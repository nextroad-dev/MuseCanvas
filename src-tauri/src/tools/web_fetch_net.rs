//! Bounded HTTP fetcher for static webpage reads (`web.fetch`).
//!
//! Policy:
//! - Supports `http://` and `https://` on any port, allowing public, local, private/intranet,
//!   and proxy/Fake-IP addresses, and respects system proxy settings.
//! - Rejects embedded userinfo/credentials, control characters, and non-HTTP(S) schemes.
//! - Follows redirects manually (max 5 hops), re-validating every hop and invoking an
//!   optional `cross_origin_guard` callback whenever origin `(scheme, host, port)` changes.
//! - Enforces `text/html`, `application/xhtml+xml`, `text/plain` content-type allowlist,
//!   15s total timeout, `CancellationToken`, 2 MiB compressed byte cap, and 4 MiB
//!   decompressed byte cap (with bounded `flate2` decoding to defeat gzip bombs).

use crate::contract::{AppError, AppResult, ErrorKind};
use flate2::read::{GzDecoder, ZlibDecoder};
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use url::Url;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_REDIRECTS: usize = 5;
pub const MAX_COMPRESSED_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_DECOMPRESSED_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_URL_BYTES: usize = 2_048;

const FETCH_USER_AGENT: &str = "MuseCanvas/1.0 (+local-first desktop workspace)";
const FETCH_ACCEPT: &str = "text/markdown, text/html;q=0.95, application/xhtml+xml;q=0.9, text/plain;q=0.8";
const FETCH_ACCEPT_ENCODING: &str = "gzip, deflate, identity";

/// Optional guard called before following a redirect to a different `(scheme, host, port)`.
/// Arguments are `(from_url, to_url)`. Returning `Err` aborts the fetch immediately.
pub type CrossOriginGuard = Arc<
    dyn Fn(String, String) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send>> + Send + Sync,
>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedDocument {
    pub requested_url: String,
    pub final_url: String,
    pub status: u16,
    pub content_type: String,
    pub body_bytes: Vec<u8>,
    pub truncated: bool,
    pub redirects: Vec<String>,
    pub retrieved_at: i64,
}

#[derive(Debug, Clone, Copy)]
struct FetchPolicy {
    request_timeout: Duration,
    max_redirects: usize,
    max_compressed_bytes: usize,
    max_decompressed_bytes: usize,
}

impl Default for FetchPolicy {
    fn default() -> Self {
        Self {
            request_timeout: REQUEST_TIMEOUT,
            max_redirects: MAX_REDIRECTS,
            max_compressed_bytes: MAX_COMPRESSED_BYTES,
            max_decompressed_bytes: MAX_DECOMPRESSED_BYTES,
        }
    }
}

/// Public entry point for `web.fetch`.
pub async fn fetch_public_webpage(
    raw_url: &str,
    cancel: CancellationToken,
    cross_origin_guard: Option<CrossOriginGuard>,
) -> AppResult<FetchedDocument> {
    fetch_with_policy(raw_url, cancel, cross_origin_guard, FetchPolicy::default()).await
}

