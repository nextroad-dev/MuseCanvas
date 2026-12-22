//! Third-party & self-hosted webpage fetch adapters (11 providers).
//!
//! Security & reliability invariants:
//! - Credentials are read lazily from `CredentialStore` and NEVER logged or echoed in errors.
//! - HTTP redirects are disabled (`Policy::none()`) so `Authorization` / `x-api-key` headers
//!   never leak across redirects.
//! - Response bodies are streamed with a strict 4 MiB byte cap and bounded timeout + cancel.
//! - HTTP 401/403 -> `ErrorKind::Auth`, 429 -> `ErrorKind::RateLimit`, other non-2xx -> `Provider`,
//!   transport/timeout -> `Network`.

use crate::contract::{AppError, AppResult, CredentialStore, ErrorKind, FetchCostTier, FetchProviderKind};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::redirect::Policy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use url::Url;

pub const REMOTE_FETCH_TIMEOUT: Duration = Duration::from_secs(25);
pub const MAX_REMOTE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub const PROVIDER_TEST_URL: &str = "https://example.com";

pub const FIRECRAWL_DEFAULT_BASE: &str = "https://api.firecrawl.dev";
pub const JINA_ENDPOINT: &str = "https://r.jina.ai/";
pub const TAVILY_EXTRACT_ENDPOINT: &str = "https://api.tavily.com/extract";
pub const EXA_CONTENTS_ENDPOINT: &str = "https://api.exa.ai/contents";
pub const ZHIPU_READER_ENDPOINT: &str = "https://open.bigmodel.cn/api/paas/v4/reader";
pub const UNIFUNCS_READER_ENDPOINT: &str = "https://api.unifuncs.com/api/web-reader/read";
pub const SPIDER_SCRAPE_ENDPOINT: &str = "https://api.spider.cloud/scrape";
pub const OLOSTEP_SCRAPE_ENDPOINT: &str = "https://api.olostep.com/v1/scrapes";
pub const PARALLEL_EXTRACT_ENDPOINT: &str = "https://api.parallel.ai/v1/extract";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFetchedPage {
    pub final_url: String,
    pub title: Option<String>,
    pub markdown: String,
    pub retrieved_at: i64,
    pub provider_display_name: String,
    pub retrieval_mode: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteFetchOptions {
    /// Optional extraction depth hint (`"basic"` | `"advanced"`), honored by Tavily Extract
    /// (defaults to `"basic"` when omitted).
    pub extract_depth: Option<String>,
}

#[async_trait]
pub trait RemoteFetchAdapter: Send + Sync {
    fn kind(&self) -> FetchProviderKind;
    fn display_name(&self) -> &str;
    fn endpoint_url(&self) -> &str;

    async fn fetch_markdown(
        &self,
        url: &str,
        options: &RemoteFetchOptions,
        cancel: CancellationToken,
    ) -> AppResult<RemoteFetchedPage>;
}

pub fn kind_display_name(kind: FetchProviderKind) -> &'static str {
    match kind {
        FetchProviderKind::Firecrawl => "Firecrawl",
        FetchProviderKind::Jina => "Jina Reader",
        FetchProviderKind::Tavily => "Tavily Extract",
        FetchProviderKind::Exa => "Exa Contents",
        FetchProviderKind::Zhipu => "智谱 Web Reader",
        FetchProviderKind::Unifuncs => "UniFuncs Web Reader",
        FetchProviderKind::Spider => "Spider.cloud",
        FetchProviderKind::Olostep => "Olostep",
        FetchProviderKind::Parallel => "Parallel Extract",
        FetchProviderKind::Cloudflare => "Cloudflare Browser Rendering",
        FetchProviderKind::Crawl4ai => "Crawl4AI",
    }
}

pub fn cost_note_for(kind: FetchProviderKind, tier: FetchCostTier, has_key: bool) -> String {
    match (kind, tier) {
        (FetchProviderKind::Jina, FetchCostTier::FreeRemote) => {
            "Jina 无密钥模式免费（约 20 RPM/IP 限频）；不消耗付费额度。".to_owned()
        }
        (FetchProviderKind::Jina, _) if has_key => {
            "将向 Jina Reader 发送 1 次抓取请求并按返回 Token 扣减额度（免费 Key 仅限非商用 CC-BY-NC）。".to_owned()
        }
        (FetchProviderKind::Cloudflare, _) => {
            "Cloudflare Browser Rendering 含每日 10 分钟免费浏览器时长，超额按 $0.09/小时计费（保守归入独立付费档位）。".to_owned()
        }
        (FetchProviderKind::Tavily, FetchCostTier::ReusedQuota) => {
            "将复用 Tavily 搜索凭据发送提取请求：默认 basic（每 5 页 1 credit），Agent 可按需传 extractDepth=\"advanced\"（每 5 页 2 credits）。".to_owned()
        }
        (FetchProviderKind::Exa, FetchCostTier::ReusedQuota) => {
            "将复用 Exa 搜索凭据发送 1 次正文提取（仅请求 text，约 $1/千页，与搜索共享额度）。".to_owned()
        }
        (FetchProviderKind::Zhipu, FetchCostTier::ReusedQuota) => {
            "将复用智谱 AI 模型凭据发送 1 次 Web Reader 请求，按智谱开放平台账号额度计费。".to_owned()
        }
        (_, FetchCostTier::FreeLocal) => {
            "本地或局域网自托管抓取服务，不产生第三方云端费用。".to_owned()
        }
        (_, FetchCostTier::ReusedQuota) => {
            "将复用已有服务商凭据发送 1 次抓取请求，可能按原服务商套餐扣减共享额度。".to_owned()
        }
        _ => format!(
            "将向 {} 官方端点发送 1 次抓取请求，可能按服务商套餐扣减额度（非实际账单报价）。",
            kind_display_name(kind)
        ),
    }
}

