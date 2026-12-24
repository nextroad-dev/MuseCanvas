//! Read-only, frozen dist bytes behind short-lived, unpredictable capabilities.
//!
//! This is a protocol implementation, **not** evidence that native WebViews can load
//! opaque-origin ESM or block navigation before a network packet is sent. Release
//! builds are unavailable; debug builds additionally require an explicit opt-in.
//! Strict Offline always refuses this preview, including after that opt-in. CSP
//! blocks external subresources but is deliberately not described as a navigation
//! firewall. The embedding iframe must still use only `sandbox="allow-scripts"`.
//!
//! There are no filesystem, IPC, credential, artifact-id or Referer lookups here.
//! Registration takes ownership of already verified bytes; every request resolves
//! only an exact capability and an exact path in that immutable map. `Origin: null`
//! is not authentication. Credentialless CORS is safe only for these static bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::{rngs::OsRng, TryRngCore};
use tauri::http::{Method, Request, Response, StatusCode, Uri};

use crate::contract::{AppError, AppResult, WebAppPreviewRegistration};

const MAX_REGISTRATIONS: usize = 8;
const MAX_FILES: usize = 2_048;
const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 1_024;
const MAX_URI_BYTES: usize = 8_192;
const ENTRY_TTL: Duration = Duration::from_secs(5 * 60);
const EXPERIMENTAL_OPT_IN: &str = "MUSECANVAS_ENABLE_EXPERIMENTAL_WEBAPP_PREVIEW";
const DENY_CSP: &str = "default-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; worker-src 'none'; object-src 'none'; sandbox allow-scripts";

struct FrozenFile {
    mime: &'static str,
    bytes: Vec<u8>,
}

struct Entry {
    files: BTreeMap<String, FrozenFile>,
    csp: String,
    bytes: usize,
    expires_at: Instant,
}

/// Process-local authority to finish one snapshot read. It is deliberately not
/// serializable or cloneable, and never crosses IPC or survives an app restart.
pub(crate) struct RegistrationPermit {
    policy_generation: u64,
    created_at: Instant,
}

#[derive(Default)]
struct Registry {
    entries: BTreeMap<String, Entry>,
    total_bytes: usize,
    strict_offline: bool,
    policy_generation: u64,
}

impl Registry {
    fn prepare_registration(&self, now: Instant) -> AppResult<RegistrationPermit> {
        if self.strict_offline {
            return Err(offline_error());
        }
        Ok(RegistrationPermit {
            policy_generation: self.policy_generation,
            created_at: now,
        })
    }

    fn register_prepared(
        &mut self,
        permit: RegistrationPermit,
        files: BTreeMap<String, (String, Vec<u8>)>,
        entry: &str,
        now: Instant,
    ) -> AppResult<WebAppPreviewRegistration> {
        if self.strict_offline {
            return Err(offline_error());
        }
        if permit.policy_generation != self.policy_generation
            || now.saturating_duration_since(permit.created_at) >= ENTRY_TTL
        {
            return Err(AppError::invalid(
                "webappPreviewUnavailable: 预览准备许可已因策略变化或超时失效，请重新打开预览。",
            ));
        }
        self.register(files, entry, now)
    }

    fn register(
        &mut self,
        files: BTreeMap<String, (String, Vec<u8>)>,
        entry: &str,
        now: Instant,
    ) -> AppResult<WebAppPreviewRegistration> {
        if self.strict_offline {
            return Err(offline_error());
        }
        let (files, bytes) = validate_files(files, entry)?;
        // Expiry may reclaim a slot, but memory/count pressure must never revoke
        // a live pane: revoking its resources cannot unload an executing script.
        self.prune_expired(now);
        let next_bytes = self.total_bytes.checked_add(bytes)
            .filter(|total| *total <= MAX_TOTAL_BYTES)
            .filter(|_| self.entries.len() < MAX_REGISTRATIONS)
            .ok_or_else(|| AppError::invalid("webappPreviewUnavailable: 网页预览注册数或总内存已达上限，请先关闭其他预览后重试。"))?;
        let token = loop {
            let mut random = [0u8; 32];
            OsRng
                .try_fill_bytes(&mut random)
                .map_err(|_| AppError::internal("网页预览随机能力令牌生成失败。"))?;
            let candidate: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
            if !self.entries.contains_key(&candidate) {
                break candidate;
            }
        };
        let expires_at = now
            .checked_add(ENTRY_TTL)
            .ok_or_else(|| AppError::internal("网页预览截止时间溢出。"))?;
        // Sample wall time *before* monotonic time. Flooring the resulting Unix
        // milliseconds makes the advertised deadline no later than the backend
        // deadline, including time spent validating or generating the token.
        let wall_now = SystemTime::now();
        let unix_expires_at = unix_deadline_ms(expires_at, wall_now, Instant::now())?;
        self.total_bytes = next_bytes;
        self.entries.insert(
            token.clone(),
            Entry {
                files,
                csp: snapshot_csp(&token),
                bytes,
                expires_at,
            },
        );
        Ok(WebAppPreviewRegistration {
            url: crate::artifact_preview::preview_url(&format!("webapp/{token}/index.html")),
            id: token,
            expires_at: unix_expires_at,
        })
    }

    fn respond(&mut self, request: &Request<Vec<u8>>, now: Instant) -> Response<Vec<u8>> {
        let mut response = self.respond_inner(request, now);
        if request.method() == Method::HEAD {
            response.body_mut().clear();
        }
        response
    }

