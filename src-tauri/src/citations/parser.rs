//! Explicit citation marker parser shared by chat replies, artifacts, and exports.
//!
//! Only explicit markers (`[A1]`, `[B2]`, `[F1]`, `[A1, B2]`, `[^B1]`) outside code
//! spans/fences are recognized. Plain numbers like `[1]` or unbracketed text are NEVER
//! auto-linked. Unknown IDs resolve to "来源待核实" with zero fabricated link.

use super::ids::is_valid_local_label;
use std::collections::HashSet;

pub const UNVERIFIED_LABEL_TEXT: &str = "来源待核实";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMarker {
    pub label: String,
    /// Byte start offset in the source UTF-8 text.
    pub byte_start: usize,
    /// Byte end offset (exclusive) in the source UTF-8 text.
    pub byte_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCitation {
    pub label: String,
    pub byte_start: usize,
    pub byte_end: usize,
    /// True iff `label` exists in the authoritative binding map.
    pub bound: bool,
    pub fallback_text: Option<&'static str>,
}

/// Extracts explicit citation markers outside fenced code blocks (` ``` `) and inline code (`` ` ``).
pub fn parse_citation_markers(text: &str) -> Vec<ParsedMarker> {
    let bytes = text.as_bytes();
    let mut markers = Vec::new();
    let mut i = 0usize;
    let mut in_fence = false;
    let mut at_line_start = true;
    let mut inline_ticks: usize = 0;

    while i < bytes.len() {
        // Toggle triple-backtick code fence at start of line.
        if inline_ticks == 0 && at_line_start && bytes[i..].starts_with(b"```") {
            in_fence = !in_fence;
            i += 3;
            at_line_start = false;
            continue;
        }
        if bytes[i] == b'\n' {
            at_line_start = true;
            i += 1;
            continue;
        }
        if in_fence {
            at_line_start = at_line_start && bytes[i].is_ascii_whitespace();
            i += 1;
            continue;
        }
        if bytes[i] == b'`' {
            let mut count = 0usize;
            while i + count < bytes.len() && bytes[i + count] == b'`' {
                count += 1;
            }
            if inline_ticks == 0 {
                inline_ticks = count;
            } else if inline_ticks == count {
                inline_ticks = 0;
            }
            i += count;
            at_line_start = false;
            continue;
        }
        if inline_ticks == 0 && bytes[i] == b'[' {
            if let Some((close_rel, parsed_labels)) = try_parse_bracket_group(&text[i..]) {
                // Skip markdown links like `[A1](https://...)` so explicit link syntax isn't confused.
                let after = i + close_rel + 1;
                if bytes.get(after) != Some(&b'(') {
                    for label in parsed_labels {
                        markers.push(ParsedMarker {
                            label,
                            byte_start: i,
                            byte_end: after,
                        });
                    }
                    i = after;
                    at_line_start = false;
                    continue;
                }
            }
        }
        at_line_start = at_line_start && bytes[i].is_ascii_whitespace();
        i += 1;
    }

    markers
}

fn try_parse_bracket_group(slice: &str) -> Option<(usize, Vec<String>)> {
    let close = slice.find(']')?;
    if close <= 1 || close > 64 {
        return None;
    }
    let inner = slice[1..close].trim();
    if inner.is_empty() {
        return None;
    }
    // Support footnote prefix `[^B1]`.
    let inner = inner.strip_prefix('^').unwrap_or(inner).trim();
    let mut labels = Vec::new();
    for part in inner.split(',') {
        let token = part.trim();
        let token = token.strip_prefix('^').unwrap_or(token).trim();
        if !is_valid_local_label(token) {
            return None;
        }
        labels.push(token.to_owned());
    }
    if labels.is_empty() {
        None
    } else {
        Some((close, labels))
    }
}

/// Matches parsed markers against the set of bound labels for a message or artifact version.
/// Any marker not present in `bound_labels` becomes `bound: false` with `"来源待核实"`.
pub fn resolve_markers(text: &str, bound_labels: &HashSet<String>) -> Vec<ResolvedCitation> {
    parse_citation_markers(text)
        .into_iter()
        .map(|m| {
            let bound = bound_labels.contains(&m.label);
            ResolvedCitation {
                label: m.label,
                byte_start: m.byte_start,
                byte_end: m.byte_end,
                bound,
                fallback_text: if bound {
                    None
                } else {
                    Some(UNVERIFIED_LABEL_TEXT)
                },
            }
        })
        .collect()
}

/// Returns unique referenced labels in order of first appearance.
pub fn unique_referenced_labels(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for m in parse_citation_markers(text) {
        if seen.insert(m.label.clone()) {
            out.push(m.label);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_explicit_markers_and_ignores_plain_numbers_and_code() {
        let sample = "营收增长 18% [B1]，结合内部数据 [F1, A1]。普通编号 [1]、第 2 条、裸文本 B2 与 `行内代码 [B9]` 都不能自动变链接。\n```md\n代码块内 [A9]\n```\n末尾脚注 [^B2] 与未知 [B99]。";
        let markers = parse_citation_markers(sample);
        let labels: Vec<&str> = markers.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, vec!["B1", "F1", "A1", "B2", "B99"]);

        let bound: HashSet<String> = ["A1", "B1", "B2", "F1"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let resolved = resolve_markers(sample, &bound);
        assert!(resolved[0].bound);
        assert!(!resolved[4].bound);
        assert_eq!(resolved[4].fallback_text, Some(UNVERIFIED_LABEL_TEXT));
    }

    #[test]
    fn ignores_markdown_inline_links_and_handles_multibyte_offsets() {
        let sample = "中文说明[A1](https://example.org) 与有效引用 [B1]。";
        let markers = parse_citation_markers(sample);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].label, "B1");
        assert_eq!(&sample[markers[0].byte_start..markers[0].byte_end], "[B1]");
    }
}
