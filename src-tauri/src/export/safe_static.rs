//! Pure-Rust static sanitizer for safe HTML/SVG copy exports.
//!
//! Security invariants:
//! - Strips dangerous/active elements and their entire subtrees (`script`, `iframe`, `object`,
//!   `embed`, `base`, `form`, `input`, `select`, `textarea`, `link`, `meta`, `foreignObject`,
//!   `portal`, `frame`, `frameset`, `applet`, `noscript`, `template`).
//! - Strips inline `on*` event handlers, `srcset`, `poster`, `action`, `formaction`, and
//!   active/external URL attributes (`http://`, `https://`, `//`, `javascript:`, `vbscript:`,
//!   `data:text/html`).
//! - Strips CSS `@import`, `expression()`, `-moz-binding`, `behavior`, and non-local `url(...)`
//!   references while preserving valid internal `url(#id)` references for SVG gradients/clips/masks.
//! - Injects a strict `<meta http-equiv="Content-Security-Policy" ...>` header for exported HTML.
//! - Exported safe copies are explicitly distinguished from raw HTML/SVG exports.

use std::collections::HashSet;

pub const SAFE_STATIC_CSP: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'none'; connect-src 'none'; font-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; navigate-to 'none'";

const DANGEROUS_ELEMENTS: &[&str] = &[
    "script",
    "iframe",
    "object",
    "embed",
    "base",
    "form",
    "input",
    "select",
    "textarea",
    "link",
    "meta",
    "foreignobject",
    "portal",
    "frame",
    "frameset",
    "applet",
    "noscript",
    "template",
    // Active SMIL/SVG animation & scripting elements that can mutate href/attributes dynamically
    "set",
    "animate",
    "animatetransform",
    "animatemotion",
    "mpath",
    "handler",
    "listener",
    "discard",
];