    fn respond_inner(&mut self, request: &Request<Vec<u8>>, now: Instant) -> Response<Vec<u8>> {
        if self.strict_offline {
            return text_response(
                StatusCode::FORBIDDEN,
                "webapp preview unavailable in strict offline mode",
            );
        }
        let Some((token, path)) = resource_from_uri(request.uri()) else {
            return text_response(StatusCode::NOT_FOUND, "not found");
        };
        self.prune_expired(now);
        let Some(entry) = self.entries.get(token) else {
            return text_response(StatusCode::NOT_FOUND, "not found");
        };
        let Some(file) = entry.files.get(&path) else {
            // No directory indexes, history fallback, redirects or sibling trees.
            return text_response(StatusCode::NOT_FOUND, "not found");
        };
        match *request.method() {
            Method::GET | Method::HEAD => response(
                StatusCode::OK,
                if request.method() == Method::HEAD {
                    Vec::new()
                } else {
                    file.bytes.clone()
                },
                file.bytes.len(),
                file.mime,
                &entry.csp,
            ),
            Method::OPTIONS => {
                let requested_method = request.headers().get("access-control-request-method");
                let valid_method =
                    requested_method.is_none_or(|value| value == "GET" || value == "HEAD");
                let has_custom_headers = request
                    .headers()
                    .get("access-control-request-headers")
                    .is_some_and(|value| !value.as_bytes().is_empty());
                if !valid_method || has_custom_headers {
                    return text_response(
                        StatusCode::FORBIDDEN,
                        "only credentialless GET and HEAD are supported",
                    );
                }
                let mut result =
                    response(StatusCode::NO_CONTENT, Vec::new(), 0, file.mime, &entry.csp);
                // RFC 9110: a 204 response must not carry Content-Length.
                result.headers_mut().remove("content-length");
                result.headers_mut().insert(
                    "access-control-allow-methods",
                    "GET, HEAD, OPTIONS".parse().expect("fixed header"),
                );
                result
                    .headers_mut()
                    .insert("access-control-max-age", "0".parse().expect("fixed header"));
                result
            }
            _ => {
                let mut result =
                    text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
                result
                    .headers_mut()
                    .insert("allow", "GET, HEAD, OPTIONS".parse().expect("fixed header"));
                result
            }
        }
    }

    fn release(&mut self, id: &str) {
        if let Some(entry) = self.entries.remove(id) {
            self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
        }
    }

    fn set_strict_offline(&mut self, offline: bool) -> usize {
        if self.strict_offline != offline {
            // Exhaustion poisons the registry rather than rebinding an ancient
            // preparation to a reused generation. This cannot wrap silently.
            self.policy_generation = self
                .policy_generation
                .checked_add(1)
                .expect("webapp preview policy generation exhausted");
        }
        self.strict_offline = offline;
        if offline {
            let removed = self.entries.len();
            self.entries.clear();
            self.total_bytes = 0;
            removed
        } else {
            0
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        self.entries.retain(|_, entry| now < entry.expires_at);
        self.total_bytes = self.entries.values().map(|entry| entry.bytes).sum();
    }
}

fn unix_deadline_ms(deadline: Instant, wall_now: SystemTime, mono_now: Instant) -> AppResult<i64> {
    let remaining = deadline
        .checked_duration_since(mono_now)
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(|| {
            AppError::invalid("webappPreviewUnavailable: 预览注册准备已超时，请重试。")
        })?;
    let unix_expiry = wall_now
        .checked_add(remaining)
        .and_then(|expiry| expiry.duration_since(UNIX_EPOCH).ok())
        .and_then(|expiry| i64::try_from(expiry.as_millis()).ok())
        .ok_or_else(|| AppError::internal("网页预览 Unix 截止时间不可用。"))?;
    Ok(unix_expiry)
}

fn global_registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

fn with_registry<T>(f: impl FnOnce(&mut Registry) -> T) -> AppResult<T> {
    let mut registry = global_registry()
        .lock()
        .map_err(|_| AppError::internal("网页预览注册表不可用。"))?;
    Ok(f(&mut registry))
}

fn offline_error() -> AppError {
    AppError::invalid("webappPreviewUnavailable: 严格离线模式下禁止网页项目运行预览：原生自导航与重定向的发包前阻断尚未验证。仍可读取文件与导出。")
}

fn check_availability(debug: bool, opted_in: bool, strict_offline: bool) -> AppResult<()> {
    if strict_offline {
        return Err(offline_error());
    }
    if !debug {
        return Err(AppError::invalid("webappPreviewUnavailable: 当前发行构建尚未通过原生 WebView 多文件协议与导航隔离验证，网页项目运行预览已禁用。"));
    }
    if !opted_in {
        return Err(AppError::invalid(format!("webappPreviewUnavailable: 网页项目运行预览尚未通过原生 WebView 验证；仅调试构建可显式设置 {EXPERIMENTAL_OPT_IN}=1 启用实验功能。该功能不保证阻止页面自导航联网。")));
    }
    Ok(())
}

/// Fails closed until platform-native validation is available. An environment
/// variable can never enable a release build, nor override Strict Offline.
pub fn availability() -> AppResult<()> {
    prepare_registration().map(|_| ())
}

/// Capture policy before the command starts its potentially slow blob reads.
/// A later registration must consume this exact, still-current preparation.
pub(crate) fn prepare_registration() -> AppResult<RegistrationPermit> {
    let global_offline = crate::artifact_preview::is_strict_offline();
    let opted_in = std::env::var(EXPERIMENTAL_OPT_IN).is_ok_and(|value| value == "1");
    with_registry(|registry| {
        check_availability(
            cfg!(debug_assertions),
            opted_in,
            global_offline || registry.strict_offline,
        )?;
        registry.prepare_registration(Instant::now())
    })?
}

/// Copies no path from a request or manifest to disk. The caller must have
/// authorized and verified the complete snapshot before transferring its bytes.
/// `id` is a bearer capability, not a stable artifact or version identifier.
pub fn register(
    files: BTreeMap<String, (String, Vec<u8>)>,
    entry: &str,
) -> AppResult<WebAppPreviewRegistration> {
    register_prepared(prepare_registration()?, files, entry)
}

pub(crate) fn register_prepared(
    permit: RegistrationPermit,
    files: BTreeMap<String, (String, Vec<u8>)>,
    entry: &str,
) -> AppResult<WebAppPreviewRegistration> {
    let global_offline = crate::artifact_preview::is_strict_offline();
    let opted_in = std::env::var(EXPERIMENTAL_OPT_IN).is_ok_and(|value| value == "1");
    with_registry(|registry| {
        check_availability(
            cfg!(debug_assertions),
            opted_in,
            global_offline || registry.strict_offline,
        )?;
        registry.register_prepared(permit, files, entry, Instant::now())
    })?
}

/// Idempotently revokes only this registration, never a stable artifact id.
pub fn release(id: &str) {
    let _ = with_registry(|registry| registry.release(id));
}

/// Call alongside the global offline policy transition. The frontend must also
/// unload active iframes: revoking bytes cannot stop an already loaded script.
pub fn set_strict_offline(offline: bool) -> usize {
    with_registry(|registry| registry.set_strict_offline(offline)).unwrap_or(0)
}

/// Dispatch only `/webapp` and `/webapp/…` here, before locking the legacy HTML
/// registry. Invalid/expired tokens never fall through to that legacy channel.
pub fn respond(request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let global_offline = crate::artifact_preview::is_strict_offline();
    let opted_in = std::env::var(EXPERIMENTAL_OPT_IN).is_ok_and(|value| value == "1");
    let mut result = with_registry(|registry| {
        if global_offline || registry.strict_offline {
            return text_response(
                StatusCode::FORBIDDEN,
                "webapp preview unavailable in strict offline mode",
            );
        }
        if check_availability(cfg!(debug_assertions), opted_in, false).is_err() {
            return text_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "webapp preview unavailable: native WebView validation is incomplete",
            );
        }
        registry.respond(request, Instant::now())
    })
    .unwrap_or_else(|_| {
        text_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "webapp preview unavailable",
        )
    });
    if request.method() == Method::HEAD {
        result.body_mut().clear();
    }
    result
}

