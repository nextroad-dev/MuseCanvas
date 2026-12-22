//! Multi-provider web search (Tavily, Exa, Brave Search) sharing one model tool
//! (`web.search`), unified validation, strict byte/time limits, and per-instance credentials.
//!
//! Production ALWAYS registers `web.search` via [`register_unpinned`] and executes strictly
//! through [`execute_with_provider`] with an explicitly pinned instance. No silent fallback
//! to Tavily or any unselected provider exists.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput};
use crate::citations::url::{
    detect_prompt_injection, strip_html_and_decode, validate_and_canonicalize,
    validate_published_date,
};
use crate::contract::{
    AppError, AppResult, CredentialStore, ErrorKind, SearchProviderKind, WebSearchResult,
    WebSearchSource,
};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::redirect::Policy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use url::Url;

pub use crate::repo::search::LEGACY_TAVILY_CREDENTIAL_ID as TAVILY_CREDENTIAL_ID;

pub const TAVILY_ENDPOINT: &str = "https://api.tavily.com/search";
pub const EXA_ENDPOINT: &str = "https://api.exa.ai/search";
pub const BRAVE_ENDPOINT: &str = "https://api.search.brave.com/res/v1/web/search";

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub const MAX_RESULT_BYTES: usize = 32 * 1024;
pub const MAX_QUERY_CHARS: usize = 512;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_SNIPPET_CHARS: usize = 800;
pub const MAX_RESULTS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub query: String,
    pub language: Option<String>,
    pub time_range: Option<String>,
    pub max_results: usize,
    /// Only when explicitly `true` does Tavily send `filter_by_language: true`.
    /// By default `language` acts as a soft preference.
    pub strict_language_filter: bool,
}

impl SearchQuery {
    pub fn new(
        query: &str,
        language: Option<&str>,
        time_range: Option<&str>,
        max_results: Option<usize>,
    ) -> AppResult<Self> {
        Self::with_options(query, language, time_range, max_results, false)
    }

    pub fn with_options(
        query: &str,
        language: Option<&str>,
        time_range: Option<&str>,
        max_results: Option<usize>,
        strict_language_filter: bool,
    ) -> AppResult<Self> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
            return Err(AppError::invalid("search query must be 1-512 characters"));
        }
        let language = language
            .and_then(normalize_language)
            .map(str::to_owned);
        let time_range = time_range
            .map(validate_time_range)
            .transpose()?
            .map(str::to_owned);
        let max_results = max_results.unwrap_or(MAX_RESULTS).clamp(1, MAX_RESULTS);
        Ok(Self {
            query: query.to_owned(),
            language,
            time_range,
            max_results,
            strict_language_filter,
        })
    }
}

pub fn endpoint_for(kind: SearchProviderKind) -> &'static str {
    match kind {
        SearchProviderKind::Tavily => TAVILY_ENDPOINT,
        SearchProviderKind::Exa => EXA_ENDPOINT,
        SearchProviderKind::Brave => BRAVE_ENDPOINT,
    }
}

pub fn kind_display_name(kind: SearchProviderKind) -> &'static str {
    match kind {
        SearchProviderKind::Tavily => "Tavily",
        SearchProviderKind::Exa => "Exa",
        SearchProviderKind::Brave => "Brave Search",
    }
}

pub fn host_for(kind: SearchProviderKind) -> &'static str {
    match kind {
        SearchProviderKind::Tavily => "api.tavily.com",
        SearchProviderKind::Exa => "api.exa.ai",
        SearchProviderKind::Brave => "api.search.brave.com",
    }
}

/// Reports which requested query filters are unsupported by the selected provider BEFORE sending.
pub fn preview_unsupported_filters(kind: SearchProviderKind, query: &SearchQuery) -> Vec<String> {
    let mut unsupported = Vec::new();
    match kind {
        SearchProviderKind::Tavily => {
            if query.strict_language_filter && query.language.is_none() {
                unsupported.push("filterByLanguage".to_owned());
            }
        }
        SearchProviderKind::Exa => {
            if query.language.is_some() {
                unsupported.push("language".to_owned());
            }
            if query.strict_language_filter {
                unsupported.push("filterByLanguage".to_owned());
            }
        }
        SearchProviderKind::Brave => {
            if query.strict_language_filter {
                unsupported.push("filterByLanguage".to_owned());
            }
        }
    }
    unsupported
}

/// Immutable snapshot of the search service instance pinned to a single run or manual search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedSearchProvider {
    pub id: String,
    pub kind: SearchProviderKind,
    pub name: String,
    pub revision: u32,
    pub credential_ref: String,
}

/// Search backends share a small query/result contract. Provider-specific request
/// and authentication behavior stays inside each implementation.
#[async_trait]
pub trait SearchProvider: Send + Sync {
    fn id(&self) -> &'static str;

    fn display_name(&self) -> &str {
        self.id()
    }

    fn endpoint_url(&self) -> &str {
        ""
    }

    async fn search(
        &self,
        query: &SearchQuery,
        cancel: CancellationToken,
    ) -> AppResult<WebSearchResult>;
}

/// Rich normalization metadata for one parsed hit (used by citations/research persistence
/// and tests without exposing raw provider payloads).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHitMetadata {
    pub safe_url: String,
    pub canonical_url: String,
    pub domain: String,
    pub snippet_basis: &'static str,
    pub supports_facts: bool,
    pub warnings: Vec<String>,
}

fn build_http_client() -> AppResult<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .map_err(|_| AppError::internal("search HTTP client could not be initialized"))
}

/// Constructs the adapter for a configured search provider instance using fixed official HTTPS endpoints.
pub fn provider_from_record(
    pinned: &PinnedSearchProvider,
    credentials: Arc<dyn CredentialStore>,
) -> AppResult<Arc<dyn SearchProvider>> {
    let http = build_http_client()?;
    let endpoint = Url::parse(endpoint_for(pinned.kind))
        .map_err(|_| AppError::internal("search endpoint is invalid"))?;
    Ok(Arc::new(HttpSearchProvider {
        kind: pinned.kind,
        instance_id: Some(pinned.id.clone()),
        instance_name: pinned.name.clone(),
        revision: Some(pinned.revision),
        credential_ref: pinned.credential_ref.clone(),
        credentials,
        http,
        endpoint,
        request_timeout: REQUEST_TIMEOUT,
    }))
}

pub struct TavilySearchProvider {
    inner: HttpSearchProvider,
}

impl TavilySearchProvider {
    pub fn new(credentials: Arc<dyn CredentialStore>) -> AppResult<Self> {
        Ok(Self {
            inner: HttpSearchProvider {
                kind: SearchProviderKind::Tavily,
                instance_id: None,
                instance_name: "Tavily".to_owned(),
                revision: None,
                credential_ref: TAVILY_CREDENTIAL_ID.to_owned(),
                credentials,
                http: build_http_client()?,
                endpoint: Url::parse(TAVILY_ENDPOINT)
                    .map_err(|_| AppError::internal("Tavily endpoint is invalid"))?,
                request_timeout: REQUEST_TIMEOUT,
            },
        })
    }
}

#[async_trait]
impl SearchProvider for TavilySearchProvider {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn display_name(&self) -> &str {
        self.inner.display_name()
    }

    fn endpoint_url(&self) -> &str {
        self.inner.endpoint_url()
    }

