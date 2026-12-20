//! Backup, isolated restore validation, rollback safety, and updater signature verification.

pub mod archive;
pub mod manifest;
pub mod restore;
pub mod rollback;
pub mod snapshot;
pub mod updater_check;

pub use archive::ArchiveLimits;
pub use manifest::{BACKUP_FORMAT_VERSION, DB_ENTRY_PATH, EXCLUDED_CATEGORIES, MANIFEST_ENTRY_PATH};
pub use restore::{
    inspect_backup, restore_backup_confirmed, restore_backup_with_fault, SwapFaultInjection,
};
pub use snapshot::{export_backup, export_backup_with_overwrite};
