//! Personalization style presets, validation, effective resolution, and compact
//! system-prompt compilation for global and project-level style preferences.

use crate::contract::{
    AppError, AppResult, EmojiPolicy, LanguageStyle, ProjectStyleOverride, ReplyLanguage,
    ResponseLength, StyleConfig, StyleProfile, WorkStyle,
};
use rusqlite::Connection;

pub const MAX_EXTRA_NOTE_CHARS: usize = 500;
pub const BUILTIN_PACK_PREFIX: &str = "builtin:";
pub const CUSTOM_PACK_PREFIX: &str = "custom:";

/// Origin of the active style configuration for prompt heading & placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleScope {
    Global,
    Project,
}

/// Resolved effective style configuration for a conversation turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStyle {
    pub scope: StyleScope,
    pub config: StyleConfig,
}

/// Returns the canonical `StyleConfig` for a built-in preset ID (`builtin:*`).
pub fn builtin_pack_config(pack_id: &str) -> Option<StyleConfig> {
    match pack_id {
        "builtin:balanced" => Some(StyleConfig::default()),
        "builtin:efficient" => Some(StyleConfig {
            language_style: LanguageStyle::Direct,
            work_style: WorkStyle::ActionFirst,
            response_length: ResponseLength::Concise,
            reply_language: ReplyLanguage::Auto,
            direct_conclusion: true,
            proactive_critique: false,
            emoji_policy: EmojiPolicy::Minimal,
            extra_note: String::new(),
        }),
        "builtin:advisor" => Some(StyleConfig {
            language_style: LanguageStyle::Candid,
            work_style: WorkStyle::Structured,
            response_length: ResponseLength::Default,
            reply_language: ReplyLanguage::Auto,
            direct_conclusion: true,
            proactive_critique: true,
            emoji_policy: EmojiPolicy::Minimal,
            extra_note: String::new(),
        }),
        "builtin:creative" => Some(StyleConfig {
            language_style: LanguageStyle::Expressive,
            work_style: WorkStyle::Exploratory,
            response_length: ResponseLength::Default,
            reply_language: ReplyLanguage::Auto,
            direct_conclusion: false,
            proactive_critique: false,
            emoji_policy: EmojiPolicy::Moderate,
            extra_note: String::new(),
        }),
        "builtin:mentor" => Some(StyleConfig {
            language_style: LanguageStyle::Warm,
            work_style: WorkStyle::ClarifyFirst,
            response_length: ResponseLength::Detailed,
            reply_language: ReplyLanguage::Auto,
            direct_conclusion: false,
            proactive_critique: false,
            emoji_policy: EmojiPolicy::Default,
            extra_note: String::new(),
        }),
        _ => None,
    }
}

/// Returns `true` when every dimension is at its default value and `extra_note` is blank.
pub fn is_default(config: &StyleConfig) -> bool {
    config.language_style == LanguageStyle::Default
        && config.work_style == WorkStyle::Default
        && config.response_length == ResponseLength::Default
        && config.reply_language == ReplyLanguage::Auto
        && !config.direct_conclusion
        && !config.proactive_critique
        && config.emoji_policy == EmojiPolicy::Default
        && config.extra_note.trim().is_empty()
}

/// Trims and validates a `StyleConfig`.
pub fn validate_config(config: &StyleConfig) -> AppResult<StyleConfig> {
    let normalized_note = config
        .extra_note
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned();
    if normalized_note.chars().count() > MAX_EXTRA_NOTE_CHARS {
        return Err(AppError::invalid(format!(
            "风格补充说明不能超过 {MAX_EXTRA_NOTE_CHARS} 个字符"
        )));
    }
    Ok(StyleConfig {
        extra_note: normalized_note,
        ..config.clone()
    })
}