async fn fetch_with_policy(
    raw_url: &str,
    cancel: CancellationToken,
    cross_origin_guard: Option<CrossOriginGuard>,
    policy: FetchPolicy,
) -> AppResult<FetchedDocument> {
    if crate::runtime::is_strict_offline_active() {
        return Err(AppError::new(
            ErrorKind::Network,
            "严格离线模式已开启，已阻止外部网络连接",
        ));
    }
    let mut deadline = tokio::time::Instant::now() + policy.request_timeout;
    let requested_url = raw_url.trim().to_owned();
    let mut current_url = parse_and_validate_url(&requested_url)?;
    let mut redirects: Vec<String> = Vec::new();
    let client = build_http_client(policy)?;

    loop {
        if crate::runtime::is_strict_offline_active() {
            return Err(AppError::new(
                ErrorKind::Network,
                "严格离线模式已开启，已阻止外部网络连接",
            ));
        }
        if cancel.is_cancelled() {
            return Err(AppError::new(ErrorKind::Network, "网页读取已取消"));
        }

        let send_fut = client
            .get(current_url.clone())
            .header(USER_AGENT, FETCH_USER_AGENT)
            .header(ACCEPT, FETCH_ACCEPT)
            .header(ACCEPT_ENCODING, FETCH_ACCEPT_ENCODING)
            .send();

        let response = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AppError::new(ErrorKind::Network, "网页读取已取消"));
            }
            _ = tokio::time::sleep_until(deadline) => {
                return Err(AppError::new(ErrorKind::Network, "网页读取超时"));
            }
            res = send_fut => {
                res.map_err(|e| classify_reqwest_error(&e))?
            }
        };

        let status = response.status();
        if is_redirect_status(status) {
            if redirects.len() >= policy.max_redirects {
                return Err(AppError::new(
                    ErrorKind::Network,
                    format!("网页重定向次数超过上限 ({})", policy.max_redirects),
                ));
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| AppError::new(ErrorKind::Network, "网页返回重定向但缺少 Location 头"))?;

            let next_url_raw = current_url
                .join(location)
                .map_err(|_| AppError::invalid("重定向目标 URL 无效"))?
                .to_string();
            let next_url = parse_and_validate_url(&next_url_raw)?;

            if origin_tuple(&current_url) != origin_tuple(&next_url) {
                if let Some(guard) = &cross_origin_guard {
                    let guard_fut = guard(current_url.to_string(), next_url.to_string());
                    let approval_started = tokio::time::Instant::now();
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            return Err(AppError::new(ErrorKind::Network, "网页读取已取消"));
                        }
                        res = guard_fut => res?,
                    }
                    // User deliberation is not network I/O; retain the transfer budget.
                    deadline += approval_started.elapsed();
                }
            }

            redirects.push(next_url.to_string());
            current_url = next_url;
            continue;
        }

        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(AppError::new(
                ErrorKind::Auth,
                format!("目标网页拒绝访问 (HTTP {})", status.as_u16()),
            ));
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(AppError::new(
                ErrorKind::RateLimit,
                "目标网页触发限流 (HTTP 429)",
            ));
        }
        if !status.is_success() {
            return Err(AppError::new(
                ErrorKind::Network,
                format!("目标网页返回错误状态 (HTTP {})", status.as_u16()),
            ));
        }

        let content_type_header = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let mime = extract_mime_essence(&content_type_header);
        if !is_allowed_content_type(&mime) {
            return Err(AppError::invalid(format!(
                "不支持的网页内容类型 '{}'，仅支持 text/html、application/xhtml+xml、text/markdown 和 text/plain",
                if mime.is_empty() { "unknown" } else { &mime }
            )));
        }

        let content_encoding = response
            .headers()
            .get(CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        let raw_bytes =
            read_bounded_stream(response, policy.max_compressed_bytes, &cancel, deadline).await?;
        let body_bytes =
            decode_body_bounded(&raw_bytes, &content_encoding, policy.max_decompressed_bytes)?;

        let mut final_url = current_url;
        final_url.set_fragment(None);

        return Ok(FetchedDocument {
            requested_url,
            final_url: final_url.to_string(),
            status: status.as_u16(),
            content_type: content_type_header,
            body_bytes,
            truncated: false,
            redirects,
            retrieved_at: now_unix_ms(),
        });
    }
}

fn is_redirect_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

fn origin_tuple(url: &Url) -> (String, String, u16) {
    let scheme = url.scheme().to_ascii_lowercase();
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let port = url.port_or_known_default().unwrap_or(443);
    (scheme, host, port)
}

pub(crate) fn parse_and_validate_url(raw: &str) -> AppResult<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES {
        return Err(AppError::invalid("网页 URL 为空或超过 2048 字节限制"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(AppError::invalid("网页 URL 包含非法控制字符"));
    }
    let mut url = Url::parse(trimmed).map_err(|_| AppError::invalid("网页 URL 格式无效"))?;

    if !url.username().is_empty() || url.password().is_some() {
        return Err(AppError::invalid("网页 URL 不允许包含用户名或密码凭据"));
    }

    let host_raw = url
        .host_str()
        .ok_or_else(|| AppError::invalid("网页 URL 缺少主机名"))?
        .to_ascii_lowercase();
    if host_raw.is_empty() {
        return Err(AppError::invalid("网页 URL 主机名为空"));
    }

    let scheme = url.scheme().to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return Err(AppError::invalid("仅支持 HTTP/HTTPS 协议"));
    }

    url.set_fragment(None);
    Ok(url)
}

