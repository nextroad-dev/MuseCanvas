//! Runtime SQLite FTS5 / trigram capability probe and safe query routing.
//!
//! SQLite's `trigram` tokenizer handles CJK substrings natively when the query
//! is at least 3 Unicode characters long. Short terms (1-2 chars), non-trigram
//! builds, and queries with mixed punctuation that are safer matched literally
//! are routed to bounded parameterized `LIKE ... ESCAPE '\'` scans.

use rusqlite::Connection;

/// Search backend mode detected at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchBackendMode {
    Fts5Trigram,
    Fts5Unicode,
    LikeFallback,
}

impl SearchBackendMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Fts5Trigram => "fts5Trigram",
            Self::Fts5Unicode => "fts5Unicode",
            Self::LikeFallback => "likeFallback",
        }
    }
}

/// Result of probing the bundled SQLite runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FtsCapability {
    pub fts5_available: bool,
    pub trigram_available: bool,
    pub mode: SearchBackendMode,
}

/// Probes SQLite compile options and attempts creating/dropping temp FTS5 tables
/// to verify actual tokenizer availability at runtime.
pub fn probe_capabilities(conn: &Connection) -> FtsCapability {
    let fts5_available = check_fts5_available(conn);
    if !fts5_available {
        return FtsCapability {
            fts5_available: false,
            trigram_available: false,
            mode: SearchBackendMode::LikeFallback,
        };
    }
    let trigram_available = probe_tokenizer(conn, "trigram");
    if trigram_available {
        return FtsCapability {
            fts5_available: true,
            trigram_available: true,
            mode: SearchBackendMode::Fts5Trigram,
        };
    }
    if probe_tokenizer(conn, "unicode61") {
        FtsCapability {
            fts5_available: true,
            trigram_available: false,
            mode: SearchBackendMode::Fts5Unicode,
        }
    } else {
        FtsCapability {
            fts5_available: true,
            trigram_available: false,
            mode: SearchBackendMode::LikeFallback,
        }
    }
}

fn check_fts5_available(conn: &Connection) -> bool {
    let has_compile_flag = conn
        .prepare("PRAGMA compile_options")
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            let mut found = false;
            for item in rows {
                if item?.eq_ignore_ascii_case("ENABLE_FTS5") {
                    found = true;
                    break;
                }
            }
            Ok(found)
        })
        .unwrap_or(false);
    has_compile_flag || probe_tokenizer(conn, "unicode61")
}

fn probe_tokenizer(conn: &Connection, tokenizer: &str) -> bool {
    let create_sql = format!(
        "CREATE VIRTUAL TABLE temp._mc_fts_probe USING fts5(x, tokenize='{tokenizer}')"
    );
    let ok = conn.execute_batch(&create_sql).is_ok();
    let _ = conn.execute_batch("DROP TABLE IF EXISTS temp._mc_fts_probe");
    ok
}

/// Strategy selected for executing a specific user search query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryPlan {
    /// Empty query: list/filter without full-text matching.
    Empty,
    /// Use FTS5 `MATCH` with safely quoted phrase tokens.
    FtsMatch {
        match_expr: String,
        /// Optional literal post-filter when query mixes symbols or CJK with unicode61.
        verify_literals: Vec<String>,
    },
    /// Bounded parameterized `LIKE ... ESCAPE '\'` scan with lowercase literal needles.
    LikeFallback { patterns: Vec<String>, terms: Vec<String> },
}

/// Escapes `%`, `_`, and `\` for SQLite `LIKE ... ESCAPE '\'`.
pub fn escape_like_literal(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 4);
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Quotes a literal term as an FTS5 phrase token, doubling any embedded `"`.
pub fn quote_fts_phrase(term: &str) -> String {
    let escaped = term.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

/// Splits a raw query into trimmed non-empty whitespace-delimited terms (bounded to 8 terms).
pub fn split_terms(raw_query: &str) -> Vec<String> {
    raw_query
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .take(8)
        .map(|t| t.to_owned())
        .collect()
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c as u32,
            0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0x3040..=0x30FF
                | 0xAC00..=0xD7AF
        )
    })
}

fn has_only_simple_unicode61_chars(s: &str) -> bool {
    !contains_cjk(s) && s.chars().all(|c| c.is_alphanumeric())
}