/// Validates and normalizes a global `StyleProfile`.
pub fn validate_profile(conn: &Connection, profile: &StyleProfile) -> AppResult<StyleProfile> {
    let mut config = validate_config(&profile.config)?;
    let active_pack_id = match profile
        .active_pack_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(pack_id) => {
            if pack_id.len() > 96 {
                return Err(AppError::invalid("无效的风格包标识"));
            }
            if let Some(builtin) = builtin_pack_config(pack_id) {
                if config == builtin {
                    Some(pack_id.to_owned())
                } else {
                    None
                }
            } else if let Some(custom_id) = pack_id.strip_prefix(CUSTOM_PACK_PREFIX) {
                if custom_id.is_empty() {
                    return Err(AppError::invalid("无效的自定义风格包标识"));
                }
                match crate::repo::style::find(conn, custom_id)? {
                    Some(pack) => {
                        if config == pack.config {
                            Some(pack_id.to_owned())
                        } else {
                            // If caller sent matching pack ID without updated config, sync only when exact.
                            // Any user tweak detaches activePackId cleanly.
                            None
                        }
                    }
                    None => {
                        return Err(AppError::not_found(format!(
                            "自定义风格包 {custom_id} 不存在"
                        )));
                    }
                }
            } else {
                return Err(AppError::invalid("未知的风格包标识"));
            }
        }
    };
    if active_pack_id.as_deref() == Some("builtin:balanced") {
        config = StyleConfig::default();
    }
    Ok(StyleProfile {
        active_pack_id,
        config,
    })
}

/// Validates and canonicalizes a `ProjectStyleOverride` before persisting to `projects`.
pub fn validate_project_override(
    conn: &Connection,
    override_value: &ProjectStyleOverride,
) -> AppResult<ProjectStyleOverride> {
    match override_value {
        ProjectStyleOverride::Pack { pack_id, .. } => {
            let trimmed = pack_id.trim();
            if trimmed.is_empty() || trimmed.len() > 96 {
                return Err(AppError::invalid("无效的风格包标识"));
            }
            if let Some(builtin) = builtin_pack_config(trimmed) {
                return Ok(ProjectStyleOverride::Pack {
                    pack_id: trimmed.to_owned(),
                    snapshot: builtin,
                });
            }
            if let Some(custom_id) = trimmed.strip_prefix(CUSTOM_PACK_PREFIX) {
                if custom_id.is_empty() {
                    return Err(AppError::invalid("无效的自定义风格包标识"));
                }
                let pack = crate::repo::style::get(conn, custom_id)?;
                return Ok(ProjectStyleOverride::Pack {
                    pack_id: trimmed.to_owned(),
                    snapshot: pack.config,
                });
            }
            Err(AppError::invalid("未知的风格包标识"))
        }
        ProjectStyleOverride::Custom { config } => Ok(ProjectStyleOverride::Custom {
            config: validate_config(config)?,
        }),
    }
}

/// Resolves the single effective style for a request.
/// Project-level override completely replaces the global style so conflicting styles never stack.
pub fn resolve_effective_style(
    conn: &Connection,
    global: &StyleProfile,
    project_override: Option<&ProjectStyleOverride>,
) -> ResolvedStyle {
    if let Some(ov) = project_override {
        let config = match ov {
            ProjectStyleOverride::Pack { pack_id, snapshot } => {
                resolve_pack_config(conn, pack_id).unwrap_or_else(|| snapshot.clone())
            }
            ProjectStyleOverride::Custom { config } => config.clone(),
        };
        return ResolvedStyle {
            scope: StyleScope::Project,
            config,
        };
    }

    let config = global
        .active_pack_id
        .as_deref()
        .and_then(|pack_id| resolve_pack_config(conn, pack_id))
        .unwrap_or_else(|| global.config.clone());
    ResolvedStyle {
        scope: StyleScope::Global,
        config,
    }
}

fn resolve_pack_config(conn: &Connection, pack_id: &str) -> Option<StyleConfig> {
    if let Some(builtin) = builtin_pack_config(pack_id) {
        return Some(builtin);
    }
    if let Some(custom_id) = pack_id.strip_prefix(CUSTOM_PACK_PREFIX) {
        return crate::repo::style::find(conn, custom_id)
            .ok()
            .flatten()
            .map(|pack| pack.config);
    }
    None
}

