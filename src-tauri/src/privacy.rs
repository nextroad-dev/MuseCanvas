//! Sanitization at diagnostic creation and persistence boundaries.
use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};
use serde_json::Value;

fn secrets() -> &'static Mutex<BTreeSet<String>> {
    static SECRETS: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    SECRETS.get_or_init(Mutex::default)
}

/// Register credentials while they are already in process memory. Never log this input.
pub fn remember_secret(secret: &str) {
    if secret.len() >= 8 {
        secrets().lock().unwrap_or_else(|p| p.into_inner()).insert(secret.to_owned());
    }
}

pub fn sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace(['-', '_'], "");
    key.contains("authorization") || key.contains("cookie") || key.ends_with("key")
        || key.ends_with("token") || key.ends_with("secret") || key.ends_with("password")
        || key == "credential" || key == "credentials"
}

pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| {
            (k.clone(), if sensitive_key(k) { Value::String("[已脱敏]".into()) } else { redact_value(v) })
        }).collect()),
        Value::Array(values) => Value::Array(values.iter().map(redact_value).collect()),
        Value::String(text) => Value::String(redact_diagnostic(text)),
        other => other.clone(),
    }
}

fn redact_fields(input: &str) -> String {
    let mut output = String::new();
    let mut cursor = 0;
    let chars = input.char_indices().collect::<Vec<_>>();
    let mut i = 0;
    while i < chars.len() {
        let (start, ch) = chars[i];
        if !(ch.is_ascii_alphabetic() || ch == '_') { i += 1; continue; }
        let mut key_end = i + 1;
        while key_end < chars.len() && (chars[key_end].1.is_ascii_alphanumeric() || matches!(chars[key_end].1, '_' | '-')) { key_end += 1; }
        let end = chars.get(key_end).map_or(input.len(), |item| item.0);
        let key = &input[start..end];
        let mut value_start = end;
        if input.as_bytes().get(value_start).is_some_and(|b| matches!(b, b'"' | b'\'')) { value_start += 1; }
        while input.as_bytes().get(value_start).is_some_and(u8::is_ascii_whitespace) { value_start += 1; }
        if !sensitive_key(key) || !input.as_bytes().get(value_start).is_some_and(|b| matches!(b, b':' | b'=')) { i = key_end; continue; }
        let delimiter = input.as_bytes()[value_start];
        value_start += 1;
        while input.as_bytes().get(value_start).is_some_and(u8::is_ascii_whitespace) { value_start += 1; }
        // Only known validation diagnostics may use the generic word `key`
        // without introducing a credential value. Dots in arbitrary upstream
        // prose (or a key=value assignment) do not make that exception safe.
        let path_prefix = &input[..start];
        let validation_message = &input[value_start..];
        let diagnostic_key_path = key.eq_ignore_ascii_case("key")
            && delimiter == b':'
            && (path_prefix.starts_with("$.") || path_prefix.starts_with("components."))
            && !path_prefix.contains([':', '=', '\n', '\r', '{', '}', '"', '\''])
            && (validation_message == "forbidden column key"
                || validation_message.starts_with("duplicate column key \"")
                || validation_message == "alias keys may contain only ASCII letters"
                || validation_message == "alias keys may contain only ASCII letters, digits, \"_\" or \"-\" (max 64)");
        if diagnostic_key_path { i = key_end; continue; }
        let quote = input.as_bytes().get(value_start).copied().filter(|b| matches!(b, b'"' | b'\''));
        if quote.is_some() { value_start += 1; }
        let value_end = if let Some(quote) = quote {
            let mut escaped = false;
            input[value_start..].char_indices().find_map(|(offset, ch)| {
                if escaped { escaped = false; return None; }
                if ch == '\\' { escaped = true; return None; }
                (ch as u32 == quote as u32).then_some(value_start + offset)
            }).unwrap_or(input.len())
        } else if key.to_ascii_lowercase().contains("cookie") || key.eq_ignore_ascii_case("authorization") {
            input[value_start..].find(['\n', '\r']).map_or(input.len(), |n| value_start + n)
        } else {
            input[value_start..].find(|c: char| c.is_whitespace() || matches!(c, ',' | '}' | ']' | ';')).map_or(input.len(), |n| value_start + n)
        };
        if value_start < value_end {
            output.push_str(&input[cursor..value_start]); output.push_str("[已脱敏]"); cursor = value_end;
            while i < chars.len() && chars[i].0 < value_end { i += 1; }
        } else { i = key_end; }
    }
    output.push_str(&input[cursor..]); output
}

