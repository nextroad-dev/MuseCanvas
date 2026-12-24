//! `style_packs` repository for custom named style profiles, with atomic sync
//! across global `agent.styleProfile` and `projects.style_override_json`.

use super::{new_id, now_ms, settings};
use crate::contract::{
    AppError, AppResult, CustomStylePack, CustomStylePackInput, ProjectStyleOverride, StyleConfig,
    StylePackDeleteImpact, StylePackDeleteResult, StyleProfile,
};
use crate::style::{self, CUSTOM_PACK_PREFIX};
use rusqlite::{params, Connection, OptionalExtension, Row};

pub const MAX_STYLE_PACKS: usize = 30;
pub const MAX_PACK_NAME_CHARS: usize = 40;
pub const MAX_PACK_DESCRIPTION_CHARS: usize = 120;

fn from_row(row: &Row<'_>) -> rusqlite::Result<CustomStylePack> {
    let raw_config: String = row.get(3)?;
    let config: StyleConfig = serde_json::from_str(&raw_config).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(CustomStylePack {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        config,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

fn validate_input(
    conn: &Connection,
    input: &CustomStylePackInput,
    exclude_id: Option<&str>,
) -> AppResult<(String, String, StyleConfig)> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::invalid("风格包名称不能为空"));
    }
    if name.chars().count() > MAX_PACK_NAME_CHARS {
        return Err(AppError::invalid(format!(
            "风格包名称不能超过 {MAX_PACK_NAME_CHARS} 个字符"
        )));
    }
    let description = input.description.trim();
    if description.chars().count() > MAX_PACK_DESCRIPTION_CHARS {
        return Err(AppError::invalid(format!(
            "风格包简介不能超过 {MAX_PACK_DESCRIPTION_CHARS} 个字符"
        )));
    }
    let config = style::validate_config(&input.config)?;
    if style::is_default(&config) {
        return Err(AppError::invalid("请至少调整一项风格设置或填写补充说明"));
    }

    // Enforce case-insensitive unique pack names for clear selection menus.
    let mut stmt = conn.prepare("SELECT id, name FROM style_packs")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let lower_name = name.to_lowercase();
    for row in rows {
        let (existing_id, existing_name) = row?;
        if exclude_id != Some(existing_id.as_str())
            && existing_name.trim().to_lowercase() == lower_name
        {
            return Err(AppError::invalid(format!("已存在名为「{name}」的风格包")));
        }
    }

    Ok((name.to_owned(), description.to_owned(), config))
}

pub fn list(conn: &Connection) -> AppResult<Vec<CustomStylePack>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, description, config_json, created_at, updated_at
         FROM style_packs
         ORDER BY updated_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn find(conn: &Connection, id: &str) -> AppResult<Option<CustomStylePack>> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT id, name, description, config_json, created_at, updated_at
             FROM style_packs WHERE id = ?1",
            [trimmed],
            from_row,
        )
        .optional()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<CustomStylePack> {
    find(conn, id)?
        .ok_or_else(|| AppError::not_found(format!("自定义风格包 {id} 不存在")))
}

pub fn create(conn: &Connection, input: &CustomStylePackInput) -> AppResult<CustomStylePack> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM style_packs", [], |r| r.get(0))?;
    if count as usize >= MAX_STYLE_PACKS {
        return Err(AppError::invalid(format!(
            "最多保存 {MAX_STYLE_PACKS} 个自定义风格包"
        )));
    }
    let (name, description, config) = validate_input(conn, input, None)?;
    let now = now_ms();
    let id = new_id();
    let config_json = serde_json::to_string(&config)?;
    conn.execute(
        "INSERT INTO style_packs (id, name, description, config_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, name, description, config_json, now, now],
    )?;
    Ok(CustomStylePack {
        id,
        name,
        description,
        config,
        created_at: now,
        updated_at: now,
    })
}

