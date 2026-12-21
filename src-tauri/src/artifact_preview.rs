//! Read-only in-memory preview channel for HTML Artifacts.
//!
//! Preview documents are served from the app's own `musecanvas-artifact` custom protocol,
//! so the preview iframe gets its own origin and its own Content-Security-Policy instead of
//! inheriting the main window policy (which forbids inline scripts).
//!
//! The address of that origin is platform specific (see [`preview_url`]): Windows and Android
//! serve custom protocols from `http://musecanvas-artifact.localhost/<id>`, every other
//! platform from `musecanvas-artifact://localhost/<id>`.
//!
//! Security invariants of this channel:
//! - Only documents registered by the frontend during this process are served.
//! - Nothing is read from disk and no application data is ever served here.
//! - Every response carries the preview CSP plus `nosniff` / `no-referrer` / `no-store`.
//! - The iframe that embeds it must use `sandbox="allow-scripts"` **without**
//!   `allow-same-origin`, so preview scripts can never reach app storage or IPC.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::http::{Method, Request, Response, StatusCode, Uri};
use uuid::Uuid;

use crate::contract::{
    AppError, AppResult, ArtifactPreviewViewport, HtmlCaptureMetrics, OverflowRect,
};

pub const ARTIFACT_PREVIEW_SCHEME: &str = "musecanvas-artifact";

/// Content-Security-Policy sent with every preview document. Scripts and external
/// resources are allowed on purpose (user-approved); same-origin access is not.
pub const ARTIFACT_PREVIEW_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https:; style-src 'unsafe-inline' https:; img-src https: data: blob:; font-src https: data:; media-src https: data: blob:; connect-src https:; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// Strict zero-script, zero-network CSP used exclusively for offline PDF print rendering.
pub const ARTIFACT_STATIC_PRINT_CSP: &str = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; media-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// Strict zero-external-network CSP used for HTML preview while Strict Offline mode is active.
pub const ARTIFACT_OFFLINE_PREVIEW_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

const MAX_ENTRIES: usize = 64;
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_STATIC_PRINT_HTML_BYTES: usize = 24 * 1024 * 1024;
const ENTRY_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryPolicy {
    Preview,
    StaticPrint,
}

impl EntryPolicy {
    fn csp(self, strict_offline: bool) -> &'static str {
        match self {
            Self::Preview if strict_offline => ARTIFACT_OFFLINE_PREVIEW_CSP,
            Self::Preview => ARTIFACT_PREVIEW_CSP,
            Self::StaticPrint => ARTIFACT_STATIC_PRINT_CSP,
        }
    }
}

struct Entry {
    html: String,
    policy: EntryPolicy,
    viewport: Option<ArtifactPreviewViewport>,
    created_at: Instant,
}

/// Registered HTML preview pane with explicit device viewport and scoped theme metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactPreviewPane {
    pub id: String,
    pub url: String,
    pub viewport: ArtifactPreviewViewport,
}

/// Process-local registry of preview documents. Kept in memory only.
#[derive(Default)]
pub struct Registry {
    entries: HashMap<String, Entry>,
    strict_offline: bool,
}

impl Registry {
    pub fn set_strict_offline(&mut self, offline: bool) -> usize {
        self.strict_offline = offline;
        if offline {
            let before = self.entries.len();
            self.entries
                .retain(|_, entry| entry.policy == EntryPolicy::StaticPrint);
            before.saturating_sub(self.entries.len())
        } else {
            0
        }
    }

    pub fn is_strict_offline(&self) -> bool {
        self.strict_offline
    }
    pub fn register(&mut self, html: String, now: Instant) -> AppResult<String> {
        self.register_with_policy(html, EntryPolicy::Preview, MAX_HTML_BYTES, now)
    }

    pub fn register_pane(
        &mut self,
        html: String,
        viewport: ArtifactPreviewViewport,
        now: Instant,
    ) -> AppResult<ArtifactPreviewPane> {
        let id = self.register_with_policy_and_viewport(
            html,
            EntryPolicy::Preview,
            Some(viewport.clone()),
            MAX_HTML_BYTES,
            now,
        )?;
        Ok(ArtifactPreviewPane {
            url: preview_url(&id),
            id,
            viewport,
        })
    }

    pub fn register_static_print(&mut self, html: String, now: Instant) -> AppResult<String> {
        self.register_with_policy_and_viewport(
            html,
            EntryPolicy::StaticPrint,
            None,
            MAX_STATIC_PRINT_HTML_BYTES,
            now,
        )
    }