pub fn resolve_endpoint_url(
    kind: FetchProviderKind,
    base_url: Option<&str>,
    account_id: Option<&str>,
) -> AppResult<String> {
    match kind {
        FetchProviderKind::Firecrawl => {
            let base = base_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(FIRECRAWL_DEFAULT_BASE)
                .trim_end_matches('/');
            if base.ends_with("/v2/scrape") || base.ends_with("/v1/scrape") {
                Ok(base.to_owned())
            } else {
                Ok(format!("{base}/v2/scrape"))
            }
        }
        FetchProviderKind::Jina => Ok(JINA_ENDPOINT.to_owned()),
        FetchProviderKind::Tavily => Ok(TAVILY_EXTRACT_ENDPOINT.to_owned()),
        FetchProviderKind::Exa => Ok(EXA_CONTENTS_ENDPOINT.to_owned()),
        FetchProviderKind::Zhipu => Ok(ZHIPU_READER_ENDPOINT.to_owned()),
        FetchProviderKind::Unifuncs => Ok(UNIFUNCS_READER_ENDPOINT.to_owned()),
        FetchProviderKind::Spider => Ok(SPIDER_SCRAPE_ENDPOINT.to_owned()),
        FetchProviderKind::Olostep => Ok(OLOSTEP_SCRAPE_ENDPOINT.to_owned()),
        FetchProviderKind::Parallel => Ok(PARALLEL_EXTRACT_ENDPOINT.to_owned()),
        FetchProviderKind::Cloudflare => {
            let acc = account_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::invalid("Cloudflare 缺少 Account ID"))?;
            if !acc
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(AppError::invalid("Cloudflare Account ID 格式无效"));
            }
            Ok(format!(
                "https://api.cloudflare.com/client/v4/accounts/{acc}/browser-run/markdown"
            ))
        }
        FetchProviderKind::Crawl4ai => {
            let base = base_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::invalid("Crawl4AI 缺少服务地址 (Base URL)"))?
                .trim_end_matches('/');
            if base.ends_with("/md") {
                Ok(base.to_owned())
            } else {
                Ok(format!("{base}/md"))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteFetchConfig {
    pub kind: FetchProviderKind,
    pub display_name: String,
    pub endpoint: String,
    pub credential_ref: Option<String>,
    pub auth_optional: bool,
}

pub struct HttpRemoteFetchAdapter {
    config: RemoteFetchConfig,
    credentials: Arc<dyn CredentialStore>,
    http: reqwest::Client,
    endpoint_url: Url,
    timeout: Duration,
}

impl HttpRemoteFetchAdapter {
    pub fn new(
        config: RemoteFetchConfig,
        credentials: Arc<dyn CredentialStore>,
    ) -> AppResult<Self> {
        let endpoint_url = Url::parse(&config.endpoint)
            .map_err(|_| AppError::invalid("抓取服务端点 URL 无效"))?;
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .build()
            .map_err(|_| AppError::internal("抓取 HTTP 客户端初始化失败"))?;
        Ok(Self {
            config,
            credentials,
            http,
            endpoint_url,
            timeout: REMOTE_FETCH_TIMEOUT,
        })
    }

    fn read_optional_key(&self) -> AppResult<Option<String>> {
        let key = match self.config.credential_ref.as_deref() {
            Some(cred_ref) => self
                .credentials
                .get(cred_ref)?
                .map(|k| k.trim().to_owned())
                .filter(|k| !k.is_empty()),
            None => None,
        };
        if key.is_none() && !self.config.auth_optional {
            return Err(AppError::new(
                ErrorKind::Auth,
                format!("{} 尚未配置 API Key / Token", self.config.display_name),
            ));
        }
        Ok(key)
    }

    fn build_request(
        &self,
        target_url: &str,
        key: Option<&str>,
        options: &RemoteFetchOptions,
    ) -> reqwest::RequestBuilder {
        let mut builder = self
            .http
            .post(self.endpoint_url.clone())
            .timeout(self.timeout);

        match self.config.kind {
            FetchProviderKind::Firecrawl => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url": target_url,
                    "formats": ["markdown"],
                    "onlyMainContent": true,
                    "proxy": "auto"
                }))
            }
            FetchProviderKind::Jina => {
                builder = builder.header(ACCEPT, "application/json");
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url": target_url
                }))
            }
            FetchProviderKind::Tavily => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                let depth = match options.extract_depth.as_deref() {
                    Some("advanced") => "advanced",
                    _ => "basic",
                };
                builder.json(&json!({
                    "urls": [target_url],
                    "format": "markdown",
                    "extract_depth": depth
                }))
            }
            FetchProviderKind::Exa => {
                if let Some(k) = key {
                    builder = builder.header("x-api-key", k);
                }
                builder.json(&json!({
                    "urls": [target_url],
                    "text": true,
                    "maxAgeHours": 24,
                    "livecrawlTimeout": 10000
                }))
            }
            FetchProviderKind::Zhipu => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url": target_url,
                    "return_format": "markdown",
                    "timeout": 20
                }))
            }
            FetchProviderKind::Unifuncs => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url": target_url,
                    "format": "md",
                    "liteMode": true
                }))
            }
            FetchProviderKind::Spider => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url": target_url,
                    "return_format": "markdown",
                    "request": "smart"
                }))
            }
            FetchProviderKind::Olostep => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url_to_scrape": target_url,
                    "formats": ["markdown"]
                }))
            }
            FetchProviderKind::Parallel => {
                if let Some(k) = key {
                    builder = builder.header("x-api-key", k);
                }
                builder.json(&json!({
                    "urls": [target_url],
                    "advanced_settings": {
                        "full_content": true
                    }
                }))
            }
            FetchProviderKind::Cloudflare => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url": target_url
                }))
            }
            FetchProviderKind::Crawl4ai => {
                if let Some(k) = key {
                    builder = builder.bearer_auth(k);
                }
                builder.json(&json!({
                    "url": target_url
                }))
            }
        }
    }

    fn parse_response(
        &self,
        requested_url: &str,
        content_type: &str,
        body: &[u8],
    ) -> AppResult<(String, Option<String>, String)> {
        let label = &self.config.display_name;
        match self.config.kind {
            FetchProviderKind::Firecrawl => {
                let parsed: FirecrawlResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                if parsed.success == Some(false) {
                    let msg = parsed.error.unwrap_or_else(|| "抓取失败".to_owned());
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("{label} 抓取失败: {}", sanitize_error(&msg)),
                    ));
                }
                let data = parsed.data.ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 未返回页面数据"))
                })?;
                let md = non_empty_opt(data.markdown).ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 未返回 Markdown 正文"))
                })?;
                let title = data.metadata.as_ref().and_then(|m| non_empty_opt(m.title.clone()));
                let final_url = data
                    .metadata
                    .and_then(|m| non_empty_opt(m.source_url).or_else(|| non_empty_opt(m.url)))
                    .unwrap_or_else(|| requested_url.to_owned());
                Ok((final_url, title, md))
            }
            FetchProviderKind::Jina => {
                let mime = mime_essence(content_type);
                if mime.starts_with("text/") {
                    let text = String::from_utf8_lossy(body).trim().to_owned();
                    if text.is_empty() {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            format!("{label} 返回内容为空"),
                        ));
                    }
                    return Ok((requested_url.to_owned(), None, text));
                }
                let parsed: JinaResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的 JSON 响应"))
                })?;
                let data = parsed.data.ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 未返回页面内容"))
                })?;
                let md = non_empty_opt(data.content).ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回正文为空"))
                })?;
                let title = non_empty_opt(data.title);
                let final_url = non_empty_opt(data.url).unwrap_or_else(|| requested_url.to_owned());
                Ok((final_url, title, md))
            }
            FetchProviderKind::Tavily => {
                let parsed: TavilyExtractResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                if let Some(first) = parsed.results.into_iter().next() {
                    let md = non_empty_opt(first.raw_content).ok_or_else(|| {
                        AppError::new(ErrorKind::Provider, format!("{label} 提取到的正文为空"))
                    })?;
                    let final_url =
                        non_empty_opt(first.url).unwrap_or_else(|| requested_url.to_owned());
                    return Ok((final_url, None, md));
                }
                let reason = parsed
                    .failed_results
                    .into_iter()
                    .next()
                    .and_then(|f| f.error)
                    .unwrap_or_else(|| "未能提取目标网页".to_owned());
                Err(AppError::new(
                    ErrorKind::Provider,
                    format!("{label} 提取失败: {}", sanitize_error(&reason)),
                ))
            }
            FetchProviderKind::Exa => {
                let parsed: ExaContentsResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                if let Some(first) = parsed.results.into_iter().next() {
                    if let Some(md) = non_empty_opt(first.text) {
                        let title = non_empty_opt(first.title);
                        let final_url =
                            non_empty_opt(first.url).unwrap_or_else(|| requested_url.to_owned());
                        return Ok((final_url, title, md));
                    }
                }
                let status_err = parsed
                    .statuses
                    .into_iter()
                    .find(|s| s.status.as_deref() == Some("error"))
                    .and_then(|s| s.error.and_then(|e| e.tag))
                    .unwrap_or_else(|| "未能获取网页正文".to_owned());
                Err(AppError::new(
                    ErrorKind::Provider,
                    format!("{label} 提取失败: {}", sanitize_error(&status_err)),
                ))
            }
            FetchProviderKind::Zhipu => {
                let parsed: ZhipuReaderResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                if let Some(err) = parsed.error {
                    let msg = err.message.unwrap_or_else(|| "接口返回错误".to_owned());
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("{label} 抓取失败: {}", sanitize_error(&msg)),
                    ));
                }
                let result = parsed.reader_result.ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 未返回 reader_result"))
                })?;
                let md = non_empty_opt(result.content).ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回正文为空"))
                })?;
                let title = non_empty_opt(result.title);
                let final_url =
                    non_empty_opt(result.url).unwrap_or_else(|| requested_url.to_owned());
                Ok((final_url, title, md))
            }
            FetchProviderKind::Unifuncs => {
                // UniFuncs returns raw text/markdown for `format: "md"`, or JSON on error / wrappers.
                let mime = mime_essence(content_type);
                let text_body = String::from_utf8_lossy(body);
                if mime.contains("json") || text_body.trim_start().starts_with('{') {
                    if let Ok(val) = serde_json::from_slice::<Value>(body) {
                        if let Some(err) = val
                            .get("error")
                            .and_then(|e| e.as_str().or_else(|| e.get("message").and_then(Value::as_str)))
                            .or_else(|| val.get("message").and_then(Value::as_str))
                        {
                            let has_content = extract_json_markdown(&val).is_some();
                            if !has_content {
                                return Err(AppError::new(
                                    ErrorKind::Provider,
                                    format!("{label} 抓取失败: {}", sanitize_error(err)),
                                ));
                            }
                        }
                        if let Some(md) = extract_json_markdown(&val) {
                            let title = val
                                .get("title")
                                .or_else(|| val.get("data").and_then(|d| d.get("title")))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned);
                            return Ok((requested_url.to_owned(), title, md));
                        }
                    }
                }
                let trimmed = text_body.trim().to_owned();
                if trimmed.is_empty() {
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("{label} 返回正文为空"),
                    ));
                }
                Ok((requested_url.to_owned(), None, trimmed))
            }
            FetchProviderKind::Spider => {
                let val: Value = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                let item = match val {
                    Value::Array(mut arr) => arr.drain(..).next().ok_or_else(|| {
                        AppError::new(ErrorKind::Provider, format!("{label} 返回空结果数组"))
                    })?,
                    other => other,
                };
                let parsed: SpiderItem = serde_json::from_value(item).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 响应结构无效"))
                })?;
                if let Some(err) = non_empty_opt(parsed.error) {
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("{label} 抓取失败: {}", sanitize_error(&err)),
                    ));
                }
                let md = non_empty_opt(parsed.content).ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 未返回 Markdown 正文"))
                })?;
                let final_url =
                    non_empty_opt(parsed.url).unwrap_or_else(|| requested_url.to_owned());
                Ok((final_url, None, md))
            }
            FetchProviderKind::Olostep => {
                let parsed: OlostepResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                let result = parsed.result.ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 未返回抓取结果"))
                })?;
                let md = non_empty_opt(result.markdown_content)
                    .or_else(|| non_empty_opt(result.text_content))
                    .ok_or_else(|| {
                        AppError::new(ErrorKind::Provider, format!("{label} 返回正文为空"))
                    })?;
                let title = result
                    .page_metadata
                    .and_then(|m| non_empty_opt(m.title));
                let final_url = non_empty_opt(parsed.url_to_scrape)
                    .unwrap_or_else(|| requested_url.to_owned());
                Ok((final_url, title, md))
            }
            FetchProviderKind::Parallel => {
                let parsed: ParallelExtractResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                let first = parsed.results.into_iter().next().ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 未返回任何提取结果"))
                })?;
                if first.success == Some(false) {
                    let msg = first.error.unwrap_or_else(|| "提取失败".to_owned());
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("{label} 提取失败: {}", sanitize_error(&msg)),
                    ));
                }
                let md = non_empty_opt(first.markdown)
                    .or_else(|| {
                        let joined = first
                            .excerpts
                            .into_iter()
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        (!joined.is_empty()).then_some(joined)
                    })
                    .ok_or_else(|| {
                        AppError::new(ErrorKind::Provider, format!("{label} 返回正文为空"))
                    })?;
                let title = non_empty_opt(first.title);
                let final_url =
                    non_empty_opt(first.url).unwrap_or_else(|| requested_url.to_owned());
                Ok((final_url, title, md))
            }
            FetchProviderKind::Cloudflare => {
                let parsed: CloudflareMarkdownResponse =
                    serde_json::from_slice(body).map_err(|_| {
                        AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                    })?;
                if !parsed.success {
                    let msg = parsed
                        .errors
                        .into_iter()
                        .next()
                        .and_then(|e| e.message)
                        .unwrap_or_else(|| "渲染失败".to_owned());
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("{label} 抓取失败: {}", sanitize_error(&msg)),
                    ));
                }
                let md = non_empty_opt(parsed.result).ok_or_else(|| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回的 Markdown 为空"))
                })?;
                Ok((requested_url.to_owned(), None, md))
            }
            FetchProviderKind::Crawl4ai => {
                let parsed: Crawl4aiResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(ErrorKind::Provider, format!("{label} 返回了无法解析的响应"))
                })?;
                if parsed.success == Some(false) {
                    let msg = parsed.error.unwrap_or_else(|| "抓取失败".to_owned());
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("{label} 抓取失败: {}", sanitize_error(&msg)),
                    ));
                }
                let md = parsed
                    .markdown
                    .and_then(extract_crawl4ai_markdown)
                    .ok_or_else(|| {
                        AppError::new(ErrorKind::Provider, format!("{label} 返回 Markdown 为空"))
                    })?;
                let title = parsed.metadata.and_then(|m| non_empty_opt(m.title));
                let final_url = non_empty_opt(parsed.final_url)
                    .or_else(|| non_empty_opt(parsed.url))
                    .unwrap_or_else(|| requested_url.to_owned());
                Ok((final_url, title, md))
            }
        }
    }
}