fn validate_files(
    files: BTreeMap<String, (String, Vec<u8>)>,
    entry: &str,
) -> AppResult<(BTreeMap<String, FrozenFile>, usize)> {
    if entry != "index.html" {
        return Err(AppError::invalid(
            "网页项目预览仅支持固定入口 index.html；请在外部以相对 base 与 hash 路由重新构建。",
        ));
    }
    if files.is_empty() || files.len() > MAX_FILES {
        return Err(AppError::invalid("网页预览文件数超出限制（1–2048）。"));
    }
    let Some((_, html)) = files.get(entry) else {
        return Err(AppError::invalid("网页预览缺少 index.html 入口。"));
    };
    if html.is_empty() || std::str::from_utf8(html).map_or(true, |text| text.trim().is_empty()) {
        return Err(AppError::invalid(
            "网页预览 index.html 必须是非空 UTF-8 HTML。",
        ));
    }
    let mut portable_paths = BTreeSet::new();
    let mut directory_spellings = BTreeMap::new();
    let mut total = 0usize;
    for (path, (_, bytes)) in &files {
        if !valid_path(path)
            || super::import::is_excluded_path(path)
            || !portable_paths.insert(path.to_lowercase())
        {
            return Err(AppError::invalid(format!(
                "网页预览路径不规范、含敏感文件、保留名称或跨平台重名：{path}"
            )));
        }
        for (offset, _) in path.match_indices('/') {
            let prefix = &path[..offset];
            if directory_spellings
                .insert(prefix.to_lowercase(), prefix)
                .is_some_and(|previous| previous != prefix)
            {
                return Err(AppError::invalid("网页预览路径存在跨平台目录重名。"));
            }
        }
        if bytes.len() > MAX_FILE_BYTES {
            return Err(AppError::invalid("网页预览单文件超过 16 MiB 限制。"));
        }
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| AppError::invalid("网页预览文件体积溢出。"))?;
        if total > MAX_SNAPSHOT_BYTES {
            return Err(AppError::invalid("网页预览快照超过 32 MiB 限制。"));
        }
    }
    for path in &portable_paths {
        for (index, _) in path.match_indices('/') {
            if portable_paths.contains(&path[..index]) {
                return Err(AppError::invalid("网页预览路径存在文件与目录冲突。"));
            }
        }
    }
    let mut frozen = BTreeMap::new();
    for (path, (provided_mime, bytes)) in files {
        let mime = canonical_mime(&path, &provided_mime)?;
        if mime.starts_with("text/")
            || matches!(
                mime,
                "application/json"
                    | "application/manifest+json"
                    | "application/xml"
                    | "image/svg+xml"
            )
        {
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| AppError::invalid(format!("网页预览文本文件不是 UTF-8：{path}")))?;
            super::import::validate_compatibility(&path, mime, text)?;
        }
        frozen.insert(path, FrozenFile { mime, bytes });
    }
    Ok((frozen, total))
}

fn valid_path(path: &str) -> bool {
    super::manifest::validate_path(path).is_ok()
}

fn canonical_mime(path: &str, provided: &str) -> AppResult<&'static str> {
    if provided.len() > 128 || provided.chars().any(char::is_control) {
        return Err(AppError::invalid("网页预览 MIME 无效。"));
    }
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let mime = match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    };
    let supplied = provided
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let expected = mime.split(';').next().unwrap_or(mime);
    let alias = matches!(
        (expected, supplied.as_str()),
        (
            "text/javascript",
            "application/javascript" | "application/ecmascript" | "text/ecmascript"
        ) | ("image/x-icon", "image/vnd.microsoft.icon")
            | ("font/woff", "application/font-woff")
    );
    if supplied != expected && !alias {
        return Err(AppError::invalid(format!(
            "网页预览文件 MIME 与扩展名不匹配：{path}（应为 {expected}）。"
        )));
    }
    Ok(mime)
}