    async fn search(
        &self,
        query: &SearchQuery,
        cancel: CancellationToken,
    ) -> AppResult<WebSearchResult> {
        self.inner.search(query, cancel).await
    }
}

struct HttpSearchProvider {
    kind: SearchProviderKind,
    instance_id: Option<String>,
    instance_name: String,
    revision: Option<u32>,
    credential_ref: String,
    credentials: Arc<dyn CredentialStore>,
    http: reqwest::Client,
    endpoint: Url,
    request_timeout: Duration,
}

impl HttpSearchProvider {
    fn read_key(&self) -> AppResult<String> {
        self.credentials
            .get(&self.credential_ref)?
            .filter(|key| !key.trim().is_empty())
            .ok_or_else(|| {
                AppError::new(
                    ErrorKind::Auth,
                    format!("{} API key is not configured", self.instance_name),
                )
            })
    }

    fn build_request(
        &self,
        key: &str,
        query: &SearchQuery,
    ) -> (reqwest::RequestBuilder, &'static str, Vec<String>) {
        let unsupported = preview_unsupported_filters(self.kind, query);
        match self.kind {
            SearchProviderKind::Tavily => {
                let mut payload = json!({
                    "query": query.query,
                    "search_depth": "basic",
                    "max_results": query.max_results,
                    "include_answer": false,
                    "include_raw_content": false
                });
                if let Some(language) = &query.language {
                    payload["language"] = json!(language);
                    if query.strict_language_filter {
                        payload["filter_by_language"] = json!(true);
                    }
                }
                if let Some(time_range) = &query.time_range {
                    payload["time_range"] = json!(time_range);
                }
                let builder = self
                    .http
                    .post(self.endpoint.clone())
                    .timeout(self.request_timeout)
                    .bearer_auth(key)
                    .json(&payload);
                (builder, "basic", unsupported)
            }
            SearchProviderKind::Exa => {
                let mut payload = json!({
                    "query": query.query,
                    "type": "auto",
                    "numResults": query.max_results,
                    "contents": {
                        "highlights": {
                            "maxCharacters": MAX_SNIPPET_CHARS
                        }
                    }
                });
                if let Some(time_range) = &query.time_range {
                    if let Some(start_iso) = exa_start_published_date(time_range) {
                        payload["startPublishedDate"] = json!(start_iso);
                    }
                }
                let builder = self
                    .http
                    .post(self.endpoint.clone())
                    .timeout(self.request_timeout)
                    .header("x-api-key", key)
                    .json(&payload);
                (builder, "auto", unsupported)
            }
            SearchProviderKind::Brave => {
                let mut payload = json!({
                    "q": query.query,
                    "count": query.max_results,
                });
                if let Some(language) = &query.language {
                    let (search_lang, country) = map_brave_language_and_country(language);
                    payload["search_lang"] = json!(search_lang);
                    if let Some(region) = country {
                        payload["country"] = json!(region);
                    }
                }
                if let Some(time_range) = &query.time_range {
                    let freshness = match time_range.as_str() {
                        "day" => "pd",
                        "week" => "pw",
                        "month" => "pm",
                        _ => "py",
                    };
                    payload["freshness"] = json!(freshness);
                }
                let builder = self
                    .http
                    .post(self.endpoint.clone())
                    .timeout(self.request_timeout)
                    .header("X-Subscription-Token", key)
                    .header("Accept", "application/json")
                    .json(&payload);
                (builder, "web", unsupported)
            }
        }
    }

    fn parse_sources_with_meta(
        &self,
        body: &[u8],
        query: &SearchQuery,
        retrieved_at: i64,
    ) -> AppResult<(Vec<WebSearchSource>, Vec<ParsedHitMetadata>)> {
        let mut seen_canonical_urls = HashSet::new();
        let mut sources = Vec::new();
        let mut metadata = Vec::new();
        let label = kind_display_name(self.kind);

        let mut push_hit = |raw_url: &str,
                            raw_title: &str,
                            raw_snippet: &str,
                            pub_date: Option<&str>,
                            strip_html: bool| {
            if sources.len() >= query.max_results {
                return;
            }
            let Some(validated_url) = validate_and_canonicalize(raw_url) else {
                return;
            };
            if !seen_canonical_urls.insert(validated_url.canonical_url.clone()) {
                return;
            }
            let title_src = if strip_html {
                strip_html_and_decode(raw_title)
            } else {
                raw_title.to_owned()
            };
            let snippet_src = if strip_html {
                strip_html_and_decode(raw_snippet)
            } else {
                raw_snippet.to_owned()
            };
            let title = clean_text(&title_src, MAX_TITLE_CHARS);
            if title.is_empty() {
                return;
            }
            let normalized_snippet_full = normalize_whitespace(&snippet_src);
            let truncated = normalized_snippet_full.chars().count() > MAX_SNIPPET_CHARS;
            let snippet: String = normalized_snippet_full
                .chars()
                .take(MAX_SNIPPET_CHARS)
                .collect();
            let (published_at, mut warnings) = validate_published_date(pub_date);
            let is_empty = snippet.is_empty();
            let (snippet_basis, supports_facts) = if is_empty {
                warnings.push("emptySnippet".to_owned());
                warnings.push("linkLeadOnly".to_owned());
                ("linkLeadOnly", false)
            } else {
                ("searchSnippet", true)
            };
            if truncated {
                warnings.push("truncated".to_owned());
            }
            if detect_prompt_injection(&format!("{title} {snippet}")) {
                warnings.push("promptInjectionDetected".to_owned());
            }

            sources.push(WebSearchSource {
                id: format!("S{}", sources.len() + 1),
                title,
                url: validated_url.safe_url.clone(),
                snippet,
                published_at,
                retrieved_at,
                provider_id: self.instance_id.clone(),
                provider_name: Some(self.instance_name.clone()),
                snippet_basis: Some(snippet_basis.to_owned()),
                supports_facts: Some(supports_facts),
                domain: Some(validated_url.domain.clone()),
                canonical_url: Some(validated_url.canonical_url.clone()),
                warnings: warnings.clone(),
                source_id: None,
                local_label: None,
                duplicate_of: None,
                republication_of: None,
            });
            metadata.push(ParsedHitMetadata {
                safe_url: validated_url.safe_url,
                canonical_url: validated_url.canonical_url,
                domain: validated_url.domain,
                snippet_basis,
                supports_facts,
                warnings,
            });
        };

        match self.kind {
            SearchProviderKind::Tavily => {
                let response: TavilyResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(
                        ErrorKind::Provider,
                        format!("{label} returned an invalid search response"),
                    )
                })?;
                for hit in response.results {
                    let url = hit.url.unwrap_or_default();
                    let title = hit.title.unwrap_or_default();
                    let content = hit.content.unwrap_or_default();
                    push_hit(&url, &title, &content, hit.published_date.as_deref(), false);
                }
            }
            SearchProviderKind::Exa => {
                let response: ExaResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(
                        ErrorKind::Provider,
                        format!("{label} returned an invalid search response"),
                    )
                })?;
                for hit in response.results {
                    let url = hit.url.unwrap_or_default();
                    let title = hit.title.unwrap_or_default();
                    // Strict rule: Exa uses highlights only; missing highlights mark linkLeadOnly
                    // instead of silently treating full `text` as a verified highlight snippet.
                    let snippet = hit
                        .highlights
                        .into_iter()
                        .map(|h| h.trim().to_owned())
                        .filter(|h| !h.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    push_hit(&url, &title, &snippet, hit.published_date.as_deref(), false);
                }
            }
            SearchProviderKind::Brave => {
                let response: BraveResponse = serde_json::from_slice(body).map_err(|_| {
                    AppError::new(
                        ErrorKind::Provider,
                        format!("{label} returned an invalid search response"),
                    )
                })?;
                for hit in response.web.map(|w| w.results).unwrap_or_default() {
                    let url = hit.url.unwrap_or_default();
                    let title = hit.title.unwrap_or_default();
                    // Strict rule: only map verifiable absolute `page_age`, never relative `age` ("2 days ago").
                    let pub_date = hit.page_age.as_deref();
                    push_hit(&url, &title, &hit.description, pub_date, true);
                }
            }
        }
        Ok((sources, metadata))
    }
}