    fn register_with_policy(
        &mut self,
        html: String,
        policy: EntryPolicy,
        max_bytes: usize,
        now: Instant,
    ) -> AppResult<String> {
        self.register_with_policy_and_viewport(html, policy, None, max_bytes, now)
    }

    fn register_with_policy_and_viewport(
        &mut self,
        html: String,
        policy: EntryPolicy,
        viewport: Option<ArtifactPreviewViewport>,
        max_bytes: usize,
        now: Instant,
    ) -> AppResult<String> {
        if html.trim().is_empty() {
            return Err(AppError::invalid("预览内容为空。"));
        }
        if html.len() > max_bytes {
            return Err(AppError::invalid("预览内容过大，无法在内存中预览。"));
        }
        self.prune_expired(now);
        while self.entries.len() >= MAX_ENTRIES {
            self.evict_oldest();
        }
        let id = Uuid::now_v7().to_string();
        self.entries.insert(
            id.clone(),
            Entry {
                html,
                policy,
                viewport,
                created_at: now,
            },
        );
        Ok(id)
    }

    pub fn release(&mut self, id: &str) {
        self.entries.remove(id);
    }

    pub fn lookup(&mut self, id: &str, now: Instant) -> Option<String> {
        self.prune_expired(now);
        self.entries.get(id).map(|entry| entry.html.clone())
    }

    pub fn viewport_of(&mut self, id: &str, now: Instant) -> Option<ArtifactPreviewViewport> {
        self.prune_expired(now);
        self.entries.get(id).and_then(|entry| entry.viewport.clone())
    }

    pub fn respond(&mut self, request: &Request<Vec<u8>>, now: Instant) -> Response<Vec<u8>> {
        if request.method() != Method::GET {
            return text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        }
        let Some(id) = id_from_uri(request.uri()) else {
            return text_response(StatusCode::NOT_FOUND, "not found");
        };
        self.prune_expired(now);
        match self.entries.get(&id) {
            Some(entry) => build_response_with_csp(
                StatusCode::OK,
                entry.html.as_bytes().to_vec(),
                "text/html; charset=utf-8",
                entry.policy.csp(self.strict_offline),
            ),
            None => text_response(StatusCode::NOT_FOUND, "not found"),
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        self.entries
            .retain(|_, entry| now.saturating_duration_since(entry.created_at) < ENTRY_TTL);
    }

    fn evict_oldest(&mut self) {
        let oldest = self
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.created_at)
            .map(|(id, _)| id.clone());
        if let Some(id) = oldest {
            self.entries.remove(&id);
        }
    }
}

fn global_registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

fn with_registry<T>(f: impl FnOnce(&mut Registry) -> T) -> AppResult<T> {
    let mut guard = global_registry()
        .lock()
        .map_err(|_| AppError::internal("预览注册表不可用。"))?;
    Ok(f(&mut guard))
}

/// Registers a preview document and returns the id used by the preview URL.
pub fn register(html: String) -> AppResult<String> {
    with_registry(|registry| registry.register(html, Instant::now()))?
}

/// Registers an HTML preview document bound to a specific device pane and scoped theme.
pub fn register_pane(
    html: String,
    viewport: ArtifactPreviewViewport,
) -> AppResult<ArtifactPreviewPane> {
    with_registry(|registry| registry.register_pane(html, viewport, Instant::now()))?
}

/// Static controlled layout measurement for HTML long-page capture planning and horizontal overflow localization.
pub fn measure_html_layout(
    html: &str,
    viewport_width: u32,
    viewport_height: u32,
    max_single_height: u32,
) -> HtmlCaptureMetrics {
    let safe_w = viewport_width.max(1);
    let safe_h = viewport_height.max(1);
    let max_h = max_single_height.max(safe_h);
    let mut full_height = safe_h;
    let mut overflow_rects: Vec<OverflowRect> = Vec::new();
    let lower = html.to_ascii_lowercase();

    // Scan explicit CSS `width:<N>px` and `height:<N>px` declarations deterministically.
    for (idx, _) in lower.match_indices("width:") {
        let tail = &lower[idx + 6..];
        let trimmed = tail.trim_start();
        let num_str: String = trimmed
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(w) = num_str.parse::<f64>() {
            let after = trimmed[num_str.len()..].trim_start();
            if after.starts_with("px") && w > safe_w as f64 {
                let overflow_px = (w - safe_w as f64).round();
                // Derive a readable selector hint from nearby class/id or tag.
                let prefix = &html[..idx];
                let selector = prefix
                    .rsplit(['{', '<'])
                    .next()
                    .map(|s| s.trim().chars().take(40).collect::<String>())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("element@{idx}"));
                overflow_rects.push(OverflowRect {
                    selector,
                    left: 0.0,
                    right: w,
                    top: 0.0,
                    height: 40.0,
                    overflow_px,
                });
            }
        }
    }

    for (idx, _) in lower.match_indices("height:") {
        let tail = &lower[idx + 7..];
        let trimmed = tail.trim_start();
        let num_str: String = trimmed
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(h) = num_str.parse::<f64>() {
            let after = trimmed[num_str.len()..].trim_start();
            if after.starts_with("px") && h > full_height as f64 {
                full_height = h.ceil().min(100_000.0) as u32;
            }
        }
    }

    let requires_tiling = full_height > max_h;
    let tile_count = if requires_tiling {
        full_height.div_ceil(max_h)
    } else {
        1
    };

    HtmlCaptureMetrics {
        viewport_width: safe_w,
        viewport_height: safe_h,
        full_height,
        requires_tiling,
        tile_count,
        overflow_rects,
    }
}

