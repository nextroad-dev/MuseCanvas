//! Pure prompt composition helpers for the single built-in Agent runtime.
//!
//! Composition order (strictly preserved; NO custom assistants):
//!   global preferences -> project instructions -> conversation mode
//!
//! Built-in runtime rules, tool skills, and tool approval requirements are
//! composed strictly outside user instructions and can NEVER be overridden
//! or cleared by `SystemPromptMode::Replace` or `SystemPromptMode::Empty`.

use crate::contract::SystemPromptMode;

/// Snapshot of the active project instruction revision participating in a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInstructionRef {
    pub revision_id: String,
    pub revision: u32,
    pub content: String,
}

/// Result of composing user-level instructions across global, project, and conversation scopes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposedUserInstructions {
    /// Combined user instruction text, or `None` when empty or explicitly cleared.
    pub text: Option<String>,
    /// The project instruction revision ID that actually contributed to `text`.
    /// `None` when the conversation is independent, project instructions are blank,
    /// or the conversation mode (`replace` / `empty`) overrode them.
    pub project_instruction_revision_id: Option<String>,
    /// The sequential revision number matching `project_instruction_revision_id`.
    pub project_instruction_revision: Option<u32>,
    /// Whether an existing non-empty project instruction was overridden by `replace` or `empty`.
    pub overrode_project_instructions: bool,
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|s| !s.trim().is_empty())
}

/// Composes user instructions in exact order:
/// 1. `global_instructions`
/// 2. `project_instruction` (current revision of the conversation's project, if any)
/// 3. `conversation_mode` + `conversation_override`
///
/// Semantics of `conversation_mode`:
/// - `Inherit`: global + project (blank parts omitted)
/// - `Append`: global + project + conversation override (blank parts omitted)
/// - `Replace`: ONLY conversation override (replaces global and project user instructions)
/// - `Empty`: `None` (suppresses all user instructions: global, project, and conversation)
pub fn compose_user_instructions(
    global_instructions: &str,
    project_instruction: Option<&ProjectInstructionRef>,
    conversation_mode: SystemPromptMode,
    conversation_override: Option<&str>,
) -> ComposedUserInstructions {
    compose_user_instructions_with_style(
        None,
        global_instructions,
        None,
        project_instruction,
        conversation_mode,
        conversation_override,
    )
}

/// Composes user instructions together with an optional structured style block:
/// - Global style (when not overridden by project) comes before `global_instructions`.
/// - Project style override comes after `global_instructions` and before `project_instruction`.
/// - `Replace` and `Empty` modes suppress both global and project style blocks just like
///   their corresponding user instruction layers.
pub fn compose_user_instructions_with_style(
    global_style: Option<&str>,
    global_instructions: &str,
    project_style: Option<&str>,
    project_instruction: Option<&ProjectInstructionRef>,
    conversation_mode: SystemPromptMode,
    conversation_override: Option<&str>,
) -> ComposedUserInstructions {
    let g_style = non_blank(global_style);
    let global = non_blank(Some(global_instructions));
    let p_style = non_blank(project_style);
    let project_text = project_instruction.and_then(|p| non_blank(Some(p.content.as_str())));
    let conv_text = non_blank(conversation_override);

    match conversation_mode {
        SystemPromptMode::Empty => ComposedUserInstructions {
            text: None,
            project_instruction_revision_id: None,
            project_instruction_revision: None,
            overrode_project_instructions: project_text.is_some(),
        },
        SystemPromptMode::Replace => ComposedUserInstructions {
            text: conv_text.map(str::to_owned),
            project_instruction_revision_id: None,
            project_instruction_revision: None,
            overrode_project_instructions: project_text.is_some(),
        },
        SystemPromptMode::Inherit => {
            let text = join_non_empty(&[g_style, global, p_style, project_text]);
            let (rev_id, rev_num) = project_ref_if_active(project_instruction, project_text);
            ComposedUserInstructions {
                text,
                project_instruction_revision_id: rev_id,
                project_instruction_revision: rev_num,
                overrode_project_instructions: false,
            }
        }
        SystemPromptMode::Append => {
            let text = join_non_empty(&[g_style, global, p_style, project_text, conv_text]);
            let (rev_id, rev_num) = project_ref_if_active(project_instruction, project_text);
            ComposedUserInstructions {
                text,
                project_instruction_revision_id: rev_id,
                project_instruction_revision: rev_num,
                overrode_project_instructions: false,
            }
        }
    }
}