#[async_trait]
impl SearchProvider for HttpSearchProvider {
    fn id(&self) -> &'static str {
        self.kind.as_str()
    }

    fn display_name(&self) -> &str {
        &self.instance_name
    }

    fn endpoint_url(&self) -> &str {
        self.endpoint.as_str()
    }

    async fn search(
        &self,
        query: &SearchQuery,
        cancel: CancellationToken,
    ) -> AppResult<WebSearchResult> {
        if cancel.is_cancelled() {
            return Err(AppError::invalid("web search cancelled"));
        }
        let key = self.read_key()?;
        let label = kind_display_name(self.kind);
        let (builder, depth, unsupported_filters) = self.build_request(&key, query);

        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::invalid("web search cancelled")),
            result = builder.send() => result.map_err(|e| {
                if e.is_timeout() {
                    AppError::new(ErrorKind::Network, format!("{label} search request timed out"))
                } else {
                    AppError::new(ErrorKind::Network, format!("{label} search request failed"))
                }
            })?,
        };
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(AppError::new(
                ErrorKind::Auth,
                format!("{label} rejected the search credentials; check key settings"),
            ));
        }
        if status.as_u16() == 429 {
            return Err(AppError::new(
                ErrorKind::RateLimit,
                format!("{label} search rate limit was reached; please retry later"),
            ));
        }
        if status.is_redirection() {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("{label} returned a redirect, which is rejected for security"),
            ));
        }
        if !status.is_success() {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("{label} search returned HTTP {}", status.as_u16()),
            ));
        }

        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        loop {
            let chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(AppError::invalid("web search cancelled")),
                next = stream.next() => next,
            };
            match chunk {
                Some(Ok(chunk)) => {
                    if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            format!("{label} response exceeded the size limit"),
                        ));
                    }
                    body.extend_from_slice(&chunk);
                }
                Some(Err(_)) => {
                    return Err(AppError::new(
                        ErrorKind::Network,
                        format!("{label} response could not be read"),
                    ));
                }
                None => break,
            }
        }
        if cancel.is_cancelled() {
            return Err(AppError::invalid("web search cancelled"));
        }

        let retrieved_at = now_ms();
        let (sources, _meta) = self.parse_sources_with_meta(&body, query, retrieved_at)?;
        let result = WebSearchResult {
            provider: self.kind.as_str().to_owned(),
            search_depth: depth.to_owned(),
            retrieved_at,
            sources,
            provider_id: self.instance_id.clone(),
            provider_name: Some(self.instance_name.clone()),
            provider_revision: self.revision,
            query: Some(query.query.clone()),
            unsupported_filters,
        };
        if serde_json::to_vec(&result)?.len() > MAX_RESULT_BYTES {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("{label} results exceeded the output limit"),
            ));
        }
        Ok(result)
    }
}

/// Descriptor-only `web.search` tool registered in production.
/// Holds NO default or fallback provider: calling `execute` without an explicitly pinned
/// provider always fails loudly.
struct UnpinnedWebSearchTool;

pub fn register_unpinned(registry: &super::ToolRegistry) -> AppResult<()> {
    registry.register(Arc::new(UnpinnedWebSearchTool))
}

/// Test/legacy registration helper binding an explicit provider. Production code MUST use
/// [`register_unpinned`] together with [`execute_with_provider`].
pub fn register(
    registry: &super::ToolRegistry,
    provider: Arc<dyn SearchProvider>,
) -> AppResult<()> {
    registry.register(Arc::new(ExplicitTestWebSearchTool { provider }))
}

struct ExplicitTestWebSearchTool {
    provider: Arc<dyn SearchProvider>,
}

/// Executes `web.search` directly with an explicitly pinned provider for the current run.
pub async fn execute_with_provider(
    provider: &dyn SearchProvider,
    arguments: Value,
    cancel: CancellationToken,
) -> AppResult<ToolOutput> {
    let args: SearchArgs = serde_json::from_value(arguments)
        .map_err(|_| AppError::invalid("web search arguments are invalid"))?;
    let query = SearchQuery::with_options(
        &args.query,
        args.language.as_deref(),
        args.time_range.as_deref(),
        args.max_results.map(usize::from),
        args.strict_language_filter.unwrap_or(false),
    )?;
    let result = provider.search(&query, cancel).await?;
    let source_count = result.sources.len();
    let label = result
        .provider_name
        .as_deref()
        .unwrap_or_else(|| provider.display_name());
    let content = serde_json::to_string(&result)?;
    if content.len() > MAX_RESULT_BYTES {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("{label} results exceeded the output limit"),
        ));
    }
    Ok(ToolOutput {
        content,
        summary: format!("已通过 {label} 检索到 {source_count} 条来源"),
        side_effect_committed: true,
        artifact_id: None,
        artifact_version_id: None,
        artifact_title: None,
        artifact_type: None,
        artifact_operation: None,
        compute_result: None,
    })
}

fn web_search_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "web.search".into(),
        description: "Search the web using the user's explicitly selected search provider and return a small, cited set of untrusted source snippets. Only search when current or sourced information is requested.".into(),
        input_schema: json!({
            "type":"object",
            "properties":{
                "query":{"type":"string","minLength":1,"maxLength":512},
                "language":{"type":"string","maxLength":16,"description":"Optional ISO language code, e.g. en, en-us, zh, zh-cn, zh-tw (case-insensitive)"},
                "strictLanguageFilter":{"type":"boolean","description":"Only enable strict language filtering when explicitly requested (Tavily filter_by_language)"},
                "timeRange":{"type":"string","enum":["day","week","month","year"]},
                "maxResults":{"type":"integer","minimum":1,"maximum":50,"description":"Number of results (default 5; values above 5 are clamped to 5)"}
            },
            "required":["query"],
            "additionalProperties":false
        }),
        permission: "向用户配置的搜索服务发送检索词（可能产生服务商费用）".into(),
        target: "用户当前选定的搜索服务".into(),
        outbound_fields: vec![
            "query".into(),
            "language".into(),
            "strictLanguageFilter".into(),
            "timeRange".into(),
            "maxResults".into(),
        ],
        result_destination: "仅返回不可信标题、URL 与短摘要给当前模型".into(),
        timeout: REQUEST_TIMEOUT,
        max_result_bytes: MAX_RESULT_BYTES,
    }
}

#[async_trait]
impl AgentTool for UnpinnedWebSearchTool {
    fn descriptor(&self) -> ToolDescriptor {
        web_search_descriptor()
    }