fn build_http_client(policy: FetchPolicy) -> AppResult<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .no_gzip()
        .no_brotli()
        .timeout(policy.request_timeout)
        .build()
        .map_err(|_| AppError::internal("创建网页抓取 HTTP 客户端失败"))
}

fn extract_mime_essence(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_allowed_content_type(mime: &str) -> bool {
    matches!(
        mime,
        "text/html" | "application/xhtml+xml" | "text/plain" | "text/markdown" | "text/x-markdown"
    )
}

/// Returns `true` when `raw_url` targets localhost, a local/internal domain, or a
/// loopback/private/link-local/reserved IP address. Used to prevent leaking intranet/local
/// URLs to public third-party cloud scraping APIs and to classify self-hosted endpoints.
pub fn is_local_or_private_url(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url.trim()) else {
        return false;
    };
    let Some(host) = url.host() else {
        return false;
    };
    match host {
        url::Host::Ipv4(ip) => is_non_public_ipv4(ip),
        url::Host::Ipv6(ip) => is_non_public_ipv6(ip),
        url::Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
                || lower.ends_with(".lan")
                || lower.ends_with(".home.arpa")
                || !lower.contains('.')
        }
    }
}

fn is_non_public_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        // Shared Address Space / CGNAT (100.64.0.0/10)
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
        // Benchmarking / Fake-IP (198.18.0.0/15)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        // Reserved (240.0.0.0/4)
        || o[0] >= 240
}

fn is_non_public_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_non_public_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Unique local address fc00::/7
        || (seg0 & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (seg0 & 0xffc0) == 0xfe80
}

async fn read_bounded_stream(
    response: reqwest::Response,
    max_bytes: usize,
    cancel: &CancellationToken,
    deadline: tokio::time::Instant,
) -> AppResult<Vec<u8>> {
    if let Some(len) = response.content_length() {
        if len > max_bytes as u64 {
            return Err(AppError::invalid(format!(
                "网页响应大小超过限制 ({} bytes)",
                max_bytes
            )));
        }
    }

    let mut stream = response.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();

    loop {
        let next_chunk = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AppError::new(ErrorKind::Network, "网页读取已取消"));
            }
            _ = tokio::time::sleep_until(deadline) => {
                return Err(AppError::new(ErrorKind::Network, "网页读取超时"));
            }
            chunk = stream.next() => chunk,
        };

        let Some(chunk_res) = next_chunk else {
            break;
        };
        let chunk = chunk_res.map_err(|e| classify_reqwest_error(&e))?;
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(AppError::invalid(format!(
                "网页响应大小超过限制 ({} bytes)",
                max_bytes
            )));
        }
        buf.extend_from_slice(&chunk);
    }

    Ok(buf)
}

fn decode_body_bounded(
    raw: &[u8],
    content_encoding: &str,
    max_decompressed_bytes: usize,
) -> AppResult<Vec<u8>> {
    match content_encoding {
        "" | "identity" => {
            if raw.len() > max_decompressed_bytes {
                return Err(AppError::invalid(format!(
                    "网页正文大小超过限制 ({} bytes)",
                    max_decompressed_bytes
                )));
            }
            Ok(raw.to_vec())
        }
        "gzip" | "x-gzip" => read_limited_decoder(GzDecoder::new(raw), max_decompressed_bytes),
        "deflate" => read_limited_decoder(ZlibDecoder::new(raw), max_decompressed_bytes),
        other => Err(AppError::invalid(format!(
            "不支持的响应压缩格式: {other}"
        ))),
    }
}

fn read_limited_decoder<R: Read>(reader: R, max_bytes: usize) -> AppResult<Vec<u8>> {
    let mut limited = reader.take(max_bytes as u64 + 1);
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|_| AppError::new(ErrorKind::Network, "网页压缩内容解压失败"))?;
    if out.len() > max_bytes {
        return Err(AppError::invalid(format!(
            "网页解压后体积超过限制 ({} bytes)",
            max_bytes
        )));
    }
    Ok(out)
}

