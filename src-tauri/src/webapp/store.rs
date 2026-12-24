//! Immutable blob storage. Unreferenced blobs are intentionally retained in M1:
//! a failed DB publication may leak bytes, never delete another version's data.

use super::manifest::{is_sha256, validate_manifest, validate_path};
use super::{
    parse_manifest, PreparedImport, WebAppFile, WebAppManifest, MAX_FILE_BYTES, MAX_MANIFEST_BYTES,
};
use crate::backup::archive::{write_zip_archive_with_overwrite, ArchiveLimits, ArchiveSource};
use crate::backup::manifest::sha256_bytes;
use crate::contract::{AppError, AppResult};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(windows)]
use std::fs::{self, OpenOptions};
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub const BLOB_PREFIX: &str = "artifacts/webapp/blobs/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAppBlobRef {
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct VersionManifest {
    pub version_id: String,
    pub artifact_id: String,
    pub conversation_id: String,
    pub manifest: WebAppManifest,
}

pub(crate) struct VersionLink {
    pub artifact_id: String,
    pub parent_id: Option<String>,
    pub reverted_from_version_id: Option<String>,
}

/// SQLite's current-version pointer is not an ownership foreign key. Validate
/// the typed graph explicitly before restoring/exporting a usable webapp history.
pub(crate) fn validate_version_links(
    current_versions: &BTreeMap<String, Option<String>>,
    versions: &BTreeMap<String, VersionLink>,
) -> AppResult<()> {
    for (artifact_id, current) in current_versions {
        if !current
            .as_ref()
            .and_then(|id| versions.get(id))
            .is_some_and(|version| &version.artifact_id == artifact_id)
        {
            return Err(AppError::invalid(
                "webapp current version is missing or belongs to another artifact",
            ));
        }
    }
    for (version_id, version) in versions {
        for target in [&version.parent_id, &version.reverted_from_version_id]
            .into_iter()
            .flatten()
        {
            if target == version_id
                || !versions
                    .get(target)
                    .is_some_and(|linked| linked.artifact_id == version.artifact_id)
            {
                return Err(AppError::invalid(
                    "webapp history references a missing, foreign or self version",
                ));
            }
        }
    }
    let mut checked = BTreeSet::new();
    for version_id in versions.keys() {
        let mut chain = BTreeSet::new();
        let mut cursor = Some(version_id);
        while let Some(id) = cursor {
            if checked.contains(id) {
                break;
            }
            if !chain.insert(id.clone()) {
                return Err(AppError::invalid("webapp version parent graph contains a cycle"));
            }
            cursor = versions.get(id).and_then(|version| version.parent_id.as_ref());
        }
        checked.extend(chain);
    }
    Ok(())
}

/// Directory operations stay bound to open handles. Unix uses openat with
/// O_NOFOLLOW at *every* component. Windows holds a deny-delete handle chain,
/// opens reparse points themselves, and rejects their attributes before use.
/// This is not an atomic snapshot of a concurrently edited source filesystem;
/// the importer separately checks observed file/directory state before/after.
pub(crate) struct SafeDir {
    file: Arc<File>,
    #[cfg(windows)]
    path: PathBuf,
    #[cfg(windows)]
    parents: Vec<Arc<File>>,
}

fn io_error(context: &str, error: impl std::fmt::Display) -> AppError {
    AppError::invalid(format!("{context}: {error}"))
}

fn validate_child_name(name: &str) -> AppResult<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(AppError::invalid("invalid webapp directory child name"));
    }
    Ok(())
}

fn absolute_components(path: &Path) -> AppResult<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| io_error("current directory unavailable", e))?
            .join(path)
    };
    if absolute
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(AppError::invalid(
            "webapp filesystem paths must not contain ..",
        ));
    }
    #[cfg(target_os = "macos")]
    let absolute = {
        let mut normalized = absolute;
        for (alias, real) in [
            ("/var", "/private/var"),
            ("/tmp", "/private/tmp"),
            ("/etc", "/private/etc"),
        ] {
            if let Ok(rest) = normalized.strip_prefix(alias) {
                normalized = Path::new(real).join(rest);
                break;
            }
        }
        normalized
    };
    Ok(absolute)
}

