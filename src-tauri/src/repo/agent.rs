//! `agents` table and its JSON configuration.

use super::{expect_affected, new_id, non_empty, now_ms};
use crate::contract::{Agent, AgentConfig, AgentInput, AppError, AppResult};
use rusqlite::types::Type;
use rusqlite::{params, Connection, Row};

const COLS: &str = "id, name, system_prompt, model_id, config, created_at, updated_at";
const MIN_CONTEXT_BUDGET: u32 = 8_192;
const MAX_CONTEXT_BUDGET: u32 = 256_000;
const MAX_PROMPT_CHARS: usize = 64_000;

fn from_row(row: &Row<'_>) -> rusqlite::Result<Agent> {
    let raw_config: String = row.get(4)?;
    let config = serde_json::from_str(&raw_config)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(e)))?;
    Ok(Agent {
        id: row.get(0)?,
        name: row.get(1)?,
        system_prompt: row.get(2)?,
        model_id: row.get(3)?,
        config,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

pub fn list(conn: &Connection) -> AppResult<Vec<Agent>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM agents ORDER BY name COLLATE NOCASE ASC, id ASC"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Agent> {
    Ok(conn.query_row(
        &format!("SELECT {COLS} FROM agents WHERE id = ?1"),
        [id],
        from_row,
    )?)
}

fn validated(
    conn: &Connection,
    input: &AgentInput,
) -> AppResult<(String, String, Option<String>, AgentConfig)> {
    let name = non_empty(&input.name, "name")?;
    if input.system_prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(AppError::invalid("system prompt exceeds 64,000 characters"));
    }

    let mut config = input.config.clone();
    if let Some(budget) = config.context_budget_tokens {
        if !(MIN_CONTEXT_BUDGET..=MAX_CONTEXT_BUDGET).contains(&budget) {
            return Err(AppError::invalid(format!(
                "context budget must be between {MIN_CONTEXT_BUDGET} and {MAX_CONTEXT_BUDGET} tokens"
            )));
        }
    }
    if config.enabled_tools.len() > 64 {
        return Err(AppError::invalid(
            "an assistant may enable at most 64 tools",
        ));
    }
    let mut unique = std::collections::HashSet::new();
    for tool in &mut config.enabled_tools {
        *tool = non_empty(tool, "enabled tool")?;
        if tool.len() > 128 || !unique.insert(tool.clone()) {
            return Err(AppError::invalid(
                "enabled tool names must be unique and at most 128 bytes",
            ));
        }
    }

    let model_id = input
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    if input
        .model_id
        .as_ref()
        .is_some_and(|id| id.trim().is_empty())
    {
        return Err(AppError::invalid("modelId must not be blank"));
    }
    if let Some(id) = model_id {
        crate::repo::model::get(conn, id)?;
    }

    Ok((
        name,
        input.system_prompt.clone(),
        model_id.map(str::to_owned),
        config,
    ))
}

pub fn create(conn: &Connection, input: &AgentInput) -> AppResult<Agent> {
    let (name, system_prompt, model_id, config) = validated(conn, input)?;
    let now = now_ms();
    let agent = Agent {
        id: new_id(),
        name,
        system_prompt,
        model_id,
        config,
        created_at: now,
        updated_at: now,
    };
    let config_json = serde_json::to_string(&agent.config)?;
    conn.execute(
        "INSERT INTO agents (id, name, system_prompt, model_id, config, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            agent.id,
            agent.name,
            agent.system_prompt,
            agent.model_id,
            config_json,
            agent.created_at,
            agent.updated_at
        ],
    )?;
    Ok(agent)
}