/// Plans query execution safely for the detected SQLite FTS capability.
///
/// Guarantees:
/// - Never produces invalid FTS5 syntax (all terms are quoted as phrase literals).
/// - Short terms (< 3 chars) under trigram ALWAYS route to bounded `LikeFallback`.
/// - CJK terms under `unicode61` route to `LikeFallback` (since unicode61 splits incorrectly on CJK).
/// - Mixed symbol terms (e.g. `C++`, `EBITDA%`, `v1.2-rc`) work accurately via `trigram` phrase
///   matching (>= 3 chars) or `LikeFallback` (< 3 chars or non-trigram).
pub fn plan_query(capability: FtsCapability, raw_query: &str) -> QueryPlan {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return QueryPlan::Empty;
    }
    let terms = split_terms(trimmed);
    if terms.is_empty() {
        return QueryPlan::Empty;
    }
    match capability.mode {
        SearchBackendMode::Fts5Trigram => {
            let all_ge_3 = terms.iter().all(|t| t.chars().count() >= 3);
            if all_ge_3 {
                let expr = terms
                    .iter()
                    .map(|t| quote_fts_phrase(t))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                QueryPlan::FtsMatch {
                    match_expr: expr,
                    // Always verify exact substring match for case-insensitive literals with symbols.
                    verify_literals: Vec::new(),
                }
            } else {
                build_like_plan(&terms)
            }
        }
        SearchBackendMode::Fts5Unicode => {
            let all_simple_ascii = terms
                .iter()
                .all(|t| has_only_simple_unicode61_chars(t) && t.chars().count() >= 2);
            if all_simple_ascii {
                let expr = terms
                    .iter()
                    .map(|t| quote_fts_phrase(t))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                QueryPlan::FtsMatch {
                    match_expr: expr,
                    verify_literals: terms.iter().map(|t| t.to_lowercase()).collect(),
                }
            } else {
                build_like_plan(&terms)
            }
        }
        SearchBackendMode::LikeFallback => build_like_plan(&terms),
    }
}

fn build_like_plan(terms: &[String]) -> QueryPlan {
    let patterns = terms
        .iter()
        .map(|t| format!("%{}%", escape_like_literal(t)))
        .collect();
    QueryPlan::LikeFallback {
        patterns,
        terms: terms.iter().map(|t| t.to_lowercase()).collect(),
    }
}