#[cfg(windows)]
fn check_reparse(metadata: &Metadata) -> AppResult<()> {
    use std::os::windows::fs::MetadataExt;
    if metadata.file_attributes() & 0x400 != 0 {
        return Err(AppError::invalid(
            "webapp symlinks, junctions and reparse points are forbidden",
        ));
    }
    Ok(())
}

impl SafeDir {
    pub(crate) fn open(path: &Path, create: bool) -> AppResult<Self> {
        let absolute = absolute_components(path)?;
        #[cfg(unix)]
        {
            use rustix::fs::{open, Mode, OFlags};
            let fd = open(
                "/",
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| io_error("cannot open webapp filesystem root", e))?;
            let mut directory = Self {
                file: Arc::new(File::from(fd)),
            };
            for component in absolute.components() {
                match component {
                    Component::RootDir | Component::CurDir => {}
                    Component::Normal(name) => {
                        directory = directory.subdir(name, create)?;
                    }
                    _ => return Err(AppError::invalid("unsupported webapp filesystem path")),
                }
            }
            Ok(directory)
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let mut prefix = PathBuf::new();
            let mut names = Vec::new();
            for component in absolute.components() {
                match component {
                    Component::Prefix(_) | Component::RootDir => prefix.push(component),
                    Component::CurDir => {}
                    Component::Normal(name) => names.push(name.to_os_string()),
                    _ => return Err(AppError::invalid("unsupported webapp filesystem path")),
                }
            }
            let file = OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(&prefix)
                .map_err(|e| io_error("cannot open webapp volume root", e))?;
            check_reparse(
                &file
                    .metadata()
                    .map_err(|e| io_error("cannot inspect webapp volume", e))?,
            )?;
            let mut directory = Self {
                file: Arc::new(file),
                path: prefix,
                parents: Vec::new(),
            };
            for name in names {
                directory = directory.subdir(&name, create)?;
            }
            Ok(directory)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (absolute, create);
            Err(AppError::invalid(
                "safe webapp filesystem access is unsupported on this platform",
            ))
        }
    }

    pub(super) fn metadata(&self) -> AppResult<Metadata> {
        self.file
            .metadata()
            .map_err(|e| io_error("cannot inspect webapp directory", e))
    }