pub fn update(
    conn: &Connection,
    id: &str,
    input: &CustomStylePackInput,
) -> AppResult<CustomStylePack> {
    let trimmed_id = id.trim();
    if find(conn, trimmed_id)?.is_none() {
        return Err(AppError::not_found(format!(
            "自定义风格包 {trimmed_id} 不存在"
        )));
    }
    let (name, description, config) = validate_input(conn, input, Some(trimmed_id))?;
    let config_json = serde_json::to_string(&config)?;
    let now = now_ms();
    let pack_ref = format!("{CUSTOM_PACK_PREFIX}{trimmed_id}");

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE style_packs
         SET name = ?1, description = ?2, config_json = ?3, updated_at = ?4
         WHERE id = ?5",
        params![name, description, config_json, now, trimmed_id],
    )?;

    // Keep global active snapshot synced when global style points at this pack.
    if let Some(raw_global) = settings::get(&tx, settings::KEY_STYLE_PROFILE)? {
        if let Ok(mut profile) = serde_json::from_str::<StyleProfile>(&raw_global) {
            if profile.active_pack_id.as_deref() == Some(pack_ref.as_str()) {
                profile.config = config.clone();
                settings::set(
                    &tx,
                    settings::KEY_STYLE_PROFILE,
                    &serde_json::to_string(&profile)?,
                )?;
            }
        }
    }

    // Keep project override snapshots synced for projects bound to this pack.
    let project_rows: Vec<(String, String)> = {
        let mut stmt =
            tx.prepare("SELECT id, style_override_json FROM projects WHERE style_override_json IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (project_id, raw_ov) in project_rows {
        if let Ok(ProjectStyleOverride::Pack { pack_id, .. }) =
            serde_json::from_str::<ProjectStyleOverride>(&raw_ov)
        {
            if pack_id == pack_ref {
                let updated_ov = ProjectStyleOverride::Pack {
                    pack_id,
                    snapshot: config.clone(),
                };
                tx.execute(
                    "UPDATE projects SET style_override_json = ?1 WHERE id = ?2",
                    params![serde_json::to_string(&updated_ov)?, project_id],
                )?;
            }
        }
    }

    tx.commit()?;
    get(conn, trimmed_id)
}