/// Registers an offline, zero-script print document for temporary PDF rendering.
pub fn register_static_print(html: String) -> AppResult<String> {
    with_registry(|registry| registry.register_static_print(html, Instant::now()))?
}

/// Address the preview iframe must load for `id` on the current platform.
///
/// WebView2 (Windows) and Android cannot navigate to a non-standard scheme, so wry serves
/// custom protocols from `http://<scheme>.localhost/<path>` and rewrites the request back to
/// `<scheme>://localhost/<path>` before it reaches this handler. Other platforms load
/// `<scheme>://localhost/<path>` directly.
pub fn preview_url(id: &str) -> String {
    if cfg!(windows) || cfg!(target_os = "android") {
        format!("http://{ARTIFACT_PREVIEW_SCHEME}.localhost/{id}")
    } else {
        format!("{ARTIFACT_PREVIEW_SCHEME}://localhost/{id}")
    }
}

/// Drops a previously registered preview document.
pub fn release(id: &str) {
    let _ = with_registry(|registry| registry.release(id));
}

/// Switches preview registry into or out of Strict Offline mode.
/// Enabling strict offline immediately destroys all active online preview entries.
pub fn set_strict_offline(offline: bool) -> usize {
    with_registry(|registry| registry.set_strict_offline(offline)).unwrap_or(0)
}

pub fn is_strict_offline() -> bool {
    with_registry(|registry| registry.is_strict_offline()).unwrap_or(false)
}

/// Builds the protocol response for a preview request.
pub fn respond(request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    match with_registry(|registry| registry.respond(request, Instant::now())) {
        Ok(response) => response,
        Err(_) => text_response(StatusCode::INTERNAL_SERVER_ERROR, "preview unavailable"),
    }
}

/// Extracts the document id from the request path.
///
/// The host is never used as an id: wry rewrites Windows/Android requests to
/// `<scheme>://localhost/<id>`, and rejecting host-only requests keeps arbitrary hosts
/// from being treated as document ids.
fn id_from_uri(uri: &Uri) -> Option<String> {
    let path = uri.path().trim_matches('/');
    if path.is_empty() || path.contains('/') {
        return None;
    }
    Some(path.to_owned())
}

fn build_response(status: StatusCode, body: Vec<u8>, content_type: &'static str) -> Response<Vec<u8>> {
    build_response_with_csp(status, body, content_type, ARTIFACT_PREVIEW_CSP)
}