fn classify_reqwest_error(error: &reqwest::Error) -> AppError {
    if error.is_timeout() {
        AppError::new(ErrorKind::Network, "网页请求超时")
    } else {
        AppError::new(ErrorKind::Network, "网页请求失败")
    }
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, StatusCode as AxumStatus};
    use axum::response::Response;
    use axum::routing::get;
    use axum::Router;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;

    async fn spawn_server(app: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    fn test_policy() -> FetchPolicy {
        FetchPolicy::default()
    }

    #[test]
    fn allows_http_custom_ports_local_and_private_hosts_while_rejecting_credentials_and_non_http() {
        assert!(parse_and_validate_url("http://example.com/a").is_ok());
        assert!(parse_and_validate_url("https://example.com:8443/a").is_ok());
        assert!(parse_and_validate_url("http://127.0.0.1:8080/a").is_ok());
        assert!(parse_and_validate_url("https://198.18.0.1/a").is_ok());
        assert!(parse_and_validate_url("https://10.0.0.1/a").is_ok());
        assert!(parse_and_validate_url("https://localhost/a").is_ok());
        assert!(parse_and_validate_url("https://sub.localhost/a").is_ok());
        assert!(parse_and_validate_url("https://printer.local/a").is_ok());
        assert!(parse_and_validate_url("https://service.internal/").is_ok());
        assert!(parse_and_validate_url("https://example.com/ok#frag").is_ok());
        assert!(parse_and_validate_url("https://user:pass@example.com/a").is_err());
        assert!(parse_and_validate_url("file:///etc/passwd").is_err());
        assert!(parse_and_validate_url("ftp://example.com/a").is_err());
    }

    #[test]
    fn detects_local_and_private_urls_for_cloud_leak_protection() {
        assert!(is_local_or_private_url("http://localhost:11235/md"));
        assert!(is_local_or_private_url("http://sub.localhost/a"));
        assert!(is_local_or_private_url("http://127.0.0.1:8080/a"));
        assert!(is_local_or_private_url("https://10.0.0.8/internal"));
        assert!(is_local_or_private_url("https://192.168.1.10/docs"));
        assert!(is_local_or_private_url("https://172.16.5.2/docs"));
        assert!(is_local_or_private_url("https://100.64.0.5/a"));
        assert!(is_local_or_private_url("https://198.18.0.1/a"));
        assert!(is_local_or_private_url("http://[::1]:3000/a"));
        assert!(is_local_or_private_url("https://printer.local/a"));
        assert!(is_local_or_private_url("https://wiki.internal/doc"));
        assert!(is_local_or_private_url("http://intranet/doc"));

        assert!(!is_local_or_private_url("https://example.com/article"));
        assert!(!is_local_or_private_url("https://docs.rs/reqwest"));
        assert!(!is_local_or_private_url("https://1.1.1.1/"));
    }

    #[tokio::test]
    async fn accepts_negotiated_text_markdown_content_type() {
        let app = Router::new().route(
            "/doc",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
                    "# Markdown Endpoint\n\nThis page is served natively as clean markdown for agents.",
                )
            }),
        );
        let (base, handle) = spawn_server(app).await;
        let doc = fetch_with_policy(
            &format!("{base}/doc"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap();
        assert!(doc.content_type.starts_with("text/markdown"));
        assert!(String::from_utf8(doc.body_bytes)
            .unwrap()
            .contains("# Markdown Endpoint"));
        handle.abort();
    }

    #[tokio::test]
    async fn same_origin_redirect_succeeds() {
        let app = Router::new()
            .route(
                "/start",
                get(|| async {
                    Response::builder()
                        .status(AxumStatus::FOUND)
                        .header(header::LOCATION, "/final")
                        .body(Body::empty())
                        .unwrap()
                }),
            )
            .route(
                "/final",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html><title>OK</title><body><p>已到达最终页面，包含足够长度的正文内容用于验证。</p></body></html>",
                    )
                }),
            );
        let (base, handle) = spawn_server(app).await;
        let doc = fetch_with_policy(
            &format!("{base}/start"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap();
        assert_eq!(doc.final_url, format!("{base}/final"));
        assert_eq!(doc.redirects.len(), 1);
        assert!(String::from_utf8(doc.body_bytes).unwrap().contains("已到达最终页面"));
        handle.abort();
    }

    #[tokio::test]
    async fn cross_origin_redirect_respects_guard_allow_and_deny() {
        let (target_base, target_handle) = spawn_server(Router::new().route(
            "/dest",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                    "Cross-origin destination content that is sufficiently long.",
                )
            }),
        ))
        .await;
        let redirect_target = format!("{target_base}/dest");
        let (src_base, src_handle) = spawn_server(Router::new().route(
            "/go",
            get(move || {
                let loc = redirect_target.clone();
                async move {
                    Response::builder()
                        .status(AxumStatus::FOUND)
                        .header(header::LOCATION, loc)
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        ))
        .await;

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_deny = Arc::clone(&calls);
        let deny_guard: CrossOriginGuard = Arc::new(move |_from, _to| {
            calls_deny.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(AppError::invalid("user denied cross-origin redirect")) })
        });
        let err = fetch_with_policy(
            &format!("{src_base}/go"),
            CancellationToken::new(),
            Some(deny_guard),
            test_policy(),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("denied"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let allow_guard: CrossOriginGuard =
            Arc::new(|_from, _to| Box::pin(async { Ok(()) }));
        let doc = fetch_with_policy(
            &format!("{src_base}/go"),
            CancellationToken::new(),
            Some(allow_guard),
            test_policy(),
        )
        .await
        .unwrap();
        assert_eq!(doc.final_url, format!("{target_base}/dest"));

        src_handle.abort();
        target_handle.abort();
    }

    #[tokio::test]
    async fn redirect_loop_is_capped_at_max_redirects() {
        let app = Router::new().route(
            "/loop",
            get(|| async {
                Response::builder()
                    .status(AxumStatus::FOUND)
                    .header(header::LOCATION, "/loop")
                    .body(Body::empty())
                    .unwrap()
            }),
        );
        let (base, handle) = spawn_server(app).await;
        let err = fetch_with_policy(
            &format!("{base}/loop"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("重定向次数超过上限"));
        handle.abort();
    }

    #[tokio::test]
    async fn rejects_gzip_bomb_and_oversized_body() {
        let app = Router::new()
            .route(
                "/bomb",
                get(|| async {
                    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
                    let chunk = vec![b'A'; 64 * 1024];
                    for _ in 0..80 {
                        encoder.write_all(&chunk).unwrap();
                    }
                    let gz = encoder.finish().unwrap();
                    assert!(gz.len() < 100 * 1024);
                    Response::builder()
                        .header(header::CONTENT_TYPE, "text/plain")
                        .header(header::CONTENT_ENCODING, "gzip")
                        .body(Body::from(gz))
                        .unwrap()
                }),
            )
            .route(
                "/huge",
                get(|| async {
                    Response::builder()
                        .header(header::CONTENT_TYPE, "text/plain")
                        .body(Body::from(vec![b'B'; 2 * 1024 * 1024 + 128]))
                        .unwrap()
                }),
            )
            .route(
                "/json",
                get(|| async {
                    Response::builder()
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(r#"{"secret":true}"#))
                        .unwrap()
                }),
            );
        let (base, handle) = spawn_server(app).await;

        let bomb_err = fetch_with_policy(
            &format!("{base}/bomb"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert!(bomb_err.message.contains("解压后体积超过限制"));

        let huge_err = fetch_with_policy(
            &format!("{base}/huge"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert!(huge_err.message.contains("响应大小超过限制"));

        let json_err = fetch_with_policy(
            &format!("{base}/json"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert!(json_err.message.contains("不支持的网页内容类型"));

        handle.abort();
    }

    #[tokio::test]
    async fn enforces_timeout_and_cancellation() {
        let app = Router::new().route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(40)).await;
                ([(header::CONTENT_TYPE, "text/plain")], "too slow")
            }),
        );
        let (base, handle) = spawn_server(app).await;

        let short_policy = FetchPolicy {
            request_timeout: Duration::from_millis(5),
            ..FetchPolicy::default()
        };
        let timeout_err = fetch_with_policy(
            &format!("{base}/slow"),
            CancellationToken::new(),
            None,
            short_policy,
        )
        .await
        .unwrap_err();
        assert!(timeout_err.message.contains("超时"));

        let cancel = CancellationToken::new();
        cancel.cancel();
        let cancel_err =
            fetch_with_policy(&format!("{base}/slow"), cancel, None, test_policy())
                .await
                .unwrap_err();
        assert!(cancel_err.message.contains("取消"));

        let doc = fetch_with_policy(
            &format!("{base}/slow"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap();
        assert_eq!(doc.body_bytes, b"too slow");

        handle.abort();
    }

    #[test]
    fn validates_url_edges_and_classifies_ipv6_private_ranges() {
        assert!(parse_and_validate_url("").is_err());
        assert!(parse_and_validate_url(&"h".repeat(MAX_URL_BYTES + 1)).is_err());
        assert!(parse_and_validate_url("https://example.com/a\nb").is_err());
        assert!(parse_and_validate_url("https://example.com/a\u{0007}b").is_err());
        assert!(parse_and_validate_url("http://user@example.com/").is_err());
        assert!(parse_and_validate_url("mailto:user@example.com").is_err());
        assert!(parse_and_validate_url("data:text/plain,hello").is_err());

        assert!(!is_local_or_private_url("not a url"));
        assert!(!is_local_or_private_url("mailto:user@example.com"));
        assert!(is_local_or_private_url("http://[::]/"));
        assert!(is_local_or_private_url("http://[ff02::1]/"));
        assert!(is_local_or_private_url("http://[fd00::1]/"));
        assert!(is_local_or_private_url("http://[fe80::1]/"));
        assert!(is_local_or_private_url("http://[::ffff:10.0.0.1]/"));
        assert!(!is_local_or_private_url("http://[2001:4860:4860::8888]/"));
        assert!(!is_local_or_private_url("https://example.com."));
    }

    #[test]
    fn decodes_bounded_bodies_and_reports_codec_errors() {
        assert_eq!(
            decode_body_bounded(b"hello", "", 10).unwrap(),
            b"hello".to_vec()
        );
        assert_eq!(
            decode_body_bounded(b"hello", "identity", 10).unwrap(),
            b"hello".to_vec()
        );
        let too_large = decode_body_bounded(b"hello", "", 2).unwrap_err();
        assert_eq!(too_large.kind, ErrorKind::Invalid);
        assert!(too_large.message.contains("网页正文大小超过限制"));
        assert!(decode_body_bounded(b"hello", "identity", 2).is_err());

        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(b"decoded gzip payload").unwrap();
        let gz = gz.finish().unwrap();
        assert_eq!(
            decode_body_bounded(&gz, "gzip", 1024).unwrap(),
            b"decoded gzip payload".to_vec()
        );
        assert_eq!(
            decode_body_bounded(&gz, "x-gzip", 1024).unwrap(),
            b"decoded gzip payload".to_vec()
        );

        let mut zl = flate2::write::ZlibEncoder::new(Vec::new(), Compression::default());
        zl.write_all(b"decoded zlib payload").unwrap();
        let zl = zl.finish().unwrap();
        assert_eq!(
            decode_body_bounded(&zl, "deflate", 1024).unwrap(),
            b"decoded zlib payload".to_vec()
        );

        let bad_gzip = decode_body_bounded(b"not gzip", "gzip", 1024).unwrap_err();
        assert_eq!(bad_gzip.kind, ErrorKind::Network);
        assert!(bad_gzip.message.contains("解压失败"));

        let unsupported = decode_body_bounded(b"data", "br", 1024).unwrap_err();
        assert_eq!(unsupported.kind, ErrorKind::Invalid);
        assert!(unsupported.message.contains("不支持的响应压缩格式: br"));
    }

    #[tokio::test]
    async fn reports_redirect_location_and_http_status_errors() {
        use futures_util::StreamExt as _;

        let app = Router::new()
            .route(
                "/noloc",
                get(|| async {
                    Response::builder()
                        .status(AxumStatus::FOUND)
                        .body(Body::empty())
                        .unwrap()
                }),
            )
            .route(
                "/badloc",
                get(|| async {
                    Response::builder()
                        .status(AxumStatus::FOUND)
                        .header(header::LOCATION, "http://[::1")
                        .body(Body::empty())
                        .unwrap()
                }),
            )
            .route("/429", get(|| async { AxumStatus::TOO_MANY_REQUESTS }))
            .route(
                "/500",
                get(|| async { AxumStatus::INTERNAL_SERVER_ERROR }),
            )
            .route(
                "/chunked-huge",
                get(|| async {
                    let chunks = vec![
                        Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'X'; 1024 * 1024])),
                        Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'Y'; 1024 * 1024])),
                        Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'Z'; 1024 * 1024])),
                    ];
                    Response::builder()
                        .header(header::CONTENT_TYPE, "text/plain")
                        .body(Body::from_stream(futures_util::stream::iter(chunks)))
                        .unwrap()
                }),
            )
            .route(
                "/stream-pending",
                get(|| async {
                    let stream = futures_util::stream::once(async {
                        Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"partial"))
                    })
                    .chain(futures_util::stream::pending());
                    Response::builder()
                        .header(header::CONTENT_TYPE, "text/plain")
                        .body(Body::from_stream(stream))
                        .unwrap()
                }),
            );
        let (base, handle) = spawn_server(app).await;

        let noloc = fetch_with_policy(
            &format!("{base}/noloc"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert!(noloc.message.contains("缺少 Location 头"));

        let badloc = fetch_with_policy(
            &format!("{base}/badloc"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert!(badloc.message.contains("重定向目标 URL 无效"));

        let rate = fetch_with_policy(
            &format!("{base}/429"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert_eq!(rate.kind, ErrorKind::RateLimit);
        assert!(rate.message.contains("429"));

        let server_err = fetch_with_policy(
            &format!("{base}/500"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert_eq!(server_err.kind, ErrorKind::Network);
        assert!(server_err.message.contains("HTTP 500"));

        let chunked = fetch_with_policy(
            &format!("{base}/chunked-huge"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert_eq!(chunked.kind, ErrorKind::Invalid);
        assert!(chunked.message.contains("响应大小超过限制"));

        let short_policy = FetchPolicy {
            request_timeout: Duration::from_millis(80),
            ..FetchPolicy::default()
        };
        let timed_out = fetch_with_policy(
            &format!("{base}/stream-pending"),
            CancellationToken::new(),
            None,
            short_policy,
        )
        .await
        .unwrap_err();
        assert_eq!(timed_out.kind, ErrorKind::Network);
        assert!(timed_out.message.contains("超时"));

        let cancel = CancellationToken::new();
        let cancel_token = cancel.clone();
        let url = format!("{base}/stream-pending");
        let task = tokio::spawn(async move {
            fetch_with_policy(&url, cancel_token, None, test_policy()).await
        });
        tokio::time::sleep(Duration::from_millis(40)).await;
        cancel.cancel();
        let cancelled = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("cancel during body must not hang")
            .unwrap()
            .unwrap_err();
        assert!(cancelled.message.contains("网页读取已取消"));

        handle.abort();
    }

    #[tokio::test]
    async fn cross_origin_without_guard_and_guard_cancel_or_timeout() {
        let (target_base, target_handle) = spawn_server(Router::new().route(
            "/dest",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                    "Cross-origin target body content for redirect tests.",
                )
            }),
        ))
        .await;
        let redirect_target = format!("{target_base}/dest");
        let (src_base, src_handle) = spawn_server(Router::new().route(
            "/go",
            get(move || {
                let loc = redirect_target.clone();
                async move {
                    Response::builder()
                        .status(AxumStatus::FOUND)
                        .header(header::LOCATION, loc)
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        ))
        .await;

        let doc = fetch_with_policy(
            &format!("{src_base}/go"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap();
        assert_eq!(doc.final_url, format!("{target_base}/dest"));

        let pending_guard: CrossOriginGuard = Arc::new(|_from, _to| {
            Box::pin(async {
                tokio::time::sleep(Duration::from_millis(120)).await;
                Ok(())
            })
        });
        let short_policy = FetchPolicy {
            request_timeout: Duration::from_millis(60),
            ..FetchPolicy::default()
        };
        // Guard deliberation time is excluded from network I/O timeout budget.
        let paused_allowed = fetch_with_policy(
            &format!("{src_base}/go"),
            CancellationToken::new(),
            Some(pending_guard.clone()),
            short_policy,
        )
        .await
        .unwrap();
        assert_eq!(paused_allowed.redirects.len(), 1);
        assert_eq!(paused_allowed.final_url, format!("{target_base}/dest"));

        let allowed = fetch_with_policy(
            &format!("{src_base}/go"),
            CancellationToken::new(),
            Some(pending_guard.clone()),
            test_policy(),
        )
        .await
        .unwrap();
        assert_eq!(allowed.redirects.len(), 1);
        assert_eq!(allowed.final_url, format!("{target_base}/dest"));

        let cancel = CancellationToken::new();
        let cancel_token = cancel.clone();
        let url = format!("{src_base}/go");
        let guard_task = tokio::spawn(async move {
            fetch_with_policy(&url, cancel_token, Some(pending_guard), test_policy()).await
        });
        tokio::time::sleep(Duration::from_millis(40)).await;
        cancel.cancel();
        let guard_cancel = tokio::time::timeout(Duration::from_secs(2), guard_task)
            .await
            .expect("cancel during guard must not hang")
            .unwrap()
            .unwrap_err();
        assert!(guard_cancel.message.contains("网页读取已取消"));

        src_handle.abort();
        target_handle.abort();
    }

    #[tokio::test]
    async fn cancel_while_waiting_for_response_headers() {
        let app = Router::new().route(
            "/hang",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(40)).await;
                ([(header::CONTENT_TYPE, "text/plain")], "late")
            }),
        );
        let (base, handle) = spawn_server(app).await;
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let url = format!("{base}/hang");
        let task = tokio::spawn(async move {
            fetch_with_policy(&url, token, None, test_policy()).await
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        cancel.cancel();
        let err = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("cancel during send must not hang")
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("网页读取已取消"));

        let late = fetch_with_policy(
            &format!("{base}/hang"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap();
        assert_eq!(late.body_bytes, b"late");
        handle.abort();
    }

    #[tokio::test]
    async fn classifies_reqwest_timeout_and_transport_failures() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let holder = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_millis(120)).await;
                drop(stream);
            }
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(60))
            .build()
            .unwrap();
        let timeout_err = client
            .get(format!("http://127.0.0.1:{}/", addr.port()))
            .send()
            .await
            .unwrap_err();
        assert!(classify_reqwest_error(&timeout_err)
            .message
            .contains("网页请求超时"));
        holder.await.unwrap();

        let transport_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let transport_addr = transport_listener.local_addr().unwrap();
        let transport_peer = tokio::spawn(async move {
            if let Ok((socket, _)) = transport_listener.accept().await {
                drop(socket);
            }
        });
        let transport_err = client
            .get(format!("http://127.0.0.1:{}/", transport_addr.port()))
            .send()
            .await
            .unwrap_err();
        assert!(classify_reqwest_error(&transport_err)
            .message
            .contains("网页请求失败"));
        transport_peer.await.unwrap();
    }

    struct NetOfflineReset;
    impl Drop for NetOfflineReset {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    #[tokio::test]
    async fn strict_offline_blocks_initial_fetch_and_redirect_loop() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = NetOfflineReset;
        crate::runtime::set_strict_offline_active(false);
        let (base, handle) = spawn_server(Router::new().route(
            "/ok",
            get(|| async { ([(header::CONTENT_TYPE, "text/plain")], "ok") }),
        ))
        .await;

        crate::runtime::set_strict_offline_active(true);
        let err = fetch_with_policy(
            &format!("{base}/ok"),
            CancellationToken::new(),
            None,
            test_policy(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("严格离线模式已开启"));
        handle.abort();

        crate::runtime::set_strict_offline_active(false);
        let (target_base, target_handle) = spawn_server(Router::new().route(
            "/dest",
            get(|| async { ([(header::CONTENT_TYPE, "text/plain")], "dest") }),
        ))
        .await;
        let redirect_target = format!("{target_base}/dest");
        let (src_base, src_handle) = spawn_server(Router::new().route(
            "/go",
            get(move || {
                let loc = redirect_target.clone();
                async move {
                    Response::builder()
                        .status(AxumStatus::FOUND)
                        .header(header::LOCATION, loc)
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        ))
        .await;
        let guard: CrossOriginGuard = Arc::new(|_from, _to| {
            Box::pin(async {
                crate::runtime::set_strict_offline_active(true);
                Ok(())
            })
        });
        let err = fetch_with_policy(
            &format!("{src_base}/go"),
            CancellationToken::new(),
            Some(guard),
            test_policy(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("严格离线模式已开启"));
        src_handle.abort();
        target_handle.abort();
    }
}
