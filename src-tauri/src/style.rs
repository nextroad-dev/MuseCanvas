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
}