/// Redact before truncating: a truncated credential can no longer be matched exactly.
pub fn redact_diagnostic(input: &str) -> String {
    let mut text = redact_fields(input);
    if let Some(begin) = text.find("-----BEGIN ") {
        if text[begin..].contains("PRIVATE KEY-----") && !text[begin..].contains("-----END ") { text.truncate(begin); text.push_str("[已脱敏私钥]"); }
    }
    let guard = secrets().lock().unwrap_or_else(|p| p.into_inner());
    let mut registered = guard.iter().collect::<Vec<_>>();
    registered.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in registered { text = text.replace(secret, "[已脱敏]"); }
    drop(guard);
    if let Ok(value) = serde_json::from_str::<Value>(&text) {
        if value.is_object() || value.is_array() { return redact_value(&value).to_string(); }
    }
    let mut sanitized = String::new();
    for segment in text.split_inclusive(char::is_whitespace) {
        if let Some(index) = segment.find("https://").or_else(|| segment.find("http://")) {
            let prefix = &segment[..index];
            let candidate = segment[index..].trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ')' | ']' | '}' | '"' | '\''));
            if let Ok(mut url) = url::Url::parse(candidate) {
                let suffix = &segment[index + candidate.len()..];
                let _ = url.set_username(""); let _ = url.set_password(None);
                if url.query().is_some() { url.set_query(Some("redacted")); }
                url.set_fragment(None);
                sanitized.push_str(prefix); sanitized.push_str(url.as_str()); sanitized.push_str(suffix);
                continue;
            }
        }
        sanitized.push_str(segment);
    }
    redact_text_with_mode(&sanitized, false).0
}

pub fn serialize_diagnostic<S: serde::Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&redact_diagnostic(text))
}

pub fn redact_text(input: &str) -> (String, u32) {
    redact_text_with_mode(input, true)
}