#[async_trait]
impl RemoteFetchAdapter for HttpRemoteFetchAdapter {
    fn kind(&self) -> FetchProviderKind {
        self.config.kind
    }

    fn display_name(&self) -> &str {
        &self.config.display_name
    }

    fn endpoint_url(&self) -> &str {
        &self.config.endpoint
    }

    async fn fetch_markdown(
        &self,
        url: &str,
        options: &RemoteFetchOptions,
        cancel: CancellationToken,
    ) -> AppResult<RemoteFetchedPage> {
        if cancel.is_cancelled() {
            return Err(AppError::new(ErrorKind::Network, "网页抓取已取消"));
        }
        crate::commands::settings::ensure_outbound_allowed_shared(
            None,
            self.config.endpoint.as_str(),
            "fetch",
            None,
            None,
        )?;
        let key = self.read_optional_key()?;
        let label = &self.config.display_name;
        let builder = self.build_request(url, key.as_deref(), options);

        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::new(ErrorKind::Network, "网页抓取已取消")),
            res = builder.send() => res.map_err(|e| {
                if e.is_timeout() {
                    AppError::new(ErrorKind::Network, format!("{label} 请求超时"))
                } else {
                    AppError::new(ErrorKind::Network, format!("{label} 网络请求失败"))
                }
            })?,
        };

        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(AppError::new(
                ErrorKind::Auth,
                format!("{label} 鉴权失败 (HTTP {})，请检查 API Key 或权限", status.as_u16()),
            ));
        }
        if status.as_u16() == 429 {
            return Err(AppError::new(
                ErrorKind::RateLimit,
                format!("{label} 触发限流或额度耗尽 (HTTP 429)"),
            ));
        }
        if status.is_redirection() {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("{label} 返回了重定向 (HTTP {})，为防止凭据泄露已拒绝跟随", status.as_u16()),
            ));
        }
        if !status.is_success() {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("{label} 返回错误状态 (HTTP {})", status.as_u16()),
            ));
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();

        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        loop {
            let chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(AppError::new(ErrorKind::Network, "网页抓取已取消")),
                next = stream.next() => next,
            };
            match chunk {
                Some(Ok(bytes)) => {
                    if body.len().saturating_add(bytes.len()) > MAX_REMOTE_RESPONSE_BYTES {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            format!("{label} 响应体积超过 4 MiB 上限"),
                        ));
                    }
                    body.extend_from_slice(&bytes);
                }
                Some(Err(_)) => {
                    return Err(AppError::new(
                        ErrorKind::Network,
                        format!("{label} 响应流读取失败"),
                    ));
                }
                None => break,
            }
        }
        if cancel.is_cancelled() {
            return Err(AppError::new(ErrorKind::Network, "网页抓取已取消"));
        }

        let (final_url, title, markdown) = self.parse_response(url, &content_type, &body)?;
        Ok(RemoteFetchedPage {
            final_url,
            title,
            markdown,
            retrieved_at: now_ms(),
            provider_display_name: self.config.display_name.clone(),
            retrieval_mode: format!("thirdPartyApi:{}", self.config.kind.as_str()),
        })
    }
}