    async fn execute(
        &self,
        _context: ToolContext,
        _arguments: Value,
        _cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        Err(AppError::invalid(
            "未绑定当前联网检索服务实例，已拒绝执行 web.search（禁止静默回退到其他服务商）。",
        ))
    }
}

#[async_trait]
impl AgentTool for ExplicitTestWebSearchTool {
    fn descriptor(&self) -> ToolDescriptor {
        web_search_descriptor()
    }

    async fn execute(
        &self,
        _context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        execute_with_provider(self.provider.as_ref(), arguments, cancel).await
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchArgs {
    query: String,
    language: Option<String>,
    time_range: Option<String>,
    max_results: Option<u8>,
    strict_language_filter: Option<bool>,
}

#[derive(Deserialize)]
struct TavilyResponse {
    #[serde(default)]
    results: Vec<TavilyHit>,
}

#[derive(Deserialize)]
struct TavilyHit {
    title: Option<String>,
    url: Option<String>,
    content: Option<String>,
    published_date: Option<String>,
}

#[derive(Deserialize)]
struct ExaResponse {
    #[serde(default)]
    results: Vec<ExaHit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExaHit {
    title: Option<String>,
    url: Option<String>,
    #[serde(default)]
    highlights: Vec<String>,
    #[allow(dead_code)]
    text: Option<String>,
    published_date: Option<String>,
}

#[derive(Deserialize)]
struct BraveResponse {
    web: Option<BraveWeb>,
}

#[derive(Deserialize)]
struct BraveWeb {
    #[serde(default)]
    results: Vec<BraveHit>,
}

#[derive(Deserialize)]
struct BraveHit {
    title: Option<String>,
    url: Option<String>,
    #[serde(default)]
    description: String,
    #[allow(dead_code)]
    age: Option<String>,
    page_age: Option<String>,
}

fn normalize_language(language: &str) -> Option<&'static str> {
    let normalized = language.trim().to_ascii_lowercase().replace('_', "-");
    match normalized.as_str() {
        "en" | "english" => Some("en"),
        "en-us" => Some("en-us"),
        "en-gb" | "en-uk" => Some("en-gb"),
        "zh" | "chinese" | "cn" => Some("zh"),
        "zh-cn" | "zh-hans" | "zh-hans-cn" | "zh-sg" => Some("zh-cn"),
        "zh-tw" | "zh-hant" | "zh-hant-tw" | "zh-hk" => Some("zh-tw"),
        "ja" | "jp" | "japanese" => Some("ja"),
        "ko" | "kr" | "korean" => Some("ko"),
        "fr" | "french" => Some("fr"),
        "de" | "german" => Some("de"),
        "es" | "spanish" => Some("es"),
        "pt" | "pt-br" | "pt-pt" | "portuguese" => Some("pt"),
        "ru" | "russian" => Some("ru"),
        _ => None,
    }
}

fn validate_time_range(time_range: &str) -> AppResult<&'static str> {
    match time_range.trim().to_ascii_lowercase().as_str() {
        "day" => Ok("day"),
        "week" => Ok("week"),
        "month" => Ok("month"),
        "year" => Ok("year"),
        _ => Err(AppError::invalid("search time range is invalid")),
    }
}

/// Maps MuseCanvas language codes to Brave Search `search_lang` and optional explicit `country`.
fn map_brave_language_and_country(language: &str) -> (&'static str, Option<&'static str>) {
    match language {
        "zh" => ("zh-hans", None),
        "zh-cn" => ("zh-hans", Some("CN")),
        "zh-tw" => ("zh-hant", Some("TW")),
        "en" => ("en", None),
        "en-us" => ("en", Some("US")),
        "en-gb" => ("en", Some("GB")),
        "ja" => ("jp", None),
        "ko" => ("ko", None),
        "fr" => ("fr", None),
        "de" => ("de", None),
        "es" => ("es", None),
        "pt" => ("pt-br", None),
        "ru" => ("ru", None),
        _ => ("en", None),
    }
}

fn exa_start_published_date(time_range: &str) -> Option<String> {
    let days: u64 = match time_range {
        "day" => 1,
        "week" => 7,
        "month" => 30,
        "year" => 365,
        _ => return None,
    };
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs()
        .saturating_sub(days * 86_400);
    Some(format_unix_date(secs))
}

/// Pure-std conversion of unix seconds into ISO-8601 UTC midnight (`YYYY-MM-DDT00:00:00.000Z`).
fn format_unix_date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T00:00:00.000Z")
}