fn redact_text_with_mode(input: &str, token_scheme: bool) -> (String, u32) {
    let mut text = input.to_owned();
    let mut count = 0u32;

    // 1. PEM private key blocks (multi-line)
    while let Some(begin_idx) = text.find("-----BEGIN ") {
        if let Some(hdr_end_rel) = text[begin_idx..].find("PRIVATE KEY-----") {
            let search_from = begin_idx + hdr_end_rel + "PRIVATE KEY-----".len();
            if let Some(end_rel) = text[search_from..].find("-----END ") {
                let end_start = search_from + end_rel;
                if let Some(tail_rel) = text[end_start..].find("-----") {
                    // Find closing "-----" after "-----END ... PRIVATE KEY"
                    let after_end = end_start + "-----END ".len();
                    if let Some(close_rel) = text[after_end..].find("-----") {
                        let block_end = after_end + close_rel + "-----".len();
                        let _ = tail_rel;
                        text.replace_range(begin_idx..block_end, "[已脱敏私钥]");
                        count += 1;
                        continue;
                    }
                }
            }
        }
        break;
    }

    // 2. Bearer / Authorization header tokens across whitespace and JSON quotes
    let mut out = String::with_capacity(text.len());
    let mut tokens: Vec<(&str, &str)> = Vec::new();
    for seg in text.split_inclusive(char::is_whitespace) {
        let trimmed = seg.trim_end_matches(char::is_whitespace);
        let ws = &seg[trimmed.len()..];
        tokens.push((trimmed, ws));
    }
    fn trim_wrappers<'a>(s: &'a str) -> (&'a str, &'a str, &'a str) {
        let lead_end = s
            .find(|c: char| !matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}'))
            .unwrap_or(s.len());
        let rest = &s[lead_end..];
        let trail_start = rest
            .rfind(|c: char| !matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}'))
            .map(|idx| idx + rest[idx..].chars().next().map_or(0, char::len_utf8))
            .unwrap_or(0);
        (&s[..lead_end], &rest[..trail_start], &rest[trail_start..])
    }
    let mut i = 0usize;
    while i < tokens.len() {
        let (tok, ws) = tokens[i];
        let (lead, core, trail) = trim_wrappers(tok);
        let lower = core.to_ascii_lowercase();
        if (lower == "bearer" || lower == "basic" || (token_scheme && lower == "token"))
            && i + 1 < tokens.len()
            && !tokens[i + 1].0.is_empty()
        {
            let (n_lead, n_core, n_trail) = trim_wrappers(tokens[i + 1].0);
            if !n_core.is_empty() {
                out.push_str(tok);
                out.push_str(ws);
                out.push_str(n_lead);
                out.push_str("[已脱敏]");
                out.push_str(n_trail);
                out.push_str(tokens[i + 1].1);
                count += 1;
                i += 2;
                continue;
            }
        }
        let is_auth_header = lower == "authorization:"
            || (core.ends_with(':')
                && core[..core.len() - 1]
                    .trim_matches(|c: char| matches!(c, '"' | '\''))
                    .eq_ignore_ascii_case("authorization"));
        if is_auth_header && i + 1 < tokens.len() {
            let (n1_lead, n1_core, n1_trail) = trim_wrappers(tokens[i + 1].0);
            let next_lower = n1_core.to_ascii_lowercase();
            if (next_lower == "bearer" || next_lower == "basic" || next_lower == "token")
                && i + 2 < tokens.len()
                && !tokens[i + 2].0.is_empty()
            {
                let (n2_lead, _, n2_trail) = trim_wrappers(tokens[i + 2].0);
                out.push_str(tok);
                out.push_str(ws);
                out.push_str(n1_lead);
                out.push_str(n1_core);
                out.push_str(n1_trail);
                out.push_str(tokens[i + 1].1);
                out.push_str(n2_lead);
                out.push_str("[已脱敏]");
                out.push_str(n2_trail);
                out.push_str(tokens[i + 2].1);
                count += 1;
                i += 3;
                continue;
            }
            out.push_str(tok);
            out.push_str(ws);
            out.push_str(n1_lead);
            out.push_str("[已脱敏]");
            out.push_str(n1_trail);
            out.push_str(tokens[i + 1].1);
            count += 1;
            i += 2;
            continue;
        }

        // Check key=value / key:value secret patterns or standalone secrets/JWTs/emails
        let stripped_punct = core;
        let stripped_lower = lower;
        let is_jwt = stripped_punct.starts_with("eyJ")
            && stripped_punct.matches('.').count() >= 2
            && stripped_punct.len() >= 16;
        let has_inline_secret = stripped_lower.starts_with("sk-")
            || stripped_lower.starts_with("ghp_")
            || stripped_lower.starts_with("gho_")
            || stripped_lower.starts_with("xoxb-")
            || stripped_lower.starts_with("xoxp-")
            || stripped_lower.starts_with("aiza")
            || is_jwt
            || (stripped_punct.contains('@')
                && stripped_punct.contains('.')
                && stripped_punct.len() >= 5
                && !stripped_punct.starts_with('@'));

        if has_inline_secret {
            out.push_str(lead);
            out.push_str("[已脱敏]");
            out.push_str(trail);
            out.push_str(ws);
            count += 1;
        } else if let Some((k, v)) = tok.split_once('=').or_else(|| tok.split_once(':')) {
            let kl = k
                .trim_matches(|c: char| matches!(c, '"' | '\'' | '{' | '[' | '('))
                .to_ascii_lowercase();
            let (v_lead, v_core, v_trail) = trim_wrappers(v);
            let vl = v_core.to_ascii_lowercase();
            let sensitive_key = kl.ends_with("key")
                || kl.ends_with("token")
                || kl.ends_with("secret")
                || kl.ends_with("password")
                || kl == "authorization";
            let sensitive_val = vl.starts_with("sk-")
                || vl.starts_with("ghp_")
                || vl.starts_with("xoxb-")
                || vl.starts_with("bearer")
                || (v_core.starts_with("eyJ") && v_core.matches('.').count() >= 2);
            if (sensitive_key && !v_core.is_empty()) || sensitive_val {
                let sep = if tok.contains('=') { '=' } else { ':' };
                out.push_str(k);
                out.push(sep);
                out.push_str(v_lead);
                out.push_str("[已脱敏]");
                out.push_str(v_trail);
                out.push_str(ws);
                count += 1;
            } else {
                out.push_str(tok);
                out.push_str(ws);
            }
        } else {
            out.push_str(tok);
            out.push_str(ws);
        }
        i += 1;
    }
    (out, count)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{AppError, ErrorKind, MessageRole, MessageStatus};

    #[test]
    fn diagnostic_boundaries_redact_structured_tokens_and_registered_credentials() {
        for raw in ["api_key = secret-unregistered-42", r#"upstream error: {"api_key": "secret-unregistered-42", "message":"invalid"}"#, "Cookie: session=secret-unregistered-42"] {
            assert!(!redact_diagnostic(raw).contains("secret-unregistered-42"));
        }
        assert!(redact_diagnostic("https://example.invalid/?token=secret failed").ends_with(" failed"));
        assert_eq!(redact_diagnostic("invalid OAuth token JSON"), "invalid OAuth token JSON");
        for diagnostic in [
            "$.root.children[0].columns[0].key: forbidden column key",
            "$.components.bad key: alias keys may contain only ASCII letters",
            "components.bad key: alias keys may contain only ASCII letters",
        ] {
            assert_eq!(redact_diagnostic(diagnostic), diagnostic);
        }
        for raw in [r#"{"key": "unknown-credential-value"}"#, "key=unknown-credential-value", "$.request.api_key: unknown-credential-value"] {
            assert!(!redact_diagnostic(raw).contains("unknown-credential-value"));
        }
        for raw in [
            "upstream.example key=unknown-secret-123",
            "upstream.example key: unknown-secret-123",
            "upstream.example key = unknown-secret-123",
            "$.request.key: unknown-secret-123",
            "components.bad key=unknown-secret-123",
        ] {
            assert!(!redact_diagnostic(raw).contains("unknown-secret-123"), "{raw}");
        }
        let secret = "synthetic-private-credential-7fdc3";
        remember_secret(secret);
        let error = AppError::new(ErrorKind::Provider, format!("upstream echoed {secret}; https://user:pass@example.invalid/v1?token=unregistered-value"));
        assert!(!error.message.contains(secret));
        assert!(!error.message.contains("user:pass"));
        assert!(!error.message.contains("unregistered-value"));
        let structured = redact_diagnostic(r#"{"error":{"api_key": "unknown-secret-value", "message":"try again"}}"#);
        assert!(!structured.contains("unknown-secret-value"));
        assert!(structured.contains("try again"));
        let forged = AppError { kind: ErrorKind::Provider, message: format!("Bearer {secret}") };
        assert!(!serde_json::to_string(&forged).unwrap().contains(secret));
        let conn = crate::repo::test_conn();
        let conv = crate::repo::conversation::create(&conn, "privacy").unwrap();
        let msg = crate::repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "", MessageStatus::Streaming, None).unwrap();
        crate::repo::message::finish(&conn, &msg.id, MessageStatus::Error, None, Some(&forged)).unwrap();
        let stored: String = conn.query_row("SELECT error FROM messages WHERE id=?1", [&msg.id], |row| row.get(0)).unwrap();
        assert!(!stored.contains(secret));
        assert!(stored.contains("已脱敏"));
        let dir = std::env::temp_dir().join(format!("mc-privacy-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("privacy.zip");
        crate::backup::export_backup(&conn, &dir, &zip, 1, "test", crate::backup::ArchiveLimits::default()).unwrap();
        let unpacked = dir.join("unpacked");
        crate::backup::archive::extract_zip_archive(&zip, &unpacked, crate::backup::ArchiveLimits::default()).unwrap();
        let bytes = std::fs::read(unpacked.join(crate::backup::DB_ENTRY_PATH)).unwrap();
        assert!(!bytes.windows(secret.len()).any(|window| window == secret.as_bytes()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