const EXTERNAL_URL_ATTRS: &[&str] = &[
    "src",
    "href",
    "xlink:href",
    "srcset",
    "poster",
    "action",
    "formaction",
    "background",
    "data",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeStaticResult {
    pub content: String,
    pub removed_tags: Vec<String>,
    pub removed_external_refs: usize,
    pub removed_handlers: usize,
}

const MAX_SAFE_STATIC_DATA_IMG_LEN: usize = 120_000;
const MAX_PRINT_HTML_DATA_IMG_LEN: usize = 8 * 1024 * 1024;

/// Sanitizes raw HTML into a self-contained static HTML copy with strict CSP meta injected.
pub fn sanitize_html_copy(raw: &str) -> SafeStaticResult {
    sanitize_html_with_options(raw, MAX_SAFE_STATIC_DATA_IMG_LEN, true)
}

/// Sanitizes offline print HTML for offscreen PDF rendering.
/// Applies the exact same active-element, event-handler, CSS, and external-reference stripping,
/// while allowing high-resolution embedded raster `data:image/*;base64,` payloads (such as
/// offscreen-rendered ECharts PNGs) up to 8 MiB each and omitting the safe-static file notice.
pub fn sanitize_print_html(raw: &str) -> SafeStaticResult {
    sanitize_html_with_options(raw, MAX_PRINT_HTML_DATA_IMG_LEN, false)
}

fn sanitize_html_with_options(
    raw: &str,
    max_data_img_len: usize,
    wrap_with_safe_copy_notice: bool,
) -> SafeStaticResult {
    let mut removed_tags = HashSet::new();
    let mut removed_external_refs = 0usize;
    let mut removed_handlers = 0usize;

    // Strip comments first so comment-hidden tags or conditional comments cannot bypass scanning.
    let mut working = strip_comments(raw);
    working = strip_dangerous_elements(&working, &mut removed_tags);
    let valid_ids = collect_ids(&working);

    working = sanitize_style_blocks(&working, &valid_ids, &mut removed_external_refs);
    working = sanitize_tag_attributes(
        &working,
        &valid_ids,
        &mut removed_external_refs,
        &mut removed_handlers,
        Some(max_data_img_len),
    );
    working = downgrade_buttons(&working);

    let mut tags: Vec<String> = removed_tags.into_iter().collect();
    tags.sort();

    let content = if wrap_with_safe_copy_notice {
        wrap_html_with_csp(&working, &tags, removed_external_refs, removed_handlers)
    } else {
        working
    };
    SafeStaticResult {
        content,
        removed_tags: tags,
        removed_external_refs,
        removed_handlers,
    }
}

/// Sanitizes raw SVG into a standalone safe static SVG copy (no scripts, no foreignObject,
/// no external links, preserves safe internal `#id` references).
pub fn sanitize_svg_copy(raw: &str) -> SafeStaticResult {
    let mut removed_tags = HashSet::new();
    let mut removed_external_refs = 0usize;
    let mut removed_handlers = 0usize;

    // Strip comments first so comment-hidden tags or SMIL elements cannot bypass scanning.
    let mut working = strip_comments(raw);
    working = strip_dangerous_elements(&working, &mut removed_tags);
    let valid_ids = collect_ids(&working);
    working = sanitize_style_blocks(&working, &valid_ids, &mut removed_external_refs);
    working = sanitize_tag_attributes(
        &working,
        &valid_ids,
        &mut removed_external_refs,
        &mut removed_handlers,
        None,
    );
    working = ensure_svg_xmlns(&working);

    let mut tags: Vec<String> = removed_tags.into_iter().collect();
    tags.sort();

    let notice = format!(
        "<!-- MuseCanvas 安全静态 SVG 副本：已移除脚本、活动内容与外部引用（移除标签: {}, 外部引用: {}, 事件处理: {}） -->\n",
        tags.len(),
        removed_external_refs,
        removed_handlers
    );
    let output = if working.trim_start().starts_with("<?xml") {
        if let Some(end_idx) = working.find("?>") {
            let split = end_idx + 2;
            format!("{}\n{}{}", &working[..split], notice, working[split..].trim_start())
        } else {
            format!("{notice}{working}")
        }
    } else {
        format!("{notice}{}", working.trim_start())
    };

    SafeStaticResult {
        content: output,
        removed_tags: tags,
        removed_external_refs,
        removed_handlers,
    }
}

fn strip_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 4..];
        if let Some(end) = after_start.find("-->") {
            rest = &after_start[end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn strip_dangerous_elements(input: &str, removed: &mut HashSet<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some((tag_name, is_closing, tag_end, self_closing)) = parse_tag_header(input, i) {
                let lower = tag_name.to_ascii_lowercase();
                if DANGEROUS_ELEMENTS.contains(&lower.as_str()) {
                    removed.insert(lower.clone());
                    if is_closing || self_closing || is_void_dangerous(&lower) {
                        i = tag_end;
                        continue;
                    }
                    // Raw-text elements (<script>, <textarea>, <noscript>) terminate at the FIRST
                    // matching closing tag — inner `<script` strings must NOT increase nesting depth.
                    if is_raw_text_dangerous(&lower) {
                        let lower_tail = input[tag_end..].to_ascii_lowercase();
                        let close_needle = format!("</{lower}");
                        let mut search_from = 0usize;
                        let mut found_end = bytes.len();
                        while let Some(rel) = lower_tail[search_from..].find(&close_needle) {
                            let cand = tag_end + search_from + rel;
                            let after = cand + close_needle.len();
                            let valid_delim = bytes
                                .get(after)
                                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/');
                            if valid_delim {
                                if let Some(gt) = input[after..].find('>') {
                                    found_end = after + gt + 1;
                                } else {
                                    found_end = bytes.len();
                                }
                                break;
                            }
                            search_from += rel + close_needle.len();
                        }
                        i = found_end;
                        continue;
                    }
                    // Non-raw-text container: skip until matching closing tag respecting nesting.
                    let mut cursor = tag_end;
                    let mut depth = 1usize;
                    while cursor < bytes.len() && depth > 0 {
                        if let Some(next_lt) = input[cursor..].find('<') {
                            let pos = cursor + next_lt;
                            if let Some((inner_tag, inner_close, inner_end, inner_self)) =
                                parse_tag_header(input, pos)
                            {
                                if inner_tag.eq_ignore_ascii_case(&lower) {
                                    if inner_close {
                                        depth -= 1;
                                    } else if !inner_self {
                                        depth += 1;
                                    }
                                    cursor = inner_end;
                                    continue;
                                }
                                cursor = inner_end;
                                continue;
                            }
                            cursor = pos + 1;
                        } else {
                            cursor = bytes.len();
                        }
                    }
                    i = cursor;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_raw_text_dangerous(tag: &str) -> bool {
    matches!(tag, "script" | "textarea" | "noscript" | "iframe")
}

fn is_void_dangerous(tag: &str) -> bool {
    matches!(tag, "base" | "input" | "link" | "meta" | "embed" | "frame")
}

/// Parses `<tag ...>` or `</tag>` starting at byte offset `start`.
/// Returns `(tag_name, is_closing, end_byte_exclusive, is_self_closing)`.
fn parse_tag_header(input: &str, start: usize) -> Option<(&str, bool, usize, bool)> {
    let bytes = input.as_bytes();
    if bytes.get(start) != Some(&b'<') {
        return None;
    }
    let mut pos = start + 1;
    let is_closing = if bytes.get(pos) == Some(&b'/') {
        pos += 1;
        true
    } else {
        false
    };
    // Skip comments, doctypes, XML declarations.
    if matches!(bytes.get(pos), Some(b'!') | Some(b'?')) {
        return None;
    }
    let name_start = pos;
    while pos < bytes.len()
        && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b':' || bytes[pos] == b'-' || bytes[pos] == b'_')
    {
        pos += 1;
    }
    if pos == name_start {
        return None;
    }
    let name = &input[name_start..pos];
    // Find closing '>' honoring quoted attribute strings.
    let mut quote: Option<u8> = None;
    while pos < bytes.len() {
        let b = bytes[pos];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => {
                let mut back = pos;
                while back > name_start && bytes[back - 1].is_ascii_whitespace() {
                    back -= 1;
                }
                let self_closing = !is_closing && back > name_start && bytes[back - 1] == b'/';
                return Some((name, is_closing, pos + 1, self_closing));
            }
            None => {}
        }
        pos += 1;
    }
    None
}

fn collect_ids(input: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    let mut pos = 0usize;
    while let Some(rel) = input[pos..].find('<') {
        let start = pos + rel;
        if let Some((_name, is_closing, end, _self_closing)) = parse_tag_header(input, start) {
            if !is_closing {
                let inner = &input[start + 1..end - 1];
                for (attr_name, attr_val) in parse_attributes(inner) {
                    if attr_name.eq_ignore_ascii_case("id") {
                        let cleaned = attr_val.trim();
                        if is_safe_id(cleaned) {
                            ids.insert(cleaned.to_owned());
                        }
                    }
                }
            }
            pos = end;
        } else {
            pos = start + 1;
        }
    }
    ids
}

fn is_safe_id(id: &str) -> bool {
    let mut chars = id.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

fn sanitize_style_blocks(
    input: &str,
    valid_ids: &HashSet<String>,
    external_refs: &mut usize,
) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = input[pos..].find('<') {
        let start = pos + rel;
        out.push_str(&input[pos..start]);
        if let Some((name, is_closing, end, self_closing)) = parse_tag_header(input, start) {
            if !is_closing && !self_closing && name.eq_ignore_ascii_case("style") {
                out.push_str(&input[start..end]);
                // Find closing </style>
                let lower_tail = input[end..].to_ascii_lowercase();
                if let Some(close_rel) = lower_tail.find("</style") {
                    let css = &input[end..end + close_rel];
                    out.push_str(&sanitize_css(css, valid_ids, external_refs));
                    pos = end + close_rel;
                    continue;
                }
                let css = &input[end..];
                out.push_str(&sanitize_css(css, valid_ids, external_refs));
                return out;
            }
            out.push_str(&input[start..end]);
            pos = end;
        } else {
            out.push('<');
            pos = start + 1;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn normalize_css_for_sanitization(css: &str) -> String {
    // 1. Strip CSS /* ... */ comments (even unterminated ones).
    let mut no_comments = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        no_comments.push_str(&rest[..start]);
        if let Some(end) = rest[start + 2..].find("*/") {
            rest = &rest[start + 2 + end + 2..];
        } else {
            rest = "";
            break;
        }
    }
    no_comments.push_str(rest);

    // 2. Decode CSS backslash hex escapes (e.g. `\69` -> `i`, `\000072 ` -> `r`) so obfuscated
    // `@\69mport`, `u\72l(...)`, or `expre\73sion(...)` cannot bypass filtering.
    let mut decoded = String::with_capacity(no_comments.len());
    let chars: Vec<char> = no_comments.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            if chars[i + 1] == '\n' || chars[i + 1] == '\r' {
                i += 2;
                continue;
            }
            if chars[i + 1].is_ascii_hexdigit() {
                let mut hex = String::new();
                let mut j = i + 1;
                while j < chars.len() && hex.len() < 6 && chars[j].is_ascii_hexdigit() {
                    hex.push(chars[j]);
                    j += 1;
                }
                // Consume optional single trailing whitespace after CSS hex escape.
                if j < chars.len() && matches!(chars[j], ' ' | '\t' | '\n' | '\r' | '\x0c') {
                    j += 1;
                }
                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(code) {
                        decoded.push(ch);
                        i = j;
                        continue;
                    }
                }
            }
            decoded.push(chars[i + 1]);
            i += 2;
            continue;
        }
        decoded.push(chars[i]);
        i += 1;
    }
    decoded
}

fn sanitize_css(css: &str, valid_ids: &HashSet<String>, external_refs: &mut usize) -> String {
    let mut out = normalize_css_for_sanitization(css);
    out = strip_css_statement(&out, "@import", external_refs);
    out = strip_css_function_call(&out, "expression", "none", external_refs);
    out = strip_css_property(&out, "-moz-binding", external_refs);
    out = strip_css_property(&out, "behavior", external_refs);

    // Filter url(...) references: allow ONLY url(#existingId)
    let mut filtered = String::with_capacity(out.len());
    let lower = out.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("url(") {
        let pos = cursor + rel;
        // Skip partial word matches like `myurl(`
        if pos > 0 {
            let prev = out.as_bytes()[pos - 1];
            if prev.is_ascii_alphanumeric() || prev == b'-' || prev == b'_' {
                filtered.push_str(&out[cursor..pos + 4]);
                cursor = pos + 4;
                continue;
            }
        }
        filtered.push_str(&out[cursor..pos]);
        if let Some(close_rel) = out[pos + 4..].find(')') {
            let inner = out[pos + 4..pos + 4 + close_rel]
                .trim()
                .trim_matches(|c| c == '"' || c == '\'');
            if let Some(id) = inner.strip_prefix('#') {
                if is_safe_id(id) && valid_ids.contains(id) {
                    filtered.push_str("url(#");
                    filtered.push_str(id);
                    filtered.push(')');
                } else {
                    *external_refs += 1;
                    filtered.push_str("none");
                }
            } else {
                *external_refs += 1;
                filtered.push_str("none");
            }
            cursor = pos + 4 + close_rel + 1;
        } else {
            *external_refs += 1;
            filtered.push_str("none");
            cursor = out.len();
        }
    }
    filtered.push_str(&out[cursor..]);
    filtered
}

fn strip_css_statement(css: &str, keyword: &str, counter: &mut usize) -> String {
    let mut out = String::with_capacity(css.len());
    let lower = css.to_ascii_lowercase();
    let kw_lower = keyword.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(&kw_lower) {
        let start = pos + rel;
        out.push_str(&css[pos..start]);
        *counter += 1;
        if let Some(semi) = css[start..].find(';') {
            pos = start + semi + 1;
        } else {
            pos = css.len();
        }
    }
    out.push_str(&css[pos..]);
    out
}

fn strip_css_property(css: &str, prop: &str, counter: &mut usize) -> String {
    let mut out = String::with_capacity(css.len());
    let lower = css.to_ascii_lowercase();
    let p_lower = prop.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(&p_lower) {
        let start = pos + rel;
        out.push_str(&css[pos..start]);
        *counter += 1;
        let end_semi = css[start..].find(';');
        let end_brace = css[start..].find('}');
        pos = match (end_semi, end_brace) {
            (Some(s), Some(b)) if s < b => start + s + 1,
            (_, Some(b)) => start + b,
            (Some(s), None) => start + s + 1,
            (None, None) => css.len(),
        };
    }
    out.push_str(&css[pos..]);
    out
}

fn strip_css_function_call(
    css: &str,
    func: &str,
    replacement: &str,
    counter: &mut usize,
) -> String {
    let mut out = String::with_capacity(css.len());
    let lower = css.to_ascii_lowercase();
    let needle = format!("{}(", func.to_ascii_lowercase());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(&needle) {
        let start = pos + rel;
        out.push_str(&css[pos..start]);
        *counter += 1;
        out.push_str(replacement);
        if let Some(close) = css[start + needle.len()..].find(')') {
            pos = start + needle.len() + close + 1;
        } else {
            pos = css.len();
        }
    }
    out.push_str(&css[pos..]);
    out
}

fn sanitize_tag_attributes(
    input: &str,
    valid_ids: &HashSet<String>,
    external_refs: &mut usize,
    removed_handlers: &mut usize,
    max_data_img_len: Option<usize>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = input[pos..].find('<') {
        let start = pos + rel;
        out.push_str(&input[pos..start]);
        if let Some((tag_name, is_closing, end, self_closing)) = parse_tag_header(input, start) {
            if is_closing {
                out.push_str(&input[start..end]);
                pos = end;
                continue;
            }
            let raw_inner = &input[start + 1..end - 1];
            let attrs_raw = raw_inner
                .strip_prefix(tag_name)
                .unwrap_or("")
                .trim_end_matches('/');
            let mut rebuilt = String::new();
            rebuilt.push('<');
            rebuilt.push_str(tag_name);

            for (name, value) in parse_attributes(attrs_raw) {
                let lower = name.to_ascii_lowercase();
                let trimmed = value.trim();
                if lower.starts_with("on") {
                    *removed_handlers += 1;
                    continue;
                }
                if contains_active_scheme(trimmed) {
                    *external_refs += 1;
                    continue;
                }
                if lower == "href" || lower == "xlink:href" {
                    if let Some(id) = trimmed.strip_prefix('#') {
                        if is_safe_id(id) && valid_ids.contains(id) {
                            rebuilt.push(' ');
                            rebuilt.push_str(&name);
                            rebuilt.push_str("=\"#");
                            rebuilt.push_str(id);
                            rebuilt.push('"');
                        } else {
                            *external_refs += 1;
                        }
                    } else if !trimmed.is_empty() {
                        *external_refs += 1;
                    }
                    continue;
                }
                if lower == "src" {
                    if let Some(max_len) = max_data_img_len {
                        if is_safe_data_image(trimmed, max_len) {
                            rebuilt.push_str(" src=\"");
                            rebuilt.push_str(&escape_attr(trimmed));
                            rebuilt.push('"');
                        } else if !trimmed.is_empty() {
                            *external_refs += 1;
                        }
                    } else if !trimmed.is_empty() {
                        *external_refs += 1;
                    }
                    continue;
                }
                if EXTERNAL_URL_ATTRS.contains(&lower.as_str()) {
                    if !trimmed.is_empty() {
                        *external_refs += 1;
                    }
                    continue;
                }
                if matches!(
                    lower.as_str(),
                    "fill" | "stroke" | "clip-path" | "mask" | "filter" | "marker-start" | "marker-mid" | "marker-end"
                ) && trimmed.to_ascii_lowercase().contains("url(")
                {
                    let cleaned = sanitize_css(trimmed, valid_ids, external_refs);
                    if cleaned != "none" {
                        rebuilt.push(' ');
                        rebuilt.push_str(&name);
                        rebuilt.push_str("=\"");
                        rebuilt.push_str(&escape_attr(&cleaned));
                        rebuilt.push('"');
                    }
                    continue;
                }
                if lower == "style" {
                    let cleaned = sanitize_css(trimmed, valid_ids, external_refs);
                    if !cleaned.trim().is_empty() {
                        rebuilt.push_str(" style=\"");
                        rebuilt.push_str(&escape_attr(&cleaned));
                        rebuilt.push('"');
                    }
                    continue;
                }
                rebuilt.push(' ');
                rebuilt.push_str(&name);
                if !value.is_empty() {
                    rebuilt.push_str("=\"");
                    rebuilt.push_str(&escape_attr(&value));
                    rebuilt.push('"');
                }
            }

            if self_closing {
                rebuilt.push_str(" />");
            } else {
                rebuilt.push('>');
            }
            out.push_str(&rebuilt);
            pos = end;
        } else {
            out.push('<');
            pos = start + 1;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn parse_attributes(raw: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = raw[name_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            attrs.push((name, String::new()));
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = match bytes.get(i) {
            Some(&q @ (b'"' | b'\'')) => {
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let val = raw[v_start..i].to_owned();
                if i < bytes.len() {
                    i += 1;
                }
                val
            }
            Some(_) => {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                raw[v_start..i].to_owned()
            }
            None => String::new(),
        };
        attrs.push((name, value));
    }
    attrs
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = input[i + 1..].find(';') {
                if semi_rel <= 12 {
                    let entity = &input[i + 1..i + 1 + semi_rel];
                    if let Some(decoded) = decode_single_entity(entity) {
                        out.push(decoded);
                        i = i + 1 + semi_rel + 1;
                        continue;
                    }
                }
            }
            // Handle numeric references missing trailing semicolon (e.g. `&#x6a`).
            if bytes.get(i + 1) == Some(&b'#') {
                let (radix, start) = if matches!(bytes.get(i + 2), Some(b'x' | b'X')) {
                    (16, i + 3)
                } else {
                    (10, i + 2)
                };
                let mut j = start;
                while j < bytes.len() && j - start < 8 {
                    let is_digit = if radix == 16 {
                        bytes[j].is_ascii_hexdigit()
                    } else {
                        bytes[j].is_ascii_digit()
                    };
                    if !is_digit {
                        break;
                    }
                    j += 1;
                }
                if j > start {
                    if let Ok(code) = u32::from_str_radix(&input[start..j], radix) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                            i = if bytes.get(j) == Some(&b';') { j + 1 } else { j };
                            continue;
                        }
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_single_entity(entity: &str) -> Option<char> {
    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        return char::from_u32(code);
    }
    if let Some(dec) = entity.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        return char::from_u32(code);
    }
    match entity.to_ascii_lowercase().as_str() {
        "colon" => Some(':'),
        "tab" => Some('\t'),
        "newline" => Some('\n'),
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

fn contains_active_scheme(value: &str) -> bool {
    let decoded = decode_html_entities(value);
    let lower: String = decoded
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    lower.contains("javascript:")
        || lower.contains("vbscript:")
        || lower.contains("data:text/html")
        || lower.contains("data:application/xhtml")
        || lower.contains("data:image/svg")
}

fn is_safe_data_image(value: &str, max_len: usize) -> bool {
    if value.len() > max_len {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    let Some(rest) = ["data:image/png;base64,", "data:image/jpeg;base64,", "data:image/gif;base64,", "data:image/webp;base64,"]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
    else {
        return false;
    };
    !rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

fn escape_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn downgrade_buttons(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = input[pos..].find('<') {
        let start = pos + rel;
        out.push_str(&input[pos..start]);
        if let Some((tag_name, is_closing, end, _self_closing)) = parse_tag_header(input, start) {
            if tag_name.eq_ignore_ascii_case("button") {
                if is_closing {
                    out.push_str("</span>");
                } else {
                    out.push_str("<span class=\"mc-static-btn\" role=\"presentation\">");
                }
                pos = end;
                continue;
            }
            out.push_str(&input[start..end]);
            pos = end;
        } else {
            out.push('<');
            pos = start + 1;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn ensure_svg_xmlns(input: &str) -> String {
    let mut pos = 0usize;
    while let Some(rel) = input[pos..].find('<') {
        let start = pos + rel;
        if let Some((tag_name, is_closing, end, self_closing)) = parse_tag_header(input, start) {
            if !is_closing && tag_name.eq_ignore_ascii_case("svg") {
                let tag = &input[start..end];
                if !tag.to_ascii_lowercase().contains("xmlns=") {
                    let insert_at = if self_closing { end - 2 } else { end - 1 };
                    return format!(
                        "{} xmlns=\"http://www.w3.org/2000/svg\"{}",
                        &input[..insert_at],
                        &input[insert_at..]
                    );
                }
                return input.to_owned();
            }
            pos = end;
        } else {
            pos = start + 1;
        }
    }
    input.to_owned()
}

fn wrap_html_with_csp(
    sanitized: &str,
    removed_tags: &[String],
    removed_external_refs: usize,
    removed_handlers: usize,
) -> String {
    let csp_meta = format!(
        "<meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{SAFE_STATIC_CSP}\">"
    );
    let notice = format!(
        "<!-- MuseCanvas 安全静态 HTML 副本：已注入严格 CSP 并移除脚本、活动内容与外部引用（移除标签: {}, 外部引用: {}, 事件处理: {}） -->\n",
        removed_tags.len(),
        removed_external_refs,
        removed_handlers
    );
    let static_btn_style = "<style>.mc-static-btn{display:inline-flex;align-items:center;padding:0.35em 0.75em;border:1px solid currentColor;border-radius:6px;opacity:0.85;cursor:default;}</style>";

    // Ensure <!doctype html> stays strictly on line 1 (never preceded by a comment) to avoid quirks mode.
    let (doctype_prefix, body_part) = {
        let trimmed = sanitized.trim_start();
        let lower_trim = trimmed.to_ascii_lowercase();
        if lower_trim.starts_with("<!doctype") {
            if let Some(gt) = trimmed.find('>') {
                (format!("{}\n", &trimmed[..=gt]), trimmed[gt + 1..].trim_start())
            } else {
                ("<!doctype html>\n".to_owned(), trimmed)
            }
        } else {
            ("<!doctype html>\n".to_owned(), trimmed)
        }
    };

    let lower = body_part.to_ascii_lowercase();
    if let Some(head_start) = lower.find("<head") {
        if let Some(rel_end) = body_part[head_start..].find('>') {
            let insert_at = head_start + rel_end + 1;
            return format!(
                "{doctype_prefix}{notice}{}\n{csp_meta}\n{static_btn_style}\n{}",
                &body_part[..insert_at],
                &body_part[insert_at..]
            );
        }
    }

    if let Some(html_start) = lower.find("<html") {
        if let Some(rel_end) = body_part[html_start..].find('>') {
            let insert_at = html_start + rel_end + 1;
            return format!(
                "{doctype_prefix}{notice}{}\n<head>\n{csp_meta}\n{static_btn_style}\n</head>\n{}",
                &body_part[..insert_at],
                &body_part[insert_at..]
            );
        }
    }

    format!(
        "{doctype_prefix}{notice}<html lang=\"zh-CN\">\n<head>\n{csp_meta}\n{static_btn_style}\n</head>\n<body>\n{body_part}\n</body>\n</html>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[&str]) -> HashSet<String> {
        values.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn svg_copy_handles_xml_declaration_variants_and_missing_svg() {
        let with_decl = sanitize_svg_copy(
            "<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>",
        );
        assert!(with_decl.content.starts_with("<?xml version=\"1.0\"?>\n<!--"));
        assert!(with_decl.content.contains("<svg xmlns="));

        let broken_decl = sanitize_svg_copy("<?xml version=\"1.0\" <svg viewBox=\"0 0 1 1\"></svg>");
        assert!(broken_decl.content.starts_with("<!-- MuseCanvas"));

        let no_svg = sanitize_svg_copy("<div>not svg</div>");
        assert!(no_svg.content.contains("<div>not svg</div>"));

        let self_closing = sanitize_svg_copy("<svg/>");
        assert!(self_closing.content.contains("<svg xmlns=\"http://www.w3.org/2000/svg\"/>") || self_closing.content.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert_eq!(ensure_svg_xmlns("plain text"), "plain text");
        assert!(ensure_svg_xmlns("<?xml version=\"1.0\"?><svg></svg>")
            .contains("xmlns=\"http://www.w3.org/2000/svg\""));
    }

    #[test]
    fn comments_dangerous_elements_and_raw_text_edge_cases() {
        assert_eq!(strip_comments("a<!-- x -->b"), "ab");
        assert_eq!(strip_comments("a<!-- unterminated"), "a");

        let mut removed = HashSet::new();
        let out = strip_dangerous_elements(
            "<script>a</scriptx>b</script><p>ok</p>",
            &mut removed,
        );
        assert_eq!(out.trim(), "<p>ok</p>");
        assert!(removed.contains("script"));

        let mut removed = HashSet::new();
        let out = strip_dangerous_elements("<script>never closed</script", &mut removed);
        assert!(out.is_empty());

        let mut removed = HashSet::new();
        let out = strip_dangerous_elements(
            "<form><form><b>x</b></form></form><p>ok</p>",
            &mut removed,
        );
        assert_eq!(out.trim(), "<p>ok</p>");

        let mut removed = HashSet::new();
        let out = strip_dangerous_elements("<form>a < b</form><p>ok</p>", &mut removed);
        assert_eq!(out.trim(), "<p>ok</p>");

        let mut removed = HashSet::new();
        let out = strip_dangerous_elements("<form>unclosed", &mut removed);
        assert!(out.is_empty());

        let mut removed = HashSet::new();
        let out = strip_dangerous_elements("<input disabled><base href=\"/\"><p>keep</p>", &mut removed);
        assert_eq!(out.trim(), "<p>keep</p>");
    }

    #[test]
    fn tag_header_and_attribute_parsers_cover_malformed_inputs() {
        assert!(parse_tag_header("abc", 0).is_none());
        assert!(parse_tag_header("<>", 0).is_none());
        assert!(parse_tag_header("< div>", 0).is_none());
        assert!(parse_tag_header("<div class=\"x\"", 0).is_none());
        let (name, closing, end, self_closing) = parse_tag_header("<div   >", 0).unwrap();
        assert_eq!((name, closing, end, self_closing), ("div", false, 8, false));
        let parsed = parse_tag_header("<img src=\"a>b\" />", 0).unwrap();
        assert_eq!(parsed.3, true);
        let parsed_close = parse_tag_header("</p>", 0).unwrap();
        assert_eq!(parsed_close.1, true);

        let attrs = parse_attributes(" a = \"one\" b='two' c=three d e= =bad f=\"unterminated");
        assert_eq!(
            attrs,
            vec![
                ("a".to_owned(), "one".to_owned()),
                ("b".to_owned(), "two".to_owned()),
                ("c".to_owned(), "three".to_owned()),
                ("d".to_owned(), String::new()),
                ("e".to_owned(), "=bad".to_owned()),
                ("f".to_owned(), "unterminated".to_owned()),
            ]
        );
        assert_eq!(
            parse_attributes("=x"),
            vec![("x".to_owned(), String::new())]
        );
        assert_eq!(
            parse_attributes("a="),
            vec![("a".to_owned(), String::new())]
        );
        assert!(parse_attributes("   ").is_empty());
        assert!(parse_attributes("a = ").iter().any(|(k, v)| k == "a" && v.is_empty()));
        assert!(parse_attributes("// =x").iter().any(|(k, _)| k == "x"));
    }

    #[test]
    fn entity_decoding_and_scheme_detection_are_complete() {
        assert_eq!(decode_single_entity("#x41"), Some('A'));
        assert_eq!(decode_single_entity("#X41"), Some('A'));
        assert_eq!(decode_single_entity("#65"), Some('A'));
        assert_eq!(decode_single_entity("colon"), Some(':'));
        assert_eq!(decode_single_entity("tab"), Some('\t'));
        assert_eq!(decode_single_entity("newline"), Some('\n'));
        assert_eq!(decode_single_entity("amp"), Some('&'));
        assert_eq!(decode_single_entity("lt"), Some('<'));
        assert_eq!(decode_single_entity("gt"), Some('>'));
        assert_eq!(decode_single_entity("quot"), Some('"'));
        assert_eq!(decode_single_entity("apos"), Some('\''));
        assert_eq!(decode_single_entity("unknown"), None);
        assert_eq!(decode_single_entity("#notnum"), None);
        assert_eq!(decode_single_entity("#xzz"), None);
        assert_eq!(decode_single_entity("#1114112"), None);

        assert_eq!(decode_html_entities("a &amp; b"), "a & b");
        assert_eq!(decode_html_entities("&unknown;"), "&unknown;");
        assert_eq!(decode_html_entities("&thisiswaytoolongentity;"), "&thisiswaytoolongentity;");
        assert_eq!(decode_html_entities("&#106;avascript:"), "javascript:");
        assert_eq!(decode_html_entities("&#x6a;avascript:"), "javascript:");
        assert_eq!(decode_html_entities("&#X6a avascript:"), "j avascript:");
        assert_eq!(decode_html_entities("&#; &#x;"), "&#; &#x;");
        assert_eq!(decode_html_entities("&#1114112;"), "&#1114112;");
        assert_eq!(decode_html_entities("&#123456789;"), "&#123456789;");
        assert_eq!(decode_html_entities("tail &"), "tail &");

        assert!(contains_active_scheme("java&#x73;cript:alert(1)"));
        assert!(contains_active_scheme("java script\t:alert(1)"));
        assert!(contains_active_scheme("vbscript:msgbox"));
        assert!(contains_active_scheme("data:text/html,<script>"));
        assert!(contains_active_scheme("data:application/xhtml+xml"));
        assert!(contains_active_scheme("data:image/svg+xml"));
        assert!(!contains_active_scheme("https://example.org/ok"));
    }

    #[test]
    fn data_image_and_id_validation_boundaries() {
        assert!(is_safe_id("valid_id-1.x:y"));
        assert!(is_safe_id("_x"));
        for bad in ["", "1start", "-dash", "has space", "中文"] {
            assert!(!is_safe_id(bad), "id {bad}");
        }

        assert!(is_safe_data_image("data:image/png;base64,AAAA", 100));
        assert!(is_safe_data_image("DATA:IMAGE/JPEG;BASE64,abcd", 100));
        assert!(is_safe_data_image("data:image/gif;base64,====", 100));
        assert!(is_safe_data_image("data:image/webp;base64,a+b/", 100));
        assert!(!is_safe_data_image("data:image/png;base64,AAAA", 5));
        assert!(!is_safe_data_image("data:image/png;base64,", 100));
        assert!(!is_safe_data_image("data:image/png;base64,***", 100));
        assert!(!is_safe_data_image("data:image/svg+xml;base64,AAAA", 100));
        assert!(!is_safe_data_image("https://example.org/a.png", 100));
    }

    #[test]
    fn style_blocks_and_css_sanitization_cover_edge_cases() {
        let mut refs = 0usize;
        let out = sanitize_style_blocks("<style>.a{color:red}", &ids(&[]), &mut refs);
        assert!(out.contains("color:red"));

        let mut refs = 0usize;
        let out = sanitize_style_blocks(
            "<style>/* unclosed comment </style><p>x</p>",
            &ids(&[]),
            &mut refs,
        );
        assert!(out.contains("<p>x</p>"));

        // CSS backslash-newline continuation, hex escape with trailing space, invalid escapes.
        let css = normalize_css_for_sanitization(
            ".a{content:\"a\\\nb\";width:\\110000;x:\\71 y;y:\\q;z:\\}",
        );
        assert!(css.contains('a') && css.contains('q'));
        assert!(css.contains('y')); // non-hex escape emits the escaped char

        let mut refs = 0usize;
        let cleaned = sanitize_css(
            ".a{background:myurl(https://evil);b:url(#ok);c:url(#missing);d:url(#1bad);e:url(unclosed}",
            &ids(&["ok"]),
            &mut refs,
        );
        assert!(cleaned.contains("myurl("));
        assert!(cleaned.contains("url(#ok)"));
        assert!(cleaned.contains("c:none"));
        assert!(cleaned.contains("d:none"));
        assert!(cleaned.contains("e:none"));
        assert!(refs >= 3);

        let mut refs = 0usize;
        let cleaned = sanitize_css(
            ".a{@import url(x); content:expression(alert(1)); -moz-binding:url(x); behavior:url(y); color:red}",
            &ids(&[]),
            &mut refs,
        );
        assert!(!cleaned.contains("@import"));
        assert!(!cleaned.contains("expression("));
        assert!(!cleaned.contains("-moz-binding"));
        assert!(!cleaned.contains("behavior"));
        assert!(refs > 0);

        // Property termination variants: ';' before '}', '}' before ';', ';' only, neither.
        let mut refs = 0usize;
        let cleaned = sanitize_css(".a{behavior:x;color:red}", &ids(&[]), &mut refs);
        assert!(cleaned.contains("color:red"));
        let mut refs = 0usize;
        let cleaned = sanitize_css(".a{behavior:x}", &ids(&[]), &mut refs);
        assert!(!cleaned.contains("behavior"));
        let mut refs = 0usize;
        let cleaned = sanitize_css(".a{behavior:x;", &ids(&[]), &mut refs);
        assert!(!cleaned.contains("behavior"));
        let mut refs = 0usize;
        let cleaned = sanitize_css(".a{behavior:x", &ids(&[]), &mut refs);
        assert!(!cleaned.contains("behavior"));

        let mut refs = 0usize;
        let cleaned = sanitize_css(".a{@import url(x)}", &ids(&[]), &mut refs);
        assert!(cleaned.contains(".a{"));
        let mut refs = 0usize;
        let cleaned = sanitize_css(".a{width:expression(alert(1}", &ids(&[]), &mut refs);
        assert!(!cleaned.contains("expression("));
    }

    #[test]
    fn tag_attribute_sanitization_covers_href_src_style_and_url_functions() {
        let mut refs = 0usize;
        let mut handlers = 0usize;
        let html = r##"<div class="ok" hidden data-empty="" style="" style="color:red" fill="url(#g1)" stroke="url(https://evil/x)" poster="https://evil/p" data="https://evil/d" srcset="a.png" action="">
<a href="">empty</a><a href="#g1">ok</a><a href="#missing">bad</a><a href="#1bad">bad2</a><a href="https://evil/x">ext</a>
<img src=""><img src="https://evil/x"><img src="data:image/png;base64,AAAA">
<p title="a&amp;b&quot;c" data-x="a<b>">text</p>
<p =malformed a=unquoted></p>
</div>"##;
        let valid = ids(&["g1"]);
        let out = sanitize_tag_attributes(html, &valid, &mut refs, &mut handlers, Some(1_000_000));
        assert!(out.contains("class=\"ok\""));
        assert!(out.contains("hidden"));
        assert!(out.contains("href=\"#g1\""));
        assert!(!out.contains("href=\"#missing\""));
        assert!(!out.contains("href=\"#1bad\""));
        assert!(out.contains("src=\"data:image/png;base64,AAAA\""));
        assert!(!out.contains("https://evil/x"));
        assert!(out.contains("stroke=\"none\"") || !out.contains("stroke="));
        assert!(refs >= 5);
        assert_eq!(handlers, 0);

        let mut refs = 0usize;
        let mut handlers = 0usize;
        let svg = r#"<svg><image src="foo"/><image src=""/><rect fill="url(#g1)"/><rect fill="url(https://evil)"/><rect onload="x()"/></svg>"#;
        let out = sanitize_tag_attributes(svg, &valid, &mut refs, &mut handlers, None);
        assert!(!out.contains("src=\"foo\""));
        assert!(!out.contains("onload"));
        assert!(out.contains("<rect fill=\"url(#g1)\""));
        assert!(refs >= 2);
        assert_eq!(handlers, 1);

        assert_eq!(escape_attr("a&b\"<>"), "a&amp;b&quot;&lt;&gt;");
    }

    #[test]
    fn button_downgrade_and_collect_ids_cover_edge_cases() {
        let out = downgrade_buttons("<button class=\"x\" onclick=\"bad()\">Go</button>");
        assert!(out.contains("<span class=\"mc-static-btn\" role=\"presentation\">"));
        assert!(!out.to_ascii_lowercase().contains("<button"));
        assert!(!out.contains("onclick"));
        assert!(downgrade_buttons("<p>plain</p>").contains("<p>plain</p>"));

        let collected = collect_ids(
            "<svg id=\"root\"><g id=\"bad id\"></g><g id=\"1bad\"></g><g id=\"good-id\"></g><rect id=\"CON\"/></svg>",
        );
        assert!(collected.contains("root"));
        assert!(collected.contains("good-id"));
        assert!(!collected.contains("bad id"));
        assert!(!collected.contains("1bad"));
        // collect_ids skips malformed '<' sequences.
        let none = collect_ids("< <div x=\"unterminated");
        assert!(none.is_empty());
    }

    #[test]
    fn html_copy_wraps_doctype_head_and_malformed_document_variants() {
        let no_doctype = sanitize_html_copy("<p>hello</p>");
        assert!(no_doctype.content.starts_with("<!doctype html>\n"));
        assert!(no_doctype.content.contains("Content-Security-Policy"));
        assert!(no_doctype.content.contains("<body>"));

        let broken_doctype = sanitize_html_copy("<!doctype html");
        assert!(broken_doctype.content.starts_with("<!doctype html>\n"));
        assert!(broken_doctype.content.contains("<!doctype html>"));

        let html_without_head = sanitize_html_copy("<!doctype html><html lang=\"en\"><body><p>x</p></body></html>");
        assert!(html_without_head.content.starts_with("<!doctype html>\n"));
        assert!(html_without_head.content.contains("<head>\n<meta charset=\"utf-8\">"));
        assert!(html_without_head.content.contains("<html lang=\"en\">"));

        let unclosed_head = sanitize_html_copy("<head");
        assert!(unclosed_head.content.contains("Content-Security-Policy"));
        let unclosed_html = sanitize_html_copy("<html");
        assert!(unclosed_html.content.contains("Content-Security-Policy"));

        let with_head = sanitize_html_copy("<!doctype html><html><head><title>t</title></head><body>x</body></html>");
        assert!(with_head.content.contains("<head>\n<meta charset=\"utf-8\">"));
        assert!(with_head.content.contains("<title>t</title>"));

        // No doctype: comment stripped before doctype line placement.
        let comment_first = sanitize_html_copy("<!-- hi --><p>x</p>");
        assert!(comment_first.content.starts_with("<!doctype html>\n"));
    }

    #[test]
    fn html_copy_strips_malformed_tags_comments_and_unclosed_blocks() {
        let dirty = r#"<div><!-- broken --><p>ok</p><!-- unclosed comment"#;
        let out = sanitize_html_copy(dirty);
        assert!(out.content.contains("<p>ok</p>"));
        assert!(!out.content.contains("unclosed"));

        let malformed = sanitize_html_copy("<p x=\"1\">ok</p>< div>text</div><br><div =bad a = \"v\" hidden>x</div>");
        assert!(malformed.content.contains("ok"));
        assert!(malformed.content.contains("text"));

        let raw = sanitize_html_copy("<script>closed</script><textarea>t</textarea><noscript>n</noscript><iframe>f</iframe><p>after</p>");
        assert!(!raw.content.to_ascii_lowercase().contains("<script"));
        assert!(!raw.content.to_ascii_lowercase().contains("<textarea"));
        assert!(!raw.content.to_ascii_lowercase().contains("<noscript"));
        assert!(!raw.content.to_ascii_lowercase().contains("<iframe"));
        assert!(raw.content.contains("after"));
        assert!(raw.content.contains("after"));
    }

    #[test]
    fn html_print_mode_allows_large_data_images_and_rejects_unsafe_variants() {
        let big = "A".repeat(200_000);
        let html = format!(
            "<!doctype html><!doctype html><html><body><img src=\"data:image/png;base64,{big}\"><img src=\"data:image/svg+xml;base64,AAAA\"><img src=\"data:image/png;base64,***\"></body></html>"
        );
        let out = sanitize_print_html(&html);
        assert!(out.content.contains(&big));
        assert!(!out.content.contains("data:image/svg+xml"));
        assert!(!out.content.contains("***"));
    }
}
