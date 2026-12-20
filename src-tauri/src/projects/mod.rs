//! Project spaces: versioned project instructions, scope isolation, prompt composition,
//! and non-cascading lifecycle management.

pub mod prompt;
pub mod repo;
pub mod scope;

pub use prompt::{
    attach_builtin_rules, compose_user_instructions, compose_user_instructions_with_style,
    ComposedUserInstructions, ProjectInstructionRef,
};
pub use scope::{
    filter_context_project_assets, resolve_active_project_instruction,
    validate_asset_access, validate_conversation_in_project,
};

#[cfg(test)]
mod tests;