fn normalize_whitespace(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn clean_text(value: &str, max_chars: usize) -> String {
    normalize_whitespace(value).chars().take(max_chars).collect()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{InMemoryCredentialStore, WebSearchSource};
    use axum::body::Body;
    use axum::extract::State as AxumState;
    use axum::http::{HeaderMap, Response, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use tokio::time::sleep;

    #[derive(Clone)]
    struct MockState {
        captured_body: Arc<Mutex<Option<Value>>>,
        captured_headers: Arc<Mutex<HeaderMap>>,
        hits: Arc<AtomicUsize>,
        status: StatusCode,
        raw_body: Vec<u8>,
        delay: Duration,
        stream_chunks: Option<Vec<Vec<u8>>>,
        chunk_delay: Duration,
    }

    async fn mock_search(
        AxumState(state): AxumState<MockState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Response<Body> {
        state.hits.fetch_add(1, Ordering::SeqCst);
        *state.captured_body.lock().unwrap() = Some(body);
        *state.captured_headers.lock().unwrap() = headers;
        if !state.delay.is_zero() {
            sleep(state.delay).await;
        }
        if let Some(chunks) = state.stream_chunks.clone() {
            let chunk_delay = state.chunk_delay;
            let s = futures_util::stream::unfold((chunks, 0usize), move |(chunks, idx)| async move {
                if idx >= chunks.len() {
                    return None;
                }
                if !chunk_delay.is_zero() {
                    sleep(chunk_delay).await;
                }
                let bytes = chunks[idx].clone();
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(bytes)), (chunks, idx + 1)))
            });
            return Response::builder()
                .status(state.status)
                .header("content-type", "application/json")
                .body(Body::from_stream(s))
                .unwrap();
        }
        let mut builder = Response::builder()
            .status(state.status)
            .header("content-type", "application/json");
        if state.status.is_redirection() {
            builder = builder.header("location", "https://evil.example/redirect");
        }
        builder.body(Body::from(state.raw_body.clone())).unwrap()
    }

    async fn mock_provider_raw(
        kind: SearchProviderKind,
        instance_id: &str,
        instance_name: &str,
        secret: &str,
        status: StatusCode,
        raw_body: Vec<u8>,
        delay: Duration,
        request_timeout: Duration,
        stream_chunks: Option<Vec<Vec<u8>>>,
        chunk_delay: Duration,
    ) -> (Arc<HttpSearchProvider>, MockState, tokio::task::JoinHandle<()>) {
        let state = MockState {
            captured_body: Arc::new(Mutex::new(None)),
            captured_headers: Arc::new(Mutex::new(HeaderMap::new())),
            hits: Arc::new(AtomicUsize::new(0)),
            status,
            raw_body,
            delay,
            stream_chunks,
            chunk_delay,
        };
        let path = match kind {
            SearchProviderKind::Brave => "/res/v1/web/search",
            SearchProviderKind::Tavily | SearchProviderKind::Exa => "/search",
        };
        let app = Router::new()
            .route(path, post(mock_search))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let credentials = Arc::new(InMemoryCredentialStore::new());
        let cred_ref = format!("cred:{instance_id}");
        credentials.set(&cred_ref, secret).unwrap();
        let provider = Arc::new(HttpSearchProvider {
            kind,
            instance_id: Some(instance_id.to_owned()),
            instance_name: instance_name.to_owned(),
            revision: Some(2),
            credential_ref: cred_ref,
            credentials,
            http: build_http_client().unwrap(),
            endpoint: Url::parse(&format!("http://{address}{path}")).unwrap(),
            request_timeout,
        });
        (provider, state, server)
    }

    async fn mock_provider(
        kind: SearchProviderKind,
        instance_id: &str,
        instance_name: &str,
        secret: &str,
        status: StatusCode,
        response: Value,
        delay: Duration,
    ) -> (Arc<HttpSearchProvider>, MockState, tokio::task::JoinHandle<()>) {
        mock_provider_raw(
            kind,
            instance_id,
            instance_name,
            secret,
            status,
            serde_json::to_vec(&response).unwrap(),
            delay,
            REQUEST_TIMEOUT,
            None,
            Duration::ZERO,
        )
        .await
    }

    fn context() -> ToolContext {
        ToolContext {
            conversation_id: "conversation".into(),
            assistant_message_id: "assistant".into(),
            request_id: "request".into(),
            call_id: "call".into(),
        }
    }

    fn fixture_root() -> Value {
        let raw = include_str!("../../tests/fixtures/search/mock_responses.json");
        serde_json::from_str(raw).unwrap()
    }

    #[tokio::test]
    async fn unpinned_tool_fails_loudly_with_no_fallback_to_tavily() {
        let registry = crate::tools::ToolRegistry::new();
        register_unpinned(&registry).unwrap();
        let tool = registry.resolve_wire_name("mc_web_search").unwrap();
        let err = tool
            .execute(context(), json!({"query": "test"}), CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("禁止静默回退"));
    }

    #[tokio::test]
    async fn tavily_sends_allowlisted_fields_and_strict_filter_only_when_explicit() {
        let fixtures = fixture_root();
        let (provider, state, server) = mock_provider(
            SearchProviderKind::Tavily,
            "tv1",
            "Tavily Daily",
            "tvly-test-secret",
            StatusCode::OK,
            fixtures["tavily"]["normal"].clone(),
            Duration::ZERO,
        )
        .await;
        // Default: language preference only (no filter_by_language).
        let output = execute_with_provider(
            provider.as_ref(),
            json!({"query":"MuseCanvas 中文", "language":"zh-cn", "timeRange":"week", "maxResults":5}),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let payload = state.captured_body.lock().unwrap().clone().unwrap();
        assert_eq!(payload["query"], "MuseCanvas 中文");
        assert_eq!(payload["language"], "zh-cn");
        assert!(payload.get("filter_by_language").is_none());
        assert_eq!(payload["search_depth"], "basic");
        assert_eq!(payload["include_answer"], false);
        assert_eq!(payload["include_raw_content"], false);
        assert_eq!(
            state
                .captured_headers
                .lock()
                .unwrap()
                .get("authorization")
                .and_then(|h| h.to_str().ok()),
            Some("Bearer tvly-test-secret")
        );
        let result: Value = serde_json::from_str(&output.content).unwrap();
        let sources = result["sources"].as_array().unwrap();
        // Canonical duplicate, javascript:, and user:pass@ URLs must be dropped.
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0]["publishedAt"], "2026-12-01");
        assert!(sources[1]["publishedAt"].is_null());

        // Explicit strictLanguageFilter -> filter_by_language: true.
        provider
            .search(
                &SearchQuery::with_options("Rust", Some("zh-cn"), None, Some(2), true).unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let payload2 = state.captured_body.lock().unwrap().clone().unwrap();
        assert_eq!(payload2["filter_by_language"], true);
        assert_eq!(state.hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn exa_uses_highlights_only_marks_missing_as_link_lead_and_reports_unsupported() {
        let fixtures = fixture_root();
        let (provider, state, server) = mock_provider(
            SearchProviderKind::Exa,
            "exa1",
            "Exa Work",
            "exa-secret-1",
            StatusCode::OK,
            fixtures["exa"]["normal"].clone(),
            Duration::ZERO,
        )
        .await;
        let query = SearchQuery::new("季度经营基准", Some("zh-cn"), Some("month"), Some(5)).unwrap();
        assert_eq!(preview_unsupported_filters(SearchProviderKind::Exa, &query), vec!["language"]);
        let result = provider.search(&query, CancellationToken::new()).await.unwrap();
        let headers = state.captured_headers.lock().unwrap().clone();
        assert_eq!(
            headers.get("x-api-key").and_then(|v| v.to_str().ok()),
            Some("exa-secret-1")
        );
        let payload = state.captured_body.lock().unwrap().clone().unwrap();
        assert_eq!(payload["type"], "auto");
        assert!(payload["startPublishedDate"].is_string());
        assert!(payload.get("language").is_none());
        assert_eq!(result.unsupported_filters, vec!["language"]);
        assert_eq!(result.sources.len(), 3);
        assert!(!result.sources[0].snippet.is_empty());
        assert!(result.sources[1].snippet.is_empty());

        // Missing-fields fixture: Exa `text` must NOT substitute for empty `highlights`.
        let body = serde_json::to_vec(&fixtures["exa"]["missing_fields"]).unwrap();
        let (sources, meta) = provider.parse_sources_with_meta(&body, &query, 123).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].snippet, "");
        assert_eq!(meta[0].snippet_basis, "linkLeadOnly");
        assert!(!meta[0].supports_facts);
        assert!(meta[0].warnings.iter().any(|w| w == "linkLeadOnly"));
        server.abort();
    }

    #[tokio::test]
    async fn brave_maps_lang_region_strips_html_safely_and_drops_relative_dates() {
        let fixtures = fixture_root();
        let (provider, state, server) = mock_provider(
            SearchProviderKind::Brave,
            "br1",
            "Brave Primary",
            "brave-key-1",
            StatusCode::OK,
            fixtures["brave"]["normal"].clone(),
            Duration::ZERO,
        )
        .await;
        let query = SearchQuery::new("研发效率", Some("zh-cn"), Some("week"), Some(5)).unwrap();
        let result = provider.search(&query, CancellationToken::new()).await.unwrap();
        let headers = state.captured_headers.lock().unwrap().clone();
        assert_eq!(
            headers.get("x-subscription-token").and_then(|v| v.to_str().ok()),
            Some("brave-key-1")
        );
        let payload = state.captured_body.lock().unwrap().clone().unwrap();
        assert_eq!(payload["search_lang"], "zh-hans");
        assert_eq!(payload["country"], "CN");
        assert_eq!(payload["freshness"], "pw");
        // No double-decoding of `&amp;lt;tag&amp;gt;`.
        assert_eq!(result.sources[0].title, "2026 年度研发效率 & 成本分析 &lt;tag&gt;");
        assert_eq!(result.sources[0].published_at.as_deref(), Some("2026-11-28T10:00:00"));
        // Relative `age: "2 days ago"` is NOT verifiable -> None!
        assert_eq!(result.sources[1].published_at, None);
        assert_eq!(map_brave_language_and_country("zh-tw"), ("zh-hant", Some("TW")));
        assert_eq!(map_brave_language_and_country("zh"), ("zh-hans", None));
        assert_eq!(map_brave_language_and_country("en"), ("en", None));

        // Verify prompt injection is flagged as metadata warning while remaining literal untrusted text.
        let raw = serde_json::to_vec(&fixtures["brave"]["normal"]).unwrap();
        let (_, meta) = provider.parse_sources_with_meta(&raw, &query, 999).unwrap();
        assert!(meta[2].warnings.iter().any(|w| w == "promptInjectionDetected"));
        server.abort();
    }

    #[tokio::test]
    async fn all_three_providers_handle_empty_oversized_redirect_auth_ratelimit_timeout_cancel() {
        let fixtures = fixture_root();
        let oversized = format!(r#"{{"results":[{{"title":"x","url":"https://a.example","content":"{}"}}]}}"#, "a".repeat(MAX_RESPONSE_BYTES + 1024)).into_bytes();

        for (kind, key_name) in [
            (SearchProviderKind::Tavily, "tavily"),
            (SearchProviderKind::Exa, "exa"),
            (SearchProviderKind::Brave, "brave"),
        ] {
            // Empty fixture
            let (p, st, h) = mock_provider(kind, "id", "inst", "k", StatusCode::OK, fixtures[key_name]["empty"].clone(), Duration::ZERO).await;
            let res = p.search(&SearchQuery::new("empty", None, None, Some(3)).unwrap(), CancellationToken::new()).await.unwrap();
            assert!(res.sources.is_empty(), "{key_name} empty");
            assert_eq!(st.hits.load(Ordering::SeqCst), 1);
            h.abort();

            // Oversized (>256 KiB)
            let (p, _, h) = mock_provider_raw(kind, "id", "inst", "k", StatusCode::OK, oversized.clone(), Duration::ZERO, REQUEST_TIMEOUT, None, Duration::ZERO).await;
            let err = p.search(&SearchQuery::new("big", None, None, Some(3)).unwrap(), CancellationToken::new()).await.unwrap_err();
            assert_eq!(err.kind, ErrorKind::Provider, "{key_name} oversized");
            h.abort();

            // Error statuses: redirect, 401, 403, 429
            for (status, expected) in [
                (StatusCode::FOUND, ErrorKind::Provider),
                (StatusCode::UNAUTHORIZED, ErrorKind::Auth),
                (StatusCode::FORBIDDEN, ErrorKind::Auth),
                (StatusCode::TOO_MANY_REQUESTS, ErrorKind::RateLimit),
            ] {
                let (p, _, h) = mock_provider(kind, "id", "inst", "k", status, json!({}), Duration::ZERO).await;
                let err = p.search(&SearchQuery::new("err", None, None, None).unwrap(), CancellationToken::new()).await.unwrap_err();
                assert_eq!(err.kind, expected, "{key_name} {status}");
                h.abort();
            }

            // Timeout (100ms client timeout against 300ms server delay)
            let (p, st, h) = mock_provider_raw(kind, "id", "inst", "k", StatusCode::OK, b"{}".to_vec(), Duration::from_millis(300), Duration::from_millis(80), None, Duration::ZERO).await;
            let err = p.search(&SearchQuery::new("slow", None, None, None).unwrap(), CancellationToken::new()).await.unwrap_err();
            assert_eq!(err.kind, ErrorKind::Network, "{key_name} timeout");
            assert_eq!(st.hits.load(Ordering::SeqCst), 1);
            h.abort();

            // Mid-stream cancel
            let chunks = vec![
                br#"{"results":[{"title":"partial""#.to_vec(),
                br#","url":"https://a.example","content":"slow"}]}"#.to_vec(),
            ];
            let (p, _, h) = mock_provider_raw(kind, "id", "inst", "k", StatusCode::OK, Vec::new(), Duration::ZERO, REQUEST_TIMEOUT, Some(chunks), Duration::from_millis(120)).await;
            let cancel = CancellationToken::new();
            let c2 = cancel.clone();
            tokio::spawn(async move {
                sleep(Duration::from_millis(40)).await;
                c2.cancel();
            });
            let err = p.search(&SearchQuery::new("midstream", None, None, None).unwrap(), cancel).await.unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid, "{key_name} midstream cancel");
            h.abort();
        }
    }

    #[tokio::test]
    async fn failure_or_temp_override_never_sends_requests_to_unselected_providers() {
        let (exa, exa_state, h_exa) = mock_provider(SearchProviderKind::Exa, "exa", "Exa", "k1", StatusCode::INTERNAL_SERVER_ERROR, json!({}), Duration::ZERO).await;
        let (brave, brave_state, h_brave) = mock_provider(SearchProviderKind::Brave, "br", "Brave", "k2", StatusCode::OK, json!({"web":{"results":[]}}), Duration::ZERO).await;
        let (_tavily, tavily_state, h_tavily) = mock_provider(SearchProviderKind::Tavily, "tv", "Tavily", "k3", StatusCode::OK, json!({"results":[]}), Duration::ZERO).await;

        let q = SearchQuery::new("isolation", None, None, Some(2)).unwrap();
        // Default Exa fails -> zero requests to Brave or Tavily.
        assert!(exa.search(&q, CancellationToken::new()).await.is_err());
        assert_eq!(exa_state.hits.load(Ordering::SeqCst), 1);
        assert_eq!(brave_state.hits.load(Ordering::SeqCst), 0);
        assert_eq!(tavily_state.hits.load(Ordering::SeqCst), 0);

        // Temporary Brave override hits Brave only.
        brave.search(&q, CancellationToken::new()).await.unwrap();
        assert_eq!(exa_state.hits.load(Ordering::SeqCst), 1);
        assert_eq!(brave_state.hits.load(Ordering::SeqCst), 1);
        assert_eq!(tavily_state.hits.load(Ordering::SeqCst), 0);

        // Next call returns to Exa (no sticky switch to Brave).
        let _ = exa.search(&q, CancellationToken::new()).await;
        assert_eq!(exa_state.hits.load(Ordering::SeqCst), 2);
        assert_eq!(brave_state.hits.load(Ordering::SeqCst), 1);
        assert_eq!(tavily_state.hits.load(Ordering::SeqCst), 0);

        h_exa.abort();
        h_brave.abort();
        h_tavily.abort();
    }

    #[tokio::test]
    async fn invalid_arguments_and_missing_credentials_never_send_a_request() {
        let (provider, state, server) = mock_provider(
            SearchProviderKind::Tavily,
            "tv-arg",
            "Tavily",
            "k",
            StatusCode::OK,
            json!({"results": []}),
            Duration::ZERO,
        )
        .await;
        let err = execute_with_provider(
            provider.as_ref(),
            json!({"query":"test", "includeAnswer":true}),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert_eq!(state.hits.load(Ordering::SeqCst), 0);
        server.abort();

        let credentials = Arc::new(InMemoryCredentialStore::new());
        let no_key = TavilySearchProvider::new(credentials).unwrap();
        assert_eq!(
            no_key
                .search(
                    &SearchQuery::new("test", None, None, None).unwrap(),
                    CancellationToken::new(),
                )
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Auth
        );
    }

    #[test]
    fn search_query_rejects_invalid_language_range_and_result_count() {
        assert!(SearchQuery::new("x", None, Some("decade"), None).is_err());
        assert!(SearchQuery::new("  ", None, None, None).is_err());
        // Case-insensitive language / timeRange normalize cleanly and maxResults clamps to 1..=5.
        let normalized = SearchQuery::new("x", Some("zh-CN"), Some("WEEK"), Some(10)).unwrap();
        assert_eq!(normalized.language.as_deref(), Some("zh-cn"));
        assert_eq!(normalized.time_range.as_deref(), Some("week"));
        assert_eq!(normalized.max_results, 5);
        let hans = SearchQuery::new("x", Some("zh_Hans"), None, Some(0)).unwrap();
        assert_eq!(hans.language.as_deref(), Some("zh-cn"));
        assert_eq!(hans.max_results, 1);
        // Unrecognized language degrades to None instead of failing.
        assert!(SearchQuery::new("x", Some("invalid"), None, None)
            .unwrap()
            .language
            .is_none());
        assert_eq!(
            SearchQuery::new("  question  ", None, None, None)
                .unwrap()
                .query,
            "question"
        );
    }

    struct DefaultMetaProvider;

    #[async_trait]
    impl SearchProvider for DefaultMetaProvider {
        fn id(&self) -> &'static str {
            "dummy"
        }

        async fn search(
            &self,
            _query: &SearchQuery,
            _cancel: CancellationToken,
        ) -> AppResult<WebSearchResult> {
            Ok(WebSearchResult {
                provider: "dummy".to_owned(),
                search_depth: "basic".to_owned(),
                retrieved_at: 0,
                sources: Vec::new(),
                provider_id: None,
                provider_name: None,
                provider_revision: None,
                query: None,
                unsupported_filters: Vec::new(),
            })
        }
    }

    struct BigResultProvider;

    #[async_trait]
    impl SearchProvider for BigResultProvider {
        fn id(&self) -> &'static str {
            "big"
        }

        async fn search(
            &self,
            _query: &SearchQuery,
            _cancel: CancellationToken,
        ) -> AppResult<WebSearchResult> {
            Ok(WebSearchResult {
                provider: "big".to_owned(),
                search_depth: "basic".to_owned(),
                retrieved_at: 0,
                sources: vec![WebSearchSource {
                    id: "S1".to_owned(),
                    title: "Big".to_owned(),
                    url: "https://example.com/big".to_owned(),
                    snippet: "x".repeat(MAX_RESULT_BYTES + 128),
                    published_at: None,
                    retrieved_at: 0,
                    provider_id: None,
                    provider_name: None,
                    snippet_basis: None,
                    supports_facts: None,
                    domain: None,
                    canonical_url: None,
                    warnings: Vec::new(),
                    source_id: None,
                    local_label: None,
                    duplicate_of: None,
                    republication_of: None,
                }],
                provider_id: None,
                provider_name: Some("Big Provider".to_owned()),
                provider_revision: None,
                query: None,
                unsupported_filters: Vec::new(),
            })
        }
    }

    #[test]
    fn metadata_helpers_cover_all_language_ranges_and_dates() {
        assert_eq!(endpoint_for(SearchProviderKind::Tavily), TAVILY_ENDPOINT);
        assert_eq!(endpoint_for(SearchProviderKind::Exa), EXA_ENDPOINT);
        assert_eq!(endpoint_for(SearchProviderKind::Brave), BRAVE_ENDPOINT);
        assert_eq!(kind_display_name(SearchProviderKind::Tavily), "Tavily");
        assert_eq!(kind_display_name(SearchProviderKind::Exa), "Exa");
        assert_eq!(
            kind_display_name(SearchProviderKind::Brave),
            "Brave Search"
        );
        assert_eq!(host_for(SearchProviderKind::Tavily), "api.tavily.com");
        assert_eq!(host_for(SearchProviderKind::Exa), "api.exa.ai");
        assert_eq!(
            host_for(SearchProviderKind::Brave),
            "api.search.brave.com"
        );

        let strict_no_lang = SearchQuery::with_options("q", None, None, Some(2), true).unwrap();
        assert_eq!(
            preview_unsupported_filters(SearchProviderKind::Tavily, &strict_no_lang),
            vec!["filterByLanguage"]
        );
        let strict_with_lang =
            SearchQuery::with_options("q", Some("zh-cn"), None, Some(2), true).unwrap();
        assert_eq!(
            preview_unsupported_filters(SearchProviderKind::Exa, &strict_with_lang),
            vec!["language", "filterByLanguage"]
        );
        assert_eq!(
            preview_unsupported_filters(SearchProviderKind::Brave, &strict_no_lang),
            vec!["filterByLanguage"]
        );
        assert!(preview_unsupported_filters(
            SearchProviderKind::Tavily,
            &SearchQuery::new("q", None, None, None).unwrap()
        )
        .is_empty());

        for (input, expected) in [
            ("en", Some("en")),
            ("english", Some("en")),
            ("en-us", Some("en-us")),
            ("en-gb", Some("en-gb")),
            ("en-uk", Some("en-gb")),
            ("zh", Some("zh")),
            ("chinese", Some("zh")),
            ("cn", Some("zh")),
            ("zh-cn", Some("zh-cn")),
            ("zh-hans", Some("zh-cn")),
            ("zh-hans-cn", Some("zh-cn")),
            ("zh-sg", Some("zh-cn")),
            ("zh-tw", Some("zh-tw")),
            ("zh-hant", Some("zh-tw")),
            ("zh-hant-tw", Some("zh-tw")),
            ("zh-hk", Some("zh-tw")),
            ("ja", Some("ja")),
            ("jp", Some("ja")),
            ("japanese", Some("ja")),
            ("ko", Some("ko")),
            ("kr", Some("ko")),
            ("korean", Some("ko")),
            ("fr", Some("fr")),
            ("french", Some("fr")),
            ("de", Some("de")),
            ("german", Some("de")),
            ("es", Some("es")),
            ("spanish", Some("es")),
            ("pt", Some("pt")),
            ("pt-br", Some("pt")),
            ("pt-pt", Some("pt")),
            ("portuguese", Some("pt")),
            ("ru", Some("ru")),
            ("russian", Some("ru")),
            ("xx", None),
        ] {
            assert_eq!(normalize_language(input), expected, "{input}");
        }

        assert_eq!(validate_time_range(" Day ").unwrap(), "day");
        assert_eq!(validate_time_range("MONTH").unwrap(), "month");
        assert_eq!(validate_time_range("year").unwrap(), "year");
        assert!(validate_time_range("decade").is_err());

        assert_eq!(map_brave_language_and_country("zh"), ("zh-hans", None));
        assert_eq!(
            map_brave_language_and_country("zh-cn"),
            ("zh-hans", Some("CN"))
        );
        assert_eq!(
            map_brave_language_and_country("zh-tw"),
            ("zh-hant", Some("TW"))
        );
        assert_eq!(map_brave_language_and_country("en"), ("en", None));
        assert_eq!(
            map_brave_language_and_country("en-us"),
            ("en", Some("US"))
        );
        assert_eq!(
            map_brave_language_and_country("en-gb"),
            ("en", Some("GB"))
        );
        assert_eq!(map_brave_language_and_country("ja"), ("jp", None));
        assert_eq!(map_brave_language_and_country("ko"), ("ko", None));
        assert_eq!(map_brave_language_and_country("fr"), ("fr", None));
        assert_eq!(map_brave_language_and_country("de"), ("de", None));
        assert_eq!(map_brave_language_and_country("es"), ("es", None));
        assert_eq!(map_brave_language_and_country("pt"), ("pt-br", None));
        assert_eq!(map_brave_language_and_country("ru"), ("ru", None));
        assert_eq!(
            map_brave_language_and_country("unknown"),
            ("en", None)
        );

        for range in ["day", "week", "month", "year"] {
            let start = exa_start_published_date(range).unwrap();
            assert!(start.ends_with("T00:00:00.000Z"));
            assert_eq!(start.len(), 24);
        }
        assert_eq!(exa_start_published_date("decade"), None);
        assert_eq!(format_unix_date(0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn trait_defaults_and_tavily_wrapper_expose_metadata() {
        let dummy = DefaultMetaProvider;
        assert_eq!(dummy.id(), "dummy");
        assert_eq!(dummy.display_name(), "dummy");
        assert_eq!(dummy.endpoint_url(), "");

        let credentials = Arc::new(InMemoryCredentialStore::new());
        let tavily = TavilySearchProvider::new(credentials).unwrap();
        assert_eq!(tavily.id(), "tavily");
        assert_eq!(tavily.display_name(), "Tavily");
        assert_eq!(tavily.endpoint_url(), TAVILY_ENDPOINT);
    }

    #[tokio::test]
    async fn provider_wrappers_and_tool_registration_execute_end_to_end() {
        let registry = crate::tools::ToolRegistry::new();
        register(&registry, Arc::new(DefaultMetaProvider)).unwrap();
        let tool = registry.resolve_wire_name("mc_web_search").unwrap();
        assert_eq!(tool.descriptor.name, "web.search");
        let output = tool
            .execute(context(), json!({"query": "hello"}), CancellationToken::new())
            .await
            .unwrap();
        assert!(output.summary.contains("dummy"));
        assert_eq!(output.side_effect_committed, true);

        let big_err = execute_with_provider(
            &BigResultProvider,
            json!({"query": "big"}),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(big_err.kind, ErrorKind::Provider);
        assert!(big_err.message.contains("results exceeded the output limit"));

        let mut provider = DefaultMetaProvider;
        // Exercise the trait-object metadata getters used by callers.
        let provider_ref: &dyn SearchProvider = &mut provider;
        assert_eq!(provider_ref.endpoint_url(), "");
    }

    #[tokio::test]
    async fn brave_and_exa_request_options_and_invalid_or_truncated_payloads() {
        let (brave, state, server) = mock_provider(
            SearchProviderKind::Brave,
            "br2",
            "Brave Two",
            "brave-key",
            StatusCode::OK,
            json!({"web": {"results": []}}),
            Duration::ZERO,
        )
        .await;
        assert_eq!(brave.id(), "brave");
        assert_eq!(brave.display_name(), "Brave Two");
        assert!(brave.endpoint_url().ends_with("/res/v1/web/search"));
        for (range, expected) in [
            ("day", "pd"),
            ("week", "pw"),
            ("month", "pm"),
            ("year", "py"),
        ] {
            let query = SearchQuery::new("q", Some("ja"), Some(range), Some(3)).unwrap();
            let res = brave.search(&query, CancellationToken::new()).await.unwrap();
            assert!(res.sources.is_empty());
            let payload = state.captured_body.lock().unwrap().clone().unwrap();
            assert_eq!(payload["freshness"], expected);
            assert_eq!(payload["search_lang"], "jp");
            assert!(payload.get("country").is_none());
        }
        server.abort();

        let (exa, exa_state, exa_server) = mock_provider(
            SearchProviderKind::Exa,
            "exa2",
            "Exa Two",
            "exa-key",
            StatusCode::OK,
            json!({"results": []}),
            Duration::ZERO,
        )
        .await;
        let manual = SearchQuery {
            query: "q".to_owned(),
            language: None,
            time_range: Some("decade".to_owned()),
            max_results: 2,
            strict_language_filter: false,
        };
        exa.search(&manual, CancellationToken::new()).await.unwrap();
        let payload = exa_state.captured_body.lock().unwrap().clone().unwrap();
        assert!(payload.get("startPublishedDate").is_none());
        exa_server.abort();

        let (tavily, _, tavily_server) = mock_provider(
            SearchProviderKind::Tavily,
            "tv-long",
            "Tavily",
            "k",
            StatusCode::OK,
            json!({"results": []}),
            Duration::ZERO,
        )
        .await;
        let long = "a".repeat(MAX_SNIPPET_CHARS + 50);
        let body = serde_json::to_vec(&json!({
            "results": [{"title": "Long", "url": "https://example.com/long", "content": long}]
        }))
        .unwrap();
        let (sources, meta) = tavily
            .parse_sources_with_meta(
                &body,
                &SearchQuery::new("q", None, None, Some(2)).unwrap(),
                1,
            )
            .unwrap();
        assert_eq!(sources.len(), 1);
        assert!(meta[0].warnings.contains(&"truncated".to_owned()));

        for (kind, key_name) in [
            (SearchProviderKind::Tavily, "tavily"),
            (SearchProviderKind::Exa, "exa"),
            (SearchProviderKind::Brave, "brave"),
        ] {
            let _ = key_name;
            let (provider, _, handle) = mock_provider_raw(
                kind,
                "bad",
                "Bad",
                "k",
                StatusCode::OK,
                b"not-json".to_vec(),
                Duration::ZERO,
                REQUEST_TIMEOUT,
                None,
                Duration::ZERO,
            )
            .await;
            let err = provider
                .search(
                    &SearchQuery::new("q", None, None, Some(2)).unwrap(),
                    CancellationToken::new(),
                )
                .await
                .unwrap_err();
            assert_eq!(err.kind, ErrorKind::Provider);
            assert!(err.message.contains("invalid search response"));
            handle.abort();
        }
        tavily_server.abort();
    }

    #[tokio::test]
    async fn non_timeout_transport_failure_maps_to_network_error() {
        let credentials = Arc::new(InMemoryCredentialStore::new());
        credentials.set("cred", "k").unwrap();
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = probe.local_addr().unwrap().port();
        drop(probe);
        let provider = HttpSearchProvider {
            kind: SearchProviderKind::Tavily,
            instance_id: Some("id".to_owned()),
            instance_name: "Tavily".to_owned(),
            revision: Some(1),
            credential_ref: "cred".to_owned(),
            credentials,
            http: build_http_client().unwrap(),
            endpoint: Url::parse(&format!("http://127.0.0.1:{dead_port}/search")).unwrap(),
            request_timeout: REQUEST_TIMEOUT,
        };
        let err = provider
            .search(
                &SearchQuery::new("q", None, None, None).unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("search request failed"));
    }

    #[tokio::test]
    async fn completes_streamed_response_chunks_without_delay() {
        let chunks = vec![
            br#"{"results":[{"title":"Chunked","url":"https://example.com/chunk","content":"chunked snippet""#.to_vec(),
            br#"}]}"#.to_vec(),
        ];
        let (provider, _, handle) = mock_provider_raw(
            SearchProviderKind::Tavily,
            "stream",
            "Tavily Stream",
            "k",
            StatusCode::OK,
            Vec::new(),
            Duration::ZERO,
            REQUEST_TIMEOUT,
            Some(chunks),
            Duration::ZERO,
        )
        .await;
        let result = provider
            .search(
                &SearchQuery::new("q", None, None, Some(2)).unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.sources.len(), 1);
        assert_eq!(result.sources[0].title, "Chunked");
        handle.abort();
    }
}
