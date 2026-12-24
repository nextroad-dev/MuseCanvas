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
    AppError, AppResult, ArtifactPreviewViewport, HtmlCaptureMetrics, IsolatedEditOp,
    IsolatedNodeSelection, OverflowRect, SourceByteRange,
};
use sha2::{Digest, Sha256};

pub const ARTIFACT_PREVIEW_SCHEME: &str = "musecanvas-artifact";

/// Content-Security-Policy sent with every preview document. Scripts and external
/// resources are allowed on purpose (user-approved); same-origin access is not.
pub const ARTIFACT_PREVIEW_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https:; style-src 'unsafe-inline' https:; img-src https: data: blob:; font-src https: data:; media-src https: data: blob:; connect-src https:; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// Strict zero-script, zero-network CSP used exclusively for offline PDF print rendering.
pub const ARTIFACT_STATIC_PRINT_CSP: &str = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; media-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// Strict zero-external-network CSP used for HTML preview while Strict Offline mode is active.
pub const ARTIFACT_OFFLINE_PREVIEW_CSP: &str = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

const MAX_ENTRIES: usize = 64;
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_STATIC_PRINT_HTML_BYTES: usize = 24 * 1024 * 1024;
const ENTRY_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryPolicy {
    Preview,
    NetworkPreview,
    StaticPrint,
}