/// Appends built-in runtime rules/skills strictly AFTER user instructions so
/// user `replace` / `empty` modes can NEVER strip or override built-in rules or
/// tool approval boundaries.
pub fn attach_builtin_rules(
    user_instructions: Option<String>,
    builtin_rules: &[&str],
) -> Option<String> {
    let mut parts: Vec<&str> = Vec::with_capacity(builtin_rules.len() + 1);
    if let Some(user) = user_instructions.as_deref() {
        if !user.trim().is_empty() {
            parts.push(user);
        }
    }
    for rule in builtin_rules {
        if !rule.trim().is_empty() {
            parts.push(*rule);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

fn project_ref_if_active(
    project_instruction: Option<&ProjectInstructionRef>,
    project_text: Option<&str>,
) -> (Option<String>, Option<u32>) {
    if project_text.is_some() {
        if let Some(p) = project_instruction {
            return (Some(p.revision_id.clone()), Some(p.revision));
        }
    }
    (None, None)
}

fn join_non_empty(parts: &[Option<&str>]) -> Option<String> {
    let collected: Vec<&str> = parts.iter().copied().flatten().collect();
    if collected.is_empty() {
        None
    } else {
        Some(collected.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proj(rev: u32, content: &str) -> ProjectInstructionRef {
        ProjectInstructionRef {
            revision_id: format!("rev-{rev}"),
            revision: rev,
            content: content.to_owned(),
        }
    }

    #[test]
    fn order_is_global_then_project_then_conversation() {
        let p = proj(2, "PROJECT RULE");
        let res = compose_user_instructions(
            "GLOBAL RULE",
            Some(&p),
            SystemPromptMode::Append,
            Some("CONV RULE"),
        );
        assert_eq!(
            res.text.as_deref(),
            Some("GLOBAL RULE\n\nPROJECT RULE\n\nCONV RULE")
        );
        assert_eq!(res.project_instruction_revision_id.as_deref(), Some("rev-2"));
        assert_eq!(res.project_instruction_revision, Some(2));
        assert!(!res.overrode_project_instructions);
    }

    #[test]
    fn inherit_combines_global_and_project_only() {
        let p = proj(1, "PROJECT ONLY");
        let res = compose_user_instructions(
            "GLOBAL",
            Some(&p),
            SystemPromptMode::Inherit,
            Some("ignored stale override"),
        );
        assert_eq!(res.text.as_deref(), Some("GLOBAL\n\nPROJECT ONLY"));
        assert_eq!(res.project_instruction_revision_id.as_deref(), Some("rev-1"));
        assert_eq!(res.project_instruction_revision, Some(1));
    }

    #[test]
    fn independent_conversation_uses_global_and_mode() {
        let res = compose_user_instructions(
            "GLOBAL",
            None,
            SystemPromptMode::Append,
            Some("CONV"),
        );
        assert_eq!(res.text.as_deref(), Some("GLOBAL\n\nCONV"));
        assert_eq!(res.project_instruction_revision_id, None);
        assert_eq!(res.project_instruction_revision, None);
        assert!(!res.overrode_project_instructions);
    }

    #[test]
    fn replace_overrides_global_and_project_but_preserves_builtin_rules() {
        let p = proj(3, "PROJECT RULE");
        let res = compose_user_instructions(
            "GLOBAL RULE",
            Some(&p),
            SystemPromptMode::Replace,
            Some("ONLY CONV"),
        );
        assert_eq!(res.text.as_deref(), Some("ONLY CONV"));
        assert_eq!(res.project_instruction_revision_id, None);
        assert_eq!(res.project_instruction_revision, None);
        assert!(res.overrode_project_instructions);

        let full = attach_builtin_rules(res.text, &["BUILTIN TOOL APPROVAL RULE"]);
        assert_eq!(
            full.as_deref(),
            Some("ONLY CONV\n\nBUILTIN TOOL APPROVAL RULE")
        );
    }

    #[test]
    fn empty_mode_clears_all_user_instructions_but_never_builtin_rules() {
        let p = proj(4, "PROJECT RULE");
        let res = compose_user_instructions(
            "GLOBAL RULE",
            Some(&p),
            SystemPromptMode::Empty,
            Some("ignored"),
        );
        assert_eq!(res.text, None);
        assert_eq!(res.project_instruction_revision_id, None);
        assert_eq!(res.project_instruction_revision, None);
        assert!(res.overrode_project_instructions);

        let full = attach_builtin_rules(res.text, &["BUILTIN RULE 1", "BUILTIN RULE 2"]);
        assert_eq!(full.as_deref(), Some("BUILTIN RULE 1\n\nBUILTIN RULE 2"));
    }

    #[test]
    fn blank_project_instruction_does_not_record_revision_reference() {
        let p = proj(1, "   \n\t  ");
        let res = compose_user_instructions("GLOBAL", Some(&p), SystemPromptMode::Inherit, None);
        assert_eq!(res.text.as_deref(), Some("GLOBAL"));
        assert_eq!(res.project_instruction_revision_id, None);
        assert_eq!(res.project_instruction_revision, None);
        assert!(!res.overrode_project_instructions);
    }

    #[test]
    fn blank_builtin_rules_and_style_blocks_are_omitted_from_composition() {
        assert_eq!(
            attach_builtin_rules(Some("   ".to_owned()), &[" ", "RULE"]).as_deref(),
            Some("RULE")
        );
        assert_eq!(attach_builtin_rules(None, &[" ", ""]), None);
        assert_eq!(
            attach_builtin_rules(Some("USER".to_owned()), &[]).as_deref(),
            Some("USER")
        );

        let p = proj(5, "PROJECT");
        let inherit = compose_user_instructions_with_style(
            Some("  GLOBAL STYLE  "),
            "GLOBAL",
            Some("   "),
            Some(&p),
            SystemPromptMode::Inherit,
            Some("ignored"),
        );
        assert_eq!(
            inherit.text.as_deref(),
            Some("  GLOBAL STYLE  \n\nGLOBAL\n\nPROJECT")
        );
        assert_eq!(inherit.project_instruction_revision_id.as_deref(), Some("rev-5"));
        assert!(!inherit.overrode_project_instructions);

        let append = compose_user_instructions_with_style(
            None,
            "GLOBAL",
            Some("PROJECT STYLE"),
            Some(&p),
            SystemPromptMode::Append,
            Some("CONV"),
        );
        assert_eq!(
            append.text.as_deref(),
            Some("GLOBAL\n\nPROJECT STYLE\n\nPROJECT\n\nCONV")
        );

        let replace = compose_user_instructions_with_style(
            Some("GS"),
            "GLOBAL",
            Some("PS"),
            Some(&p),
            SystemPromptMode::Replace,
            None,
        );
        assert_eq!(replace.text, None);
        assert!(replace.overrode_project_instructions);

        let empty = compose_user_instructions_with_style(
            Some("GS"),
            "GLOBAL",
            Some("PS"),
            None,
            SystemPromptMode::Empty,
            Some("CONV"),
        );
        assert_eq!(empty.text, None);
        assert!(!empty.overrode_project_instructions);

        assert_eq!(
            project_ref_if_active(None, Some("ghost")),
            (None, None)
        );
        assert_eq!(project_ref_if_active(Some(&p), None), (None, None));
    }
}