pub fn update(conn: &Connection, id: &str, input: &AgentInput) -> AppResult<Agent> {
    let (name, system_prompt, model_id, config) = validated(conn, input)?;
    let config_json = serde_json::to_string(&config)?;
    let now = now_ms();
    let affected = conn.execute(
        "UPDATE agents
         SET name = ?1, system_prompt = ?2, model_id = ?3, config = ?4, updated_at = ?5
         WHERE id = ?6",
        params![name, system_prompt, model_id, config_json, now, id],
    )?;
    expect_affected(affected, "agent", id)?;
    get(conn, id)
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let affected = conn.execute("DELETE FROM agents WHERE id = ?1", [id])?;
    expect_affected(affected, "agent", id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::{conversation, test_conn};

    fn input() -> AgentInput {
        AgentInput {
            name: " Writer ".into(),
            system_prompt: "Write clearly.".into(),
            model_id: None,
            config: AgentConfig {
                enabled_tools: vec!["artifact.create".into()],
                context_budget_tokens: Some(32_000),
            },
        }
    }

    #[test]
    fn agent_crud_persists_config_and_delete_resets_conversations() {
        let conn = test_conn();
        let agent = create(&conn, &input()).unwrap();
        assert_eq!(agent.name, "Writer");
        assert_eq!(get(&conn, &agent.id).unwrap(), agent);
        assert_eq!(list(&conn).unwrap(), vec![agent.clone()]);

        let conv = conversation::create(&conn, "session").unwrap();
        conn.execute(
            "UPDATE conversations SET agent_id = ?1, system_prompt_mode = 'replace', system_prompt_override = 'session prompt' WHERE id = ?2",
            params![agent.id, conv.id],
        )
        .unwrap();
        let updated = update(
            &conn,
            &agent.id,
            &AgentInput {
                name: "Editor".into(),
                system_prompt: "Be precise.".into(),
                model_id: None,
                config: AgentConfig::default(),
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Editor");
        assert_eq!(updated.config, AgentConfig::default());

        delete(&conn, &agent.id).unwrap();
        let db_agent_id: Option<String> = conn
            .query_row(
                "SELECT agent_id FROM conversations WHERE id = ?1",
                [&conv.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(db_agent_id, None);
        let after_delete = conversation::get(&conn, &conv.id).unwrap();
        assert_eq!(
            after_delete.system_prompt_override.as_deref(),
            Some("session prompt")
        );
        assert_eq!(get(&conn, &agent.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(
            delete(&conn, &agent.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn invalid_agent_config_is_rejected() {
        let conn = test_conn();
        let mut bad = input();
        bad.config.context_budget_tokens = Some(512);
        assert_eq!(create(&conn, &bad).unwrap_err().kind, ErrorKind::Invalid);

        let mut duplicate = input();
        duplicate.config.enabled_tools = vec!["web.search".into(), "web.search".into()];
        assert_eq!(
            create(&conn, &duplicate).unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert!(list(&conn).unwrap().is_empty());
    }

    #[test]
    fn validation_lengths_blank_and_missing_model_and_corrupt_row() {
        use crate::repo::{model, provider};

        let conn = test_conn();

        let mut long_prompt = input();
        long_prompt.system_prompt = "a".repeat(MAX_PROMPT_CHARS + 1);
        assert_eq!(
            create(&conn, &long_prompt).unwrap_err().kind,
            ErrorKind::Invalid
        );

        let mut too_many_tools = input();
        too_many_tools.config.enabled_tools =
            (0..65).map(|i| format!("tool.{i}")).collect();
        assert_eq!(
            create(&conn, &too_many_tools).unwrap_err().kind,
            ErrorKind::Invalid
        );

        let mut blank_model = input();
        blank_model.model_id = Some("   ".into());
        assert_eq!(
            create(&conn, &blank_model).unwrap_err().kind,
            ErrorKind::Invalid
        );

        let mut missing_model = input();
        missing_model.model_id = Some("missing-model".into());
        assert_eq!(
            create(&conn, &missing_model).unwrap_err().kind,
            ErrorKind::NotFound
        );

        let prov = provider::create(&conn, &provider::sample("p")).unwrap();
        let mdl = model::add(&conn, &prov.id, "gpt-test", "GPT Test").unwrap();
        let mut valid_model = input();
        valid_model.model_id = Some(format!("  {}  ", mdl.id));
        let created = create(&conn, &valid_model).unwrap();
        assert_eq!(created.model_id.as_deref(), Some(mdl.id.as_str()));

        // Corrupt JSON config surfaces as an internal conversion error.
        conn.execute(
            "INSERT INTO agents (id, name, system_prompt, model_id, config, created_at, updated_at)
             VALUES ('bad-agent', 'Bad', '', NULL, '{not-json', 1, 1)",
            [],
        )
        .unwrap();
        assert!(list(&conn).unwrap_err().kind == ErrorKind::Internal);
        assert!(get(&conn, "bad-agent").unwrap_err().kind == ErrorKind::Internal);
    }
}