pub fn delete_impact(conn: &Connection, id: &str) -> AppResult<StylePackDeleteImpact> {
    let pack = get(conn, id)?;
    let pack_ref = format!("{CUSTOM_PACK_PREFIX}{}", pack.id);

    let used_by_global = settings::get(conn, settings::KEY_STYLE_PROFILE)?
        .and_then(|raw| serde_json::from_str::<StyleProfile>(&raw).ok())
        .is_some_and(|p| p.active_pack_id.as_deref() == Some(pack_ref.as_str()));

    let mut stmt = conn.prepare(
        "SELECT name, style_override_json FROM projects
         WHERE style_override_json IS NOT NULL
         ORDER BY updated_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut project_names = Vec::new();
    for row in rows {
        let (project_name, raw_ov) = row?;
        if let Ok(ProjectStyleOverride::Pack { pack_id, .. }) =
            serde_json::from_str::<ProjectStyleOverride>(&raw_ov)
        {
            if pack_id == pack_ref {
                project_names.push(project_name);
            }
        }
    }

    Ok(StylePackDeleteImpact {
        pack_id: pack.id,
        name: pack.name,
        used_by_global,
        project_names,
    })
}

/// Atomically deletes a custom style pack while preserving effective styles:
/// - Global active binding keeps its `StyleConfig` and clears `active_pack_id`.
/// - Bound projects downgrade from `Pack` to `Custom { config }` with the pack's latest config.
pub fn delete(conn: &Connection, id: &str) -> AppResult<StylePackDeleteResult> {
    let pack = get(conn, id)?;
    let pack_ref = format!("{CUSTOM_PACK_PREFIX}{}", pack.id);
    let now = now_ms();

    let tx = conn.unchecked_transaction()?;
    let mut detached_global = false;
    if let Some(raw_global) = settings::get(&tx, settings::KEY_STYLE_PROFILE)? {
        if let Ok(mut profile) = serde_json::from_str::<StyleProfile>(&raw_global) {
            if profile.active_pack_id.as_deref() == Some(pack_ref.as_str()) {
                profile.active_pack_id = None;
                profile.config = pack.config.clone();
                settings::set(
                    &tx,
                    settings::KEY_STYLE_PROFILE,
                    &serde_json::to_string(&profile)?,
                )?;
                detached_global = true;
            }
        }
    }

    let project_rows: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT id, style_override_json FROM projects WHERE style_override_json IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut detached_project_count: u32 = 0;
    for (project_id, raw_ov) in project_rows {
        if let Ok(ProjectStyleOverride::Pack { pack_id, .. }) =
            serde_json::from_str::<ProjectStyleOverride>(&raw_ov)
        {
            if pack_id == pack_ref {
                let downgraded = ProjectStyleOverride::Custom {
                    config: pack.config.clone(),
                };
                tx.execute(
                    "UPDATE projects SET style_override_json = ?1, updated_at = ?2 WHERE id = ?3",
                    params![serde_json::to_string(&downgraded)?, now, project_id],
                )?;
                detached_project_count = detached_project_count.saturating_add(1);
            }
        }
    }

    tx.execute("DELETE FROM style_packs WHERE id = ?1", [&pack.id])?;
    tx.commit()?;

    Ok(StylePackDeleteResult {
        deleted_pack_id: pack.id,
        detached_global,
        detached_project_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        EmojiPolicy, ErrorKind, LanguageStyle, ReplyLanguage, RuntimePreferencesPatch, WorkStyle,
    };
    use crate::repo::test_conn;

    fn sample_input(name: &str) -> CustomStylePackInput {
        CustomStylePackInput {
            name: name.into(),
            description: "用于周报".into(),
            config: StyleConfig {
                language_style: LanguageStyle::Professional,
                work_style: WorkStyle::Structured,
                reply_language: ReplyLanguage::ZhCn,
                direct_conclusion: true,
                emoji_policy: EmojiPolicy::Minimal,
                extra_note: "按进展/阻塞/计划三段输出".into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn style_pack_crud_validation_sync_and_atomic_delete() {
        let conn = test_conn();

        // Rejects empty name or all-default config.
        assert_eq!(
            create(
                &conn,
                &CustomStylePackInput {
                    name: "   ".into(),
                    description: "".into(),
                    config: sample_input("x").config,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            create(
                &conn,
                &CustomStylePackInput {
                    name: "空风格".into(),
                    description: "".into(),
                    config: StyleConfig::default(),
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        let pack = create(&conn, &sample_input("周报汇报")).unwrap();
        assert_eq!(list(&conn).unwrap(), vec![pack.clone()]);

        // Duplicate name (case-insensitive) is rejected.
        assert_eq!(
            create(&conn, &sample_input(" 周报汇报 ")).unwrap_err().kind,
            ErrorKind::Invalid
        );

        // Bind global style and a project to this pack.
        let pack_ref = format!("custom:{}", pack.id);
        settings::update_runtime_preferences(
            &conn,
            &RuntimePreferencesPatch {
                style_profile: Some(StyleProfile {
                    active_pack_id: Some(pack_ref.clone()),
                    config: pack.config.clone(),
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let proj = crate::projects::repo::create(&conn, "季度复盘", None, None).unwrap();
        crate::projects::repo::update_style_override(
            &conn,
            &proj.id,
            Some(&ProjectStyleOverride::Pack {
                pack_id: pack_ref.clone(),
                snapshot: StyleConfig::default(),
            }),
        )
        .unwrap();

        // Updating pack syncs both global snapshot and project snapshot.
        let mut edited = sample_input("周报汇报");
        edited.config.reply_language = ReplyLanguage::En;
        let updated_pack = update(&conn, &pack.id, &edited).unwrap();
        assert_eq!(updated_pack.config.reply_language, ReplyLanguage::En);

        let global_after_update = settings::get_runtime_preferences(&conn).unwrap().style_profile;
        assert_eq!(
            global_after_update.active_pack_id.as_deref(),
            Some(pack_ref.as_str())
        );
        assert_eq!(global_after_update.config.reply_language, ReplyLanguage::En);

        let proj_after_update = crate::projects::repo::get_project(&conn, &proj.id).unwrap();
        assert_eq!(
            proj_after_update.style_override,
            Some(ProjectStyleOverride::Pack {
                pack_id: pack_ref.clone(),
                snapshot: updated_pack.config.clone(),
            })
        );

        // Impact accurately lists global and project references.
        let impact = delete_impact(&conn, &pack.id).unwrap();
        assert!(impact.used_by_global);
        assert_eq!(impact.project_names, vec!["季度复盘".to_owned()]);

        // Delete preserves effective config on global (detached) and downgrades project to Custom.
        let del = delete(&conn, &pack.id).unwrap();
        assert_eq!(del.deleted_pack_id, pack.id);
        assert!(del.detached_global);
        assert_eq!(del.detached_project_count, 1);
        assert!(list(&conn).unwrap().is_empty());

        let global_after_del = settings::get_runtime_preferences(&conn).unwrap().style_profile;
        assert_eq!(global_after_del.active_pack_id, None);
        assert_eq!(global_after_del.config, updated_pack.config);

        let proj_after_del = crate::projects::repo::get_project(&conn, &proj.id).unwrap();
        assert_eq!(
            proj_after_del.style_override,
            Some(ProjectStyleOverride::Custom {
                config: updated_pack.config,
            })
        );
    }

    #[test]
    fn validation_limits_missing_find_and_corrupt_rows() {
        let conn = test_conn();

        assert_eq!(find(&conn, "   ").unwrap(), None);
        assert_eq!(find(&conn, "missing").unwrap(), None);
        assert_eq!(get(&conn, "missing").unwrap_err().kind, ErrorKind::NotFound);

        let mut long_name = sample_input("x");
        long_name.name = "a".repeat(MAX_PACK_NAME_CHARS + 1);
        assert_eq!(create(&conn, &long_name).unwrap_err().kind, ErrorKind::Invalid);

        let mut long_desc = sample_input("ok");
        long_desc.description = "a".repeat(MAX_PACK_DESCRIPTION_CHARS + 1);
        assert_eq!(create(&conn, &long_desc).unwrap_err().kind, ErrorKind::Invalid);

        // Reaches the 30-pack cap and rejects the next create.
        for i in 0..MAX_STYLE_PACKS {
            create(&conn, &sample_input(&format!("pack-{i}"))).unwrap();
        }
        assert_eq!(
            create(&conn, &sample_input("pack-overflow"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        // Corrupt config JSON is surfaced as an internal conversion error.
        conn.execute(
            "INSERT INTO style_packs (id, name, description, config_json, created_at, updated_at)
             VALUES ('corrupt', 'Corrupt', '', '{bad', 1, 1)",
            [],
        )
        .unwrap();
        assert_eq!(list(&conn).unwrap_err().kind, ErrorKind::Internal);
        assert_eq!(find(&conn, "corrupt").unwrap_err().kind, ErrorKind::Internal);
    }

    #[test]
    fn update_and_delete_skip_unrelated_or_malformed_global_and_project_bindings() {
        let conn = test_conn();
        let pack = create(&conn, &sample_input("绑定")).unwrap();
        let pack_ref = format!("custom:{}", pack.id);
        let other_pack = create(&conn, &sample_input("其他包")).unwrap();
        let other_ref = format!("custom:{}", other_pack.id);

        // Global style JSON is malformed: update/delete must ignore it gracefully.
        settings::set(&conn, settings::KEY_STYLE_PROFILE, "{bad").unwrap();
        let p_custom = crate::projects::repo::create(&conn, "自定义项目", None, None).unwrap();
        crate::projects::repo::update_style_override(
            &conn,
            &p_custom.id,
            Some(&ProjectStyleOverride::Custom {
                config: StyleConfig::default(),
            }),
        )
        .unwrap();
        let p_other = crate::projects::repo::create(&conn, "其他包项目", None, None).unwrap();
        crate::projects::repo::update_style_override(
            &conn,
            &p_other.id,
            Some(&ProjectStyleOverride::Pack {
                pack_id: other_ref.clone(),
                snapshot: StyleConfig::default(),
            }),
        )
        .unwrap();
        let p_bad = crate::projects::repo::create(&conn, "损坏项目", None, None).unwrap();
        conn.execute(
            "UPDATE projects SET style_override_json = '{bad' WHERE id = ?1",
            [&p_bad.id],
        )
        .unwrap();
        let p_match = crate::projects::repo::create(&conn, "绑定项目", None, None).unwrap();
        crate::projects::repo::update_style_override(
            &conn,
            &p_match.id,
            Some(&ProjectStyleOverride::Pack {
                pack_id: pack_ref.clone(),
                snapshot: StyleConfig::default(),
            }),
        )
        .unwrap();

        let mut edited = sample_input("绑定");
        edited.config.reply_language = ReplyLanguage::En;
        let updated = update(&conn, &pack.id, &edited).unwrap();
        assert_eq!(updated.config.reply_language, ReplyLanguage::En);
        // Malformed global setting remains untouched; matching project snapshot was refreshed.
        assert_eq!(
            settings::get(&conn, settings::KEY_STYLE_PROFILE).unwrap().as_deref(),
            Some("{bad")
        );
        let matching = crate::projects::repo::get_project(&conn, &p_match.id).unwrap();
        assert_eq!(
            matching.style_override,
            Some(ProjectStyleOverride::Pack {
                pack_id: pack_ref.clone(),
                snapshot: updated.config.clone(),
            })
        );

        // A different active global bind and non-matching/malformed project rows are not flagged.
        settings::set(
            &conn,
            settings::KEY_STYLE_PROFILE,
            &serde_json::to_string(&StyleProfile {
                active_pack_id: Some(other_ref.clone()),
                config: StyleConfig::default(),
            })
            .unwrap(),
        )
        .unwrap();
        let impact = delete_impact(&conn, &pack.id).unwrap();
        assert!(!impact.used_by_global);
        assert_eq!(impact.project_names, vec!["绑定项目".to_owned()]);

        let deleted = delete(&conn, &pack.id).unwrap();
        assert_eq!(deleted.deleted_pack_id, pack.id);
        assert!(!deleted.detached_global);
        assert_eq!(deleted.detached_project_count, 1);
        // Global active binding remains on the other pack.
        let prefs = settings::get_runtime_preferences(&conn).unwrap();
        assert_eq!(
            prefs.style_profile.active_pack_id.as_deref(),
            Some(other_ref.as_str())
        );
    }
}

#[cfg(test)]
mod coverage_style_tests {
    use super::*;
    use crate::contract::{
        CustomStylePackInput, EmojiPolicy, ErrorKind, LanguageStyle, ProjectStyleOverride,
        ReplyLanguage, StyleConfig, WorkStyle,
    };
    use crate::repo::{settings, test_conn};

    fn sample_input(name: &str) -> CustomStylePackInput {
        CustomStylePackInput {
            name: name.into(),
            description: "用于周报".into(),
            config: StyleConfig {
                language_style: LanguageStyle::Professional,
                work_style: WorkStyle::Structured,
                reply_language: ReplyLanguage::ZhCn,
                direct_conclusion: true,
                emoji_policy: EmojiPolicy::Minimal,
                extra_note: "按进展/阻塞/计划三段输出".into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn update_sync_and_delete_error_branches_are_covered() {
        // 1. Global settings write failure while updating a bound pack.
        let conn = test_conn();
        let pack = create(&conn, &sample_input("周报同步")).unwrap();
        let pack_ref = format!("custom:{}", pack.id);
        settings::set(
            &conn,
            settings::KEY_STYLE_PROFILE,
            &serde_json::to_string(&StyleProfile {
                active_pack_id: Some(pack_ref.clone()),
                config: pack.config.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER abort_style_settings BEFORE UPDATE ON settings
             WHEN NEW.key = 'agent.styleProfile'
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        let mut edited = sample_input("周报同步");
        edited.config.reply_language = ReplyLanguage::En;
        assert!(update(&conn, &pack.id, &edited).is_err());
        conn.execute_batch("DROP TRIGGER abort_style_settings").unwrap();

        // 2. Project snapshot write failure while updating a bound pack.
        let project = crate::projects::repo::create(&conn, "项目同步", None, None).unwrap();
        crate::projects::repo::update_style_override(
            &conn,
            &project.id,
            Some(&ProjectStyleOverride::Pack {
                pack_id: pack_ref.clone(),
                snapshot: StyleConfig::default(),
            }),
        )
        .unwrap();
        conn.execute_batch(&format!(
            "CREATE TRIGGER abort_style_project BEFORE UPDATE ON projects
             WHEN NEW.id = '{}'
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            project.id
        ))
        .unwrap();
        assert!(update(&conn, &pack.id, &edited).is_err());
        conn.execute_batch("DROP TRIGGER abort_style_project").unwrap();

        // 3. Delete fails when detaching the global binding cannot be persisted.
        conn.execute_batch(
            "CREATE TRIGGER abort_style_delete_settings BEFORE UPDATE ON settings
             WHEN NEW.key = 'agent.styleProfile'
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        assert!(delete(&conn, &pack.id).is_err());
        conn.execute_batch("DROP TRIGGER abort_style_delete_settings").unwrap();

        // 4. A malformed global binding is ignored by delete (Err parse branch).
        settings::set(&conn, settings::KEY_STYLE_PROFILE, "{bad").unwrap();
        let deleted = delete(&conn, &pack.id).unwrap();
        assert!(!deleted.detached_global);
        assert_eq!(deleted.detached_project_count, 1);

        // 5. Delete fails when downgrading a bound project cannot be persisted.
        let conn2 = test_conn();
        let pack2 = create(&conn2, &sample_input("项目删除失败")).unwrap();
        let pack2_ref = format!("custom:{}", pack2.id);
        let project2 = crate::projects::repo::create(&conn2, "项目二", None, None).unwrap();
        crate::projects::repo::update_style_override(
            &conn2,
            &project2.id,
            Some(&ProjectStyleOverride::Pack {
                pack_id: pack2_ref,
                snapshot: StyleConfig::default(),
            }),
        )
        .unwrap();
        conn2
            .execute_batch(
                "CREATE TRIGGER abort_delete_project BEFORE UPDATE ON projects
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(delete(&conn2, &pack2.id).is_err());
        conn2.execute_batch("DROP TRIGGER abort_delete_project").unwrap();

        // Validation error helper still reports Invalid for empty names.
        assert_eq!(
            create(&conn2, &sample_input("   ")).unwrap_err().kind,
            ErrorKind::Invalid
        );

        // Updating a pack while the valid global binding points to another pack skips sync.
        let conn3 = test_conn();
        let pack3 = create(&conn3, &sample_input("非当前全局")).unwrap();
        settings::set(
            &conn3,
            settings::KEY_STYLE_PROFILE,
            &serde_json::to_string(&StyleProfile {
                active_pack_id: Some("custom:other-pack".into()),
                config: StyleConfig::default(),
            })
            .unwrap(),
        )
        .unwrap();
        let mut edited3 = sample_input("非当前全局");
        edited3.config.reply_language = ReplyLanguage::En;
        let updated3 = update(&conn3, &pack3.id, &edited3).unwrap();
        assert_eq!(updated3.config.reply_language, ReplyLanguage::En);
    }
}