    fn subdir(&self, name: &std::ffi::OsStr, create: bool) -> AppResult<Self> {
        #[cfg(unix)]
        {
            use rustix::fs::{mkdirat, openat, Mode, OFlags};
            if create {
                match mkdirat(&*self.file, name, Mode::from_raw_mode(0o700)) {
                    Ok(()) => self
                        .file
                        .sync_all()
                        .map_err(|e| io_error("cannot sync new webapp directory", e))?,
                    Err(rustix::io::Errno::EXIST) => {}
                    Err(e) => return Err(io_error("cannot create webapp directory", e)),
                }
            }
            let fd = openat(
                &*self.file,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| io_error("webapp directory must exist and not be a link", e))?;
            Ok(Self {
                file: Arc::new(File::from(fd)),
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let path = self.path.join(name);
            if create {
                match fs::create_dir(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(io_error("cannot create webapp directory", e)),
                }
            }
            let file = OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(&path)
                .map_err(|e| io_error("cannot open webapp directory", e))?;
            let metadata = file
                .metadata()
                .map_err(|e| io_error("cannot inspect webapp directory", e))?;
            check_reparse(&metadata)?;
            if !metadata.is_dir() {
                return Err(AppError::invalid("webapp parent must be a directory"));
            }
            let mut parents = self.parents.clone();
            parents.push(self.file.clone());
            Ok(Self {
                file: Arc::new(file),
                path,
                parents,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (name, create);
            Err(AppError::invalid("unsupported webapp filesystem"))
        }
    }

    pub(super) fn child_dir(&self, name: &str) -> AppResult<Self> {
        self.subdir(std::ffi::OsStr::new(name), false)
    }

    pub(super) fn open_child(&self, name: &str) -> AppResult<File> {
        validate_child_name(name)?;
        #[cfg(unix)]
        {
            use rustix::fs::{openat, statat, AtFlags, FileType, Mode, OFlags};
            let entry = statat(&*self.file, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|e| io_error("cannot inspect webapp file without following links", e))?;
            if !matches!(
                FileType::from_raw_mode(entry.st_mode),
                FileType::RegularFile | FileType::Directory
            ) {
                return Err(AppError::invalid(
                    "webapp links, sockets, FIFOs and devices are forbidden",
                ));
            }
            let fd = openat(
                &*self.file,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| io_error("webapp file must exist and not be a link", e))?;
            let opened = File::from(fd);
            let metadata = opened
                .metadata()
                .map_err(|e| io_error("cannot inspect opened webapp file", e))?;
            use std::os::unix::fs::MetadataExt;
            if metadata.dev() != entry.st_dev as u64
                || metadata.ino() != entry.st_ino as u64
                || (!metadata.is_file() && !metadata.is_dir())
            {
                return Err(AppError::invalid(
                    "webapp source entry changed while opening; inspect again",
                ));
            }
            Ok(opened)
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let file = OpenOptions::new()
                .read(true)
                .share_mode(1)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(self.path.join(name))
                .map_err(|e| io_error("cannot open webapp file", e))?;
            check_reparse(
                &file
                    .metadata()
                    .map_err(|e| io_error("cannot inspect webapp file", e))?,
            )?;
            Ok(file)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = name;
            Err(AppError::invalid("unsupported webapp filesystem"))
        }
    }

    pub(super) fn names(&self, limit: usize) -> AppResult<Vec<String>> {
        let mut names = Vec::new();
        #[cfg(unix)]
        {
            let entries = rustix::fs::Dir::read_from(&*self.file)
                .map_err(|e| io_error("cannot enumerate webapp directory", e))?;
            for entry in entries {
                let entry = entry.map_err(|e| io_error("cannot enumerate webapp entry", e))?;
                let name = entry
                    .file_name()
                    .to_str()
                    .map_err(|_| AppError::invalid("webapp filenames must be valid UTF-8"))?;
                if matches!(name, "." | "..") {
                    continue;
                }
                if names.len() >= limit {
                    return Err(AppError::invalid(
                        "webapp directory traversal exceeds 10000 entries",
                    ));
                }
                names.push(name.to_owned());
            }
        }
        #[cfg(windows)]
        {
            for entry in fs::read_dir(&self.path)
                .map_err(|e| io_error("cannot enumerate webapp directory", e))?
            {
                let entry = entry.map_err(|e| io_error("cannot enumerate webapp entry", e))?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| AppError::invalid("webapp filenames must be valid UTF-8"))?;
                if names.len() >= limit {
                    return Err(AppError::invalid(
                        "webapp directory traversal exceeds 10000 entries",
                    ));
                }
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    pub(crate) fn create_file(&self, name: &str) -> AppResult<File> {
        validate_child_name(name)?;
        #[cfg(unix)]
        {
            use rustix::fs::{openat, Mode, OFlags};
            let fd = openat(
                &*self.file,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map_err(|e| io_error("cannot create private webapp blob", e))?;
            Ok(File::from(fd))
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(1)
                .custom_flags(0x0020_0000)
                .open(self.path.join(name))
                .map_err(|e| io_error("cannot create private webapp blob", e))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = name;
            Err(AppError::invalid("unsupported webapp filesystem"))
        }
    }

    pub(crate) fn rename_child_to(&self, name: &str, target: &Self, next: &str) -> AppResult<()> {
        validate_child_name(name)?;
        validate_child_name(next)?;
        #[cfg(unix)]
        {
            rustix::fs::renameat(&*self.file, name, &*target.file, next)
                .map_err(|e| io_error("cannot rename private stored file", e))
        }
        #[cfg(windows)]
        {
            fs::rename(self.path.join(name), target.path.join(next))
                .map_err(|e| io_error("cannot rename private stored file", e))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (name, target, next);
            Err(AppError::invalid("unsupported webapp filesystem"))
        }
    }

    pub(crate) fn sync(&self) -> AppResult<()> {
        #[cfg(unix)]
        self.file.sync_all().map_err(|e| io_error("cannot sync private stored directory", e))?;
        Ok(())
    }

    pub(crate) fn remove_file(&self, name: &str) {
        #[cfg(unix)]
        {
            let _ = rustix::fs::unlinkat(&*self.file, name, rustix::fs::AtFlags::empty());
        }
        #[cfg(windows)]
        {
            let _ = fs::remove_file(self.path.join(name));
        }
    }

    fn publish(&self, temporary: &str, hash: &str) -> AppResult<()> {
        #[cfg(unix)]
        {
            match rustix::fs::linkat(
                &*self.file,
                temporary,
                &*self.file,
                hash,
                rustix::fs::AtFlags::empty(),
            ) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => Ok(()),
                Err(e) => Err(io_error(
                    "cannot atomically publish immutable webapp blob",
                    e,
                )),
            }
        }
        #[cfg(windows)]
        {
            match fs::hard_link(self.path.join(temporary), self.path.join(hash)) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                Err(e) => Err(io_error(
                    "cannot atomically publish immutable webapp blob",
                    e,
                )),
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (temporary, hash);
            Err(AppError::invalid("unsupported webapp filesystem"))
        }
    }
}

pub(super) fn same_state(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        before.dev() == after.dev()
            && before.ino() == after.ino()
            && before.len() == after.len()
            && before.mode() == after.mode()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
            && before.ctime() == after.ctime()
            && before.ctime_nsec() == after.ctime_nsec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        before.file_size() == after.file_size()
            && before.file_attributes() == after.file_attributes()
            && before.last_write_time() == after.last_write_time()
            && before.creation_time() == after.creation_time()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (before, after);
        false
    }
}

pub(super) fn read_bounded(mut file: File, max_bytes: u64) -> AppResult<(Vec<u8>, Metadata)> {
    let before = file
        .metadata()
        .map_err(|e| io_error("cannot inspect webapp file", e))?;
    if !before.is_file() || before.len() > max_bytes {
        return Err(AppError::invalid(
            "webapp file must be regular and within its byte limit",
        ));
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io_error("cannot read webapp file", e))?;
    let after = file
        .metadata()
        .map_err(|e| io_error("cannot reinspect webapp file", e))?;
    if bytes.len() as u64 > max_bytes
        || bytes.len() as u64 != before.len()
        || !same_state(&before, &after)
    {
        return Err(AppError::invalid(
            "webapp source changed while being read; inspect again",
        ));
    }
    Ok((bytes, after))
}

pub fn blob_relative_path(sha256: &str) -> AppResult<String> {
    if !is_sha256(sha256) {
        return Err(AppError::invalid("invalid webapp blob SHA-256"));
    }
    Ok(format!("{BLOB_PREFIX}{sha256}"))
}

pub fn referenced_blobs(manifest: &WebAppManifest) -> AppResult<Vec<WebAppBlobRef>> {
    validate_manifest(manifest)?;
    let mut refs = BTreeMap::new();
    for file in &manifest.files {
        if let Some(previous) = refs.insert(
            file.sha256.clone(),
            WebAppBlobRef {
                relative_path: blob_relative_path(&file.sha256)?,
                sha256: file.sha256.clone(),
                size_bytes: file.size_bytes,
            },
        ) {
            if previous.size_bytes != file.size_bytes {
                return Err(AppError::invalid(
                    "webapp digest has inconsistent byte sizes",
                ));
            }
        }
    }
    Ok(refs.into_values().collect())
}

pub fn persist_prepared(data_dir: &Path, prepared: &PreparedImport) -> AppResult<()> {
    validate_manifest(&prepared.manifest)?;
    if prepared.files.len() != prepared.manifest.files.len() {
        return Err(AppError::invalid("incomplete frozen webapp import"));
    }
    for file in &prepared.manifest.files {
        let bytes = prepared
            .files
            .get(&file.path)
            .ok_or_else(|| AppError::invalid("missing frozen webapp file"))?;
        verify_bytes(file, bytes)?;
    }
    // Fully validate before touching managed storage. Each final object appears
    // atomically, and existing objects (even corrupt ones) are never overwritten.
    for file in &prepared.manifest.files {
        persist_blob(data_dir, &file.sha256, &prepared.files[&file.path])?;
    }
    Ok(())
}

pub fn persist_blob(data_dir: &Path, sha256: &str, bytes: &[u8]) -> AppResult<()> {
    blob_relative_path(sha256)?;
    if bytes.len() as u64 > MAX_FILE_BYTES || sha256_bytes(bytes) != sha256 {
        return Err(AppError::invalid(
            "webapp blob bytes do not match their digest/limit",
        ));
    }
    let directory = SafeDir::open(&data_dir.join("artifacts/webapp/blobs"), true)?;
    if let Ok(existing) = directory.open_child(sha256) {
        let (stored, _) = read_bounded(existing, MAX_FILE_BYTES)?;
        if stored != bytes {
            return Err(AppError::invalid(
                "existing immutable webapp blob is corrupt",
            ));
        }
        return Ok(());
    }
    let temporary = format!(".webapp-{}.tmp", uuid::Uuid::now_v7());
    let outcome = (|| {
        let mut file = directory.create_file(&temporary)?;
        file.write_all(bytes)
            .map_err(|e| io_error("cannot write webapp blob", e))?;
        file.sync_all()
            .map_err(|e| io_error("cannot sync webapp blob", e))?;
        drop(file);
        directory.publish(&temporary, sha256)?;
        let (stored, _) = read_bounded(directory.open_child(sha256)?, MAX_FILE_BYTES)?;
        if stored != bytes {
            return Err(AppError::invalid(
                "immutable webapp blob publication conflict",
            ));
        }
        #[cfg(unix)]
        directory
            .file
            .sync_all()
            .map_err(|e| io_error("cannot sync webapp blob directory", e))?;
        Ok(())
    })();
    directory.remove_file(&temporary);
    outcome
}

pub fn read_blob_by_hash(data_dir: &Path, sha256: &str, size_bytes: u64) -> AppResult<Vec<u8>> {
    blob_relative_path(sha256)?;
    if size_bytes > MAX_FILE_BYTES {
        return Err(AppError::invalid("webapp blob exceeds file limit"));
    }
    let directory = SafeDir::open(&data_dir.join("artifacts/webapp/blobs"), false)?;
    let (bytes, _) = read_bounded(directory.open_child(sha256)?, size_bytes)?;
    if bytes.len() as u64 != size_bytes || sha256_bytes(&bytes) != sha256 {
        return Err(AppError::invalid(
            "webapp blob SHA-256 or size verification failed",
        ));
    }
    Ok(bytes)
}

pub fn read_blob(data_dir: &Path, file: &WebAppFile) -> AppResult<Vec<u8>> {
    let bytes = read_blob_by_hash(data_dir, &file.sha256, file.size_bytes)?;
    verify_bytes(file, &bytes)?;
    Ok(bytes)
}

fn verify_bytes(file: &WebAppFile, bytes: &[u8]) -> AppResult<()> {
    if bytes.len() as u64 != file.size_bytes || sha256_bytes(bytes) != file.sha256 {
        return Err(AppError::invalid(format!(
            "webapp file integrity verification failed: {}",
            file.path
        )));
    }
    if file.text && std::str::from_utf8(bytes).is_err() {
        return Err(AppError::invalid(format!(
            "webapp text file is not UTF-8: {}",
            file.path
        )));
    }
    Ok(())
}

pub fn read_file(data_dir: &Path, manifest: &WebAppManifest, path: &str) -> AppResult<Vec<u8>> {
    validate_manifest(manifest)?;
    validate_path(path)?;
    let file = manifest
        .files
        .binary_search_by(|file| file.path.as_str().cmp(path))
        .ok()
        .map(|index| &manifest.files[index])
        .ok_or_else(|| AppError::not_found("webapp file is not in the frozen manifest"))?;
    let bytes = read_blob(data_dir, file)?;
    verify_bytes(file, &bytes)?;
    Ok(bytes)
}

pub fn read_all(
    data_dir: &Path,
    manifest: &WebAppManifest,
) -> AppResult<BTreeMap<String, Vec<u8>>> {
    validate_manifest(manifest)?;
    let mut files = BTreeMap::new();
    for file in &manifest.files {
        let bytes = read_blob(data_dir, file)?;
        verify_bytes(file, &bytes)?;
        files.insert(file.path.clone(), bytes);
    }
    Ok(files)
}

pub fn load_preview_files(
    data_dir: &Path,
    manifest: &WebAppManifest,
) -> AppResult<BTreeMap<String, (String, Vec<u8>)>> {
    let bytes = read_all(data_dir, manifest)?;
    Ok(bytes
        .into_iter()
        .map(|(path, bytes)| {
            let mime = super::manifest::mime_for_path(&path).0.to_owned();
            (path, (mime, bytes))
        })
        .collect())
}

/// Runnable site archive: intentionally preserves scripts; not SafeStatic.
pub fn export_snapshot(
    data_dir: &Path,
    manifest: &WebAppManifest,
    destination: &Path,
    allow_overwrite: bool,
) -> AppResult<()> {
    let selected = destination
        .to_str()
        .ok_or_else(|| AppError::invalid("webapp export path must be UTF-8"))?;
    let validated = crate::export::path_guard::validate_export_path(selected, allow_overwrite)?;
    let managed = std::fs::canonicalize(data_dir)
        .map_err(|e| io_error("webapp data directory unavailable", e))?;
    if validated.target_path.starts_with(&managed) {
        return Err(AppError::invalid(
            "webapp exports cannot overwrite application-managed data",
        ));
    }
    let files = read_all(data_dir, manifest)?;
    let entries = files
        .into_iter()
        .map(|(path, bytes)| (path, ArchiveSource::Bytes(bytes)))
        .collect();
    write_zip_archive_with_overwrite(
        &validated.target_path,
        &entries,
        ArchiveLimits {
            max_entries: super::MAX_FILES,
            max_single_entry_bytes: MAX_FILE_BYTES,
            max_total_bytes: super::MAX_TOTAL_BYTES,
            ..ArchiveLimits::default()
        },
        allow_overwrite,
    )
}

/// Only explicitly typed `artifacts.type = 'webapp'` versions are interpreted.
/// Includes every historical/branched/trashed version, not just current pointers.
/// File-backed manifest content is bounded and its original content SHA checked.
pub fn collect_version_manifests(
    conn: &Connection,
    data_dir: &Path,
) -> AppResult<Vec<VersionManifest>> {
    for table in ["artifacts", "artifact_versions"] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(Vec::new());
        }
    }
    let current_versions = conn
        .prepare("SELECT id, current_version_id FROM artifacts WHERE type='webapp'")?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let mut statement = conn.prepare(
        "SELECT v.id, v.artifact_id, a.conversation_id, v.content, v.file_path, v.sha256,
                v.parent_id, v.reverted_from_version_id
         FROM artifact_versions v JOIN artifacts a ON a.id=v.artifact_id
         WHERE a.type='webapp' ORDER BY v.id ASC",
    )?;
    let mut rows = statement.query([])?;
    let mut manifests = Vec::new();
    let mut version_links = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let inline: Option<String> = row.get(3)?;
        let relative: Option<String> = row.get(4)?;
        let expected_hash: Option<String> = row.get(5)?;
        let content = match (inline, relative) {
            (Some(content), None) => content,
            (None, Some(relative)) => {
                crate::backup::archive::validate_archive_rel_path(&relative)?;
                if !relative.starts_with("artifacts/") {
                    return Err(AppError::invalid(
                        "webapp manifest content must reside under artifacts/",
                    ));
                }
                let relative_path = Path::new(&relative);
                let parent = relative_path
                    .parent()
                    .ok_or_else(|| AppError::invalid("invalid webapp manifest storage path"))?;
                let name = relative_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| AppError::invalid("invalid webapp manifest storage filename"))?;
                let directory = SafeDir::open(&data_dir.join(parent), false)?;
                let (bytes, _) =
                    read_bounded(directory.open_child(name)?, MAX_MANIFEST_BYTES as u64)?;
                String::from_utf8(bytes)
                    .map_err(|_| AppError::invalid("webapp manifest content must be UTF-8"))?
            }
            _ => {
                return Err(AppError::invalid(
                    "webapp version storage metadata is invalid",
                ))
            }
        };
        if content.len() > MAX_MANIFEST_BYTES {
            return Err(AppError::invalid("webapp manifest exceeds size limit"));
        }
        if expected_hash.as_deref() != Some(sha256_bytes(content.as_bytes()).as_str()) {
            return Err(AppError::invalid(
                "webapp version content SHA-256 verification failed",
            ));
        }
        let version_id: String = row.get(0)?;
        let artifact_id: String = row.get(1)?;
        version_links.insert(version_id.clone(), VersionLink {
            artifact_id: artifact_id.clone(),
            parent_id: row.get(6)?,
            reverted_from_version_id: row.get(7)?,
        });
        manifests.push(VersionManifest {
            version_id,
            artifact_id,
            conversation_id: row.get(2)?,
            manifest: parse_manifest(&content)?,
        });
    }
    validate_version_links(&current_versions, &version_links)?;
    Ok(manifests)
}