impl EntryPolicy {
    fn csp(self, strict_offline: bool) -> &'static str {
        match self {
            Self::Preview => ARTIFACT_OFFLINE_PREVIEW_CSP,
            Self::NetworkPreview if strict_offline => ARTIFACT_OFFLINE_PREVIEW_CSP,
            Self::NetworkPreview => ARTIFACT_PREVIEW_CSP,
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

    pub fn register_network(&mut self, html: String, now: Instant) -> AppResult<String> {
        if self.strict_offline {
            return Err(AppError::invalid("严格离线模式已开启，无法允许预览联网"));
        }
        self.register_with_policy(html, EntryPolicy::NetworkPreview, MAX_HTML_BYTES, now)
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
            Some(entry) => {
                let body = if entry.policy == EntryPolicy::Preview || (entry.policy == EntryPolicy::NetworkPreview && self.strict_offline) {
                    crate::export::safe_static::sanitize_html_copy(&entry.html).content.into_bytes()
                } else { entry.html.as_bytes().to_vec() };
                build_response_with_csp(StatusCode::OK, body, "text/html; charset=utf-8", entry.policy.csp(self.strict_offline))
            },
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

pub fn register_network(html: String) -> AppResult<String> {
    with_registry(|registry| registry.register_network(html, Instant::now()))?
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

fn overlay_nonces() -> &'static Mutex<std::collections::HashSet<String>> {
    static NONCES: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    NONCES.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Issues a single-use nonce for trusted outer-layer visual selection overlays (C04).
pub fn issue_overlay_nonce() -> String {
    let nonce = Uuid::now_v7().to_string();
    if let Ok(mut guard) = overlay_nonces().lock() {
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert(nonce.clone());
    }
    nonce
}

/// Verifies and consumes a single-use overlay message nonce; forged or replayed messages return false.
pub fn verify_overlay_message_nonce(nonce: &str) -> bool {
    let trimmed = nonce.trim();
    if trimmed.is_empty() {
        return false;
    }
    overlay_nonces()
        .lock()
        .map(|mut guard| guard.remove(trimmed))
        .unwrap_or(false)
}

/// Finds the `>` terminating the tag starting at/after `from`, ignoring `>` inside quoted
/// attribute values (so `<p title="a>b" onmouseover="x">` is parsed as one real tag).
fn find_tag_close(source: &str, from: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut i = from;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn slice_fingerprint(slice: &str) -> String {
    format!("{:x}", Sha256::digest(slice.as_bytes()))
}

/// Parses static HTML or SVG source elements with deterministic byte ranges and SHA-256 node fingerprints (C04).
/// Script tags and dynamic/ambiguous elements are marked `dynamic_readonly = true`.
pub fn inspect_isolated_source_tree(source: &str, is_svg: bool) -> Vec<IsolatedNodeSelection> {
    let mut nodes = Vec::new();
    let allowed_tags: &[&str] = if is_svg {
        &["rect", "circle", "ellipse", "line", "text", "g", "path", "polygon"]
    } else {
        &["h1", "h2", "h3", "p", "div", "span", "section", "button", "a", "img", "script"]
    };
    let lower = source.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < source.len() && nodes.len() < 128 {
        let Some(rel) = source[pos..].find('<') else { break };
        let start = pos + rel;
        // Skip the entire HTML/XML comment body so tags inside `<!-- ... -->` are never exposed
        // as editable nodes (C04).
        if source[start..].starts_with("<!--") {
            match source[start + 4..].find("-->") {
                Some(end) => pos = start + 4 + end + 3,
                None => break,
            }
            continue;
        }
        if source[start..].starts_with("</") || source[start..].starts_with("<!") || source[start..].starts_with("<?") {
            pos = start + 2;
            continue;
        }
        let Some(open_end) = find_tag_close(source, start + 1) else { break };
        let tag_end = open_end + 1;
        let header = &source[start + 1..open_end];
        let tag_name = header
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if !allowed_tags.contains(&tag_name.as_str()) {
            // Skip the entire element body for script/style so markup-like text inside
            // `<script>` is never exposed as an editable node (C04).
            if tag_name == "script" || tag_name == "style" {
                let self_closing_tag = header.trim_end().ends_with('/');
                let skip_to = if self_closing_tag {
                    tag_end
                } else {
                    find_matching_close_tag(&lower, &tag_name, tag_end).unwrap_or(tag_end)
                };
                pos = skip_to.max(tag_end);
            } else {
                pos = tag_end;
            }
            continue;
        }
        let self_closing = header.trim_end().ends_with('/');
        let full_end = if self_closing {
            tag_end
        } else {
            find_matching_close_tag(&lower, &tag_name, tag_end).unwrap_or(tag_end)
        };
        let slice = &source[start..full_end];
        let dynamic_readonly = tag_name == "script"
            || tag_name == "style"
            || slice.to_ascii_lowercase().contains("data-dynamic")
            || tag_header_has_event_handler(slice);
        let id_attr = extract_attr(header, "id");
        let text_preview = slice.chars().take(60).collect();
        let is_script_like = tag_name == "script" || tag_name == "style";
        nodes.push(IsolatedNodeSelection {
            tag: tag_name,
            id_attr,
            source_range: SourceByteRange { start, end: full_end },
            node_fingerprint: slice_fingerprint(slice),
            dynamic_readonly,
            text_preview,
        });
        pos = if is_script_like {
            full_end.max(tag_end)
        } else {
            tag_end
        };
    }
    nodes
}

fn find_matching_close_tag(lower: &str, tag_name: &str, mut cursor: usize) -> Option<usize> {
    let mut depth = 1usize;
    let bytes = lower.as_bytes();
    while cursor < bytes.len() {
        let Some(rel) = lower[cursor..].find('<') else {
            return None;
        };
        let start = cursor + rel;
        if lower[start..].starts_with("<!--") {
            let end = lower[start + 4..].find("-->")?;
            cursor = start + 4 + end + 3;
            continue;
        }
        if lower[start..].starts_with("<!") || lower[start..].starts_with("<?") {
            let Some(gt) = find_tag_close(lower, start + 2) else {
                return None;
            };
            cursor = gt + 1;
            continue;
        }
        let closing = lower[start..].starts_with("</");
        let Some(gt) = find_tag_close(lower, start + if closing { 2 } else { 1 }) else {
            cursor = start + 1;
            continue;
        };
        if closing {
            let name = lower[start + 2..gt].trim();
            if name.eq_ignore_ascii_case(tag_name) {
                depth -= 1;
                if depth == 0 {
                    return Some(gt + 1);
                }
            }
            cursor = gt + 1;
            continue;
        }
        let header = &lower[start + 1..gt];
        let name = header
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if name.eq_ignore_ascii_case(tag_name) && !header.trim_end().ends_with('/') {
            depth += 1;
        }
        cursor = gt + 1;
    }
    None
}

fn is_safe_attr_name(attr_name: &str) -> bool {
    if attr_name.is_empty() || attr_name.len() > 64 {
        return false;
    }
    let mut chars = attr_name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return false;
    }
    let lower = attr_name.to_ascii_lowercase();
    if lower.starts_with("on") {
        return false;
    }
    !matches!(
        lower.as_str(),
        "href"
            | "src"
            | "srcdoc"
            | "srcset"
            | "formaction"
            | "action"
            | "data"
            | "ping"
            | "xmlns"
            | "poster"
            | "background"
            | "codebase"
    )
}

fn tag_header_has_event_handler(tag_slice: &str) -> bool {
    let Some(open_end) = find_tag_close(tag_slice, 0) else {
        return false;
    };
    let header = &tag_slice[..open_end];
    let bytes = header.as_bytes();
    let mut i = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() || b == b'/' {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let name = &header[start..i];
        let lower = name.to_ascii_lowercase();
        if lower.len() > 2 && lower.starts_with("on") {
            return true;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'=' {
            if i == start {
                i += 1;
                continue;
            }
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                let quote = bytes[j];
                j += 1;
                while j < bytes.len() && bytes[j] != quote {
                    j += 1;
                }
                j = (j + 1).min(bytes.len());
            } else {
                while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                    j += 1;
                }
            }
            i = j;
        }
    }
    false
}

/// Inserts or replaces a single attribute in the opening tag of an isolated source node,
/// so repeated `setAttr` edits keep valid XML/HTML without duplicate attributes (C04).
fn upsert_tag_attribute(tag_slice: &str, attr_name: &str, safe_val: &str) -> Option<String> {
    let open_end = find_tag_close(tag_slice, 0)?;
    let trimmed_header_len = tag_slice[..open_end].trim_end().len();
    let self_closing = tag_slice[..open_end].trim_end().ends_with('/');
    let insert_at = if self_closing {
        trimmed_header_len.saturating_sub(1)
    } else {
        open_end
    };
    let header = &tag_slice[..insert_at];
    let bytes = header.as_bytes();
    let mut i = 1usize;
    let mut found: Option<(usize, usize)> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() || b == b'/' {
            i += 1;
            continue;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &header[name_start..i];
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'=' {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let after;
            if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                let quote = bytes[j];
                j += 1;
                while j < bytes.len() && bytes[j] != quote {
                    j += 1;
                }
                after = (j + 1).min(bytes.len());
            } else {
                while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                    j += 1;
                }
                after = j;
            }
            if name.eq_ignore_ascii_case(attr_name) {
                found = Some((name_start, after));
                break;
            }
            i = after;
        } else if name.eq_ignore_ascii_case(attr_name) {
            found = Some((name_start, i));
            break;
        }
    }
    let mut out = String::with_capacity(tag_slice.len() + attr_name.len() + safe_val.len() + 4);
    if let Some((start, end)) = found {
        out.push_str(&tag_slice[..start]);
        out.push_str(attr_name);
        out.push_str("=\"");
        out.push_str(safe_val);
        out.push('"');
        out.push_str(&tag_slice[end..]);
    } else {
        out.push_str(&tag_slice[..insert_at]);
        out.push(' ');
        out.push_str(attr_name);
        out.push_str("=\"");
        out.push_str(safe_val);
        out.push('"');
        out.push_str(&tag_slice[insert_at..]);
    }
    Some(out)
}

fn extract_attr(header: &str, name: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let needle = format!("{name}=");
    let idx = lower.find(&needle)?;
    let rest = header[idx + needle.len()..].trim_start();
    let q = rest.as_bytes().first().copied()?;
    if q == b'"' || q == b'\'' {
        let qc = q as char;
        rest[1..].split(qc).next().map(ToOwned::to_owned)
    } else {
        rest.split_whitespace().next().map(ToOwned::to_owned)
    }
}

/// Applies verified edits to a static HTML/SVG source range using `node_fingerprint` verification.
/// Refuses edits to dynamic/script nodes or stale fingerprints; re-sanitizes SVG output so saved SVG stays script-free.
pub fn apply_isolated_source_edits(
    source: &str,
    is_svg: bool,
    source_range: &SourceByteRange,
    node_fingerprint: &str,
    operations: &[IsolatedEditOp],
) -> AppResult<String> {
    if source_range.start >= source_range.end
        || source_range.end > source.len()
        || !source.is_char_boundary(source_range.start)
        || !source.is_char_boundary(source_range.end)
    {
        return Err(AppError::invalid("源码编辑字节范围无效"));
    }
    let target_slice = &source[source_range.start..source_range.end];
    if slice_fingerprint(target_slice) != node_fingerprint {
        return Err(AppError::invalid("节点指纹不匹配，文档已变更或消息无效，已拒绝覆盖"));
    }
    let target_lower = target_slice.to_ascii_lowercase();
    if target_lower.starts_with("<script") || target_lower.contains("data-dynamic") {
        return Err(AppError::invalid("脚本生成或动态节点为只读状态，不可直接可视化编辑"));
    }
    if tag_header_has_event_handler(target_slice) {
        return Err(AppError::invalid("节点包含 on* 事件属性，属于动态节点，禁止直接编辑"));
    }

    let mut edited = target_slice.to_owned();
    for op in operations {
        match op.op.trim().to_ascii_lowercase().as_str() {
            "settext" => {
                let new_text = op
                    .text
                    .as_deref()
                    .ok_or_else(|| AppError::invalid("setText 需要 text 参数"))?;
                let escaped = new_text
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                if let (Some(open_end), Some(close_start)) = (find_tag_close(&edited, 0), edited.rfind("</")) {
                    if open_end < close_start {
                        edited = format!(
                            "{}{}{}",
                            &edited[..=open_end],
                            escaped,
                            &edited[close_start..]
                        );
                    }
                }
            }
            "setattr" => {
                let attr_name = op
                    .attr_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::invalid("setAttr 需要 attrName"))?;
                if !is_safe_attr_name(attr_name) {
                    return Err(AppError::invalid(format!("禁止写入非法或危险属性：{attr_name}")));
                }
                let attr_lower = attr_name.to_ascii_lowercase();
                let val = op.attr_value.as_deref().unwrap_or("");
                let val_lower = val.to_ascii_lowercase();
                if val_lower.contains("javascript:")
                    || val_lower.contains("vbscript:")
                    || (attr_lower == "style"
                        && (val_lower.contains("url(")
                            || val_lower.contains("expression(")
                            || val_lower.contains("@import")
                            || val_lower.contains("behavior:")))
                {
                    return Err(AppError::invalid("禁止在属性中使用不安全的脚本或外联表达式"));
                }
                if find_tag_close(&edited, 0).is_some() {
                    let safe_val = val
                        .replace('&', "&amp;")
                        .replace('"', "&quot;")
                        .replace('\'', "&#39;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;");
                    match upsert_tag_attribute(&edited, attr_name, &safe_val) {
                        Some(next) => edited = next,
                        None => {
                            return Err(AppError::invalid("隔离编辑目标缺少合法的起始标签"));
                        }
                    }
                }
            }
            other => {
                return Err(AppError::invalid(format!("不支持的隔离编辑操作：{other}")));
            }
        }
    }