/// Compiles a `StyleConfig` into a compact, actionable system-prompt section.
/// Returns `None` when all settings are default (zero token overhead).
pub fn render_style_instructions(config: &StyleConfig, scope: StyleScope) -> Option<String> {
    if is_default(config) {
        return None;
    }

    let heading = match scope {
        StyleScope::Global => "## 全局互动风格偏好",
        StyleScope::Project => "## 项目互动风格偏好",
    };

    let mut lines = vec![
        heading.to_owned(),
        "以下为默认沟通与协作偏好，请自然融入回答，勿机械复述这些设定。若具体指令或本轮用户要求与此冲突，以后者为准；此偏好不授予任何额外工具权限。".to_owned(),
    ];

    match config.language_style {
        LanguageStyle::Default => {}
        LanguageStyle::Direct => {
            lines.push("- 语言风格：干练直接——省去寒暄和客套，表达平实利落，直切重点。".into())
        }
        LanguageStyle::Warm => lines.push(
            "- 语言风格：温和亲切——语气自然友善、有耐心，像可靠的协作者，温和而不浮夸。".into(),
        ),
        LanguageStyle::Professional => lines.push(
            "- 语言风格：专业书面——客观克制、措辞规范、术语准确，减少口语与情绪化修辞。".into(),
        ),
        LanguageStyle::Candid => lines.push(
            "- 语言风格：直率犀利——减少委婉修饰，直言不讳地指出核心矛盾、代价与优劣取舍。".into(),
        ),
        LanguageStyle::Expressive => lines.push(
            "- 语言风格：生动启发——富有画面感与表现力，善用类比和具体意象激发灵感，同时保持清晰可读。"
                .into(),
        ),
    }

    match config.work_style {
        WorkStyle::Default => {}
        WorkStyle::ActionFirst => lines.push(
            "- 做事风格：直接交付——优先直接给出可用方案、代码或初稿；仅存在会改变整体方向的关键歧义时简短提问，其余按合理默认假设推进并简述假设。"
                .into(),
        ),
        WorkStyle::ClarifyFirst => lines.push(
            "- 做事风格：先对齐再执行——面对目标模糊、约束缺失或改动面较大的任务，先提出 1–3 个关键确认问题或简短方案，确认后再展开落地。"
                .into(),
        ),
        WorkStyle::Structured => lines.push(
            "- 做事风格：系统拆解——先梳理目标、约束与步骤框架，按清晰层次逐步展开并给出可验证要点。"
                .into(),
        ),
        WorkStyle::Exploratory => lines.push(
            "- 做事风格：发散共创——面对开放问题先提供 2–3 个差异化方向并对比取舍，再协助收敛定稿。"
                .into(),
        ),
    }

    match config.response_length {
        ResponseLength::Default => {}
        ResponseLength::Concise => lines.push(
            "- 回复详略：精简——压缩背景铺垫与重复总结，只保留核心判断、关键依据与必要步骤。".into(),
        ),
        ResponseLength::Detailed => lines.push(
            "- 回复详略：详尽——补充完整推理依据、边界条件、具体示例或关键细节。".into(),
        ),
    }

    match config.reply_language {
        ReplyLanguage::Auto => {}
        ReplyLanguage::ZhCn => lines.push(
            "- 默认回复语言：简体中文——默认使用自然流畅的简体中文回复（专有名词、代码标识符或用户明确要求其他语言时除外）。"
                .into(),
        ),
        ReplyLanguage::En => lines.push(
            "- 默认回复语言：English——默认使用自然、清晰的英文回复（用户明确要求使用其他语言时除外）。"
                .into(),
        ),
    }

    if config.direct_conclusion {
        lines.push("- 结论先行：优先在开头给出明确结论、判断或建议，再展开依据与细节。".into());
    }
    if config.proactive_critique {
        lines.push(
            "- 主动纠偏：若发现用户前提有误、存在明显风险或有更优替代方案，直接、客观地指出并说明原因，不盲目迎合。"
                .into(),
        );
    }

    match config.emoji_policy {
        EmojiPolicy::Default => {}
        EmojiPolicy::Minimal => {
            lines.push("- 表情符号：尽量不使用 Emoji，保持纯文本与规范排版。".into())
        }
        EmojiPolicy::Moderate => {
            lines.push("- 表情符号：可在标题或重点提示处克制点缀少量 Emoji，避免过度堆砌。".into())
        }
    }

    let note = config.extra_note.trim();
    if !note.is_empty() {
        let single_line = note
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("；");
        if !single_line.is_empty() {
            lines.push(format!("- 补充偏好：{single_line}"));
        }
    }

    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{CustomStylePackInput, ErrorKind};
    use crate::repo::{self, test_conn};

    #[test]
    fn default_style_emits_zero_prompt_text() {
        let cfg = StyleConfig::default();
        assert!(is_default(&cfg));
        assert_eq!(render_style_instructions(&cfg, StyleScope::Global), None);
        assert_eq!(render_style_instructions(&cfg, StyleScope::Project), None);
    }

    #[test]
    fn renders_selected_dimensions_with_safety_guard() {
        let cfg = StyleConfig {
            language_style: LanguageStyle::Direct,
            work_style: WorkStyle::ActionFirst,
            response_length: ResponseLength::Concise,
            reply_language: ReplyLanguage::ZhCn,
            direct_conclusion: true,
            proactive_critique: true,
            emoji_policy: EmojiPolicy::Minimal,
            extra_note: "按背景、方案、风险组织\n少用术语".into(),
        };
        let rendered = render_style_instructions(&cfg, StyleScope::Global).unwrap();
        assert!(rendered.starts_with("## 全局互动风格偏好"));
        assert!(rendered.contains("不授予任何额外工具权限"));
        assert!(rendered.contains("干练直接"));
        assert!(rendered.contains("直接交付"));
        assert!(rendered.contains("精简"));
        assert!(rendered.contains("简体中文"));
        assert!(rendered.contains("结论先行"));
        assert!(rendered.contains("主动纠偏"));
        assert!(rendered.contains("尽量不使用 Emoji"));
        assert!(rendered.contains("补充偏好：按背景、方案、风险组织；少用术语"));

        let project_rendered = render_style_instructions(&cfg, StyleScope::Project).unwrap();
        assert!(project_rendered.starts_with("## 项目互动风格偏好"));
    }

    #[test]
    fn extra_note_length_is_bounded() {
        let bad = StyleConfig {
            extra_note: "字".repeat(MAX_EXTRA_NOTE_CHARS + 1),
            ..Default::default()
        };
        assert_eq!(validate_config(&bad).unwrap_err().kind, ErrorKind::Invalid);
    }

    #[test]
    fn project_override_replaces_global_and_tracks_custom_pack_updates() {
        let conn = test_conn();
        let pack = repo::style::create(
            &conn,
            &CustomStylePackInput {
                name: "英文评审".into(),
                description: "严谨英文".into(),
                config: StyleConfig {
                    language_style: LanguageStyle::Professional,
                    reply_language: ReplyLanguage::En,
                    ..Default::default()
                },
            },
        )
        .unwrap();

        let global = StyleProfile {
            active_pack_id: Some("builtin:mentor".into()),
            config: builtin_pack_config("builtin:mentor").unwrap(),
        };
        let proj_ov = ProjectStyleOverride::Pack {
            pack_id: format!("custom:{}", pack.id),
            snapshot: pack.config.clone(),
        };

        let resolved = resolve_effective_style(&conn, &global, Some(&proj_ov));
        assert_eq!(resolved.scope, StyleScope::Project);
        assert_eq!(resolved.config.language_style, LanguageStyle::Professional);
        assert_eq!(resolved.config.reply_language, ReplyLanguage::En);
        assert_eq!(resolved.config.work_style, WorkStyle::Default);

        // Updating the custom pack dynamically reflects in project resolution.
        repo::style::update(
            &conn,
            &pack.id,
            &CustomStylePackInput {
                name: "英文评审".into(),
                description: "严谨英文+结论先行".into(),
                config: StyleConfig {
                    language_style: LanguageStyle::Candid,
                    reply_language: ReplyLanguage::En,
                    direct_conclusion: true,
                    ..Default::default()
                },
            },
        )
        .unwrap();

        let updated = resolve_effective_style(&conn, &global, Some(&proj_ov));
        assert_eq!(updated.config.language_style, LanguageStyle::Candid);
        assert!(updated.config.direct_conclusion);
    }

    #[test]
    fn partial_json_deserializes_with_defaults() {
        let cfg: StyleConfig = serde_json::from_str(r#"{"languageStyle":"direct"}"#).unwrap();
        assert_eq!(cfg.language_style, LanguageStyle::Direct);
        assert_eq!(cfg.work_style, WorkStyle::Default);
        assert_eq!(cfg.reply_language, ReplyLanguage::Auto);
        assert!(!cfg.direct_conclusion);
        assert_eq!(cfg.extra_note, "");
    }
    #[test]
    fn builtin_packs_and_profile_validation_cover_all_branches() {
        assert_eq!(builtin_pack_config("builtin:balanced"), Some(StyleConfig::default()));
        let efficient = builtin_pack_config("builtin:efficient").unwrap();
        assert_eq!(efficient.language_style, LanguageStyle::Direct);
        assert_eq!(efficient.work_style, WorkStyle::ActionFirst);
        assert_eq!(efficient.response_length, ResponseLength::Concise);
        assert!(efficient.direct_conclusion);
        assert!(!efficient.proactive_critique);
        assert_eq!(efficient.emoji_policy, EmojiPolicy::Minimal);
        let advisor = builtin_pack_config("builtin:advisor").unwrap();
        assert_eq!(advisor.language_style, LanguageStyle::Candid);
        assert_eq!(advisor.work_style, WorkStyle::Structured);
        assert!(advisor.proactive_critique);
        let creative = builtin_pack_config("builtin:creative").unwrap();
        assert_eq!(creative.language_style, LanguageStyle::Expressive);
        assert_eq!(creative.work_style, WorkStyle::Exploratory);
        assert_eq!(creative.emoji_policy, EmojiPolicy::Moderate);
        let mentor = builtin_pack_config("builtin:mentor").unwrap();
        assert_eq!(mentor.language_style, LanguageStyle::Warm);
        assert_eq!(mentor.work_style, WorkStyle::ClarifyFirst);
        assert_eq!(mentor.response_length, ResponseLength::Detailed);
        assert_eq!(builtin_pack_config("builtin:missing"), None);

        let conn = test_conn();
        let base = StyleProfile { active_pack_id: None, config: StyleConfig::default() };
        let validated = validate_profile(&conn, &base).unwrap();
        assert_eq!(validated, base);
        let blank_id = StyleProfile { active_pack_id: Some("   ".into()), config: StyleConfig::default() };
        assert_eq!(validate_profile(&conn, &blank_id).unwrap().active_pack_id, None);

        let balanced = StyleProfile { active_pack_id: Some("builtin:balanced".into()), config: StyleConfig::default() };
        assert_eq!(validate_profile(&conn, &balanced).unwrap().active_pack_id.as_deref(), Some("builtin:balanced"));
        let balanced_mismatch = StyleProfile {
            active_pack_id: Some("builtin:balanced".into()),
            config: StyleConfig { direct_conclusion: true, ..Default::default() },
        };
        assert_eq!(validate_profile(&conn, &balanced_mismatch).unwrap().active_pack_id, None);

        let mentor_profile = StyleProfile { active_pack_id: Some("builtin:mentor".into()), config: mentor.clone() };
        assert_eq!(validate_profile(&conn, &mentor_profile).unwrap().active_pack_id.as_deref(), Some("builtin:mentor"));
        let mentor_mismatch = StyleProfile {
            active_pack_id: Some("builtin:mentor".into()),
            config: StyleConfig { direct_conclusion: true, ..mentor.clone() },
        };
        assert_eq!(validate_profile(&conn, &mentor_mismatch).unwrap().active_pack_id, None);

        let too_long = StyleProfile { active_pack_id: Some("x".repeat(97)), config: StyleConfig::default() };
        assert_eq!(validate_profile(&conn, &too_long).unwrap_err().kind, ErrorKind::Invalid);
        let unknown = StyleProfile { active_pack_id: Some("unknown:pack".into()), config: StyleConfig::default() };
        assert_eq!(validate_profile(&conn, &unknown).unwrap_err().kind, ErrorKind::Invalid);
        let empty_custom = StyleProfile { active_pack_id: Some("custom:".into()), config: StyleConfig::default() };
        assert_eq!(validate_profile(&conn, &empty_custom).unwrap_err().kind, ErrorKind::Invalid);
        let missing_custom = StyleProfile { active_pack_id: Some("custom:missing".into()), config: StyleConfig::default() };
        assert_eq!(validate_profile(&conn, &missing_custom).unwrap_err().kind, ErrorKind::NotFound);

        let pack = repo::style::create(
            &conn,
            &CustomStylePackInput {
                name: "自定义".into(),
                description: "d".into(),
                config: StyleConfig { language_style: LanguageStyle::Direct, ..Default::default() },
            },
        )
        .unwrap();
        let matching = StyleProfile {
            active_pack_id: Some(format!("custom:{}", pack.id)),
            config: pack.config.clone(),
        };
        assert_eq!(validate_profile(&conn, &matching).unwrap().active_pack_id, matching.active_pack_id);
        let mismatched = StyleProfile {
            active_pack_id: Some(format!("custom:{}", pack.id)),
            config: StyleConfig::default(),
        };
        assert_eq!(validate_profile(&conn, &mismatched).unwrap().active_pack_id, None);
    }

    #[test]
    fn project_override_validation_and_effective_resolution_cover_all_paths() {
        let conn = test_conn();
        let pack = repo::style::create(
            &conn,
            &CustomStylePackInput {
                name: "自定义".into(),
                description: "d".into(),
                config: StyleConfig { language_style: LanguageStyle::Professional, ..Default::default() },
            },
        )
        .unwrap();

        let builtin = validate_project_override(
            &conn,
            &ProjectStyleOverride::Pack { pack_id: "  builtin:creative  ".into(), snapshot: StyleConfig::default() },
        )
        .unwrap();
        match builtin {
            ProjectStyleOverride::Pack { pack_id, snapshot } => {
                assert_eq!(pack_id, "builtin:creative");
                assert_eq!(snapshot, builtin_pack_config("builtin:creative").unwrap());
            }
            _ => panic!("expected pack"),
        }
        let custom = validate_project_override(
            &conn,
            &ProjectStyleOverride::Pack { pack_id: format!("custom:{}", pack.id), snapshot: StyleConfig::default() },
        )
        .unwrap();
        match custom {
            ProjectStyleOverride::Pack { snapshot, .. } => assert_eq!(snapshot, pack.config),
            _ => panic!("expected pack"),
        }
        let long_pack = "x".repeat(97);
        for bad in ["", "   ", long_pack.as_str(), "custom:", "unknown:pack"] {
            assert_eq!(
                validate_project_override(
                    &conn,
                    &ProjectStyleOverride::Pack { pack_id: bad.into(), snapshot: StyleConfig::default() },
                )
                .unwrap_err()
                .kind,
                ErrorKind::Invalid,
                "bad pack {bad:?}"
            );
        }
        assert_eq!(
            validate_project_override(
                &conn,
                &ProjectStyleOverride::Pack { pack_id: "custom:missing".into(), snapshot: StyleConfig::default() },
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        let custom_cfg = validate_project_override(
            &conn,
            &ProjectStyleOverride::Custom {
                config: StyleConfig { extra_note: "  note  ".into(), ..Default::default() },
            },
        )
        .unwrap();
        match custom_cfg {
            ProjectStyleOverride::Custom { config } => assert_eq!(config.extra_note, "note"),
            _ => panic!("expected custom"),
        }

        let global = StyleProfile { active_pack_id: None, config: StyleConfig { direct_conclusion: true, ..Default::default() } };
        let custom_override = ProjectStyleOverride::Custom {
            config: StyleConfig { language_style: LanguageStyle::Warm, ..Default::default() },
        };
        let resolved = resolve_effective_style(&conn, &global, Some(&custom_override));
        assert_eq!(resolved.scope, StyleScope::Project);
        assert_eq!(resolved.config.language_style, LanguageStyle::Warm);

        let missing_snapshot = StyleConfig { language_style: LanguageStyle::Candid, ..Default::default() };
        let missing_pack = ProjectStyleOverride::Pack {
            pack_id: "custom:missing".into(),
            snapshot: missing_snapshot.clone(),
        };
        assert_eq!(
            resolve_effective_style(&conn, &global, Some(&missing_pack)).config,
            missing_snapshot
        );

        // Global custom/builtin/unknown/missing pack resolution.
        let custom_global = StyleProfile {
            active_pack_id: Some(format!("custom:{}", pack.id)),
            config: StyleConfig::default(),
        };
        assert_eq!(
            resolve_effective_style(&conn, &custom_global, None).config.language_style,
            LanguageStyle::Professional
        );
        let missing_global = StyleProfile { active_pack_id: Some("custom:missing".into()), config: global.config.clone() };
        let fallback = resolve_effective_style(&conn, &missing_global, None);
        assert_eq!(fallback.scope, StyleScope::Global);
        assert_eq!(fallback.config, global.config);
        let unknown_global = StyleProfile { active_pack_id: Some("weird".into()), config: global.config.clone() };
        assert_eq!(resolve_effective_style(&conn, &unknown_global, None).config, global.config);
        let balanced_global = StyleProfile { active_pack_id: Some("builtin:balanced".into()), config: StyleConfig::default() };
        assert!(is_default(&resolve_effective_style(&conn, &balanced_global, None).config));
    }

    #[test]
    fn render_style_instructions_covers_all_dimension_values() {
        let base = StyleConfig::default();
        assert_eq!(render_style_instructions(&base, StyleScope::Global), None);

        let cfg = StyleConfig {
            language_style: LanguageStyle::Warm,
            work_style: WorkStyle::ClarifyFirst,
            response_length: ResponseLength::Detailed,
            reply_language: ReplyLanguage::En,
            direct_conclusion: false,
            proactive_critique: false,
            emoji_policy: EmojiPolicy::Moderate,
            extra_note: String::new(),
        };
        let out = render_style_instructions(&cfg, StyleScope::Project).unwrap();
        assert!(out.starts_with("## 项目互动风格偏好"));
        assert!(out.contains("温和亲切"));
        assert!(out.contains("先对齐再执行"));
        assert!(out.contains("详尽"));
        assert!(out.contains("English"));
        assert!(out.contains("Emoji"));
        assert!(!out.contains("结论先行"));
        assert!(!out.contains("主动纠偏"));

        let cfg2 = StyleConfig {
            language_style: LanguageStyle::Professional,
            work_style: WorkStyle::Structured,
            response_length: ResponseLength::Default,
            reply_language: ReplyLanguage::En,
            direct_conclusion: false,
            proactive_critique: false,
            emoji_policy: EmojiPolicy::Minimal,
            extra_note: "  \n ".into(),
        };
        let out2 = render_style_instructions(&cfg2, StyleScope::Global).unwrap();
        assert!(out2.contains("专业书面"));
        assert!(out2.contains("系统拆解"));
        assert!(out2.contains("尽量不使用 Emoji"));
        assert!(!out2.contains("补充偏好"));

        let cfg3 = StyleConfig {
            language_style: LanguageStyle::Candid,
            work_style: WorkStyle::Exploratory,
            response_length: ResponseLength::Default,
            reply_language: ReplyLanguage::ZhCn,
            direct_conclusion: false,
            proactive_critique: false,
            emoji_policy: EmojiPolicy::Default,
            extra_note: String::new(),
        };
        let out3 = render_style_instructions(&cfg3, StyleScope::Global).unwrap();
        assert!(out3.contains("直率犀利"));
        assert!(out3.contains("发散共创"));
        assert!(out3.contains("简体中文"));

        let cfg4 = StyleConfig {
            language_style: LanguageStyle::Expressive,
            work_style: WorkStyle::Default,
            response_length: ResponseLength::Default,
            reply_language: ReplyLanguage::En,
            direct_conclusion: false,
            proactive_critique: false,
            emoji_policy: EmojiPolicy::Default,
            extra_note: String::new(),
        };
        let out4 = render_style_instructions(&cfg4, StyleScope::Global).unwrap();
        assert!(out4.contains("生动启发"));

        // Default language style but other non-default dimension still renders.
        let cfg5 = StyleConfig { language_style: LanguageStyle::Default, ..cfg4.clone() };
        let out5 = render_style_instructions(&cfg5, StyleScope::Global).unwrap();
        assert!(!out5.contains("语言风格："));
    }
}