fn non_empty_opt(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn mime_essence(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn sanitize_error(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn extract_json_markdown(val: &Value) -> Option<String> {
    val.get("markdown")
        .or_else(|| val.get("content"))
        .or_else(|| val.get("data").and_then(|d| d.get("markdown").or_else(|| d.get("content"))))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn extract_crawl4ai_markdown(val: Value) -> Option<String> {
    match val {
        Value::String(s) => non_empty_opt(Some(s)),
        Value::Object(map) => map
            .get("fit_markdown")
            .or_else(|| map.get("raw_markdown"))
            .or_else(|| map.get("markdown"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------- Deserialization DTOs

#[derive(Deserialize)]
struct FirecrawlResponse {
    success: Option<bool>,
    error: Option<String>,
    data: Option<FirecrawlData>,
}

#[derive(Deserialize)]
struct FirecrawlData {
    markdown: Option<String>,
    metadata: Option<FirecrawlMeta>,
}

#[derive(Deserialize)]
struct FirecrawlMeta {
    title: Option<String>,
    #[serde(rename = "sourceURL")]
    source_url: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct JinaResponse {
    data: Option<JinaData>,
}

#[derive(Deserialize)]
struct JinaData {
    title: Option<String>,
    url: Option<String>,
    content: Option<String>,
}

#[derive(Deserialize)]
struct TavilyExtractResponse {
    #[serde(default)]
    results: Vec<TavilyExtractItem>,
    #[serde(default)]
    failed_results: Vec<TavilyFailedItem>,
}

#[derive(Deserialize)]
struct TavilyExtractItem {
    url: Option<String>,
    raw_content: Option<String>,
}

#[derive(Deserialize)]
struct TavilyFailedItem {
    error: Option<String>,
}

#[derive(Deserialize)]
struct ExaContentsResponse {
    #[serde(default)]
    results: Vec<ExaContentsItem>,
    #[serde(default)]
    statuses: Vec<ExaStatusItem>,
}

#[derive(Deserialize)]
struct ExaContentsItem {
    url: Option<String>,
    title: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct ExaStatusItem {
    status: Option<String>,
    error: Option<ExaStatusError>,
}

#[derive(Deserialize)]
struct ExaStatusError {
    tag: Option<String>,
}

#[derive(Deserialize)]
struct ZhipuReaderResponse {
    reader_result: Option<ZhipuReaderResult>,
    error: Option<ZhipuError>,
}

#[derive(Deserialize)]
struct ZhipuReaderResult {
    title: Option<String>,
    url: Option<String>,
    content: Option<String>,
}

#[derive(Deserialize)]
struct ZhipuError {
    message: Option<String>,
}

#[derive(Deserialize)]
struct SpiderItem {
    url: Option<String>,
    content: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct OlostepResponse {
    url_to_scrape: Option<String>,
    result: Option<OlostepResult>,
}

#[derive(Deserialize)]
struct OlostepResult {
    markdown_content: Option<String>,
    text_content: Option<String>,
    page_metadata: Option<OlostepMeta>,
}

#[derive(Deserialize)]
struct OlostepMeta {
    title: Option<String>,
}

#[derive(Deserialize)]
struct ParallelExtractResponse {
    #[serde(default)]
    results: Vec<ParallelExtractItem>,
}

#[derive(Deserialize)]
struct ParallelExtractItem {
    url: Option<String>,
    success: Option<bool>,
    title: Option<String>,
    markdown: Option<String>,
    #[serde(default)]
    excerpts: Vec<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct CloudflareMarkdownResponse {
    success: bool,
    result: Option<String>,
    #[serde(default)]
    errors: Vec<CloudflareError>,
}

#[derive(Deserialize)]
struct CloudflareError {
    message: Option<String>,
}

#[derive(Deserialize)]
struct Crawl4aiResponse {
    success: Option<bool>,
    url: Option<String>,
    final_url: Option<String>,
    markdown: Option<Value>,
    metadata: Option<Crawl4aiMeta>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Crawl4aiMeta {
    title: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use axum::body::Body;
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::Response;
    use axum::routing::post;
    use axum::{Json, Router};
    use tokio::net::TcpListener;

    async fn spawn(app: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    #[tokio::test]
    async fn all_eleven_adapters_parse_markdown_and_send_expected_auth() {
        let app = Router::new()
            .route(
                "/firecrawl",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer fc-key");
                    assert_eq!(body["proxy"], "auto");
                    Json(json!({
                        "success": true,
                        "data": {
                            "markdown": "# Firecrawl OK\n\nBody text from Firecrawl v2.",
                            "metadata": { "title": "FC Title", "sourceURL": "https://example.com/fc" }
                        }
                    }))
                }),
            )
            .route(
                "/jina",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert!(headers.get("authorization").is_none());
                    assert_eq!(body["url"], "https://example.com/a");
                    Json(json!({
                        "code": 200,
                        "data": { "title": "Jina Title", "url": "https://example.com/a", "content": "# Jina OK\n\nContent." }
                    }))
                }),
            )
            .route(
                "/tavily",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer tv-key");
                    let depth = body["extract_depth"].as_str().unwrap_or("missing");
                    assert!(matches!(depth, "basic" | "advanced"));
                    Json(json!({
                        "results": [{ "url": "https://example.com/tv", "raw_content": format!("# Tavily OK ({depth})\n\nExtracted.") }],
                        "failed_results": []
                    }))
                }),
            )
            .route(
                "/exa",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("x-api-key").unwrap(), "exa-key");
                    assert_eq!(body["text"], true);
                    assert!(body.get("highlights").is_none());
                    Json(json!({
                        "results": [{ "url": "https://example.com/exa", "title": "Exa Title", "text": "# Exa OK\n\nExtracted." }]
                    }))
                }),
            )
            .route(
                "/zhipu",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer zp-key");
                    assert_eq!(body["return_format"], "markdown");
                    Json(json!({
                        "reader_result": { "title": "智谱标题", "url": "https://example.com/zp", "content": "# 智谱正文\n\n内容" }
                    }))
                }),
            )
            .route(
                "/unifuncs",
                post(|headers: HeaderMap, Json(_body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer uf-key");
                    (
                        [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
                        "# UniFuncs OK\n\nRaw markdown stream.",
                    )
                }),
            )
            .route(
                "/spider",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer sp-key");
                    assert_eq!(body["return_format"], "markdown");
                    Json(json!([{ "url": "https://example.com/sp", "content": "# Spider OK\n\nFast rust." }]))
                }),
            )
            .route(
                "/olostep",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer olo-key");
                    assert_eq!(body["url_to_scrape"], "https://example.com/a");
                    Json(json!({
                        "url_to_scrape": "https://example.com/olo",
                        "result": {
                            "markdown_content": "# Olostep OK\n\nClean md.",
                            "page_metadata": { "title": "Olo Title" }
                        }
                    }))
                }),
            )
            .route(
                "/parallel",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("x-api-key").unwrap(), "par-key");
                    assert_eq!(body["advanced_settings"]["full_content"], true);
                    Json(json!({
                        "results": [{ "url": "https://example.com/par", "success": true, "title": "Par Title", "markdown": "# Parallel OK\n\nBody." }]
                    }))
                }),
            )
            .route(
                "/cloudflare",
                post(|headers: HeaderMap, Json(_body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer cf-tok");
                    Json(json!({
                        "success": true,
                        "result": "# CF OK\n\nRendered at edge."
                    }))
                }),
            )
            .route(
                "/crawl4ai",
                post(|headers: HeaderMap, Json(_body): Json<Value>| async move {
                    assert_eq!(headers.get("authorization").unwrap(), "Bearer c4-tok");
                    Json(json!({
                        "success": true,
                        "final_url": "https://example.com/c4",
                        "markdown": { "fit_markdown": "# Crawl4AI OK\n\nSelf hosted." },
                        "metadata": { "title": "C4 Title" }
                    }))
                }),
            );

        let (base, handle) = spawn(app).await;
        let creds = Arc::new(InMemoryCredentialStore::new());

        let cases: Vec<(FetchProviderKind, &str, Option<(&str, &str)>, bool, &str)> = vec![
            (FetchProviderKind::Firecrawl, "/firecrawl", Some(("k:fc", "fc-key")), false, "Firecrawl OK"),
            (FetchProviderKind::Jina, "/jina", None, true, "Jina OK"),
            (FetchProviderKind::Tavily, "/tavily", Some(("k:tv", "tv-key")), false, "Tavily OK"),
            (FetchProviderKind::Exa, "/exa", Some(("k:exa", "exa-key")), false, "Exa OK"),
            (FetchProviderKind::Zhipu, "/zhipu", Some(("k:zp", "zp-key")), false, "智谱正文"),
            (FetchProviderKind::Unifuncs, "/unifuncs", Some(("k:uf", "uf-key")), false, "UniFuncs OK"),
            (FetchProviderKind::Spider, "/spider", Some(("k:sp", "sp-key")), false, "Spider OK"),
            (FetchProviderKind::Olostep, "/olostep", Some(("k:olo", "olo-key")), false, "Olostep OK"),
            (FetchProviderKind::Parallel, "/parallel", Some(("k:par", "par-key")), false, "Parallel OK"),
            (FetchProviderKind::Cloudflare, "/cloudflare", Some(("k:cf", "cf-tok")), false, "CF OK"),
            (FetchProviderKind::Crawl4ai, "/crawl4ai", Some(("k:c4", "c4-tok")), true, "Crawl4AI OK"),
        ];

        for (kind, path, cred, auth_optional, expected) in cases {
            let cred_ref = cred.map(|(r, v)| {
                creds.set(r, v).unwrap();
                r.to_owned()
            });
            let adapter = HttpRemoteFetchAdapter::new(
                RemoteFetchConfig {
                    kind,
                    display_name: kind_display_name(kind).to_owned(),
                    endpoint: format!("{base}{path}"),
                    credential_ref: cred_ref,
                    auth_optional,
                },
                creds.clone(),
            )
            .unwrap();
            let page = adapter
                .fetch_markdown(
                    "https://example.com/a",
                    &RemoteFetchOptions::default(),
                    CancellationToken::new(),
                )
                .await
                .unwrap_or_else(|e| panic!("adapter {} failed: {}", kind.as_str(), e.message));
            assert!(
                page.markdown.contains(expected),
                "adapter {} markdown mismatch: {}",
                kind.as_str(),
                page.markdown
            );
            if kind == FetchProviderKind::Tavily {
                assert!(page.markdown.contains("(basic)"), "Tavily default should be basic");
                let adv = adapter
                    .fetch_markdown(
                        "https://example.com/a",
                        &RemoteFetchOptions {
                            extract_depth: Some("advanced".to_owned()),
                        },
                        CancellationToken::new(),
                    )
                    .await
                    .unwrap();
                assert!(adv.markdown.contains("(advanced)"), "Tavily should honor advanced option");
            }
        }

        handle.abort();
    }

    #[tokio::test]
    async fn classifies_auth_rate_limit_redirect_oversize_and_cancel_errors() {
        let app = Router::new()
            .route("/401", post(|| async { StatusCode::UNAUTHORIZED }))
            .route("/429", post(|| async { StatusCode::TOO_MANY_REQUESTS }))
            .route("/502", post(|| async { StatusCode::BAD_GATEWAY }))
            .route(
                "/302",
                post(|| async {
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, "https://evil.example/steal")
                        .body(Body::empty())
                        .unwrap()
                }),
            )
            .route(
                "/huge",
                post(|| async {
                    Response::builder()
                        .header(header::CONTENT_TYPE, "text/markdown")
                        .body(Body::from(vec![b'A'; MAX_REMOTE_RESPONSE_BYTES + 128]))
                        .unwrap()
                }),
            );
        let (base, handle) = spawn(app).await;
        let creds = Arc::new(InMemoryCredentialStore::new());
        creds.set("k", "secret-val").unwrap();

        let make = |path: &str| {
            HttpRemoteFetchAdapter::new(
                RemoteFetchConfig {
                    kind: FetchProviderKind::Unifuncs,
                    display_name: "UniFuncs".to_owned(),
                    endpoint: format!("{base}{path}"),
                    credential_ref: Some("k".to_owned()),
                    auth_optional: false,
                },
                creds.clone(),
            )
            .unwrap()
        };

        let opts = RemoteFetchOptions::default();
        let e401 = make("/401")
            .fetch_markdown("https://example.com", &opts, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(e401.kind, ErrorKind::Auth);
        assert!(!e401.message.contains("secret-val"));

        let e429 = make("/429")
            .fetch_markdown("https://example.com", &opts, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(e429.kind, ErrorKind::RateLimit);

        let e502 = make("/502")
            .fetch_markdown("https://example.com", &opts, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(e502.kind, ErrorKind::Provider);

        let e302 = make("/302")
            .fetch_markdown("https://example.com", &opts, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(e302.kind, ErrorKind::Provider);
        assert!(e302.message.contains("重定向"));

        let ehuge = make("/huge")
            .fetch_markdown("https://example.com", &opts, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(ehuge.kind, ErrorKind::Provider);
        assert!(ehuge.message.contains("4 MiB"));

        let cancel = CancellationToken::new();
        cancel.cancel();
        let ecancel = make("/401")
            .fetch_markdown("https://example.com", &opts, cancel)
            .await
            .unwrap_err();
        assert_eq!(ecancel.kind, ErrorKind::Network);

        handle.abort();
    }

    struct ResetOffline;
    impl Drop for ResetOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    #[tokio::test]
    async fn remote_fetch_adapter_blocks_db_strict_offline_before_network_and_audits() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let conn = crate::repo::test_conn();
        let db = Arc::new(std::sync::Mutex::new(conn));
        crate::commands::settings::register_outbound_db(&db);
        {
            let conn = db.lock().unwrap();
            crate::repo::settings::set_strict_offline(&conn, true).unwrap();
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let server = tokio::spawn(async move {
            while let Ok((_stream, _)) = listener.accept().await {
                hits_clone.fetch_add(1, Ordering::SeqCst);
            }
        });

        let creds = Arc::new(InMemoryCredentialStore::new());
        let adapter = HttpRemoteFetchAdapter::new(
            RemoteFetchConfig {
                kind: FetchProviderKind::Firecrawl,
                display_name: "Firecrawl Local".into(),
                endpoint: format!("http://{addr}/scrape"),
                credential_ref: None,
                auth_optional: true,
            },
            creds,
        )
        .unwrap();
        let err = adapter
            .fetch_markdown(
                "https://example.com/page",
                &RemoteFetchOptions::default(),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(err.message.contains("离线"), "got: {}", err.message);
        // Give any accidental connect a moment to show up.
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        {
            let conn = db.lock().unwrap();
            let logs = crate::repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert_eq!(logs.len(), 1);
            assert_eq!(logs[0].destination, format!("127.0.0.1:{}", addr.port()));
            assert_eq!(logs[0].category, "fetch");
            assert_eq!(logs[0].outcome, "blocked_offline");
            assert_eq!(logs[0].bytes, 0);
        }
        server.abort();
    }
}