    let mut full = String::with_capacity(source.len() + edited.len());
    full.push_str(&source[..source_range.start]);
    full.push_str(&edited);
    full.push_str(&source[source_range.end..]);

    if is_svg {
        Ok(crate::export::safe_static::sanitize_svg_copy(&full).content)
    } else {
        Ok(full)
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
    let webapp_removed = crate::webapp::preview::set_strict_offline(offline);
    with_registry(|registry| registry.set_strict_offline(offline)).unwrap_or(0)
        .saturating_add(webapp_removed)
}

pub fn is_strict_offline() -> bool {
    with_registry(|registry| registry.is_strict_offline()).unwrap_or(false)
}

/// Builds the protocol response for a preview request.
pub fn respond(request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    if request.uri().path() == "/webapp" || request.uri().path().starts_with("/webapp/") {
        return crate::webapp::preview::respond(request);
    }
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
        assert_eq!(response.body(), crate::export::safe_static::sanitize_html_copy(&html).content.as_bytes());
        assert_eq!(header_value(&response, "content-type"), "text/html; charset=utf-8");
        assert_eq!(header_value(&response, "content-security-policy"), ARTIFACT_OFFLINE_PREVIEW_CSP);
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
    #[test]
    fn public_register_static_print_respond_and_release_work_through_global_registry() {
        let id = register("<p>global preview</p>".to_owned()).unwrap();
        let response = respond(&request(
            Method::GET,
            &preview_url(&id),
        ));
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), crate::export::safe_static::sanitize_html_copy("<p>global preview</p>").content.as_bytes());
        assert_eq!(
            header_value(&response, "content-security-policy"),
            ARTIFACT_OFFLINE_PREVIEW_CSP
        );
        release(&id);
        let gone = respond(&request(Method::GET, &preview_url(&id)));
        assert_eq!(gone.status(), StatusCode::NOT_FOUND);