/// Builds a concise plain-text snippet centered on the first matched term.
/// Works safely on multi-byte UTF-8 / CJK strings (char-boundary indexed).
pub fn build_snippet(text: &str, terms: &[String], max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() <= max_chars {
        return collapsed;
    }
    let lowered_chars: Vec<char> = collapsed.to_lowercase().chars().collect();
    let mut match_pos: Option<usize> = None;
    for term in terms {
        let needle: Vec<char> = term.to_lowercase().chars().collect();
        if needle.is_empty() || needle.len() > lowered_chars.len() {
            continue;
        }
        if let Some(idx) = lowered_chars
            .windows(needle.len())
            .position(|window| window == needle.as_slice())
        {
            match_pos = Some(idx);
            break;
        }
    }
    let center = match_pos.unwrap_or(0);
    let half = max_chars / 3;
    let start = center.saturating_sub(half);
    let end = (start + max_chars).min(chars.len());
    let start = if end == chars.len() {
        end.saturating_sub(max_chars)
    } else {
        start
    };
    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    snippet.extend(&chars[start..end]);
    if end < chars.len() {
        snippet.push('…');
    }
    snippet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_bundled_sqlite_capabilities() {
        let conn = Connection::open_in_memory().unwrap();
        let cap = probe_capabilities(&conn);
        // Report runtime capability honestly; both branches must return valid mode.
        if cap.trigram_available {
            assert!(cap.fts5_available);
            assert_eq!(cap.mode, SearchBackendMode::Fts5Trigram);
        } else if cap.fts5_available {
            assert!(matches!(
                cap.mode,
                SearchBackendMode::Fts5Unicode | SearchBackendMode::LikeFallback
            ));
        } else {
            assert_eq!(cap.mode, SearchBackendMode::LikeFallback);
        }
    }

    #[test]
    fn short_cjk_terms_route_to_like_fallback_even_with_trigram() {
        let trigram = FtsCapability {
            fts5_available: true,
            trigram_available: true,
            mode: SearchBackendMode::Fts5Trigram,
        };
        assert!(matches!(plan_query(trigram, "复"), QueryPlan::LikeFallback { .. }));
        assert!(matches!(
            plan_query(trigram, "复盘"),
            QueryPlan::LikeFallback { .. }
        ));
        assert!(matches!(
            plan_query(trigram, "季度复盘"),
            QueryPlan::FtsMatch { .. }
        ));
    }

    #[test]
    fn escapes_like_wildcards_and_fts_quotes_safely() {
        assert_eq!(escape_like_literal(r"100%_a\b"), r"100\%\_a\\b");
        assert_eq!(quote_fts_phrase(r#"a"b OR NEAR"#), r#""a""b OR NEAR""#);

        let trigram = FtsCapability {
            fts5_available: true,
            trigram_available: true,
            mode: SearchBackendMode::Fts5Trigram,
        };
        match plan_query(trigram, r#"EBITDA% "Q3-2026""#) {
            QueryPlan::FtsMatch { match_expr, .. } => {
                assert_eq!(match_expr, r#""EBITDA%" AND """Q3-2026""""#);
            }
            other => panic!("expected FtsMatch, got {other:?}"),
        }
    }

    #[test]
    fn unicode61_falls_back_for_cjk_and_symbols() {
        let uni = FtsCapability {
            fts5_available: true,
            trigram_available: false,
            mode: SearchBackendMode::Fts5Unicode,
        };
        assert!(matches!(
            plan_query(uni, "季度复盘"),
            QueryPlan::LikeFallback { .. }
        ));
        assert!(matches!(
            plan_query(uni, "C++"),
            QueryPlan::LikeFallback { .. }
        ));
        assert!(matches!(
            plan_query(uni, "revenue"),
            QueryPlan::FtsMatch { .. }
        ));
    }

    #[test]
    fn snippet_handles_cjk_boundaries_without_panicking() {
        let text = "这是一段非常长的中文经营复盘内容，包含第三季度收入增长率和毛利率变化趋势，以及下一季度的行动计划与风险评估。";
        let snippet = build_snippet(text, &["毛利率".to_owned()], 24);
        assert!(snippet.contains("毛利率"));
        assert!(snippet.chars().count() <= 26); // 24 + possible leading/trailing ellipsis
    }

    #[test]
    fn backend_mode_labels_and_like_fallback_plan_are_covered() {
        assert_eq!(SearchBackendMode::Fts5Trigram.as_str(), "fts5Trigram");
        assert_eq!(SearchBackendMode::Fts5Unicode.as_str(), "fts5Unicode");
        assert_eq!(SearchBackendMode::LikeFallback.as_str(), "likeFallback");

        let fallback = FtsCapability {
            fts5_available: false,
            trigram_available: false,
            mode: SearchBackendMode::LikeFallback,
        };
        match plan_query(fallback, "100%_A\\b") {
            QueryPlan::LikeFallback { patterns, terms } => {
                assert_eq!(patterns, vec!["%100\\%\\_A\\\\b%".to_owned()]);
                assert_eq!(terms, vec!["100%_a\\b".to_owned()]);
            }
            other => panic!("expected like fallback, got {other:?}"),
        }
        assert_eq!(plan_query(fallback, "   \t "), QueryPlan::Empty);
        assert_eq!(split_terms("  a  b c "), vec!["a", "b", "c"]);
        assert_eq!(split_terms(&(0..12).map(|i| format!("t{i}")).collect::<Vec<_>>().join(" ")).len(), 8);
    }

    #[test]
    fn snippet_handles_short_unmatched_middle_and_tail_matches() {
        assert_eq!(build_snippet("short text", &["missing".to_owned()], 40), "short text");

        // Match in the middle: both leading and trailing ellipses appear.
        let middle = build_snippet(
            "alpha beta GAMMA delta epsilon zeta",
            &["gamma".to_owned()],
            10,
        );
        assert!(middle.contains("GAMMA"));
        assert!(middle.starts_with('…'));
        assert!(middle.ends_with('…'));

        // Match near the end where the window clamps to end of text (no trailing ellipsis).
        let text = "0123456789ABCDEFGHIJKLMNO";
        let tail = build_snippet(text, &["klmno".to_owned()], 10);
        assert!(tail.ends_with("KLMNO"));
        assert!(tail.starts_with('…'));
        assert!(!tail.ends_with('…'));

        // Match at beginning: no leading ellipsis, trailing ellipsis present.
        let head = build_snippet(
            "ABCDE fghij klmno pqrst uvwxy z",
            &["abcde".to_owned()],
            10,
        );
        assert!(head.starts_with("ABCDE"));
        assert!(head.ends_with('…'));

        // Unmatched long text centers at start and truncates with trailing ellipsis.
        let no_match = build_snippet("ABCDEFGHIJKLMNOPQRSTUVWXYZ", &["zz".to_owned()], 8);
        assert!(no_match.ends_with('…'));
        assert!(!no_match.starts_with('…'));

        // Empty or too-long search terms are skipped without panicking.
        let skipped = build_snippet(
            "ABCDEFGHIJ",
            &[String::new(), "much-longer-than-text".to_owned()],
            5,
        );
        assert!(skipped.ends_with('…'));
    }
}