fn resource_from_uri(uri: &Uri) -> Option<(&str, String)> {
    if uri.to_string().len() > MAX_URI_BYTES {
        return None;
    }
    match (uri.scheme_str()?, uri.authority()?.as_str()) {
        ("musecanvas-artifact", "localhost")
        | ("http" | "https", "musecanvas-artifact.localhost") => {}
        _ => return None,
    }
    let (token, encoded) = uri.path().strip_prefix("/webapp/")?.split_once('/')?;
    if token.len() != 64
        || !token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    if encoded.len() > MAX_PATH_BYTES * 3 {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut cursor = encoded.as_bytes().iter().copied();
    while let Some(byte) = cursor.next() {
        if byte == b'%' {
            let high = (cursor.next()? as char).to_digit(16)?;
            let low = (cursor.next()? as char).to_digit(16)?;
            let decoded = ((high << 4) | low) as u8;
            // Browsers escape spaces, braces, backticks and UTF-8 in otherwise
            // supported path segments. Separators, dots, %, ? and # must never
            // acquire alternate or twice-decoded spellings.
            if decoded.is_ascii() && !matches!(decoded, b' ' | b'{' | b'}' | b'`') {
                return None;
            }
            bytes.push(decoded);
        } else {
            bytes.push(byte);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    valid_path(&path).then_some((token, path))
}

fn snapshot_csp(token: &str) -> String {
    let sources = format!("musecanvas-artifact://localhost/webapp/{token}/ http://musecanvas-artifact.localhost/webapp/{token}/ https://musecanvas-artifact.localhost/webapp/{token}/");
    format!("default-src 'none'; script-src 'unsafe-inline' {sources}; style-src 'unsafe-inline' {sources}; img-src {sources} data: blob:; font-src {sources} data:; media-src {sources} data: blob:; connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; sandbox allow-scripts")
}

fn response(
    status: StatusCode,
    body: Vec<u8>,
    length: usize,
    mime: &str,
    csp: &str,
) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("content-type", mime)
        .header("content-length", length.to_string())
        .header("access-control-allow-origin", "*")
        .header("content-security-policy", csp)
        .header("cross-origin-resource-policy", "cross-origin")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .header("cache-control", "no-store")
        .header("x-dns-prefetch-control", "off")
        .header(
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
        )
        .body(body)
        .expect("all preview response headers are generated from fixed values and validated tokens")
}

fn text_response(status: StatusCode, text: &'static str) -> Response<Vec<u8>> {
    response(
        status,
        text.as_bytes().to_vec(),
        text.len(),
        "text/plain; charset=utf-8",
        DENY_CSP,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> BTreeMap<String, (String, Vec<u8>)> {
        BTreeMap::from([
            ("index.html".into(), ("text/html".into(), br##"<!doctype html><link rel="stylesheet" href="./assets/main.css"><script type="module" src="./assets/main.js"></script><a href="#/about">hash route</a>"##.to_vec())),
            ("assets/main.js".into(), ("text/javascript".into(), b"import {message} from './nested/message.js'; import('./lazy.js').then(m => document.title=message+m.value);".to_vec())),
            ("assets/nested/message.js".into(), ("application/javascript".into(), b"export const message='frozen';".to_vec())),
            ("assets/lazy.js".into(), ("text/javascript".into(), b"export const value=' dynamic';".to_vec())),
            ("assets/main.css".into(), ("text/css".into(), b"@import './nested/colors.css'; @font-face{font-family:fixture;src:url('./fixture.woff2')}body{background-image:url('./pixel.png')}".to_vec())),
            ("assets/nested/colors.css".into(), ("text/css".into(), b"body{color:rgb(1,2,3)}".to_vec())),
            ("assets/fixture.woff2".into(), ("font/woff2".into(), b"wOF2\0\0\0\0".to_vec())),
            ("assets/pixel.png".into(), ("image/png".into(), vec![137, 80, 78, 71, 13, 10, 26, 10])),
            ("assets/空 白.txt".into(), ("text/plain".into(), b"unicode".to_vec())),
            ("assets/empty.txt".into(), ("text/plain".into(), Vec::new())),
        ])
    }

    fn request(method: Method, uri: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(Vec::new())
            .unwrap()
    }

    fn resource_url(registration: &WebAppPreviewRegistration, path: &str) -> String {
        format!(
            "{}/{}",
            registration.url.strip_suffix("/index.html").unwrap(),
            path
        )
    }

    fn header<'a>(response: &'a Response<Vec<u8>>, name: &str) -> &'a str {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
    }

    #[test]
    fn frozen_multifile_gets_have_exact_bytes_mime_and_credentialless_cors() {
        let now = Instant::now();
        let files = fixture();
        let mut registry = Registry::default();
        let registration = registry.register(files.clone(), "index.html", now).unwrap();
        for (path, (mime, bytes)) in files.iter().filter(|(path, _)| path.is_ascii()) {
            let mut req = request(Method::GET, &resource_url(&registration, path));
            req.headers_mut().insert("origin", "null".parse().unwrap());
            let response = registry.respond(&req, now);
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(response.body(), bytes, "{path}");
            let expected_mime = if mime == "application/javascript" {
                "text/javascript"
            } else {
                mime
            };
            assert_eq!(
                header(&response, "content-type").split(';').next().unwrap(),
                expected_mime
            );
            assert_eq!(header(&response, "access-control-allow-origin"), "*");
            assert_eq!(header(&response, "access-control-allow-credentials"), "");
            assert_eq!(header(&response, "x-content-type-options"), "nosniff");
            assert_eq!(header(&response, "cache-control"), "no-store");
            assert_eq!(header(&response, "referrer-policy"), "no-referrer");
            assert_eq!(header(&response, "set-cookie"), "");
        }
    }

    #[test]
    fn head_and_minimal_preflight_preserve_the_authorized_resource_boundary() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let registration = registry.register(fixture(), "index.html", now).unwrap();
        let url = resource_url(&registration, "assets/main.js");
        let get = registry.respond(&request(Method::GET, &url), now);
        let head = registry.respond(&request(Method::HEAD, &url), now);
        assert_eq!(head.status(), StatusCode::OK);
        assert!(head.body().is_empty());
        assert_eq!(
            header(&head, "content-length"),
            get.body().len().to_string()
        );
        assert_eq!(header(&head, "content-type"), header(&get, "content-type"));
        let mut options = request(Method::OPTIONS, &url);
        options
            .headers_mut()
            .insert("origin", "null".parse().unwrap());
        options
            .headers_mut()
            .insert("access-control-request-method", "GET".parse().unwrap());
        let response = registry.respond(&options, now);
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(response.body().is_empty());
        assert_eq!(header(&response, "content-length"), "");
        assert_eq!(
            header(&response, "access-control-allow-methods"),
            "GET, HEAD, OPTIONS"
        );
        assert_eq!(header(&response, "access-control-max-age"), "0");
        options.headers_mut().insert(
            "access-control-request-headers",
            "authorization".parse().unwrap(),
        );
        assert_eq!(
            registry.respond(&options, now).status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            registry.respond(&request(Method::POST, &url), now).status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        assert_eq!(
            registry
                .respond(
                    &request(Method::OPTIONS, &resource_url(&registration, "missing.js")),
                    now
                )
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn missing_modules_and_history_routes_are_404_not_entry_html() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let registration = registry.register(fixture(), "index.html", now).unwrap();
        for path in [
            "assets/missing.js",
            "about",
            "",
            "assets/",
            "index.html/extra",
        ] {
            let response = registry.respond(
                &request(Method::GET, &resource_url(&registration, path)),
                now,
            );
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            assert_eq!(
                header(&response, "content-type"),
                "text/plain; charset=utf-8"
            );
            assert!(!response.body().starts_with(b"<!doctype"));
        }
        let response = registry.respond(
            &request(Method::GET, &format!("{}?cache=1", registration.url)),
            now,
        );
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[test]
    fn strict_decoding_rejects_traversal_encoded_separators_and_double_encoding() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let registration = registry.register(fixture(), "index.html", now).unwrap();
        for path in [
            "../index.html",
            "assets/../main.js",
            "%2e%2e/index.html",
            "assets/%2E%2E/main.js",
            "assets%2fmain.js",
            "assets%5cmain.js",
            "assets/%252e%252e/main.js",
            "assets/%00.js",
            "assets/%FF.js",
            "assets/%",
            "assets/%GG.js",
            "assets//main.js",
            "assets/./main.js",
            "C:/secret",
            "assets/main.js%3fraw",
            "assets/main.js%23x",
        ] {
            assert_eq!(
                registry
                    .respond(
                        &request(Method::GET, &resource_url(&registration, path)),
                        now
                    )
                    .status(),
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
        let unicode = resource_url(&registration, "assets/%E7%A9%BA%20%E7%99%BD.txt");
        let response = registry.respond(&request(Method::GET, &unicode), now);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), b"unicode");
        assert_eq!(
            registry
                .respond(
                    &request(
                        Method::GET,
                        &resource_url(&registration, "assets/%6dain.js")
                    ),
                    now
                )
                .status(),
            StatusCode::NOT_FOUND,
            "noncanonical encoded ASCII must not alias a filename"
        );
    }

    #[test]
    fn browser_encoded_filename_punctuation_resolves_only_within_the_same_capability() {
        let now = Instant::now();
        let mut files = fixture();
        files.insert(
            "assets/data{v1}`.bin".into(),
            ("application/octet-stream".into(), vec![0, 255, 42]),
        );
        let mut registry = Registry::default();
        let registration = registry.register(files, "index.html", now).unwrap();
        let response = registry.respond(
            &request(
                Method::GET,
                &resource_url(&registration, "assets/data%7Bv1%7D%60.bin"),
            ),
            now,
        );
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), &[0, 255, 42]);
        let other = registry.register(fixture(), "index.html", now).unwrap();
        assert_eq!(
            registry
                .respond(
                    &request(
                        Method::GET,
                        &resource_url(&other, "assets/data%7Bv1%7D%60.bin")
                    ),
                    now,
                )
                .status(),
            StatusCode::NOT_FOUND,
        );
    }

    #[test]
    fn only_exact_protocol_authorities_and_plain_random_tokens_are_accepted() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let registration = registry.register(fixture(), "index.html", now).unwrap();
        assert_eq!(registration.id.len(), 64);
        assert!(registration
            .id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        for origin in [
            "musecanvas-artifact://localhost",
            "http://musecanvas-artifact.localhost",
            "https://musecanvas-artifact.localhost",
        ] {
            assert_eq!(
                registry
                    .respond(
                        &request(
                            Method::GET,
                            &format!("{origin}/webapp/{}/index.html", registration.id)
                        ),
                        now
                    )
                    .status(),
                StatusCode::OK
            );
        }
        for uri in [
            format!("https://evil.invalid/webapp/{}/index.html", registration.id),
            format!(
                "musecanvas-artifact://evil.invalid/webapp/{}/index.html",
                registration.id
            ),
            format!(
                "musecanvas-artifact://localhost:9/webapp/{}/index.html",
                registration.id
            ),
            format!(
                "musecanvas-artifact://user@localhost/webapp/{}/index.html",
                registration.id
            ),
            format!(
                "musecanvas-artifact://localhost/webapp/%{}/index.html",
                registration.id
            ),
            "musecanvas-artifact://localhost/webapp/known-artifact-id/index.html".into(),
        ] {
            assert_eq!(
                registry.respond(&request(Method::GET, &uri), now).status(),
                StatusCode::NOT_FOUND,
                "{uri}"
            );
        }
    }

    #[test]
    fn origin_is_not_authentication_and_one_registration_cannot_address_another_tree() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let first = registry.register(fixture(), "index.html", now).unwrap();
        let mut other = fixture();
        other.insert(
            "private.txt".into(),
            ("text/plain".into(), b"only second".to_vec()),
        );
        let second = registry.register(other, "index.html", now).unwrap();
        assert_ne!(first.id, second.id);
        let mut unknown = request(Method::GET, "musecanvas-artifact://localhost/webapp/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/index.html");
        unknown
            .headers_mut()
            .insert("origin", "null".parse().unwrap());
        assert_eq!(
            registry.respond(&unknown, now).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry
                .respond(
                    &request(Method::GET, &resource_url(&first, "private.txt")),
                    now
                )
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry
                .respond(
                    &request(Method::GET, &resource_url(&second, "private.txt")),
                    now
                )
                .body(),
            b"only second"
        );
        let mut arbitrary_origin = request(Method::GET, &first.url);
        arbitrary_origin
            .headers_mut()
            .insert("origin", "https://untrusted.invalid".parse().unwrap());
        assert_eq!(
            registry.respond(&arbitrary_origin, now).status(),
            StatusCode::OK,
            "the unpredictable token, not Origin, authorizes these public static bytes"
        );
    }

    #[test]
    fn response_csp_scopes_subresources_to_this_token_without_claiming_navigation_is_safe() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let registration = registry.register(fixture(), "index.html", now).unwrap();
        let response = registry.respond(&request(Method::GET, &registration.url), now);
        let csp = header(&response, "content-security-policy");
        assert!(csp.contains(&format!("/webapp/{}/", registration.id)));
        for directive in [
            "default-src 'none'",
            "connect-src 'none'",
            "worker-src 'none'",
            "frame-src 'none'",
            "object-src 'none'",
            "base-uri 'none'",
            "form-action 'none'",
            "sandbox allow-scripts",
        ] {
            assert!(csp.contains(directive), "{directive}: {csp}");
        }
        for forbidden in [
            "allow-same-origin",
            "'unsafe-eval'",
            "script-src *",
            " https:;",
            " http:;",
        ] {
            assert!(!csp.contains(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn release_expiry_and_strict_offline_destroy_authority() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let registration = registry.register(fixture(), "index.html", now).unwrap();
        registry.release(&registration.id);
        registry.release("unknown");
        assert_eq!(
            registry
                .respond(&request(Method::GET, &registration.url), now)
                .status(),
            StatusCode::NOT_FOUND
        );
        let expired = registry.register(fixture(), "index.html", now).unwrap();
        assert_eq!(
            registry
                .respond(&request(Method::GET, &expired.url), now + ENTRY_TTL)
                .status(),
            StatusCode::NOT_FOUND
        );
        let active = registry.register(fixture(), "index.html", now).unwrap();
        assert_eq!(registry.set_strict_offline(true), 1);
        assert!(registry
            .register(fixture(), "index.html", now)
            .unwrap_err()
            .message
            .contains("严格离线"));
        assert_eq!(
            registry
                .respond(&request(Method::GET, &active.url), now)
                .status(),
            StatusCode::FORBIDDEN
        );
        registry.set_strict_offline(false);
        assert_eq!(
            registry
                .respond(&request(Method::GET, &active.url), now)
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn registration_reports_a_frontend_deadline_no_later_than_its_backend_expiry() {
        let now = Instant::now();
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        // Account for time already spent validating: adding the full TTL to a
        // later wall-clock read would leave an already-loaded frame alive too long.
        let registered_at = now - Duration::from_secs(17);
        let mut registry = Registry::default();
        let registration = registry
            .register(fixture(), "index.html", registered_at)
            .unwrap();
        let serialized = serde_json::to_value(&registration).unwrap();
        let expires_at = serialized
            .get("expiresAt")
            .and_then(serde_json::Value::as_i64)
            .expect(
                "webapp registration must expose its backend-bound expiry in Unix milliseconds",
            );
        assert_eq!(registration.expires_at, expires_at);
        assert_eq!(serialized.as_object().unwrap().len(), 3);
        assert!(expires_at > unix_ms);
        assert!(
            expires_at <= unix_ms + ENTRY_TTL.as_millis() as i64 - 17_000,
            "validation time must not extend frontend lifetime beyond backend authority"
        );
        let deadline = registered_at + ENTRY_TTL;
        assert_eq!(
            registry
                .respond(
                    &request(Method::GET, &registration.url),
                    deadline - Duration::from_nanos(1)
                )
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            registry
                .respond(&request(Method::GET, &registration.url), deadline)
                .status(),
            StatusCode::NOT_FOUND
        );
        assert!(
            registry.register(fixture(), "index.html", deadline).is_ok(),
            "normal expiry must reclaim capacity without evicting a live registration"
        );
    }

    #[test]
    fn unix_expiry_conversion_floors_fractional_milliseconds_and_rejects_expired_deadlines() {
        let now = Instant::now();
        let wall = UNIX_EPOCH + Duration::new(1_800_000_000, 999_999_900);
        let deadline = now + Duration::from_micros(1_001);
        let mono_sample = now + Duration::from_nanos(333);
        let expires_at = unix_deadline_ms(deadline, wall, mono_sample).unwrap();
        let exact = wall.duration_since(UNIX_EPOCH).unwrap() + (deadline - mono_sample);
        assert_eq!(expires_at as u128, exact.as_millis());
        assert!(
            Duration::from_millis(expires_at as u64) <= exact,
            "serialization must never round a frontend deadline past the backend cutoff"
        );
        assert!(unix_deadline_ms(deadline, wall, deadline).is_err());
        assert!(unix_deadline_ms(deadline, wall, deadline + Duration::from_nanos(1)).is_err());
    }

    #[test]
    fn offline_round_trips_and_expiry_reject_late_preparations_without_evicting_active_panes() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let stale = registry.prepare_registration(now).unwrap();
        registry.set_strict_offline(true);
        assert!(registry.prepare_registration(now).is_err());
        registry.set_strict_offline(false);
        let active = registry.register(fixture(), "index.html", now).unwrap();
        assert!(
            registry
                .register_prepared(stale, fixture(), "index.html", now)
                .is_err(),
            "a policy round-trip must not resurrect a previously started snapshot load"
        );
        assert_eq!(registry.entries.len(), 1);
        assert_eq!(
            registry
                .respond(&request(Method::GET, &active.url), now)
                .status(),
            StatusCode::OK
        );
        let expired = registry.prepare_registration(now).unwrap();
        assert!(registry
            .register_prepared(expired, fixture(), "index.html", now + ENTRY_TTL)
            .is_err());
        let current = registry.prepare_registration(now + ENTRY_TTL).unwrap();
        assert!(registry
            .register_prepared(current, fixture(), "index.html", now + ENTRY_TTL)
            .is_ok());
    }

    #[test]
    fn registration_rejects_noncanonical_paths_case_collisions_and_wrong_mime() {
        let now = Instant::now();
        for path in [
            "/absolute.js",
            "../parent.js",
            "assets/../parent.js",
            "assets\\windows.js",
            "assets/%2e.js",
            "assets//double.js",
            "assets/./dot.js",
            "assets/a.js?query",
            "assets/a.js#fragment",
            "assets/C:drive",
            "assets/CON.txt",
            "assets/trailing.",
            "assets/a\u{202e}js",
        ] {
            let mut files = fixture();
            files.insert(path.into(), ("text/javascript".into(), b"x".to_vec()));
            assert!(
                Registry::default()
                    .register(files, "index.html", now)
                    .is_err(),
                "{path}"
            );
        }
        let mut duplicate = fixture();
        duplicate.insert(
            "ASSETS/MAIN.JS".into(),
            ("text/javascript".into(), b"x".to_vec()),
        );
        assert!(Registry::default()
            .register(duplicate, "index.html", now)
            .is_err());
        let mut mime = fixture();
        mime.get_mut("assets/main.js").unwrap().0 = "text/html".into();
        assert!(Registry::default()
            .register(mime, "index.html", now)
            .is_err());
        let mut header_injection = fixture();
        header_injection.get_mut("assets/main.js").unwrap().0 =
            "text/javascript\r\nx-evil: yes".into();
        assert!(Registry::default()
            .register(header_injection, "index.html", now)
            .is_err());
        assert!(Registry::default()
            .register(fixture(), "other.html", now)
            .is_err());
    }

    #[test]
    fn registration_rejects_excluded_files_and_case_colliding_directory_spellings() {
        let now = Instant::now();
        for (path, mime) in [
            ("Assets/other.js", "text/javascript"),
            (".env.production", "application/octet-stream"),
            ("node_modules/package/main.js", "text/javascript"),
            ("assets/main.js.map", "application/json"),
        ] {
            let mut files = fixture();
            files.insert(path.into(), (mime.into(), b"{}".to_vec()));
            assert!(
                Registry::default()
                    .register(files, "index.html", now)
                    .is_err(),
                "accepted {path}"
            );
        }
    }

    #[test]
    fn incompatible_root_assets_and_base_tags_are_rejected_without_rewriting_any_bytes() {
        let now = Instant::now();
        for (path, content) in [
            (
                "index.html",
                r#"<script type="module" src="/assets/main.js"></script>"#,
            ),
            (
                "index.html",
                "<link href = '/assets/main.css' rel='stylesheet'>",
            ),
            ("index.html", "<img src=&#47;assets/pixel.png>"),
            (
                "index.html",
                "<base href='./'><p>base is not a build base</p>",
            ),
            ("assets/main.js", "import '/assets/main.js';"),
            ("assets/main.js", "import('/assets/lazy.js')"),
            ("assets/main.js", "const p='\\x2fassets/lazy.js'; import(p)"),
            ("assets/main.css", "@import '/assets/theme.css';"),
            (
                "assets/main.css",
                "body{background:url( /assets/pixel.png)}",
            ),
        ] {
            let mut files = fixture();
            files.get_mut(path).unwrap().1 = content.as_bytes().to_vec();
            let error = Registry::default()
                .register(files, "index.html", now)
                .unwrap_err();
            assert!(
                error.message.contains("相对") || error.message.contains("base"),
                "{path}: {}",
                error.message
            );
        }
    }

    #[test]
    fn full_registration_count_rejects_new_panes_without_revoking_existing_panes() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let mut ids = Vec::new();
        for _ in 0..MAX_REGISTRATIONS {
            ids.push(registry.register(fixture(), "index.html", now).unwrap());
        }
        let bytes_before = registry.total_bytes;
        assert!(registry.register(fixture(), "index.html", now).is_err(),
            "capacity pressure must reject the new pane, never silently revoke a loaded script's resources");
        assert_eq!(registry.entries.len(), MAX_REGISTRATIONS);
        assert_eq!(registry.total_bytes, bytes_before);
        for registration in &ids {
            assert_eq!(
                registry
                    .respond(&request(Method::GET, &registration.url), now)
                    .status(),
                StatusCode::OK,
                "an unsuccessful registration must preserve every active pane",
            );
        }
        registry.release(&ids[0].id);
        let replacement = registry.register(fixture(), "index.html", now).unwrap();
        assert_eq!(registry.entries.len(), MAX_REGISTRATIONS);
        assert_eq!(
            registry
                .respond(&request(Method::GET, &ids[0].url), now)
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry
                .respond(&request(Method::GET, &replacement.url), now)
                .status(),
            StatusCode::OK
        );
        for registration in &ids[1..] {
            assert_eq!(
                registry
                    .respond(&request(Method::GET, &registration.url), now)
                    .status(),
                StatusCode::OK
            );
        }
        let mut oversized = fixture();
        oversized.insert(
            "too-large.bin".into(),
            (
                "application/octet-stream".into(),
                vec![0; MAX_FILE_BYTES + 1],
            ),
        );
        assert!(registry.register(oversized, "index.html", now).is_err());
        let mut too_many = fixture();
        for index in 0..MAX_FILES {
            too_many.insert(
                format!("empty-{index}.txt"),
                ("text/plain".into(), Vec::new()),
            );
        }
        assert!(registry.register(too_many, "index.html", now).is_err());
        assert_eq!(registry.entries.len(), MAX_REGISTRATIONS);
        assert!(registry
            .register(fixture(), "index.html", now + ENTRY_TTL)
            .is_ok());
        assert_eq!(
            registry.entries.len(),
            1,
            "normal expiry reclaims full capacity without a live-pane eviction policy"
        );
    }

    #[test]
    fn native_validation_and_offline_gates_are_fail_closed_for_all_configurations() {
        for opted_in in [false, true] {
            assert!(check_availability(false, opted_in, false)
                .unwrap_err()
                .message
                .contains("发行"));
            assert!(check_availability(false, opted_in, true)
                .unwrap_err()
                .message
                .contains("严格离线"));
            assert!(check_availability(true, opted_in, true)
                .unwrap_err()
                .message
                .contains("严格离线"));
        }
        assert!(check_availability(true, false, false)
            .unwrap_err()
            .message
            .contains(EXPERIMENTAL_OPT_IN));
        assert!(check_availability(true, true, false).is_ok());
    }

    #[test]
    fn registration_owns_immutable_bytes_and_revocation_does_not_rebind_other_panes() {
        let now = Instant::now();
        let mut source = fixture();
        let original = source["assets/main.js"].1.clone();
        let mut registry = Registry::default();
        let first = registry
            .register(source.clone(), "index.html", now)
            .unwrap();
        source.get_mut("assets/main.js").unwrap().1 =
            b"throw Error('changed external source')".to_vec();
        let second = registry.register(source, "index.html", now).unwrap();
        assert_eq!(
            registry
                .respond(
                    &request(Method::GET, &resource_url(&first, "assets/main.js")),
                    now
                )
                .body(),
            &original
        );
        assert_ne!(
            registry
                .respond(
                    &request(Method::GET, &resource_url(&second, "assets/main.js")),
                    now
                )
                .body(),
            &original
        );
        registry.release(&first.id);
        assert_eq!(
            registry
                .respond(
                    &request(Method::GET, &resource_url(&second, "assets/main.js")),
                    now
                )
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            registry
                .respond(
                    &request(Method::GET, &resource_url(&first, "assets/main.js")),
                    now
                )
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn total_memory_and_snapshot_quotas_are_enforced_and_reclaimed() {
        let now = Instant::now();
        let mut registry = Registry::default();
        let baseline = registry.register(fixture(), "index.html", now).unwrap();
        let mut too_large = fixture();
        too_large.insert(
            "one.bin".into(),
            ("application/octet-stream".into(), vec![0; MAX_FILE_BYTES]),
        );
        too_large.insert(
            "two.bin".into(),
            ("application/octet-stream".into(), vec![0; MAX_FILE_BYTES]),
        );
        assert!(registry
            .register(too_large, "index.html", now)
            .unwrap_err()
            .message
            .contains("32 MiB"));
        assert_eq!(
            registry
                .respond(&request(Method::GET, &baseline.url), now)
                .status(),
            StatusCode::OK,
            "invalid registrations must not evict valid ones"
        );
        let large_snapshot = || {
            let mut files = fixture();
            files.insert(
                "one.bin".into(),
                ("application/octet-stream".into(), vec![0; 15 * 1024 * 1024]),
            );
            files.insert(
                "two.bin".into(),
                ("application/octet-stream".into(), vec![0; 15 * 1024 * 1024]),
            );
            files
        };
        let first = registry
            .register(large_snapshot(), "index.html", now)
            .unwrap();
        let second = registry
            .register(large_snapshot(), "index.html", now)
            .unwrap();
        let bytes_before = registry.total_bytes;
        assert!(
            registry
                .register(large_snapshot(), "index.html", now)
                .is_err(),
            "global byte pressure must reject the new pane instead of evicting existing panes"
        );
        assert_eq!(registry.entries.len(), 3);
        assert_eq!(registry.total_bytes, bytes_before);
        assert!(registry.total_bytes <= MAX_TOTAL_BYTES);
        for registration in [&baseline, &first, &second] {
            assert_eq!(
                registry
                    .respond(&request(Method::GET, &registration.url), now)
                    .status(),
                StatusCode::OK
            );
        }
        registry.release(&first.id);
        let replacement = registry
            .register(large_snapshot(), "index.html", now)
            .unwrap();
        assert_eq!(registry.entries.len(), 3);
        for registration in [&baseline, &second, &replacement] {
            assert_eq!(
                registry
                    .respond(&request(Method::GET, &registration.url), now)
                    .status(),
                StatusCode::OK
            );
        }
        registry.prune_expired(now + ENTRY_TTL + Duration::from_secs(4));
        assert_eq!(registry.total_bytes, 0);
        assert!(registry.entries.is_empty());
    }

    #[test]
    fn file_directory_conflicts_and_missing_or_non_utf8_entries_are_rejected() {
        let now = Instant::now();
        let mut conflict = fixture();
        conflict.insert(
            "assets".into(),
            ("application/octet-stream".into(), Vec::new()),
        );
        assert!(Registry::default()
            .register(conflict, "index.html", now)
            .is_err());
        for entry_bytes in [Vec::new(), b"   ".to_vec(), vec![0xff, 0xfe]] {
            let mut files = fixture();
            files.get_mut("index.html").unwrap().1 = entry_bytes;
            assert!(Registry::default()
                .register(files, "index.html", now)
                .is_err());
        }
        let mut missing = fixture();
        missing.remove("index.html");
        assert!(Registry::default()
            .register(missing, "index.html", now)
            .is_err());
        assert!(Registry::default()
            .register(BTreeMap::new(), "index.html", now)
            .is_err());
    }
}