        let print_id = register_static_print("<p>print</p>".to_owned()).unwrap();
        let print_response = respond(&request(Method::GET, &preview_url(&print_id)));
        assert_eq!(print_response.status(), StatusCode::OK);
        assert_eq!(
            header_value(&print_response, "content-security-policy"),
            ARTIFACT_STATIC_PRINT_CSP
        );
        release(&print_id);
        assert_eq!(
            respond(&request(Method::GET, &preview_url(&print_id))).status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn response_builder_fallback_and_empty_evict_are_safe() {
        let mut registry = Registry::default();
        registry.evict_oldest();
        assert!(registry.entries.is_empty());

        let response = build_response_with_csp(
            StatusCode::OK,
            b"body".to_vec(),
            "text/plain",
            "invalid\nheader",
        );
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.body().is_empty());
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
            ARTIFACT_OFFLINE_PREVIEW_CSP
        );
    }

    #[test]
    fn gap_preview_pane_viewport_and_scoped_theme_metadata_contract() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let pane_mobile = ArtifactPreviewViewport {
            pane_id: "pane-mobile".into(),
            width: 844,
            height: 390,
            rotated: true,
            theme: "dark".into(),
        };
        let pane_desktop = ArtifactPreviewViewport {
            pane_id: "pane-desktop".into(),
            width: 1280,
            height: 800,
            rotated: false,
            theme: "light".into(),
        };
        let p1 = registry
            .register_pane("<html><body>mobile</body></html>".into(), pane_mobile.clone(), now)
            .unwrap();
        let p2 = registry
            .register_pane("<html><body>desktop</body></html>".into(), pane_desktop.clone(), now)
            .unwrap();
        assert_ne!(p1.id, p2.id);
        assert_eq!(p1.viewport.theme, "dark");
        assert!(p1.viewport.rotated);
        assert_eq!(p2.viewport.theme, "light");
        assert!(!p2.viewport.rotated);
        let req1 = Request::builder().method(Method::GET).uri(&p1.url).body(Vec::new()).unwrap();
        let req2 = Request::builder().method(Method::GET).uri(&p2.url).body(Vec::new()).unwrap();
        assert_eq!(registry.respond(&req1, now).status(), StatusCode::OK);
        assert_eq!(registry.respond(&req2, now).status(), StatusCode::OK);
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
    use super::*;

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
    fn c04_rejects_attr_injection_empty_or_replayed_nonce_and_handles_nested_tags() {
        // 1. Nonce must reject empty, forged, and replayed values
        assert!(!verify_overlay_message_nonce(""), "Q02-02 RED: 空 nonce 必须被拒绝");
        assert!(!verify_overlay_message_nonce("nonce-forged-123"), "Q02-02 RED: 伪造 nonce 必须被拒绝");
        let issued = issue_overlay_nonce();
        assert!(verify_overlay_message_nonce(&issued), "首次消费合法 nonce 应成功");
        assert!(!verify_overlay_message_nonce(&issued), "重放已消费 nonce 必须被拒绝");

        // 2. Nested same-name tags must map outer range to the matching outer closing tag
        let nested_html = r#"<div id="outer"><div id="inner">hello</div></div>"#;
        let nodes = inspect_isolated_source_tree(nested_html, false);
        let outer = nodes.iter().find(|n| n.id_attr.as_deref() == Some("outer")).expect("outer node");
        assert_eq!(
            &nested_html[outer.source_range.start..outer.source_range.end],
            nested_html,
            "Q02-02 RED: 同名嵌套标签外层范围必须匹配外层闭合标签"
        );

        // 3. Attribute injection via crafted attrName must be rejected
        let inner = nodes.iter().find(|n| n.id_attr.as_deref() == Some("inner")).expect("inner node");
        let injected = apply_isolated_source_edits(
            nested_html,
            false,
            &inner.source_range,
            &inner.node_fingerprint,
            &[IsolatedEditOp {
                op: "setAttr".into(),
                text: None,
                attr_name: Some("data-x=\"1\" onclick=\"alert(1)\"".into()),
                attr_value: Some("ok".into()),
            }],
        );
        assert!(
            injected.is_err(),
            "Q02-02 RED: setAttr 必须拒绝含引号/空格/事件注入的非法属性名，实得：{injected:?}"
        );

        // 4. Static SVG edit succeeds and remains script-free; dynamic/script nodes remain readonly
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><text id="t1">Old</text><rect id="d1" data-dynamic="1"/></svg>"#;
        let svg_nodes = inspect_isolated_source_tree(svg, true);
        let text_node = svg_nodes.iter().find(|n| n.id_attr.as_deref() == Some("t1")).unwrap();
        let edited_svg = apply_isolated_source_edits(
            svg,
            true,
            &text_node.source_range,
            &text_node.node_fingerprint,
            &[IsolatedEditOp {
                op: "setText".into(),
                text: Some("New<script>alert(1)</script>".into()),
                attr_name: None,
                attr_value: None,
            }],
        )
        .unwrap();
        assert!(edited_svg.contains("New&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!edited_svg.to_ascii_lowercase().contains("<script>"));

        let dyn_node = svg_nodes.iter().find(|n| n.id_attr.as_deref() == Some("d1")).unwrap();
        assert!(dyn_node.dynamic_readonly);
        assert!(apply_isolated_source_edits(
            svg,
            true,
            &dyn_node.source_range,
            &dyn_node.node_fingerprint,
            &[IsolatedEditOp {
                op: "setAttr".into(),
                text: None,
                attr_name: Some("fill".into()),
                attr_value: Some("red".into()),
            }],
        )
        .is_err());
    }
}

#[cfg(test)]
mod q02r4_c04_parser_tests {
    use super::*;
    use crate::contract::IsolatedEditOp;

    #[test]
    fn quoted_gt_attributes_and_late_event_handlers_are_parsed_safely() {
        let malicious = r#"<p title="a>b" onmouseover="steal()">hello</p>"#;
        let nodes = inspect_isolated_source_tree(malicious, false);
        assert_eq!(nodes.len(), 1);
        assert!(nodes[0].dynamic_readonly, "late on* after quoted > must be marked read-only");
        let safe = r#"<p title="a>b">hello</p>"#;
        let safe_nodes = inspect_isolated_source_tree(safe, false);
        assert_eq!(safe_nodes.len(), 1);
        assert!(!safe_nodes[0].dynamic_readonly);
        let edited = apply_isolated_source_edits(
            safe,
            false,
            &safe_nodes[0].source_range,
            &safe_nodes[0].node_fingerprint,
            &[IsolatedEditOp { op: "setText".into(), text: Some("new".into()), attr_name: None, attr_value: None }],
        )
        .unwrap();
        assert_eq!(edited, r#"<p title="a>b">new</p>"#);
        let attr_edit = apply_isolated_source_edits(
            r#"<p title="a>b">x</p>"#,
            false,
            &safe_nodes[0].source_range,
            &safe_nodes[0].node_fingerprint,
            &[IsolatedEditOp { op: "setAttr".into(), text: None, attr_name: Some("class".into()), attr_value: Some("ok".into()) }],
        );
        assert!(attr_edit.is_err(), "fingerprint mismatch protects against stale range");
        let malicious_edit = apply_isolated_source_edits(
            malicious,
            false,
            &nodes[0].source_range,
            &nodes[0].node_fingerprint,
            &[IsolatedEditOp { op: "setText".into(), text: Some("x".into()), attr_name: None, attr_value: None }],
        );
        assert!(malicious_edit.is_err(), "on* event handler nodes remain read-only");
        let mut attr_nodes = inspect_isolated_source_tree(r#"<p title="a>b">x</p>"#, false);
        let attr_ok = apply_isolated_source_edits(
            r#"<p title="a>b">x</p>"#,
            false,
            &attr_nodes[0].source_range,
            &attr_nodes[0].node_fingerprint.clone(),
            &[IsolatedEditOp { op: "setAttr".into(), text: None, attr_name: Some("class".into()), attr_value: Some("ok".into()) }],
        )
        .unwrap();
        assert!(attr_ok.contains(r#"title="a>b""#), "quoted > attribute is preserved: {attr_ok}");
        assert!(attr_ok.contains(r#"class="ok""#));
        attr_nodes.clear();
    }
}
#[cfg(test)]
mod q02r4_c04_quoted_gt {
    use super::*;
    use crate::contract::IsolatedEditOp;

    #[test]
    fn quoted_gt_is_not_tag_end_and_late_event_attr_is_readonly() {
        let safe = r#"<p title="a>b">hello</p>"#;
        let nodes = inspect_isolated_source_tree(safe, false);
        assert_eq!(nodes.len(), 1);
        let edited = apply_isolated_source_edits(
            safe,
            false,
            &nodes[0].source_range,
            &nodes[0].node_fingerprint,
            &[IsolatedEditOp { op: "setText".into(), text: Some("world".into()), attr_name: None, attr_value: None }],
        )
        .unwrap();
        assert_eq!(edited, r#"<p title="a>b">world</p>"#);

        let hostile = r#"<p title="a>b" onmouseover="steal()">hello</p>"#;
        let hostile_nodes = inspect_isolated_source_tree(hostile, false);
        assert!(hostile_nodes[0].dynamic_readonly);
        assert!(apply_isolated_source_edits(
            hostile,
            false,
            &hostile_nodes[0].source_range,
            &hostile_nodes[0].node_fingerprint,
            &[IsolatedEditOp { op: "setText".into(), text: Some("x".into()), attr_name: None, attr_value: None }],
        )
        .is_err());

        let mut inserted = apply_isolated_source_edits(
            r#"<p title="a>b">hello</p>"#,
            false,
            &nodes[0].source_range,
            &nodes[0].node_fingerprint,
            &[IsolatedEditOp { op: "setAttr".into(), text: None, attr_name: Some("class".into()), attr_value: Some("ok".into()) }],
        )
        .unwrap();
        assert!(inserted.contains(r#"title="a>b""#), "quoted > preserved: {inserted}");
        assert!(inserted.contains(r#"class="ok""#));
        inserted.clear();
    }

    #[test]
    fn q02r5_07_html_comments_are_skipped_and_tags_inside_are_not_exposed() {
        let html = r#"<!-- <p id="secret">hidden</p><button id="ghost">x</button> --><p id="visible">ok</p><!-- tail <div id="tail">no</div> -->"#;
        let nodes = inspect_isolated_source_tree(html, false);
        assert_eq!(nodes.len(), 1, "only the real paragraph may be exposed: {nodes:?}");
        assert_eq!(nodes[0].tag, "p");
        assert_eq!(nodes[0].id_attr.as_deref(), Some("visible"));
        assert!(!nodes.iter().any(|n| n.id_attr.as_deref() == Some("secret")));
        assert!(!nodes.iter().any(|n| n.tag == "button" || n.id_attr.as_deref() == Some("ghost")));
        // The visible node range points at real markup, not inside the comment.
        assert_eq!(&html[nodes[0].source_range.start..nodes[0].source_range.end], r#"<p id="visible">ok</p>"#);
        // SVG comments are skipped the same way.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><!-- <rect id="ghost" width="1" height="1"/> --><rect id="real" width="4" height="4"/></svg>"#;
        let svg_nodes = inspect_isolated_source_tree(svg, true);
        assert_eq!(svg_nodes.len(), 1, "comment SVG element must not be exposed: {svg_nodes:?}");
        assert_eq!(svg_nodes[0].id_attr.as_deref(), Some("real"));
        // Unterminated comment hides the rest instead of exposing fabricated tags.
        let broken = r#"<!-- <p id="never">oops</p>"#;
        assert!(inspect_isolated_source_tree(broken, false).is_empty());
        // Overlay nonce issued by inspect/issue command remains single-use and validates edits.
        let nonce = issue_overlay_nonce();
        assert!(!nonce.trim().is_empty());
        assert!(verify_overlay_message_nonce(&nonce));
        assert!(!verify_overlay_message_nonce(&nonce));
    }
}
#[cfg(test)]
mod coverage_extra {
    use super::*;
    use crate::contract::ArtifactPreviewViewport;

    fn request(method: Method, uri: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(Vec::new())
            .expect("request builds")
    }

    fn viewport() -> ArtifactPreviewViewport {
        ArtifactPreviewViewport {
            pane_id: "pane".into(),
            width: 800,
            height: 600,
            rotated: false,
            theme: "light".into(),
        }
    }

    #[test]
    fn registry_viewport_and_pane_registration_paths() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let pane = registry
            .register_pane("<p>pane</p>".into(), viewport(), now)
            .unwrap();
        assert_eq!(
            registry.viewport_of(&pane.id, now).as_ref().map(|v| v.pane_id.as_str()),
            Some("pane")
        );
        assert!(registry.viewport_of("missing", now).is_none());

        let public = register_pane("<p>public pane</p>".into(), viewport()).unwrap();
        assert!(public.url.ends_with(&public.id));
        assert_eq!(public.viewport.pane_id, "pane");
        release(&public.id);
        assert_eq!(respond(&request(Method::GET, &preview_url(&public.id))).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn measure_layout_selector_fallback_and_invalid_css_units() {
        let fallback = measure_html_layout("width:500px", 400, 300, 1000);
        assert_eq!(fallback.overflow_rects.len(), 1);
        assert_eq!(fallback.overflow_rects[0].selector, "element@0");
        assert_eq!(fallback.overflow_rects[0].overflow_px, 100.0);

        let invalid = measure_html_layout(
            "width:abcpx height:abcpx width:500em height:500em height:1000000px",
            400,
            300,
            1000,
        );
        assert!(invalid.overflow_rects.is_empty());
        assert_eq!(invalid.full_height, 100_000);
        assert_eq!(invalid.tile_count, 100);
    }

    #[test]
    fn overlay_nonce_registry_clears_when_large() {
        let first = issue_overlay_nonce();
        for _ in 0..260 {
            let nonce = issue_overlay_nonce();
            assert!(!nonce.is_empty());
        }
        assert!(!verify_overlay_message_nonce(&first));
        let fresh = issue_overlay_nonce();
        assert!(verify_overlay_message_nonce(&fresh));
        assert!(!verify_overlay_message_nonce(&fresh));
    }

    #[test]
    fn inspect_tree_handles_style_script_unclosed_and_declaration_edges() {
        let unclosed = inspect_isolated_source_tree("<p>unclosed", false);
        assert_eq!(unclosed.len(), 1);
        assert_eq!(unclosed[0].tag, "p");
        assert_eq!(unclosed[0].source_range.end, 3);

        let with_style = inspect_isolated_source_tree("<style>.a{}</style><p id=x>ok</p>", false);
        assert!(with_style.iter().all(|n| n.tag != "style"));
        let p = with_style.iter().find(|n| n.tag == "p").unwrap();
        assert_eq!(p.id_attr.as_deref(), Some("x"));

        let self_closing_style = inspect_isolated_source_tree("<style/><p>ok</p>", false);
        assert_eq!(self_closing_style.len(), 1);
        assert_eq!(self_closing_style[0].tag, "p");

        let with_comment = inspect_isolated_source_tree("<div><!-- x --><p>hi</p></div>", false);
        assert_eq!(with_comment.len(), 2);
        assert!(with_comment.iter().any(|n| n.tag == "div"));
        assert!(with_comment.iter().any(|n| n.tag == "p"));

        let open_comment = inspect_isolated_source_tree("<div><!-- never", false);
        assert_eq!(open_comment.len(), 1);
        assert_eq!(open_comment[0].source_range.end, 5);

        let declaration = inspect_isolated_source_tree("<div><!DOCTYPE html><p>x</p></div>", false);
        assert!(declaration.iter().any(|n| n.tag == "p"));
        let bad_declaration = inspect_isolated_source_tree("<div><!oops", false);
        assert_eq!(bad_declaration.len(), 1);
        let malformed = inspect_isolated_source_tree("<div><span", false);
        assert_eq!(malformed.len(), 1);
        let malformed_close = inspect_isolated_source_tree("<div></div", false);
        assert_eq!(malformed_close.len(), 1);

        assert!(find_tag_close("no-close", 0).is_none());
        assert!(find_tag_close("<p title='x", 0).is_none());
        assert!(find_matching_close_tag("abc", "p", 0).is_none());
    }

    #[test]
    fn attr_name_and_event_handler_parser_edges() {
        assert!(!is_safe_attr_name(""));
        assert!(!is_safe_attr_name(&"a".repeat(65)));
        assert!(!is_safe_attr_name("1abc"));
        assert!(!is_safe_attr_name("a b"));
        assert!(!is_safe_attr_name("onclick"));
        assert!(!is_safe_attr_name("href"));
        assert!(!is_safe_attr_name("data"));
        assert!(!is_safe_attr_name("codebase"));
        assert!(is_safe_attr_name("class"));
        assert!(is_safe_attr_name("aria-label"));

        assert!(!tag_header_has_event_handler("plain"));
        assert!(!tag_header_has_event_handler("<p class='x' id=\"y\">"));
        assert!(tag_header_has_event_handler("<p onclick=\"x\">"));
        assert!(!tag_header_has_event_handler("<p on>"));
        assert!(!tag_header_has_event_handler("<p / disabled>"));
        assert!(!tag_header_has_event_handler("<p =bad>"));
        assert!(!tag_header_has_event_handler("<p data-x=unquoted>"));
        assert!(!tag_header_has_event_handler("<p data-x = 'q'>"));
        assert!(tag_header_has_event_handler("<p title=a onclick=b>"));
    }

    #[test]
    fn upsert_attribute_and_extract_attribute_edges() {
        assert!(upsert_tag_attribute("<p", "x", "v").is_none());

        let replaced_unquoted = upsert_tag_attribute("<p class=foo>", "class", "bar").unwrap();
        assert_eq!(replaced_unquoted, "<p class=\"bar\">");
        let replaced_boolean = upsert_tag_attribute("<p disabled>", "disabled", "true").unwrap();
        assert_eq!(replaced_boolean, "<p disabled=\"true\">");
        let spaced = upsert_tag_attribute("<p data-x = 'y'>", "id", "z").unwrap();
        assert_eq!(spaced, "<p data-x = 'y' id=\"z\">");
        let replaced_spaced = upsert_tag_attribute("<p class = \"old\">", "class", "new").unwrap();
        assert_eq!(replaced_spaced, "<p class=\"new\">");
        let self_closing = upsert_tag_attribute("<br/>", "role", "none").unwrap();
        assert_eq!(self_closing, "<br role=\"none\"/>");

        assert!(extract_attr("p class=x", "id").is_none());
        assert_eq!(extract_attr("p id=foo class=bar", "id").as_deref(), Some("foo"));
        assert_eq!(extract_attr("p id='quoted'", "id").as_deref(), Some("quoted"));
        assert!(extract_attr("p id=", "id").is_none());
    }

    #[test]
    fn isolated_source_edits_cover_validation_and_operation_errors() {
        let source = "<p id=\"a\">old</p>";
        let nodes = inspect_isolated_source_tree(source, false);
        let node = &nodes[0];
        let range = &node.source_range;

        let empty_range = SourceByteRange { start: 2, end: 2 };
        assert!(apply_isolated_source_edits(source, false, &empty_range, &node.node_fingerprint, &[]).is_err());
        let beyond = SourceByteRange { start: 0, end: source.len() + 1 };
        assert!(apply_isolated_source_edits(source, false, &beyond, &node.node_fingerprint, &[]).is_err());
        let unicode = "中<p>x</p>";
        let bad_boundary = SourceByteRange { start: 1, end: unicode.len() };
        assert!(apply_isolated_source_edits(unicode, false, &bad_boundary, "x", &[]).is_err());
        assert!(apply_isolated_source_edits(source, false, range, "wrong", &[]).is_err());

        let missing_text = apply_isolated_source_edits(
            source,
            false,
            range,
            &node.node_fingerprint,
            &[IsolatedEditOp {
                op: "setText".into(),
                text: None,
                attr_name: None,
                attr_value: None,
            }],
        );
        assert!(missing_text.unwrap_err().message.contains("需要 text"));

        let self_closing_src = "<img />";
        let img_nodes = inspect_isolated_source_tree(self_closing_src, false);
        let unchanged = apply_isolated_source_edits(
            self_closing_src,
            false,
            &img_nodes[0].source_range,
            &img_nodes[0].node_fingerprint,
            &[IsolatedEditOp {
                op: "setText".into(),
                text: Some("x".into()),
                attr_name: None,
                attr_value: None,
            }],
        )
        .unwrap();
        assert_eq!(unchanged, self_closing_src);

        let missing_attr = apply_isolated_source_edits(
            source,
            false,
            range,
            &node.node_fingerprint,
            &[IsolatedEditOp {
                op: "setAttr".into(),
                text: None,
                attr_name: Some("   ".into()),
                attr_value: Some("x".into()),
            }],
        );
        assert!(missing_attr.unwrap_err().message.contains("需要 attrName"));

        for (attr, value) in [
            ("title", "javascript:alert(1)"),
            ("title", "vbscript:msgbox(1)"),
            ("style", "background:url(http://x)"),
            ("style", "width:expression(1)"),
            ("style", "@import 'x'"),
            ("style", "behavior:url(#x)"),
        ] {
            let err = apply_isolated_source_edits(
                source,
                false,
                range,
                &node.node_fingerprint,
                &[IsolatedEditOp {
                    op: "setAttr".into(),
                    text: None,
                    attr_name: Some(attr.into()),
                    attr_value: Some(value.into()),
                }],
            )
            .unwrap_err();
            assert!(err.message.contains("不安全"), "{attr}={value}");
        }

        let unsupported = apply_isolated_source_edits(
            source,
            false,
            range,
            &node.node_fingerprint,
            &[IsolatedEditOp {
                op: "delete".into(),
                text: None,
                attr_name: None,
                attr_value: None,
            }],
        );
        assert!(unsupported.unwrap_err().message.contains("不支持的隔离编辑操作"));

        let attr_replaced = apply_isolated_source_edits(
            source,
            false,
            range,
            &node.node_fingerprint,
            &[IsolatedEditOp {
                op: "setAttr".into(),
                text: None,
                attr_name: Some("id".into()),
                attr_value: Some("b".into()),
            }],
        )
        .unwrap();
        assert!(attr_replaced.contains("id=\"b\""));
    }
}

#[cfg(test)]
mod consent_tests {
    use super::*;
    #[test]
    fn external_network_requires_independent_consent_and_is_revoked_offline() {
        let mut registry = Registry::default();
        let now = Instant::now();
        let local = registry.register("<p>local</p>".into(), now).unwrap();
        let online = registry.register_network("<p>online</p>".into(), now).unwrap();
        let req = |id: &str| Request::builder().uri(preview_url(id)).body(Vec::new()).unwrap();
        assert_eq!(registry.respond(&req(&local), now).headers()["content-security-policy"], ARTIFACT_OFFLINE_PREVIEW_CSP);
        assert_eq!(registry.respond(&req(&online), now).headers()["content-security-policy"], ARTIFACT_PREVIEW_CSP);
        registry.set_strict_offline(true);
        assert_eq!(registry.respond(&req(&online), now).status(), StatusCode::NOT_FOUND);
        assert!(registry.register_network("<p>blocked</p>".into(), now).is_err());
        registry.set_strict_offline(false);
        assert_eq!(registry.respond(&req(&online), now).status(), StatusCode::NOT_FOUND);
    }
}
