//! `settings` key-value table for user preferences (e.g. appearance).

use super::{new_id, non_empty, now_ms};
use crate::contract::{
    AppError, AppResult, OutboundAuditEntry, ReasoningSummaryMode, RuntimePreferences,
    RuntimePreferencesPatch, SettingEntry, StyleProfile, WebSearchMode,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeSet;

pub const KEY_GLOBAL_INSTRUCTIONS: &str = "agent.instructions";
pub const KEY_CONTEXT_BUDGET: &str = "agent.contextBudgetTokens";
pub const KEY_DEFAULT_MODEL_ID: &str = "agent.defaultModelId";
pub const KEY_MANUAL_MODEL_ID: &str = "agent.manualModelId";
pub const KEY_STRICT_OFFLINE: &str = "privacy.strict_offline";
pub const KEY_TOOLS_ENABLED: &str = "agent.tools.enabled";
pub const KEY_ALLOWED_TOOLS: &str = "tools.allowed";
pub const KEY_ARTIFACT_ENABLED: &str = "artifact.enabled";
pub const KEY_ARTIFACT_PARTIAL_NOTICE: &str = "artifact.partialMigrationNotice";
pub const KEY_WEB_SEARCH_ENABLED: &str = "web.search.enabled";
pub const KEY_WEB_SEARCH_MODE: &str = "web.search.mode";
pub const KEY_DEFAULT_SEARCH_PROVIDER_ID: &str = "web.search.defaultProviderId";
pub const KEY_WEB_FETCH_PIPELINE: &str = "web.fetch.pipeline.v1";
pub const KEY_REASONING_SUMMARY_MODE: &str = "agent.reasoningSummaryMode";
pub const KEY_STYLE_PROFILE: &str = "agent.styleProfile";

pub const ARTIFACT_TOOLS: &[&str] = &[
    "artifact.list",
    "artifact.read",
    "artifact.create",
    "artifact.update",
    "artifact.patch",
];

pub const MAX_INSTRUCTIONS_CHARS: usize = 64_000;
pub const MIN_CONTEXT_BUDGET: u32 = 8_192;
pub const MAX_CONTEXT_BUDGET: u32 = 256_000;

/// Idempotently maps legacy per-tool Artifact checkboxes into the single `artifact.enabled` switch.
/// - 4/4 enabled -> `true` (all 4 remain allowed)
/// - 0/4 enabled -> `false`
/// - 1..=3/4 enabled -> narrowed to `false` (removes the 4 names without touching search/MCP)
///   and records a one-time notice flag so the UI explains why it was turned off.
pub fn ensure_artifact_migrated(conn: &Connection) -> AppResult<()> {
    if get(conn, KEY_ARTIFACT_ENABLED)?.is_some() {
        return Ok(());
    }
    let existing = get(conn, KEY_ALLOWED_TOOLS)?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(normalize_tools)
        .unwrap_or_default();
    let artifact_count = ARTIFACT_TOOLS[..4]
        .iter()
        .filter(|name| existing.iter().any(|t| t == **name))
        .count();
    if artifact_count == 4 || artifact_count == 0 {
        set(conn, KEY_ARTIFACT_ENABLED, "true")?;
    } else {
        let filtered: Vec<String> = existing
            .into_iter()
            .filter(|name| !ARTIFACT_TOOLS.contains(&name.as_str()))
            .collect();
        set(conn, KEY_ALLOWED_TOOLS, &serde_json::to_string(&filtered)?)?;
        set(conn, KEY_ARTIFACT_ENABLED, "true")?;
    }
    Ok(())
}

pub fn get_runtime_preferences(conn: &Connection) -> AppResult<RuntimePreferences> {
    ensure_artifact_migrated(conn)?;
    let global_instructions = get(conn, KEY_GLOBAL_INSTRUCTIONS)?.unwrap_or_default();
    let context_budget_tokens = get(conn, KEY_CONTEXT_BUDGET)?
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .filter(|&n| (MIN_CONTEXT_BUDGET..=MAX_CONTEXT_BUDGET).contains(&n));
    let default_model_id = get(conn, KEY_DEFAULT_MODEL_ID)?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let manual_model_id = get(conn, KEY_MANUAL_MODEL_ID)?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let strict_offline = is_strict_offline(conn);
    let tools_enabled = get(conn, KEY_TOOLS_ENABLED)?
        .as_deref()
        .map(|v| v == "true")
        .unwrap_or(true);
    let artifact_enabled = get(conn, KEY_ARTIFACT_ENABLED)?
        .as_deref()
        .map(|v| v == "true")
        .unwrap_or(true);
    let artifact_partial_migration_notice =
        get(conn, KEY_ARTIFACT_PARTIAL_NOTICE)?.as_deref() == Some("true");
    let mut allowed_tools = get(conn, KEY_ALLOWED_TOOLS)?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(normalize_tools)
        .unwrap_or_default();
    let web_search_mode = match get(conn, KEY_WEB_SEARCH_MODE)?.as_deref() {
        Some(raw) => raw.parse::<WebSearchMode>().unwrap_or(WebSearchMode::Model),
        None => {
            // Pre-migration fallback without mutating DB inside a pure read.
            match get(conn, KEY_WEB_SEARCH_ENABLED)?.as_deref() {
                Some("false") => WebSearchMode::Off,
                _ => WebSearchMode::Model,
            }
        }
    };
    if artifact_enabled {
        for &name in ARTIFACT_TOOLS {
            if !allowed_tools.iter().any(|t| t == name) {
                allowed_tools.push(name.to_owned());
            }
        }
    }
    if web_search_mode == WebSearchMode::Model && !allowed_tools.iter().any(|t| t == "web.search") {
        allowed_tools.push("web.search".to_owned());
    }
    let allowed_tools = normalize_tools(allowed_tools);
    let web_search_enabled = web_search_mode != WebSearchMode::Off;
    let default_search_provider_id = get(conn, KEY_DEFAULT_SEARCH_PROVIDER_ID)?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let reasoning_summary_mode = match get(conn, KEY_REASONING_SUMMARY_MODE)?.as_deref() {
        Some(raw) => raw
            .parse::<ReasoningSummaryMode>()
            .unwrap_or(ReasoningSummaryMode::Concise),
        None => ReasoningSummaryMode::Concise,
    };
    let style_profile = get(conn, KEY_STYLE_PROFILE)?
        .and_then(|raw| serde_json::from_str::<StyleProfile>(&raw).ok())
        .unwrap_or_default();
    Ok(RuntimePreferences {
        global_instructions,
        context_budget_tokens,
        default_model_id,
        manual_model_id,
        strict_offline,
        tools_enabled,
        allowed_tools,
        artifact_enabled,
        artifact_partial_migration_notice,
        web_search_enabled,
        web_search_mode,
        default_search_provider_id,
        reasoning_summary_mode,
        style_profile,
    })
}

pub fn update_runtime_preferences(
    conn: &Connection,
    patch: &RuntimePreferencesPatch,
) -> AppResult<RuntimePreferences> {
    ensure_artifact_migrated(conn)?;
    let tx = conn.unchecked_transaction()?;

    if let Some(ref instructions) = patch.global_instructions {
        if instructions.chars().count() > MAX_INSTRUCTIONS_CHARS {
            return Err(AppError::invalid(
                "global instructions exceed the 64,000 character limit",
            ));
        }
        set(&tx, KEY_GLOBAL_INSTRUCTIONS, instructions)?;
    }

    if patch.clear_context_budget {
        delete(&tx, KEY_CONTEXT_BUDGET)?;
    } else if let Some(budget) = patch.context_budget_tokens {
        if !(MIN_CONTEXT_BUDGET..=MAX_CONTEXT_BUDGET).contains(&budget) {
            return Err(AppError::invalid(
                "context budget must be between 8,192 and 256,000 tokens",
            ));
        }
        set(&tx, KEY_CONTEXT_BUDGET, &budget.to_string())?;
    }

    if patch.clear_default_model {
        delete(&tx, KEY_DEFAULT_MODEL_ID)?;
    } else if let Some(ref model_id) = patch.default_model_id {
        let trimmed = model_id.trim();
        if trimmed.is_empty() {
            delete(&tx, KEY_DEFAULT_MODEL_ID)?;
        } else {
            // Confirm model exists before storing as default preference.
            crate::repo::model::get(&tx, trimmed)?;
            set(&tx, KEY_DEFAULT_MODEL_ID, trimmed)?;
        }
    }

    if patch.clear_manual_model {
        delete(&tx, KEY_MANUAL_MODEL_ID)?;
    } else if let Some(ref model_id) = patch.manual_model_id {
        let trimmed = model_id.trim();
        if trimmed.is_empty() {
            delete(&tx, KEY_MANUAL_MODEL_ID)?;
        } else {
            set(&tx, KEY_MANUAL_MODEL_ID, trimmed)?;
        }
    }

    if let Some(strict_offline) = patch.strict_offline {
        set(
            &tx,
            KEY_STRICT_OFFLINE,
            if strict_offline { "true" } else { "false" },
        )?;
    }

    if let Some(enabled) = patch.tools_enabled {
        set(&tx, KEY_TOOLS_ENABLED, if enabled { "true" } else { "false" })?;
    }

    // Track current artifact & web.search flags atomically so stale `allowedTools` arrays
    // from older callers never accidentally override the dedicated Artifact switch or search mode.
    let current_artifact_enabled = get(&tx, KEY_ARTIFACT_ENABLED)?.as_deref() == Some("true");
    let effective_artifact_enabled = patch.artifact_enabled.unwrap_or(current_artifact_enabled);

    if let Some(ref tools) = patch.allowed_tools {
        let mut next: Vec<String> = normalize_tools(tools.clone())
            .into_iter()
            .filter(|name| !ARTIFACT_TOOLS.contains(&name.as_str()))
            .collect();
        if effective_artifact_enabled {
            for &name in ARTIFACT_TOOLS {
                next.push(name.to_owned());
            }
        }
        let normalized = normalize_tools(next);
        set(&tx, KEY_ALLOWED_TOOLS, &serde_json::to_string(&normalized)?)?;
    }

    if let Some(artifact_enabled) = patch.artifact_enabled {
        let existing = get(&tx, KEY_ALLOWED_TOOLS)?
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .map(normalize_tools)
            .unwrap_or_default();
        let mut next: Vec<String> = existing
            .into_iter()
            .filter(|name| !ARTIFACT_TOOLS.contains(&name.as_str()))
            .collect();
        if artifact_enabled {
            for &name in ARTIFACT_TOOLS {
                next.push(name.to_owned());
            }
        }
        let normalized = normalize_tools(next);
        set(&tx, KEY_ALLOWED_TOOLS, &serde_json::to_string(&normalized)?)?;
        set(
            &tx,
            KEY_ARTIFACT_ENABLED,
            if artifact_enabled { "true" } else { "false" },
        )?;
        delete(&tx, KEY_ARTIFACT_PARTIAL_NOTICE)?;
    }

    if patch.dismiss_artifact_partial_notice == Some(true) {
        delete(&tx, KEY_ARTIFACT_PARTIAL_NOTICE)?;
    }

    // Handle web search mode (preferred) or legacy `web_search_enabled` patch.
    let next_mode = if let Some(mode) = patch.web_search_mode {
        Some(mode)
    } else if let Some(enabled) = patch.web_search_enabled {
        if !enabled {
            Some(WebSearchMode::Off)
        } else {
            let allowed = get(&tx, KEY_ALLOWED_TOOLS)?
                .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                .unwrap_or_default();
            Some(if allowed.iter().any(|t| t == "web.search") {
                WebSearchMode::Model
            } else {
                WebSearchMode::Manual
            })
        }
    } else {
        None
    };

    if let Some(mode) = next_mode {
        set(&tx, KEY_WEB_SEARCH_MODE, mode.as_str())?;
        set(
            &tx,
            KEY_WEB_SEARCH_ENABLED,
            if mode != WebSearchMode::Off {
                "true"
            } else {
                "false"
            },
        )?;
        // Keep `web.search` in `tools.allowed` aligned with `Model` mode without touching artifact/MCP tools.
        let existing = get(&tx, KEY_ALLOWED_TOOLS)?
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .map(normalize_tools)
            .unwrap_or_default();
        let mut next: Vec<String> = existing
            .into_iter()
            .filter(|name| name != "web.search")
            .collect();
        if mode == WebSearchMode::Model {
            next.push("web.search".to_owned());
        }
        let normalized = normalize_tools(next);
        set(&tx, KEY_ALLOWED_TOOLS, &serde_json::to_string(&normalized)?)?;
    }

    if patch.clear_default_search_provider {
        delete(&tx, KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
    } else if let Some(ref provider_id) = patch.default_search_provider_id {
        let trimmed = provider_id.trim();
        if trimmed.is_empty() {
            delete(&tx, KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
        } else {
            crate::repo::search::get(&tx, trimmed)?;
            set(&tx, KEY_DEFAULT_SEARCH_PROVIDER_ID, trimmed)?;
        }
    }

    if let Some(mode) = patch.reasoning_summary_mode {
        set(&tx, KEY_REASONING_SUMMARY_MODE, mode.as_str())?;
    }

    if let Some(ref style_profile) = patch.style_profile {
        let validated = crate::style::validate_profile(&tx, style_profile)?;
        set(&tx, KEY_STYLE_PROFILE, &serde_json::to_string(&validated)?)?;
    }

    tx.commit()?;
    get_runtime_preferences(conn)
}

fn normalize_tools(list: Vec<String>) -> Vec<String> {
    list.into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub fn get(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    let key = non_empty(key, "key")?;
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

pub fn set(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    let key = non_empty(key, "key")?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, key: &str) -> AppResult<()> {
    let key = non_empty(key, "key")?;
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

pub fn is_strict_offline(conn: &Connection) -> bool {
    get(conn, KEY_STRICT_OFFLINE)
        .ok()
        .flatten()
        .as_deref()
        == Some("true")
}

pub fn set_strict_offline(conn: &Connection, offline: bool) -> AppResult<RuntimePreferences> {
    set(conn, KEY_STRICT_OFFLINE, if offline { "true" } else { "false" })?;
    get_runtime_preferences(conn)
}

/// Extracts only the destination host (no credentials, query, path, or secret tokens).
pub fn sanitize_destination_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "unknown".to_owned();
    }
    if let Ok(parsed) = reqwest::Url::parse(trimmed) {
        if let Some(host) = parsed.host_str() {
            return match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            };
        }
    }
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .trim();
    let clean: String = authority
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .take(128)
        .collect();
    if clean.is_empty() {
        "unknown".to_owned()
    } else {
        clean
    }
}

pub fn record_outbound_audit(
    conn: &Connection,
    destination: &str,
    category: &str,
    bytes: u64,
    outcome: &str,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) -> AppResult<OutboundAuditEntry> {
    let entry = OutboundAuditEntry {
        id: new_id(),
        timestamp: now_ms(),
        destination: sanitize_destination_host(destination),
        category: category.trim().chars().take(48).collect(),
        bytes,
        outcome: outcome.trim().chars().take(48).collect(),
        conversation_id: conversation_id.map(ToOwned::to_owned),
        request_id: request_id.map(ToOwned::to_owned),
    };
    conn.execute(
        "INSERT INTO outbound_audit_logs
         (id, timestamp, destination, category, bytes, outcome, conversation_id, request_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            entry.id,
            entry.timestamp,
            entry.destination,
            entry.category,
            entry.bytes as i64,
            entry.outcome,
            entry.conversation_id,
            entry.request_id,
        ],
    )?;
    Ok(entry)
}

pub fn list_outbound_audit(conn: &Connection, limit: Option<u32>) -> AppResult<Vec<OutboundAuditEntry>> {
    let cap = limit.unwrap_or(200).clamp(1, 1000) as i64;
    let mut stmt = conn.prepare(
        "SELECT id, timestamp, destination, category, bytes, outcome, conversation_id, request_id
         FROM outbound_audit_logs
         ORDER BY timestamp DESC, id DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map([cap], |r| {
        let bytes: i64 = r.get(4)?;
        Ok(OutboundAuditEntry {
            id: r.get(0)?,
            timestamp: r.get(1)?,
            destination: r.get(2)?,
            category: r.get(3)?,
            bytes: bytes.max(0) as u64,
            outcome: r.get(5)?,
            conversation_id: r.get(6)?,
            request_id: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn clear_outbound_audit(conn: &Connection) -> AppResult<u64> {
    let deleted = conn.execute("DELETE FROM outbound_audit_logs", [])?;
    Ok(deleted as u64)
}

pub fn list_all(conn: &Connection) -> AppResult<Vec<SettingEntry>> {
    let mut stmt = conn.prepare("SELECT key, value FROM settings ORDER BY key ASC")?;
    let rows = stmt.query_map([], |r| {
        Ok(SettingEntry {
            key: r.get(0)?,
            value: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::test_conn;

    #[test]
    fn settings_crud() {
        let conn = test_conn();
        assert_eq!(get(&conn, "appearance").unwrap(), None);
        assert!(list_all(&conn).unwrap().is_empty());

        set(&conn, "appearance", r#"{"theme":"dark"}"#).unwrap();
        set(&conn, "alpha", "1").unwrap();
        assert_eq!(
            get(&conn, "appearance").unwrap().as_deref(),
            Some(r#"{"theme":"dark"}"#)
        );

        // Upsert overwrites existing value.
        set(&conn, "appearance", r#"{"theme":"light"}"#).unwrap();
        assert_eq!(
            get(&conn, "appearance").unwrap().as_deref(),
            Some(r#"{"theme":"light"}"#)
        );

        let all = list_all(&conn).unwrap();
        assert_eq!(
            all,
            vec![
                SettingEntry {
                    key: "alpha".into(),
                    value: "1".into()
                },
                SettingEntry {
                    key: "appearance".into(),
                    value: r#"{"theme":"light"}"#.into()
                },
            ]
        );

        delete(&conn, "alpha").unwrap();
        assert_eq!(get(&conn, "alpha").unwrap(), None);
        // Deleting missing key is idempotent.
        delete(&conn, "alpha").unwrap();

        assert_eq!(get(&conn, "  ").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(set(&conn, "", "v").unwrap_err().kind, ErrorKind::Invalid);
    }

    #[test]
    fn artifact_switch_migration_and_atomic_updates() {
        // 1. All 4 enabled -> artifact_enabled = true.
        let conn = test_conn();
        set(
            &conn,
            KEY_ALLOWED_TOOLS,
            r#"["artifact.list","artifact.read","artifact.create","artifact.update","web.search"]"#,
        )
        .unwrap();
        let prefs = get_runtime_preferences(&conn).unwrap();
        assert!(prefs.artifact_enabled);
        assert!(!prefs.artifact_partial_migration_notice);
        assert!(prefs.allowed_tools.contains(&"web.search".to_owned()));

        // Toggle off removes only the 4 artifact tools, never touches web.search or MCP.
        let off = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                artifact_enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!off.artifact_enabled);
        assert_eq!(off.allowed_tools, vec!["web.search".to_owned()]);

        // Stale allowedTools patch must not re-enable artifact tools, while preserving default web.search.
        let stale = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                allowed_tools: Some(vec!["artifact.create".into(), "mcp.srv.echo".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!stale.artifact_enabled);
        assert_eq!(
            stale.allowed_tools,
            vec!["mcp.srv.echo".to_owned(), "web.search".to_owned()]
        );

        // Toggle on adds all 4 artifact tools without dropping MCP.
        let on = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                artifact_enabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(on.artifact_enabled);
        assert!(on.allowed_tools.contains(&"mcp.srv.echo".to_owned()));
        for name in ARTIFACT_TOOLS {
            assert!(on.allowed_tools.contains(&(*name).to_owned()));
        }

        // 2. Partial (1..3/4) legacy selection now upgrades cleanly to default-enabled artifacts.
        let conn = test_conn();
        set(&conn, KEY_ALLOWED_TOOLS, r#"["artifact.list","artifact.read","mcp.demo.run"]"#).unwrap();
        let partial = get_runtime_preferences(&conn).unwrap();
        assert!(partial.artifact_enabled);
        assert!(!partial.artifact_partial_migration_notice);
        assert!(partial.allowed_tools.contains(&"mcp.demo.run".to_owned()));
        for name in ARTIFACT_TOOLS {
            assert!(partial.allowed_tools.contains(&(*name).to_owned()));
        }

        // Dismiss remains a safe no-op.
        let dismissed = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                dismiss_artifact_partial_notice: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(dismissed.artifact_enabled);
        assert!(!dismissed.artifact_partial_migration_notice);

        // 3. Fresh database defaults to enabled tools, artifacts, and model web search.
        let conn = test_conn();
        let empty = get_runtime_preferences(&conn).unwrap();
        assert!(empty.tools_enabled);
        assert!(empty.artifact_enabled);
        assert_eq!(empty.web_search_mode, WebSearchMode::Model);
        assert!(!empty.artifact_partial_migration_notice);
    }

    #[test]
    fn runtime_preferences_parse_trimmed_and_fallback_values() {
        let conn = test_conn();
        set(&conn, KEY_DEFAULT_MODEL_ID, "  model-1  ").unwrap();
        set(&conn, KEY_DEFAULT_SEARCH_PROVIDER_ID, "  sp-1  ").unwrap();
        set(&conn, KEY_REASONING_SUMMARY_MODE, "detailed").unwrap();
        set(&conn, KEY_TOOLS_ENABLED, "false").unwrap();
        set(&conn, KEY_STYLE_PROFILE, "{invalid").unwrap();

        // Legacy fallback when mode key is absent and web search was disabled.
        delete(&conn, KEY_WEB_SEARCH_MODE).unwrap();
        set(&conn, KEY_WEB_SEARCH_ENABLED, "false").unwrap();
        let prefs = get_runtime_preferences(&conn).unwrap();
        assert_eq!(prefs.default_model_id.as_deref(), Some("model-1"));
        assert_eq!(prefs.default_search_provider_id.as_deref(), Some("sp-1"));
        assert_eq!(prefs.reasoning_summary_mode, ReasoningSummaryMode::Detailed);
        assert!(!prefs.tools_enabled);
        assert_eq!(prefs.web_search_mode, WebSearchMode::Off);
        assert!(!prefs.web_search_enabled);
        assert_eq!(prefs.style_profile, StyleProfile::default());

        // Invalid stored mode value falls back to concise reasoning summary.
        set(&conn, KEY_REASONING_SUMMARY_MODE, "not-a-mode").unwrap();
        set(&conn, KEY_STYLE_PROFILE, "{}").unwrap();
        let prefs = get_runtime_preferences(&conn).unwrap();
        assert_eq!(prefs.reasoning_summary_mode, ReasoningSummaryMode::Concise);
    }

    #[test]
    fn update_runtime_preferences_validation_clears_and_references() {
        use crate::contract::{SearchProviderKind, StyleConfig};
        use crate::repo::{model, provider, search};

        let conn = test_conn();

        let long = "a".repeat(MAX_INSTRUCTIONS_CHARS + 1);
        let err = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                global_instructions: Some(long),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        let out_of_range = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                context_budget_tokens: Some(100),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(out_of_range.kind, ErrorKind::Invalid);
        let with_budget = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                context_budget_tokens: Some(32_000),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(with_budget.context_budget_tokens, Some(32_000));
        let cleared_budget = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                clear_context_budget: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cleared_budget.context_budget_tokens, None);

        let prov = provider::create(&conn, &provider::sample("p")).unwrap();
        let mdl = model::add(&conn, &prov.id, "gpt-test", "GPT Test").unwrap();
        let with_model = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                default_model_id: Some(format!("  {}  ", mdl.id)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(with_model.default_model_id.as_deref(), Some(mdl.id.as_str()));
        let cleared_model = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                clear_default_model: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cleared_model.default_model_id, None);
        let blank_model = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                default_model_id: Some("   ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(blank_model.default_model_id, None);
        assert_eq!(
            update_runtime_preferences(
                &conn,
                &RuntimePreferencesPatch {
                    default_model_id: Some("missing-model".into()),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        let sp = search::create(&conn, SearchProviderKind::Tavily, "Tavily").unwrap();
        let with_search = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                default_search_provider_id: Some(format!("  {}  ", sp.id)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            with_search.default_search_provider_id.as_deref(),
            Some(sp.id.as_str())
        );
        let cleared_search = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                clear_default_search_provider: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cleared_search.default_search_provider_id, None);
        let blank_search = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                default_search_provider_id: Some("  ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(blank_search.default_search_provider_id, None);
        assert_eq!(
            update_runtime_preferences(
                &conn,
                &RuntimePreferencesPatch {
                    default_search_provider_id: Some("missing-search".into()),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        let detailed = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                reasoning_summary_mode: Some(ReasoningSummaryMode::Detailed),
                tools_enabled: Some(false),
                global_instructions: Some("Be precise".into()),
                style_profile: Some(StyleProfile {
                    active_pack_id: None,
                    config: StyleConfig {
                        extra_note: "  concise bullets  ".into(),
                        ..Default::default()
                    },
                }),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(detailed.reasoning_summary_mode, ReasoningSummaryMode::Detailed);
        assert!(!detailed.tools_enabled);
        assert_eq!(detailed.global_instructions, "Be precise");
        assert_eq!(detailed.style_profile.config.extra_note, "concise bullets");
    }

    #[test]
    fn web_search_patch_modes_and_legacy_allowed_tools_inference() {
        let conn = test_conn();

        let off = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                web_search_enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(off.web_search_mode, WebSearchMode::Off);
        assert!(!off.web_search_enabled);
        assert!(!off.allowed_tools.iter().any(|t| t == "web.search"));

        // Enabling without web.search in allowed tools upgrades to Manual.
        let manual = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                web_search_enabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(manual.web_search_mode, WebSearchMode::Manual);
        assert!(!manual.allowed_tools.iter().any(|t| t == "web.search"));

        // Malformed allowed tools JSON falls back to an empty list -> Manual.
        set(&conn, KEY_ALLOWED_TOOLS, "{not-json").unwrap();
        let manual_again = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                web_search_enabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(manual_again.web_search_mode, WebSearchMode::Manual);

        // When allowed tools already include web.search, legacy enable maps back to Model.
        set(&conn, KEY_ALLOWED_TOOLS, r#"["web.search"]"#).unwrap();
        let model = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                web_search_enabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(model.web_search_mode, WebSearchMode::Model);
        assert!(model.allowed_tools.iter().any(|t| t == "web.search"));

        let mode_off = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                web_search_mode: Some(WebSearchMode::Off),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(mode_off.web_search_mode, WebSearchMode::Off);

        let mode_on = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                web_search_mode: Some(WebSearchMode::Model),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(mode_on.web_search_mode, WebSearchMode::Model);
        assert!(mode_on.allowed_tools.iter().any(|t| t == "web.search"));
    }
}

#[cfg(test)]
mod coverage_settings_tests {
    use super::*;
    use crate::contract::RuntimePreferencesPatch;
    use crate::repo::test_conn;

    #[test]
    fn manual_model_preferences_and_sanitize_edges_are_covered() {
        let conn = test_conn();
        set(&conn, KEY_MANUAL_MODEL_ID, "  manual-1  ").unwrap();
        let prefs = get_runtime_preferences(&conn).unwrap();
        assert_eq!(prefs.manual_model_id.as_deref(), Some("manual-1"));

        let set_model = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                manual_model_id: Some("  m2  ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(set_model.manual_model_id.as_deref(), Some("m2"));

        let blank_model = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                manual_model_id: Some("   ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(blank_model.manual_model_id, None);

        set(&conn, KEY_MANUAL_MODEL_ID, "m3").unwrap();
        let cleared = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                clear_manual_model: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cleared.manual_model_id, None);

        // strict_offline success path.
        let offline = update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                strict_offline: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(offline.strict_offline, true);

        // Whitespace manual model value parses to None.
        set(&conn, KEY_MANUAL_MODEL_ID, "   ").unwrap();
        assert_eq!(get_runtime_preferences(&conn).unwrap().manual_model_id, None);

        assert_eq!(sanitize_destination_host("   "), "unknown");
        assert_eq!(
            sanitize_destination_host("mailto:user@example.com"),
            "example.com"
        );
        assert_eq!(sanitize_destination_host("https://@/"), "unknown");
        assert_eq!(
            sanitize_destination_host("https://user:pass@example.com:8443/path?q=1"),
            "example.com:8443"
        );
    }

    #[test]
    fn update_error_paths_and_settings_query_errors_are_covered() {
        // strict_offline write failure.
        let conn = test_conn();
        get_runtime_preferences(&conn).unwrap();
        set(&conn, KEY_STRICT_OFFLINE, "false").unwrap();
        conn.execute_batch(
            "CREATE TRIGGER abort_strict BEFORE UPDATE ON settings
             WHEN NEW.key = 'privacy.strict_offline'
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        assert!(update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                strict_offline: Some(true),
                ..Default::default()
            }
        )
        .is_err());

        // artifact.enabled write failure.
        let conn2 = test_conn();
        get_runtime_preferences(&conn2).unwrap();
        conn2
            .execute_batch(
                "CREATE TRIGGER abort_artifact BEFORE UPDATE ON settings
                 WHEN NEW.key = 'artifact.enabled'
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(update_runtime_preferences(
            &conn2,
            &RuntimePreferencesPatch {
                artifact_enabled: Some(false),
                ..Default::default()
            }
        )
        .is_err());

        // web.search.enabled write failure.
        let conn3 = test_conn();
        get_runtime_preferences(&conn3).unwrap();
        set(&conn3, KEY_WEB_SEARCH_ENABLED, "true").unwrap();
        conn3
            .execute_batch(
                "CREATE TRIGGER abort_web_enabled BEFORE UPDATE ON settings
                 WHEN NEW.key = 'web.search.enabled'
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(update_runtime_preferences(
            &conn3,
            &RuntimePreferencesPatch {
                web_search_mode: Some(WebSearchMode::Off),
                ..Default::default()
            }
        )
        .is_err());

        // Query failure on settings lookup.
        let conn4 = test_conn();
        conn4.execute_batch("DROP TABLE settings").unwrap();
        assert!(get(&conn4, "any-key").is_err());
    }
}