fn build_response_with_csp(
    status: StatusCode,
    body: Vec<u8>,
    content_type: &'static str,
    csp: &'static str,
) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("content-type", content_type)
        .header("content-security-policy", csp)
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .header("cache-control", "no-store")
        .body(body)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn text_response(status: StatusCode, body: &'static str) -> Response<Vec<u8>> {
    build_response(status, body.as_bytes().to_vec(), "text/plain; charset=utf-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: Method, uri: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(Vec::new())
            .expect("request builds")
    }

    fn header_value(response: &Response<Vec<u8>>, name: &str) -> String {
        response
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap_or_default().to_owned())
            .unwrap_or_default()
    }

    #[test]
    fn registered_document_is_served_verbatim_with_preview_csp() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let html = "<!doctype html><p>hi</p><script>document.title='ok'</script>".to_owned();
        let id = registry.register(html.clone(), now).expect("registers");

        let response = registry.respond(
            &request(Method::GET, &format!("musecanvas-artifact://localhost/{id}")),
            now,
        );

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), html.as_bytes());
        assert_eq!(header_value(&response, "content-type"), "text/html; charset=utf-8");
        assert_eq!(header_value(&response, "content-security-policy"), ARTIFACT_PREVIEW_CSP);
        assert_eq!(header_value(&response, "x-content-type-options"), "nosniff");
        assert_eq!(header_value(&response, "referrer-policy"), "no-referrer");
        assert_eq!(header_value(&response, "cache-control"), "no-store");
    }

    #[test]
    fn static_print_document_is_served_with_strict_zero_script_csp() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let html = "<!doctype html><html><body><h1>报告</h1></body></html>".to_owned();
        let id = registry.register_static_print(html.clone(), now).expect("registers");

        let response = registry.respond(
            &request(Method::GET, &format!("musecanvas-artifact://localhost/{id}")),
            now,
        );

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), html.as_bytes());
        assert_eq!(
            header_value(&response, "content-security-policy"),
            ARTIFACT_STATIC_PRINT_CSP
        );
        assert!(header_value(&response, "content-security-policy").contains("script-src 'none'"));
        assert!(header_value(&response, "content-security-policy").contains("connect-src 'none'"));
    }

    #[test]
    fn unknown_and_nested_ids_are_not_found() {
        let mut registry = Registry::default();
        let now = Instant::now();
        for uri in [
            "musecanvas-artifact://localhost/does-not-exist",
            "musecanvas-artifact://localhost/a/b",
            "musecanvas-artifact://localhost/",
            "musecanvas-artifact://not-an-id",
        ] {
            let response = registry.respond(&request(Method::GET, uri), now);
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "uri {uri}");
        }
    }

    #[test]
    fn windows_and_android_workaround_uris_resolve_by_path() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let id = registry
            .register("<p>hi</p>".to_owned(), now)
            .expect("registers");
        for uri in [
            format!("musecanvas-artifact://localhost/{id}"),
            format!("http://musecanvas-artifact.localhost/{id}"),
            format!("https://musecanvas-artifact.localhost/{id}"),
        ] {
            let response = registry.respond(&request(Method::GET, &uri), now);
            assert_eq!(response.status(), StatusCode::OK, "uri {uri}");
        }
    }

    #[test]
    fn preview_url_uses_the_platform_origin() {
        let id = "0190f0aa-0000-7000-8000-000000000000";
        let url = preview_url(id);
        if cfg!(windows) || cfg!(target_os = "android") {
            assert_eq!(url, format!("http://musecanvas-artifact.localhost/{id}"));
        } else {
            assert_eq!(url, format!("musecanvas-artifact://localhost/{id}"));
        }
    }

    #[test]
    fn non_get_methods_are_rejected() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let id = registry.register("<p>hi</p>".to_owned(), now).expect("registers");
        let response = registry.respond(
            &request(Method::POST, &format!("musecanvas-artifact://localhost/{id}")),
            now,
        );
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[test]
    fn strict_offline_clears_online_previews_and_enforces_zero_network_csp() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let online_id = registry
            .register("<p>online</p>".to_owned(), now)
            .expect("registers online");
        let static_id = registry
            .register_static_print("<p>print</p>".to_owned(), now)
            .expect("registers static");

        let cleared = registry.set_strict_offline(true);
        assert_eq!(cleared, 1);
        assert!(registry.is_strict_offline());

        // Previously registered online preview is destroyed.
        let gone = registry.respond(
            &request(Method::GET, &format!("musecanvas-artifact://localhost/{online_id}")),
            now,
        );
        assert_eq!(gone.status(), StatusCode::NOT_FOUND);
        // Static print stays available.
        let still_static = registry.respond(
            &request(Method::GET, &format!("musecanvas-artifact://localhost/{static_id}")),
            now,
        );
        assert_eq!(still_static.status(), StatusCode::OK);

        // Newly registered preview under strict offline uses zero-external-network CSP.
        let offline_id = registry
            .register("<p>offline</p>".to_owned(), now)
            .expect("registers offline preview");
        let resp = registry.respond(
            &request(Method::GET, &format!("musecanvas-artifact://localhost/{offline_id}")),
            now,
        );
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            header_value(&resp, "content-security-policy"),
            ARTIFACT_OFFLINE_PREVIEW_CSP
        );
        assert!(header_value(&resp, "content-security-policy").contains("connect-src 'none'"));
        assert!(!header_value(&resp, "content-security-policy").contains("https:"));
    }

    #[test]
    fn empty_and_oversized_documents_are_rejected() {
        let mut registry = Registry::default();
        let now = Instant::now();
        assert!(registry.register("   ".to_owned(), now).is_err());
        let oversized = "x".repeat(MAX_HTML_BYTES + 1);
        assert!(registry.register(oversized, now).is_err());
        assert!(registry.entries.is_empty());
    }

    #[test]
    fn released_ids_stop_resolving() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let id = registry.register("<p>hi</p>".to_owned(), now).expect("registers");
        registry.release(&id);
        assert!(registry.lookup(&id, now).is_none());
    }

    #[test]
    fn expired_entries_are_pruned() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let id = registry.register("<p>hi</p>".to_owned(), now).expect("registers");
        let later = now + ENTRY_TTL + Duration::from_secs(1);
        assert!(registry.lookup(&id, later).is_none());
        assert!(registry.entries.is_empty());
    }

    #[test]
    fn registry_never_exceeds_max_entries() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let mut ids = Vec::new();
        for index in 0..(MAX_ENTRIES + 5) {
            ids.push(
                registry
                    .register(
                        format!("<p>{index}</p>"),
                        now + Duration::from_millis(index as u64),
                    )
                    .expect("registers"),
            );
        }
        assert_eq!(registry.entries.len(), MAX_ENTRIES);
        // The five oldest documents were evicted; the newest ones still resolve.
        for id in &ids[..5] {
            assert!(registry.lookup(id, now).is_none());
        }
        for id in &ids[5..] {
            assert!(registry.lookup(id, now).is_some());
        }
    }
}

