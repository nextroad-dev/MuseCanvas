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
        crate::commands::settings::ensure_outbound_allowed_shared(
            None,
            self.endpoint.as_str(),
            "search",
            None,
            None,
        )?;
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
    execute_with_provider_inner(provider, arguments, cancel, None, None, None).await
}

pub(crate) async fn execute_with_provider_inner(
    provider: &dyn SearchProvider,
    arguments: Value,
    cancel: CancellationToken,
    db: Option<&Arc<std::sync::Mutex<rusqlite::Connection>>>,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) -> AppResult<ToolOutput> {
    let destination = {
        let endpoint = provider.endpoint_url();
        if endpoint.trim().is_empty() {
            provider.display_name().to_owned()
        } else {
            endpoint.to_owned()
        }
    };
    if cancel.is_cancelled() {
        crate::commands::settings::record_outbound_audit_shared(
            db,
            &destination,
            "search",
            0,
            "cancelled",
            conversation_id,
            request_id,
        );
        return Err(AppError::invalid("web search cancelled"));
    }
    // Check both the SQLite strict-offline setting and process atomic before any provider call.
    crate::commands::settings::ensure_outbound_allowed_shared(
        db,
        &destination,
        "search",
        conversation_id,
        request_id,
    )?;
    let args: SearchArgs = match serde_json::from_value(arguments) {
        Ok(args) => args,
        Err(_) => {
            crate::commands::settings::record_outbound_audit_shared(
                db,
                &destination,
                "search",
                0,
                "error",
                conversation_id,
                request_id,
            );
            return Err(AppError::invalid("web search arguments are invalid"));
        }
    };
    let query = match SearchQuery::with_options(
        &args.query,
        args.language.as_deref(),
        args.time_range.as_deref(),
        args.max_results.map(usize::from),
        args.strict_language_filter.unwrap_or(false),
    ) {
        Ok(query) => query,
        Err(err) => {
            crate::commands::settings::record_outbound_audit_shared(
                db,
                &destination,
                "search",
                0,
                "error",
                conversation_id,
                request_id,
            );
            return Err(err);
        }
    };
    let result = match provider.search(&query, cancel.clone()).await {
        Ok(result) => result,
        Err(err) => {
            if !err.message.contains("严格离线") {
                let outcome = if cancel.is_cancelled() { "cancelled" } else { "error" };
                crate::commands::settings::record_outbound_audit_shared(
                    db,
                    &destination,
                    "search",
                    0,
                    outcome,
                    conversation_id,
                    request_id,
                );
            }
            return Err(err);
        }
    };
    let source_count = result.sources.len();
    let label = result
        .provider_name
        .as_deref()
        .unwrap_or_else(|| provider.display_name());
    let content = match serde_json::to_string(&result) {
        Ok(content) => content,
        Err(err) => {
            crate::commands::settings::record_outbound_audit_shared(
                db,
                &destination,
                "search",
                0,
                "error",
                conversation_id,
                request_id,
            );
            return Err(err.into());
        }
    };
    if content.len() > MAX_RESULT_BYTES {
        crate::commands::settings::record_outbound_audit_shared(
            db,
            &destination,
            "search",
            content.len() as u64,
            "error",
            conversation_id,
            request_id,
        );
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("{label} results exceeded the output limit"),
        ));
    }
    crate::commands::settings::record_outbound_audit_shared(
        db,
        &destination,
        "search",
        content.len() as u64,
        "allowed",
        conversation_id,
        request_id,
    );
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
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        execute_with_provider_inner(
            self.provider.as_ref(),
            arguments,
            cancel,
            None,
            Some(&context.conversation_id),
            Some(&context.request_id),
        )
        .await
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
    use crate::contract::InMemoryCredentialStore;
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

    struct CountingSearchProvider {
        endpoint: &'static str,
        result: Result<WebSearchResult, AppError>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl SearchProvider for CountingSearchProvider {
        fn id(&self) -> &'static str {
            "counting"
        }
        fn display_name(&self) -> &str {
            "Counting Search"
        }
        fn endpoint_url(&self) -> &str {
            self.endpoint
        }
        async fn search(
            &self,
            _query: &SearchQuery,
            _cancel: CancellationToken,
        ) -> AppResult<WebSearchResult> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match &self.result {
                Ok(res) => Ok(res.clone()),
                Err(err) => Err(err.clone()),
            }
        }
    }

    fn sample_search_result() -> WebSearchResult {
        WebSearchResult {
            provider: "tavily".into(),
            search_depth: "basic".into(),
            retrieved_at: 1_700_000_000_000,
            sources: vec![WebSearchSource {
                id: "S1".into(),
                title: "Result".into(),
                url: "https://example.com/a".into(),
                snippet: "snippet".into(),
                published_at: None,
                retrieved_at: 1_700_000_000_000,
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
            provider_name: None,
            provider_revision: None,
            query: None,
            unsupported_filters: Vec::new(),
        }
    }

    struct ResetOffline;
    impl Drop for ResetOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    #[tokio::test]
    async fn web_search_checks_db_offline_and_audits_blocked_allowed_error_cancelled() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let conn = crate::repo::test_conn();
        let db = Arc::new(std::sync::Mutex::new(conn));
        let calls = Arc::new(AtomicUsize::new(0));

        // DB says offline while the process atomic is stale-false: must block and audit.
        {
            let conn = db.lock().unwrap();
            crate::repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let provider = CountingSearchProvider {
            endpoint: "https://api.search.example.test:8443/v1/search",
            result: Ok(sample_search_result()),
            calls: calls.clone(),
        };
        let err = execute_with_provider_inner(
            &provider,
            json!({"query": "offline"}),
            CancellationToken::new(),
            Some(&db),
            Some("conv-1"),
            Some("req-1"),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("离线"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        {
            let conn = db.lock().unwrap();
            let logs = crate::repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert_eq!(logs.len(), 1);
            assert_eq!(logs[0].destination, "api.search.example.test:8443");
            assert_eq!(logs[0].category, "search");
            assert_eq!(logs[0].outcome, "blocked_offline");
            assert_eq!(logs[0].request_id.as_deref(), Some("req-1"));
            assert_eq!(logs[0].conversation_id.as_deref(), Some("conv-1"));
            crate::repo::settings::set_strict_offline(&conn, false).unwrap();
        }

        let out = execute_with_provider_inner(
            &provider,
            json!({"query": "online"}),
            CancellationToken::new(),
            Some(&db),
            Some("conv-1"),
            Some("req-2"),
        )
        .await
        .unwrap();
        assert!(out.content.len() > 10);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let failing = CountingSearchProvider {
            endpoint: "https://api.search.example.test:8443/v1/search",
            result: Err(AppError::new(ErrorKind::Network, "boom")),
            calls: calls.clone(),
        };
        let err = execute_with_provider_inner(
            &failing,
            json!({"query": "err"}),
            CancellationToken::new(),
            Some(&db),
            None,
            Some("req-3"),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("boom"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let err = execute_with_provider_inner(
            &provider,
            json!({"query": "cancel"}),
            cancelled,
            Some(&db),
            None,
            Some("req-4"),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("cancel"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let conn = db.lock().unwrap();
        let logs = crate::repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        let outcomes: Vec<(String, u64, Option<String>)> = logs
            .into_iter()
            .map(|l| (l.outcome, l.bytes, l.request_id))
            .collect();
        assert!(outcomes.iter().any(|(o, _, r)| o == "blocked_offline" && r.as_deref() == Some("req-1")));
        assert!(outcomes.iter().any(|(o, b, r)| o == "allowed" && *b > 0 && r.as_deref() == Some("req-2")));
        assert!(outcomes.iter().any(|(o, b, r)| o == "error" && *b == 0 && r.as_deref() == Some("req-3")));
        assert!(outcomes.iter().any(|(o, b, r)| o == "cancelled" && *b == 0 && r.as_deref() == Some("req-4")));
    }

    #[test]
    fn provider_helpers_cover_brave_branches_language_and_time_mappings() {
        assert_eq!(endpoint_for(SearchProviderKind::Brave), BRAVE_ENDPOINT);
        assert_eq!(host_for(SearchProviderKind::Brave), "api.search.brave.com");
        assert_eq!(kind_display_name(SearchProviderKind::Brave), "Brave Search");

        let strict_tavily = SearchQuery::with_options("q", None, None, None, true).unwrap();
        assert_eq!(
            preview_unsupported_filters(SearchProviderKind::Tavily, &strict_tavily),
            vec!["filterByLanguage"]
        );
        let strict_exa = SearchQuery::with_options("q", None, None, None, true).unwrap();
        assert_eq!(
            preview_unsupported_filters(SearchProviderKind::Exa, &strict_exa),
            vec!["filterByLanguage"]
        );
        let strict_brave = SearchQuery::with_options("q", None, None, None, true).unwrap();
        assert_eq!(
            preview_unsupported_filters(SearchProviderKind::Brave, &strict_brave),
            vec!["filterByLanguage"]
        );

        let cases = [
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
            ("zh_hans_cn", Some("zh-cn")),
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
        ];
        for (raw, expected) in cases {
            assert_eq!(normalize_language(raw), expected, "language {raw}");
        }
        assert_eq!(validate_time_range("day").unwrap(), "day");
        assert_eq!(validate_time_range("year").unwrap(), "year");
        assert!(validate_time_range("decade").is_err());
        assert!(exa_start_published_date("day").is_some());
        assert!(exa_start_published_date("week").is_some());
        assert!(exa_start_published_date("month").is_some());
        assert!(exa_start_published_date("year").is_some());
        assert_eq!(exa_start_published_date("decade"), None);

        let brave_cases = [
            ("zh", ("zh-hans", None)),
            ("zh-cn", ("zh-hans", Some("CN"))),
            ("zh-tw", ("zh-hant", Some("TW"))),
            ("en", ("en", None)),
            ("en-us", ("en", Some("US"))),
            ("en-gb", ("en", Some("GB"))),
            ("ja", ("jp", None)),
            ("ko", ("ko", None)),
            ("fr", ("fr", None)),
            ("de", ("de", None)),
            ("es", ("es", None)),
            ("pt", ("pt-br", None)),
            ("ru", ("ru", None)),
            ("unknown", ("en", None)),
        ];
        for (lang, expected) in brave_cases {
            assert_eq!(map_brave_language_and_country(lang), expected, "brave {lang}");
        }
    }

    #[tokio::test]
    async fn tavily_provider_trait_methods_and_invalid_response_are_reported() {
        let no_key = TavilySearchProvider::new(Arc::new(InMemoryCredentialStore::new())).unwrap();
        assert_eq!(no_key.id(), "tavily");
        assert_eq!(no_key.display_name(), "Tavily");
        assert_eq!(no_key.endpoint_url(), TAVILY_ENDPOINT);
        let err = no_key
            .search(
                &SearchQuery::new("test", None, None, None).unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);

        for kind in [
            SearchProviderKind::Tavily,
            SearchProviderKind::Exa,
            SearchProviderKind::Brave,
        ] {
            let (provider, _state, server) = mock_provider_raw(
                kind,
                "id",
                "Inst",
                "k",
                StatusCode::OK,
                b"{not-valid-json".to_vec(),
                Duration::ZERO,
                REQUEST_TIMEOUT,
                None,
                Duration::ZERO,
            )
            .await;
            assert_eq!(provider.id(), kind.as_str());
            assert_eq!(provider.display_name(), "Inst");
            assert!(provider.endpoint_url().contains("/"));
            let err = provider
                .search(
                    &SearchQuery::new("bad", None, None, None).unwrap(),
                    CancellationToken::new(),
                )
                .await
                .unwrap_err();
            assert_eq!(err.kind, ErrorKind::Provider);
            assert!(err.message.contains("invalid search response"));
            server.abort();
        }
    }

    #[tokio::test]
    async fn exa_and_brave_build_request_cover_optional_filters_and_invalid_exa_range() {
        let (exa, _state, server) = mock_provider(
            SearchProviderKind::Exa,
            "exa",
            "Exa",
            "k",
            StatusCode::OK,
            json!({"results": []}),
            Duration::ZERO,
        )
        .await;
        let no_range = SearchQuery::with_options("q", None, None, None, false).unwrap();
        let (builder, _depth, unsupported) = exa.build_request("k", &no_range);
        assert!(builder.build().is_ok());
        assert!(unsupported.is_empty());
        let mut unknown_range = no_range.clone();
        unknown_range.time_range = Some("decade".into());
        let (builder, _depth, _unsupported) = exa.build_request("k", &unknown_range);
        assert!(builder.build().is_ok());
        server.abort();

        let (brave, state, server) = mock_provider(
            SearchProviderKind::Brave,
            "brave",
            "Brave",
            "k",
            StatusCode::OK,
            json!({"web": {"results": []}}),
            Duration::ZERO,
        )
        .await;
        for (language, range, expected_fresh, expected_lang, expected_country) in [
            (Some("zh"), Some("day"), "pd", Some("zh-hans"), None),
            (Some("zh-tw"), Some("month"), "pm", Some("zh-hant"), Some("TW")),
            (None, Some("year"), "py", None, None),
        ] {
            let query =
                SearchQuery::with_options("q", language, range, Some(2), false).unwrap();
            brave.search(&query, CancellationToken::new()).await.unwrap();
            let payload = state.captured_body.lock().unwrap().clone().unwrap();
            assert_eq!(payload["freshness"], expected_fresh);
            assert_eq!(payload["search_lang"].as_str(), expected_lang);
            assert_eq!(payload["country"].as_str(), expected_country);
        }
        server.abort();
    }

    #[tokio::test]
    async fn search_stream_fully_consumed_and_truncated_snippet_warning() {
        let payload = serde_json::to_vec(&json!({
            "results": [{
                "title": "Chunked",
                "url": "https://example.com/chunked",
                "content": "short"
            }]
        }))
        .unwrap();
        let mid = payload.len() / 2;
        let (provider, _state, server) = mock_provider_raw(
            SearchProviderKind::Tavily,
            "chunk",
            "Chunk",
            "k",
            StatusCode::OK,
            Vec::new(),
            Duration::ZERO,
            REQUEST_TIMEOUT,
            Some(vec![payload[..mid].to_vec(), payload[mid..].to_vec()]),
            Duration::ZERO,
        )
        .await;
        let result = provider
            .search(
                &SearchQuery::new("stream", None, None, None).unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.sources.len(), 1);
        assert_eq!(result.sources[0].title, "Chunked");
        server.abort();

        let (provider, _state, server) = mock_provider(
            SearchProviderKind::Tavily,
            "long",
            "Long",
            "k",
            StatusCode::OK,
            json!({
                "results": [{
                    "title": "Long",
                    "url": "https://example.com/long",
                    "content": "x".repeat(MAX_SNIPPET_CHARS + 50)
                }]
            }),
            Duration::ZERO,
        )
        .await;
        let result = provider
            .search(
                &SearchQuery::new("long", None, None, None).unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.sources[0].snippet.chars().count(), MAX_SNIPPET_CHARS);
        assert!(result.sources[0].warnings.iter().any(|w| w == "truncated"));
        server.abort();
    }

    #[tokio::test]
    async fn search_request_transport_failure_and_register_helper_executes_tool() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let credentials = Arc::new(InMemoryCredentialStore::new());
        credentials.set("cred:closed", "key").unwrap();
        let provider = HttpSearchProvider {
            kind: SearchProviderKind::Tavily,
            instance_id: Some("closed".into()),
            instance_name: "Closed".into(),
            revision: Some(1),
            credential_ref: "cred:closed".into(),
            credentials,
            http: build_http_client().unwrap(),
            endpoint: Url::parse(&format!("http://{address}/search")).unwrap(),
            request_timeout: REQUEST_TIMEOUT,
        };
        let err = provider
            .search(
                &SearchQuery::new("closed", None, None, None).unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("search request failed"));

        let registry = crate::tools::ToolRegistry::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counting = CountingSearchProvider {
            endpoint: "https://api.search.example.test/v1/search",
            result: Ok(sample_search_result()),
            calls: calls.clone(),
        };
        assert_eq!(counting.id(), "counting");
        register(&registry, Arc::new(counting)).unwrap();
        let tool = registry.resolve_wire_name("mc_web_search").unwrap();
        assert_eq!(tool.descriptor.name, "web.search");
        let output = tool
            .execute(context(), json!({"query": "registered"}), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(output.content.contains("Result"));
        assert!(output.summary.contains("1 条来源"));
    }

    struct CancelThenFailProvider;

    #[async_trait]
    impl SearchProvider for CancelThenFailProvider {
        fn id(&self) -> &'static str {
            "cancel-then-fail"
        }

        async fn search(
            &self,
            _query: &SearchQuery,
            cancel: CancellationToken,
        ) -> AppResult<WebSearchResult> {
            cancel.cancel();
            Err(AppError::new(ErrorKind::Network, "upstream cancelled"))
        }
    }

    #[tokio::test]
    async fn execute_audits_invalid_query_provider_errors_and_oversized_output() {
        let conn = crate::repo::test_conn();
        let db = Arc::new(std::sync::Mutex::new(conn));
        let calls = Arc::new(AtomicUsize::new(0));
        let ok_provider = CountingSearchProvider {
            endpoint: "https://api.search.example.test/v1/search",
            result: Ok(sample_search_result()),
            calls: calls.clone(),
        };

        let err = execute_with_provider_inner(
            &ok_provider,
            json!({"query": "   "}),
            CancellationToken::new(),
            Some(&db),
            Some("conv-q"),
            Some("req-q"),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        {
            let conn = db.lock().unwrap();
            let logs = crate::repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let row = logs.iter().find(|l| l.request_id.as_deref() == Some("req-q")).unwrap();
            assert_eq!(row.category, "search");
            assert_eq!(row.outcome, "error");
            assert_eq!(row.bytes, 0);
        }

        let strict_provider = CountingSearchProvider {
            endpoint: "https://api.search.example.test/v1/search",
            result: Err(AppError::new(ErrorKind::Network, "严格离线模式已开启，已阻止外部网络连接")),
            calls: calls.clone(),
        };
        let err = execute_with_provider_inner(
            &strict_provider,
            json!({"query": "hello"}),
            CancellationToken::new(),
            Some(&db),
            None,
            Some("req-offline"),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("离线"));
        {
            let conn = db.lock().unwrap();
            let logs = crate::repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            assert!(!logs.iter().any(|l| l.request_id.as_deref() == Some("req-offline")));
        }

        let err = execute_with_provider_inner(
            &CancelThenFailProvider,
            json!({"query": "hello"}),
            CancellationToken::new(),
            Some(&db),
            None,
            Some("req-cancel-error"),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("cancelled"));
        {
            let conn = db.lock().unwrap();
            let logs = crate::repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            let row = logs
                .iter()
                .find(|l| l.request_id.as_deref() == Some("req-cancel-error"))
                .unwrap();
            assert_eq!(row.outcome, "cancelled");
            assert_eq!(row.bytes, 0);
        }

        let mut huge = sample_search_result();
        huge.sources = (0..80)
            .map(|idx| WebSearchSource {
                id: format!("S{idx}"),
                title: format!("Title {idx}"),
                url: format!("https://example.com/{idx}"),
                snippet: "y".repeat(700),
                published_at: None,
                retrieved_at: 1_700_000_000_000,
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
            })
            .collect();
        let huge_provider = CountingSearchProvider {
            endpoint: "https://api.search.example.test/v1/search",
            result: Ok(huge),
            calls: calls.clone(),
        };
        let err = execute_with_provider_inner(
            &huge_provider,
            json!({"query": "huge"}),
            CancellationToken::new(),
            Some(&db),
            None,
            Some("req-huge"),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("exceeded the output limit"));
        {
            let conn = db.lock().unwrap();
            let logs = crate::repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            let row = logs.iter().find(|l| l.request_id.as_deref() == Some("req-huge")).unwrap();
            assert_eq!(row.outcome, "error");
            assert!(row.bytes > MAX_RESULT_BYTES as u64);
        }
    }
}