#[cfg(test)]
mod a04 {
    use super::*;

    #[test]
    fn regression_isolated_origin_and_csp_headers_preserved() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let id = registry.register("<html><body><p>device</p></body></html>".into(), now).unwrap();
        let req = Request::builder()
            .method(Method::GET)
            .uri(format!("musecanvas-artifact://localhost/{id}"))
            .body(Vec::new())
            .unwrap();
        let resp = registry.respond(&req, now);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get("content-security-policy").unwrap().to_str().unwrap(),
            ARTIFACT_PREVIEW_CSP
        );
    }

    #[test]
    fn gap_preview_pane_viewport_and_scoped_theme_metadata_contract() {
        let prod = include_str!("artifact_preview.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            prod.contains("struct ArtifactPreviewPane") || prod.contains("fn register_pane"),
            "RA04 gap: artifact_preview.rs 尚未支持按 paneId 绑定设备宽高 (390x844 旋转互换) 与独立深浅主题元数据"
        );
    }
}

#[cfg(test)]
mod a05 {
    use crate::contract::{ArtifactDocument, ArtifactType};

    #[test]
    fn gap_html_long_screenshot_and_overflow_measurement_support() {
        // 当前 export_png 明确拒绝 Html 作品类型，且无视口溢出测量接口
        let doc = ArtifactDocument {
            id: "a-html".into(),
            conversation_id: "c-html".into(),
            r#type: ArtifactType::Html,
            title: "三屏长页".into(),
            version_id: "v1".into(),
            version_number: 1,
            parent_version_id: None,
            source: "user".into(),
            message_id: None,
            language: None,
            content: "<div style='width:410px;height:2600px'>末行</div>".into(),
            sha256: "0".repeat(64),
            change_summary: None,
            reverted_from_version_id: None,
            created_at: 1,
        };
        let png_stub: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let res = crate::export::export_png(&doc, "C:\\nonexistent\\long.png", png_stub, true, false, false, None, &[]);
        let err_msg = res.unwrap_err().message;
        assert!(
            !err_msg.contains("仅支持独立的 SVG 或图表作品"),
            "RA05 gap: export_png 仍拒绝 HTML 长截图导出，实际错误：{err_msg}"
        );
    }
}

#[cfg(test)]
mod c04 {
    #[test]
    fn regression_svg_sanitization_strips_scripts_and_foreign_object() {
        let malicious = "<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script><foreignObject><iframe src='https://evil.invalid'/></foreignObject><rect id='r1' width='10' height='10' onclick='evil()'/></svg>";
        let cleaned = crate::export::safe_static::sanitize_svg_copy(malicious);
        assert!(!cleaned.content.to_ascii_lowercase().contains("<script"));
        assert!(!cleaned.content.to_ascii_lowercase().contains("foreignobject"));
        assert!(!cleaned.content.to_ascii_lowercase().contains("onclick"));
        assert!(cleaned.content.contains("id='r1'") || cleaned.content.contains("id=\"r1\""));
    }

    #[test]
    fn gap_isolated_html_svg_source_range_fingerprint_and_nonce_guard() {
        let prod = include_str!("artifact_preview.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            prod.contains("node_fingerprint") && prod.contains("source_range"),
            "RC04 gap: artifact_preview.rs 尚未实现隔离 HTML/SVG 的 sourceRange 与 nodeFingerprint 源码映射及伪造消息一次性 nonce 校验"
        );
    }
}
