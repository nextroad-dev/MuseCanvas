//! Deterministic pure-Rust ZIP (STORE + IEEE CRC-32) archive writer and hardened reader.
//!
//! Uses zero external archive crates so offline builds stay self-contained while producing
//! standard `.zip` files readable by Windows Explorer, macOS Finder, and `unzip`.
//!
//! Security guarantees on extraction:
//! - Rejects path traversal (`..`), absolute paths, drive prefixes, backslashes, NUL/control chars.
//! - Rejects symlinks, junctions/reparse points, FIFOs, sockets, and device nodes.
//! - Rejects duplicate entry names (case-insensitively on ASCII for Windows/macOS portability).
//! - Rejects encryption, compression methods other than STORE (0), Zip64 sentinels, multi-disk
//!   archives, local/central header mismatches, CRC-32 mismatches, truncation, hidden gaps, and
//!   trailing garbage bytes.
//! - Enforces entry count, single-entry size, and total uncompressed byte limits.
//! - Uses atomic temp-file write + `sync_all` + rename when creating archives.

use crate::contract::{AppError, AppResult};
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const END_OF_CENTRAL_DIR_SIG: u32 = 0x0605_4b50;

const VERSION_MADE_BY_UNIX_20: u16 = 0x0314;
const VERSION_NEEDED_20: u16 = 20;
const FLAG_UTF8: u16 = 0x0800;
const METHOD_STORE: u16 = 0;
/// Fixed DOS timestamp (2026-01-01 00:00:00) for deterministic archive bytes.
const FIXED_DOS_TIME: u16 = 0;
const FIXED_DOS_DATE: u16 = ((2026 - 1980) << 9) | (1 << 5) | 1;
const UNIX_REGULAR_FILE_ATTR: u32 = 0o100644 << 16;

const UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const UNIX_FILE_TYPE_REGULAR: u32 = 0o100000;
const WINDOWS_REPARSE_POINT_ATTR: u32 = 0x0400;

pub const MAX_ARCHIVE_ENTRIES: usize = 20_000;
pub const MAX_SINGLE_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_TOTAL_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct ArchiveLimits {
    pub max_entries: usize,
    pub max_single_entry_bytes: u64,
    pub max_total_bytes: u64,
    pub max_manifest_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_entries: MAX_ARCHIVE_ENTRIES,
            max_single_entry_bytes: MAX_SINGLE_ENTRY_BYTES,
            max_total_bytes: MAX_TOTAL_ARCHIVE_BYTES,
            max_manifest_bytes: MAX_MANIFEST_BYTES,
        }
    }
}

/// Source data for a single deterministic archive entry.
#[derive(Debug, Clone)]
pub enum ArchiveSource {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// Validated metadata for an extracted archive entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedEntry {
    pub path: String,
    pub size_bytes: u64,
    pub crc32: u32,
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            if crc & 1 != 0 {
                crc = 0xedb8_8320 ^ (crc >> 1);
            } else {
                crc >>= 1;
            }
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

pub fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    crc = !crc;
    for &b in bytes {
        crc = CRC32_TABLE[((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

pub fn crc32_bytes(bytes: &[u8]) -> u32 {
    crc32_update(0, bytes)
}

/// Validates a normalized POSIX-style relative archive path.
/// Rejects empty strings, leading/trailing `/`, backslashes, `..`, `.`, drive prefixes,
/// Windows reserved characters/control chars, and NUL bytes.
pub fn validate_archive_rel_path(raw: &str) -> AppResult<String> {
    if raw.is_empty() {
        return Err(AppError::invalid("backup archive path must not be empty"));
    }
    if raw.len() > 512 {
        return Err(AppError::invalid("backup archive path exceeds length limit"));
    }
    if raw.starts_with('/') || raw.ends_with('/') || raw.contains('\\') || raw.contains('\0') {
        return Err(AppError::invalid(format!(
            "backup archive path is invalid: {raw}"
        )));
    }
    if raw.chars().any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return Err(AppError::invalid(format!(
            "backup archive path contains forbidden characters: {raw}"
        )));
    }
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(AppError::invalid(format!(
                "backup archive path escapes destination: {raw}"
            )));
        }
        if segment.ends_with(' ') || segment.ends_with('.') {
            return Err(AppError::invalid(format!(
                "backup archive path segment is unsafe on Windows: {raw}"
            )));
        }
        let stem = segment.split('.').next().unwrap_or(segment).to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ) {
            return Err(AppError::invalid(format!(
                "backup archive path uses reserved device name: {raw}"
            )));
        }
    }
    Ok(raw.to_owned())
}

fn portable_key(path: &str) -> String {
    path.to_ascii_lowercase()
}

struct CentralEntry {
    name: String,
    crc32: u32,
    size: u32,
    local_header_offset: u32,
}

fn file_crc_and_size(path: &Path) -> AppResult<(u32, u64)> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| AppError::internal(format!("failed to stat backup source file: {e}")))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(AppError::invalid(
            "backup source must be a regular file (symlinks are forbidden)",
        ));
    }
    let mut file = File::open(path)
        .map_err(|e| AppError::internal(format!("failed to open backup source file: {e}")))?;
    let mut buf = [0u8; 64 * 1024];
    let mut crc = 0u32;
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| AppError::internal(format!("failed to read backup source file: {e}")))?;
        if n == 0 {
            break;
        }
        crc = crc32_update(crc, &buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((crc, total))
}

/// Writes `entries` deterministically (sorted by path) into a standard ZIP STORE archive
/// using atomic temp-file creation, `sync_all`, and rename.
pub fn write_zip_archive(
    destination: &Path,
    entries: &BTreeMap<String, ArchiveSource>,
    limits: ArchiveLimits,
) -> AppResult<()> {
    write_zip_archive_with_overwrite(destination, entries, limits, true)
}

/// Variant of `write_zip_archive` that refuses to overwrite an existing destination file
/// unless `allow_overwrite` is explicitly true.
pub fn write_zip_archive_with_overwrite(
    destination: &Path,
    entries: &BTreeMap<String, ArchiveSource>,
    limits: ArchiveLimits,
    allow_overwrite: bool,
) -> AppResult<()> {
    if entries.len() > limits.max_entries {
        return Err(AppError::invalid("backup entry count exceeds limit"));
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| AppError::invalid("backup destination must include a parent directory"))?;
    fs::create_dir_all(parent)
        .map_err(|e| AppError::internal(format!("failed to create backup directory: {e}")))?;

    let mut seen_portable = HashSet::new();
    for name in entries.keys() {
        validate_archive_rel_path(name)?;
        if !seen_portable.insert(portable_key(name)) {
            return Err(AppError::invalid(format!(
                "duplicate backup entry name (case-insensitive): {name}"
            )));
        }
    }

    let tmp_name = format!(
        ".{}.tmp",
        destination
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("musecanvas-backup")
    );
    let tmp_path = parent.join(tmp_name);
    let write_res = (|| -> AppResult<()> {
        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)
            .map_err(|e| AppError::internal(format!("failed to create temp archive: {e}")))?;

        let mut central = Vec::with_capacity(entries.len());
        let mut offset = 0u64;
        let mut total_uncompressed = 0u64;

        for (name, source) in entries {
            let name_bytes = name.as_bytes();
            let name_len = u16::try_from(name_bytes.len())
                .map_err(|_| AppError::invalid("backup entry name too long"))?;
            let (crc, size_u64) = match source {
                ArchiveSource::Bytes(data) => (crc32_bytes(data), data.len() as u64),
                ArchiveSource::File(path) => file_crc_and_size(path)?,
            };
            if size_u64 > limits.max_single_entry_bytes {
                return Err(AppError::invalid(format!(
                    "backup entry exceeds single-file size limit: {name}"
                )));
            }
            total_uncompressed = total_uncompressed
                .checked_add(size_u64)
                .ok_or_else(|| AppError::invalid("backup total size overflow"))?;
            if total_uncompressed > limits.max_total_bytes {
                return Err(AppError::invalid("backup total size exceeds limit"));
            }
            let size_u32 = u32::try_from(size_u64)
                .map_err(|_| AppError::invalid("backup entry exceeds 32-bit ZIP limit"))?;
            let local_offset = u32::try_from(offset)
                .map_err(|_| AppError::invalid("backup archive exceeds 32-bit ZIP limit"))?;

            // Local file header (30 bytes + name)
            out.write_all(&LOCAL_FILE_HEADER_SIG.to_le_bytes())
                .map_err(io_err)?;
            out.write_all(&VERSION_NEEDED_20.to_le_bytes())
                .map_err(io_err)?;
            out.write_all(&FLAG_UTF8.to_le_bytes()).map_err(io_err)?;
            out.write_all(&METHOD_STORE.to_le_bytes()).map_err(io_err)?;
            out.write_all(&FIXED_DOS_TIME.to_le_bytes()).map_err(io_err)?;
            out.write_all(&FIXED_DOS_DATE.to_le_bytes()).map_err(io_err)?;
            out.write_all(&crc.to_le_bytes()).map_err(io_err)?;
            out.write_all(&size_u32.to_le_bytes()).map_err(io_err)?;
            out.write_all(&size_u32.to_le_bytes()).map_err(io_err)?;
            out.write_all(&name_len.to_le_bytes()).map_err(io_err)?;
            out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // extra len
            out.write_all(name_bytes).map_err(io_err)?;

            match source {
                ArchiveSource::Bytes(data) => {
                    out.write_all(data).map_err(io_err)?;
                }
                ArchiveSource::File(path) => {
                    let mut input = File::open(path).map_err(io_err)?;
                    let mut buf = [0u8; 64 * 1024];
                    let mut written = 0u64;
                    let mut check_crc = 0u32;
                    loop {
                        let n = input.read(&mut buf).map_err(io_err)?;
                        if n == 0 {
                            break;
                        }
                        check_crc = crc32_update(check_crc, &buf[..n]);
                        written = written.saturating_add(n as u64);
                        if written > size_u64 {
                            return Err(AppError::internal(
                                "backup source file grew while archiving",
                            ));
                        }
                        out.write_all(&buf[..n]).map_err(io_err)?;
                    }
                    if written != size_u64 || check_crc != crc {
                        return Err(AppError::internal(
                            "backup source file changed while archiving",
                        ));
                    }
                }
            }

            offset = offset
                .checked_add(30 + name_bytes.len() as u64 + size_u64)
                .ok_or_else(|| AppError::invalid("backup archive offset overflow"))?;
            central.push(CentralEntry {
                name: name.clone(),
                crc32: crc,
                size: size_u32,
                local_header_offset: local_offset,
            });
        }

        let cd_offset = u32::try_from(offset)
            .map_err(|_| AppError::invalid("backup archive central dir offset overflow"))?;
        let mut cd_size = 0u64;
        for entry in &central {
            let name_bytes = entry.name.as_bytes();
            let name_len = name_bytes.len() as u16;
            out.write_all(&CENTRAL_DIR_HEADER_SIG.to_le_bytes())
                .map_err(io_err)?;
            out.write_all(&VERSION_MADE_BY_UNIX_20.to_le_bytes())
                .map_err(io_err)?;
            out.write_all(&VERSION_NEEDED_20.to_le_bytes())
                .map_err(io_err)?;
            out.write_all(&FLAG_UTF8.to_le_bytes()).map_err(io_err)?;
            out.write_all(&METHOD_STORE.to_le_bytes()).map_err(io_err)?;
            out.write_all(&FIXED_DOS_TIME.to_le_bytes()).map_err(io_err)?;
            out.write_all(&FIXED_DOS_DATE.to_le_bytes()).map_err(io_err)?;
            out.write_all(&entry.crc32.to_le_bytes()).map_err(io_err)?;
            out.write_all(&entry.size.to_le_bytes()).map_err(io_err)?;
            out.write_all(&entry.size.to_le_bytes()).map_err(io_err)?;
            out.write_all(&name_len.to_le_bytes()).map_err(io_err)?;
            out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // extra len
            out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // comment len
            out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // disk start
            out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // internal attrs
            out.write_all(&UNIX_REGULAR_FILE_ATTR.to_le_bytes())
                .map_err(io_err)?;
            out.write_all(&entry.local_header_offset.to_le_bytes())
                .map_err(io_err)?;
            out.write_all(name_bytes).map_err(io_err)?;
            cd_size += 46 + name_bytes.len() as u64;
        }

        let cd_size_u32 = u32::try_from(cd_size)
            .map_err(|_| AppError::invalid("backup central directory exceeds 32-bit limit"))?;
        let count_u16 = u16::try_from(central.len())
            .map_err(|_| AppError::invalid("backup archive entry count exceeds 65535"))?;

        out.write_all(&END_OF_CENTRAL_DIR_SIG.to_le_bytes())
            .map_err(io_err)?;
        out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // disk number
        out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // cd start disk
        out.write_all(&count_u16.to_le_bytes()).map_err(io_err)?;
        out.write_all(&count_u16.to_le_bytes()).map_err(io_err)?;
        out.write_all(&cd_size_u32.to_le_bytes()).map_err(io_err)?;
        out.write_all(&cd_offset.to_le_bytes()).map_err(io_err)?;
        out.write_all(&0u16.to_le_bytes()).map_err(io_err)?; // comment len
        out.flush().map_err(io_err)?;
        out.sync_all().map_err(io_err)?;
        drop(out);

        if !allow_overwrite && fs::symlink_metadata(destination).is_ok() {
            return Err(AppError::invalid(
                "目标文件已存在，请确认覆盖或更改文件名",
            ));
        }

        atomic_replace_file(&tmp_path, destination)
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

fn read_u16(bytes: &[u8], off: usize) -> AppResult<u16> {
    let slice = bytes
        .get(off..off + 2)
        .ok_or_else(|| AppError::invalid("backup archive is truncated"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], off: usize) -> AppResult<u32> {
    let slice = bytes
        .get(off..off + 4)
        .ok_or_else(|| AppError::invalid("backup archive is truncated"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn check_not_symlink_attrs(version_made_by: u16, external_attrs: u32, path: &str) -> AppResult<()> {
    let os_origin = version_made_by >> 8;
    if os_origin == 3 {
        let mode = (external_attrs >> 16) & UNIX_FILE_TYPE_MASK;
        if mode != 0 && mode != UNIX_FILE_TYPE_REGULAR {
            return Err(AppError::invalid(format!(
                "backup archive contains non-regular or symlink entry: {path}"
            )));
        }
    } else if external_attrs & WINDOWS_REPARSE_POINT_ATTR != 0 {
        return Err(AppError::invalid(format!(
            "backup archive contains symlink/reparse entry: {path}"
        )));
    }
    Ok(())
}

/// Strictly validates and extracts a deterministic ZIP STORE archive into an empty directory
/// `staging_dir`. Fails immediately on any malformed header, symlink, traversal path,
/// duplicate name, hidden gap, trailing garbage, CRC mismatch, or size-limit breach.
pub fn extract_zip_archive(
    archive_path: &Path,
    staging_dir: &Path,
    limits: ArchiveLimits,
) -> AppResult<Vec<ExtractedEntry>> {
    let meta = fs::symlink_metadata(archive_path)
        .map_err(|e| AppError::not_found(format!("backup archive not found: {e}")))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(AppError::invalid(
            "backup archive path must be a regular file",
        ));
    }
    let archive_len = meta.len();
    if archive_len < 22 {
        return Err(AppError::invalid("backup archive is truncated or invalid"));
    }
    let max_archive_file_len = limits
        .max_total_bytes
        .saturating_add((limits.max_entries as u64).saturating_mul(1024))
        .saturating_add(65_536);
    if archive_len > max_archive_file_len {
        return Err(AppError::invalid("backup archive exceeds safety size limit"));
    }

    let mut file = File::open(archive_path)
        .map_err(|e| AppError::internal(format!("failed to open backup archive: {e}")))?;

    // Strict EOCD at exact EOF (comment length must be 0, preventing trailing garbage/polyglots).
    file.seek(SeekFrom::Start(archive_len - 22)).map_err(io_err)?;
    let mut eocd = [0u8; 22];
    file.read_exact(&mut eocd).map_err(io_err)?;
    if read_u32(&eocd, 0)? != END_OF_CENTRAL_DIR_SIG {
        return Err(AppError::invalid(
            "backup archive is corrupted or has trailing data",
        ));
    }
    let disk_no = read_u16(&eocd, 4)?;
    let cd_disk = read_u16(&eocd, 6)?;
    let disk_entries = read_u16(&eocd, 8)?;
    let total_entries = read_u16(&eocd, 10)?;
    let cd_size = read_u32(&eocd, 12)?;
    let cd_offset = read_u32(&eocd, 16)?;
    let comment_len = read_u16(&eocd, 20)?;

    if disk_no != 0 || cd_disk != 0 || disk_entries != total_entries || comment_len != 0 {
        return Err(AppError::invalid(
            "unsupported multi-disk or commented backup archive",
        ));
    }
    if total_entries == u16::MAX || cd_size == u32::MAX || cd_offset == u32::MAX {
        return Err(AppError::invalid("Zip64 archives are not supported"));
    }
    let entry_count = usize::from(total_entries);
    if entry_count == 0 || entry_count > limits.max_entries {
        return Err(AppError::invalid("backup archive entry count is invalid"));
    }
    let cd_end = u64::from(cd_offset)
        .checked_add(u64::from(cd_size))
        .ok_or_else(|| AppError::invalid("backup central directory overflows"))?;
    if cd_end != archive_len - 22 {
        return Err(AppError::invalid(
            "backup archive central directory bounds mismatch",
        ));
    }

    fs::create_dir_all(staging_dir)
        .map_err(|e| AppError::internal(format!("failed to create staging directory: {e}")))?;
    let staging_root = fs::canonicalize(staging_dir)
        .map_err(|e| AppError::internal(format!("failed to canonicalize staging dir: {e}")))?;

    // Parse central directory strictly.
    let mut cd_buf = vec![0u8; cd_size as usize];
    file.seek(SeekFrom::Start(u64::from(cd_offset)))
        .map_err(io_err)?;
    file.read_exact(&mut cd_buf).map_err(io_err)?;

    let mut pos = 0usize;
    let mut cursor = 0u64;
    let mut total_uncompressed = 0u64;
    let mut seen_paths = HashSet::new();
    let mut extracted = Vec::with_capacity(entry_count);

    for _ in 0..entry_count {
        if pos + 46 > cd_buf.len() {
            return Err(AppError::invalid("backup central directory is truncated"));
        }
        if read_u32(&cd_buf, pos)? != CENTRAL_DIR_HEADER_SIG {
            return Err(AppError::invalid("invalid central directory signature"));
        }
        let version_made_by = read_u16(&cd_buf, pos + 4)?;
        let flags = read_u16(&cd_buf, pos + 8)?;
        let method = read_u16(&cd_buf, pos + 10)?;
        let crc = read_u32(&cd_buf, pos + 16)?;
        let comp_size = read_u32(&cd_buf, pos + 20)?;
        let uncomp_size = read_u32(&cd_buf, pos + 24)?;
        let name_len = usize::from(read_u16(&cd_buf, pos + 28)?);
        let extra_len = usize::from(read_u16(&cd_buf, pos + 30)?);
        let comment_len = usize::from(read_u16(&cd_buf, pos + 32)?);
        let disk_start = read_u16(&cd_buf, pos + 34)?;
        let external_attrs = read_u32(&cd_buf, pos + 38)?;
        let local_offset = read_u32(&cd_buf, pos + 42)?;

        let next_pos = pos + 46 + name_len + extra_len + comment_len;
        if next_pos > cd_buf.len() {
            return Err(AppError::invalid("backup central directory entry truncated"));
        }
        let name_raw = &cd_buf[pos + 46..pos + 46 + name_len];
        let name = std::str::from_utf8(name_raw)
            .map_err(|_| AppError::invalid("backup archive entry name is not valid UTF-8"))?;
        pos = next_pos;

        if disk_start != 0 || flags & 0x0001 != 0 || flags & 0x0008 != 0 {
            return Err(AppError::invalid(
                "encrypted, streaming, or multi-disk archive entries are forbidden",
            ));
        }
        if method != METHOD_STORE {
            return Err(AppError::invalid(format!(
                "unsupported compression method {method} in backup archive"
            )));
        }
        if comp_size != uncomp_size || uncomp_size == u32::MAX || local_offset == u32::MAX {
            return Err(AppError::invalid("invalid archive entry size metadata"));
        }
        let validated_name = validate_archive_rel_path(name)?;
        check_not_symlink_attrs(version_made_by, external_attrs, &validated_name)?;
        if !seen_paths.insert(portable_key(&validated_name)) {
            return Err(AppError::invalid(format!(
                "duplicate entry in backup archive: {validated_name}"
            )));
        }
        let size_u64 = u64::from(uncomp_size);
        if validated_name == "manifest.json" && size_u64 > limits.max_manifest_bytes {
            return Err(AppError::invalid("backup manifest exceeds size limit"));
        }
        if size_u64 > limits.max_single_entry_bytes {
            return Err(AppError::invalid(format!(
                "backup entry exceeds single-file size limit: {validated_name}"
            )));
        }
        total_uncompressed = total_uncompressed
            .checked_add(size_u64)
            .ok_or_else(|| AppError::invalid("backup total uncompressed size overflow"))?;
        if total_uncompressed > limits.max_total_bytes {
            return Err(AppError::invalid(
                "backup archive exceeds total extraction limit",
            ));
        }
        if u64::from(local_offset) != cursor {
            return Err(AppError::invalid(
                "backup archive contains unexpected gaps or out-of-order entries",
            ));
        }

        // Read and verify matching local file header.
        file.seek(SeekFrom::Start(u64::from(local_offset)))
            .map_err(io_err)?;
        let mut lfh = [0u8; 30];
        file.read_exact(&mut lfh).map_err(io_err)?;
        if read_u32(&lfh, 0)? != LOCAL_FILE_HEADER_SIG {
            return Err(AppError::invalid("invalid local file header signature"));
        }
        let l_flags = read_u16(&lfh, 6)?;
        let l_method = read_u16(&lfh, 8)?;
        let l_crc = read_u32(&lfh, 14)?;
        let l_comp = read_u32(&lfh, 18)?;
        let l_uncomp = read_u32(&lfh, 22)?;
        let l_name_len = usize::from(read_u16(&lfh, 26)?);
        let l_extra_len = usize::from(read_u16(&lfh, 28)?);

        if l_flags != flags
            || l_method != method
            || l_crc != crc
            || l_comp != comp_size
            || l_uncomp != uncomp_size
            || l_name_len != name_len
            || l_extra_len != extra_len
        {
            return Err(AppError::invalid(
                "backup local header does not match central directory",
            ));
        }
        let mut l_name = vec![0u8; l_name_len];
        file.read_exact(&mut l_name).map_err(io_err)?;
        if l_name != name_raw {
            return Err(AppError::invalid(
                "backup local filename does not match central directory",
            ));
        }
        if l_extra_len > 0 {
            file.seek(SeekFrom::Current(l_extra_len as i64))
                .map_err(io_err)?;
        }

        // Ensure target stays strictly inside staging_root and never follows symlinks.
        let dest_path = staging_root.join(&validated_name);
        let parent = dest_path
            .parent()
            .ok_or_else(|| AppError::invalid("invalid destination parent path"))?;
        fs::create_dir_all(parent).map_err(io_err)?;
        let canon_parent = fs::canonicalize(parent).map_err(io_err)?;
        if !canon_parent.starts_with(&staging_root) {
            return Err(AppError::invalid(
                "backup extraction path escapes staging directory",
            ));
        }

        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest_path)
            .map_err(|e| AppError::invalid(format!("failed to extract backup entry: {e}")))?;
        let mut remaining = size_u64;
        let mut computed_crc = 0u32;
        let mut buf = [0u8; 64 * 1024];
        while remaining > 0 {
            let want = remaining.min(buf.len() as u64) as usize;
            file.read_exact(&mut buf[..want]).map_err(|_| {
                AppError::invalid("backup archive entry payload is truncated")
            })?;
            computed_crc = crc32_update(computed_crc, &buf[..want]);
            out.write_all(&buf[..want]).map_err(io_err)?;
            remaining -= want as u64;
        }
        out.flush().map_err(io_err)?;
        if computed_crc != crc {
            return Err(AppError::invalid(format!(
                "backup archive CRC-32 mismatch for {validated_name}"
            )));
        }

        cursor = u64::from(local_offset)
            .checked_add(30 + l_name_len as u64 + l_extra_len as u64 + size_u64)
            .ok_or_else(|| AppError::invalid("backup archive cursor overflow"))?;
        extracted.push(ExtractedEntry {
            path: validated_name,
            size_bytes: size_u64,
            crc32: computed_crc,
        });
    }

    if pos != cd_buf.len() || cursor != u64::from(cd_offset) {
        return Err(AppError::invalid(
            "backup archive contains trailing or unindexed bytes",
        ));
    }

    Ok(extracted)
}

/// Replaces `destination` with `tmp_path` atomically, handling Windows where `rename`
/// does not overwrite an existing target directly.
pub fn atomic_replace_file(tmp_path: &Path, destination: &Path) -> AppResult<()> {
    #[cfg(not(windows))]
    {
        fs::rename(tmp_path, destination)
            .map_err(|e| AppError::internal(format!("failed to commit file atomically: {e}")))
    }
    #[cfg(windows)]
    {
        if !destination.exists() {
            return fs::rename(tmp_path, destination)
                .map_err(|e| AppError::internal(format!("failed to move file into place: {e}")));
        }
        let backup = destination.with_extension(format!(
            "{}.bak-swap",
            destination
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("tmp")
        ));
        let _ = fs::remove_file(&backup);
        fs::rename(destination, &backup)
            .map_err(|e| AppError::internal(format!("failed to stage existing file: {e}")))?;
        match fs::rename(tmp_path, destination) {
            Ok(()) => {
                let _ = fs::remove_file(&backup);
                Ok(())
            }
            Err(e) => {
                let _ = fs::rename(&backup, destination);
                Err(AppError::internal(format!(
                    "failed to replace target file (rolled back): {e}"
                )))
            }
        }
    }
}

fn io_err(e: std::io::Error) -> AppError {
    AppError::internal(format!("backup I/O failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mc-archive-{label}-{}",
            uuid::Uuid::now_v7()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrip_deterministic_zip_with_chinese_path() {
        let dir = temp_dir("roundtrip");
        let zip_a = dir.join("a.zip");
        let zip_b = dir.join("b.zip");
        let mut entries = BTreeMap::new();
        entries.insert(
            "manifest.json".to_owned(),
            ArchiveSource::Bytes(br#"{"formatVersion":1}"#.to_vec()),
        );
        entries.insert(
            "artifacts/季度报告.md".to_owned(),
            ArchiveSource::Bytes("中文内容".as_bytes().to_vec()),
        );
        entries.insert("empty.txt".to_owned(), ArchiveSource::Bytes(Vec::new()));

        write_zip_archive(&zip_a, &entries, ArchiveLimits::default()).unwrap();
        write_zip_archive(&zip_b, &entries, ArchiveLimits::default()).unwrap();
        assert_eq!(fs::read(&zip_a).unwrap(), fs::read(&zip_b).unwrap());

        let stage = dir.join("stage");
        let extracted = extract_zip_archive(&zip_a, &stage, ArchiveLimits::default()).unwrap();
        assert_eq!(extracted.len(), 3);
        assert_eq!(
            fs::read_to_string(stage.join("artifacts/季度报告.md")).unwrap(),
            "中文内容"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_path_traversal_symlink_truncation_corruption_and_size_limit() {
        let dir = temp_dir("reject");
        // Path traversal rejected by validator directly
        for bad in [
            "../evil",
            "a/../../b",
            "/etc/passwd",
            "C:/windows/win.ini",
            "a\\b",
            "CON",
            "a/b.",
            "a//b",
            "a\0b",
        ] {
            assert!(validate_archive_rel_path(bad).is_err(), "should reject {bad}");
        }

        // Valid archive mutated for negative tests
        let zip = dir.join("good.zip");
        let mut entries = BTreeMap::new();
        entries.insert("manifest.json".to_owned(), ArchiveSource::Bytes(b"{}".to_vec()));
        entries.insert("data.bin".to_owned(), ArchiveSource::Bytes(vec![42u8; 64]));
        write_zip_archive(&zip, &entries, ArchiveLimits::default()).unwrap();
        let bytes = fs::read(&zip).unwrap();

        // 1. Truncated archive
        let trunc = dir.join("trunc.zip");
        fs::write(&trunc, &bytes[..bytes.len() - 5]).unwrap();
        assert!(extract_zip_archive(&trunc, &dir.join("s1"), ArchiveLimits::default()).is_err());

        // 2. Trailing garbage bytes
        let mut trail_bytes = bytes.clone();
        trail_bytes.extend_from_slice(b"junk");
        let trail = dir.join("trail.zip");
        fs::write(&trail, &trail_bytes).unwrap();
        assert!(extract_zip_archive(&trail, &dir.join("s2"), ArchiveLimits::default()).is_err());

        // 3. Corrupted payload byte (CRC mismatch)
        let mut bad_crc = bytes.clone();
        let payload_idx = 30 + "data.bin".len();
        bad_crc[payload_idx] ^= 0xff;
        let corrupt = dir.join("corrupt.zip");
        fs::write(&corrupt, &bad_crc).unwrap();
        assert!(extract_zip_archive(&corrupt, &dir.join("s3"), ArchiveLimits::default()).is_err());

        // 4. Symlink mode bit in central directory
        let mut sym_bytes = bytes.clone();
        let eocd_pos = sym_bytes.len() - 22;
        let cd_off = u32::from_le_bytes(sym_bytes[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;
        let symlink_attr = (0o120777u32 << 16).to_le_bytes();
        sym_bytes[cd_off + 38..cd_off + 42].copy_from_slice(&symlink_attr);
        let sym = dir.join("symlink.zip");
        fs::write(&sym, &sym_bytes).unwrap();
        assert!(extract_zip_archive(&sym, &dir.join("s4"), ArchiveLimits::default()).is_err());

        // 5. Path traversal injected directly into both local and central headers
        let mut trav_bytes = bytes.clone();
        let mut bad_name = b"../x.bin".to_vec();
        bad_name.resize("data.bin".len(), b'x');
        trav_bytes[30..30 + bad_name.len()].copy_from_slice(&bad_name);
        trav_bytes[cd_off + 46..cd_off + 46 + bad_name.len()].copy_from_slice(&bad_name);
        let trav = dir.join("trav.zip");
        fs::write(&trav, &trav_bytes).unwrap();
        assert!(extract_zip_archive(&trav, &dir.join("s5"), ArchiveLimits::default()).is_err());

        // 6. Expansion limit breach
        let tight = ArchiveLimits {
            max_total_bytes: 16,
            ..ArchiveLimits::default()
        };
        assert!(extract_zip_archive(&zip, &dir.join("s6"), tight).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    fn single_entry_zip(dir: &Path) -> (PathBuf, Vec<u8>) {
        let zip = dir.join(format!("base-{}.zip", uuid::Uuid::now_v7()));
        let mut entries = BTreeMap::new();
        entries.insert(
            "manifest.json".to_owned(),
            ArchiveSource::Bytes(b"{}".to_vec()),
        );
        write_zip_archive(&zip, &entries, ArchiveLimits::default()).unwrap();
        let bytes = fs::read(&zip).unwrap();
        (zip, bytes)
    }

    fn eocd_offset(bytes: &[u8]) -> usize {
        bytes.len() - 22
    }

    fn cd_offset_of(bytes: &[u8]) -> usize {
        let e = eocd_offset(bytes);
        u32::from_le_bytes(bytes[e + 16..e + 20].try_into().unwrap()) as usize
    }

    fn try_extract(dir: &Path, label: &str, bytes: &[u8]) -> AppResult<Vec<ExtractedEntry>> {
        let path = dir.join(format!("case-{label}-{}.zip", uuid::Uuid::now_v7()));
        fs::write(&path, bytes).unwrap();
        let stage = dir.join(format!("stage-{label}-{}", uuid::Uuid::now_v7()));
        extract_zip_archive(&path, &stage, ArchiveLimits::default())
    }

    #[test]
    fn write_zip_rejects_limits_duplicates_and_handles_file_sources() {
        let dir = temp_dir("write-errors");
        let mut entries = BTreeMap::new();
        entries.insert("a.txt".to_owned(), ArchiveSource::Bytes(b"ab".to_vec()));

        let tiny_entries = ArchiveLimits {
            max_entries: 0,
            ..ArchiveLimits::default()
        };
        assert!(write_zip_archive(&dir.join("x.zip"), &entries, tiny_entries).is_err());
        assert!(write_zip_archive(Path::new("x.zip"), &entries, ArchiveLimits::default()).is_err());

        let mut dup = BTreeMap::new();
        dup.insert("a.txt".to_owned(), ArchiveSource::Bytes(b"1".to_vec()));
        dup.insert("A.TXT".to_owned(), ArchiveSource::Bytes(b"2".to_vec()));
        assert!(write_zip_archive(&dir.join("dup.zip"), &dup, ArchiveLimits::default()).is_err());

        let single_limit = ArchiveLimits {
            max_single_entry_bytes: 1,
            ..ArchiveLimits::default()
        };
        assert!(write_zip_archive(&dir.join("s.zip"), &entries, single_limit).is_err());

        let total_limit = ArchiveLimits {
            max_single_entry_bytes: 100,
            max_total_bytes: 3,
            ..ArchiveLimits::default()
        };
        let mut two = BTreeMap::new();
        two.insert("a.txt".to_owned(), ArchiveSource::Bytes(b"ab".to_vec()));
        two.insert("b.txt".to_owned(), ArchiveSource::Bytes(b"cd".to_vec()));
        assert!(write_zip_archive(&dir.join("t.zip"), &two, total_limit).is_err());

        let mut missing = BTreeMap::new();
        missing.insert(
            "missing.txt".to_owned(),
            ArchiveSource::File(dir.join("nope.bin")),
        );
        assert!(write_zip_archive(&dir.join("m.zip"), &missing, ArchiveLimits::default()).is_err());
        let mut directory_source = BTreeMap::new();
        directory_source.insert("dir.txt".to_owned(), ArchiveSource::File(dir.clone()));
        assert!(
            write_zip_archive(&dir.join("d.zip"), &directory_source, ArchiveLimits::default())
                .is_err()
        );

        let source_file = dir.join("source.bin");
        fs::write(&source_file, b"file-content").unwrap();
        let mut file_entries = BTreeMap::new();
        file_entries.insert(
            "artifacts/source.bin".to_owned(),
            ArchiveSource::File(source_file),
        );
        let archive = dir.join("file.zip");
        write_zip_archive(&archive, &file_entries, ArchiveLimits::default()).unwrap();
        let staged = extract_zip_archive(&archive, &dir.join("file-stage"), ArchiveLimits::default())
            .unwrap();
        assert_eq!(staged.len(), 1);
        assert_eq!(
            fs::read(dir.join("file-stage/artifacts/source.bin")).unwrap(),
            b"file-content"
        );
        let err = write_zip_archive_with_overwrite(
            &archive,
            &file_entries,
            ArchiveLimits::default(),
            false,
        )
        .unwrap_err();
        assert!(err.message.contains("已存在"));
        write_zip_archive_with_overwrite(
            &archive,
            &file_entries,
            ArchiveLimits::default(),
            true,
        )
        .unwrap();

        assert!(read_u16(&[1], 0).is_err());
        assert!(read_u32(&[1, 2, 3], 0).is_err());
        assert_eq!(read_u16(&[1, 2], 0).unwrap(), 0x0201);
        assert_eq!(read_u32(&[1, 2, 3, 4], 0).unwrap(), 0x0403_0201);

        for bad in [
            String::new(),
            "a".repeat(513),
            "bad:name".to_owned(),
            "a\u{7}b".to_owned(),
            "a/b ".to_owned(),
            "nul.txt".to_owned(),
        ] {
            assert!(validate_archive_rel_path(&bad).is_err(), "bad path {bad:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_rejects_non_regular_and_oversized_containers() {
        let dir = temp_dir("container");
        let missing = dir.join("missing.zip");
        assert!(extract_zip_archive(&missing, &dir.join("s0"), ArchiveLimits::default()).is_err());
        assert!(
            extract_zip_archive(&dir, &dir.join("s1"), ArchiveLimits::default()).is_err()
        );
        let tiny = dir.join("tiny.zip");
        fs::write(&tiny, b"short").unwrap();
        assert!(extract_zip_archive(&tiny, &dir.join("s2"), ArchiveLimits::default()).is_err());
        let big = dir.join("big.bin");
        fs::write(&big, vec![0u8; 70 * 1024]).unwrap();
        let zero_limits = ArchiveLimits {
            max_total_bytes: 0,
            max_entries: 0,
            ..ArchiveLimits::default()
        };
        assert!(extract_zip_archive(&big, &dir.join("s3"), zero_limits).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_rejects_every_mutated_zip_invariant() {
        let dir = temp_dir("mutations");
        let (_zip, bytes) = single_entry_zip(&dir);
        let eocd = eocd_offset(&bytes);
        let cd = cd_offset_of(&bytes);

        // EOCD field invariants.
        for patch in vec![
            (eocd + 4, vec![1u8, 0]),
            (eocd + 6, vec![1u8, 0]),
            (eocd + 8, vec![2u8, 0]),
            (eocd + 20, vec![1u8, 0]),
            (eocd + 10, vec![0xffu8, 0xff]),
            (eocd + 12, vec![0xffu8, 0xff, 0xff, 0xff]),
            (eocd + 16, vec![0xffu8, 0xff, 0xff, 0xff]),
        ] {
            let mut b = bytes.clone();
            b[patch.0..patch.0 + patch.1.len()].copy_from_slice(&patch.1);
            assert!(try_extract(&dir, "eocd", &b).is_err(), "patch at {}", patch.0);
        }

        // Zero entry count (cd_size=0, cd_offset=eocd-? => cd_offset = eocd, cd_end=cd_end matches).
        let mut b = bytes.clone();
        b[eocd + 8..eocd + 12].copy_from_slice(&[0, 0, 0, 0]);
        b[eocd + 12..eocd + 16].copy_from_slice(&0u32.to_le_bytes());
        b[eocd + 16..eocd + 20].copy_from_slice(&(eocd as u32).to_le_bytes());
        assert!(try_extract(&dir, "zero-count", &b).is_err());

        // cd_end mismatch.
        let mut b = bytes.clone();
        b[eocd + 16..eocd + 20].copy_from_slice(&((cd + 1) as u32).to_le_bytes());
        assert!(try_extract(&dir, "cd-mismatch", &b).is_err());

        // Central directory too short to hold a header.
        let mut b = bytes.clone();
        b[eocd + 12..eocd + 16].copy_from_slice(&10u32.to_le_bytes());
        b[eocd + 16..eocd + 20].copy_from_slice(&((eocd - 10) as u32).to_le_bytes());
        assert!(try_extract(&dir, "cd-short", &b).is_err());

        // Central directory signature / fields.
        let mut b = bytes.clone();
        b[cd] ^= 0xff;
        assert!(try_extract(&dir, "cd-sig", &b).is_err());

        for (off, value) in vec![
            (cd + 8, vec![1, 0]),
            (cd + 8, vec![8, 0]),
            (cd + 10, vec![8, 0]),
            (cd + 20, vec![9, 0, 0, 0]),
            (cd + 34, vec![1, 0]),
            (cd + 42, vec![1, 0, 0, 0]),
            (cd + 28, vec![0xff, 0xff]),
        ] {
            let mut b = bytes.clone();
            b[off..off + value.len()].copy_from_slice(&value);
            assert!(try_extract(&dir, "cd-field", &b).is_err(), "patch at {off}");
        }

        // Windows reparse attribute + invalid UTF-8 name.
        let mut b = bytes.clone();
        b[cd + 4..cd + 6].copy_from_slice(&0u16.to_le_bytes());
        b[cd + 38..cd + 42].copy_from_slice(&0x0400u32.to_le_bytes());
        assert!(try_extract(&dir, "reparse", &b).is_err());
        let mut b = bytes.clone();
        b[cd + 46] = 0xff;
        assert!(try_extract(&dir, "utf8", &b).is_err());

        // Local header invariants.
        let mut b = bytes.clone();
        b[0] ^= 0xff;
        assert!(try_extract(&dir, "lfh-sig", &b).is_err());
        let mut b = bytes.clone();
        b[6..8].copy_from_slice(&[1, 0]);
        assert!(try_extract(&dir, "lfh-flags", &b).is_err());
        let mut b = bytes.clone();
        b[8..10].copy_from_slice(&[8, 0]);
        assert!(try_extract(&dir, "lfh-method", &b).is_err());
        let mut b = bytes.clone();
        b[30] = b'X';
        assert!(try_extract(&dir, "lfh-name", &b).is_err());

        // Manifest and per-entry size limits.
        let manifest_limit = ArchiveLimits {
            max_manifest_bytes: 0,
            ..ArchiveLimits::default()
        };
        let zip_path = dir.join("limit.zip");
        fs::write(&zip_path, &bytes).unwrap();
        assert!(extract_zip_archive(&zip_path, &dir.join("ls1"), manifest_limit).is_err());
        let single_limit = ArchiveLimits {
            max_single_entry_bytes: 1,
            ..ArchiveLimits::default()
        };
        assert!(extract_zip_archive(&zip_path, &dir.join("ls2"), single_limit).is_err());

        // Staging path cannot be created because it is an existing file.
        let blocking = dir.join("blocking-file");
        fs::write(&blocking, b"x").unwrap();
        assert!(extract_zip_archive(&zip_path, &blocking, ArchiveLimits::default()).is_err());

        // Duplicate case-insensitive names.
        let dup_zip = dir.join("dup-src.zip");
        let mut dup_entries = BTreeMap::new();
        dup_entries.insert("aa.txt".to_owned(), ArchiveSource::Bytes(b"1".to_vec()));
        dup_entries.insert("bb.txt".to_owned(), ArchiveSource::Bytes(b"2".to_vec()));
        write_zip_archive(&dup_zip, &dup_entries, ArchiveLimits::default()).unwrap();
        let mut b = fs::read(&dup_zip).unwrap();
        let cd = cd_offset_of(&b);
        let first_len = 46 + "aa.txt".len();
        b[cd + first_len + 46..cd + first_len + 46 + 2].copy_from_slice(b"AA");
        assert!(try_extract(&dir, "duplicate", &b).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_replace_handles_existing_and_missing_paths() {
        let dir = temp_dir("atomic");
        let tmp = dir.join("new.txt");
        let dest = dir.join("dest.txt");
        fs::write(&tmp, b"new").unwrap();
        fs::write(&dest, b"old").unwrap();
        atomic_replace_file(&tmp, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert!(!tmp.exists());

        let missing_tmp = dir.join("missing.txt");
        let dest2 = dir.join("dest2.txt");
        fs::write(&dest2, b"keep").unwrap();
        assert!(atomic_replace_file(&missing_tmp, &dest2).is_err());
        assert_eq!(fs::read(&dest2).unwrap(), b"keep");

        let dest3 = dir.join("dest3.txt");
        assert!(atomic_replace_file(&missing_tmp, &dest3).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_zip_error_branches_cover_parents_tmp_files_and_entry_count_overflow() {
        let dir = temp_dir("write-more-errors");
        let mut entries = BTreeMap::new();
        entries.insert("a.txt".to_owned(), ArchiveSource::Bytes(b"ab".to_vec()));

        // Destination parent path is a regular file -> create_dir_all fails.
        let blocking = dir.join("blocking");
        fs::write(&blocking, b"x").unwrap();
        let err = write_zip_archive(&blocking.join("out.zip"), &entries, ArchiveLimits::default())
            .unwrap_err();
        assert!(err.message.contains("failed to create backup directory"));

        // Pre-created directory at the temp archive path makes OpenOptions fail.
        let dest = dir.join("out.zip");
        fs::create_dir_all(dir.join(".out.zip.tmp")).unwrap();
        let err = write_zip_archive(&dest, &entries, ArchiveLimits::default()).unwrap_err();
        assert!(err.message.contains("failed to create temp archive"));

        // 65536 entries exceed the 16-bit ZIP entry count field.
        let mut many = BTreeMap::new();
        for i in 0..65_536u32 {
            many.insert(format!("e{i:05}"), ArchiveSource::Bytes(Vec::new()));
        }
        let limits = ArchiveLimits {
            max_entries: 70_000,
            ..ArchiveLimits::default()
        };
        let err = write_zip_archive(&dir.join("many.zip"), &many, limits).unwrap_err();
        assert!(err.message.contains("65535"), "{}", err.message);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_handles_extra_fields_windows_attrs_and_payload_or_staging_failures() {
        let dir = temp_dir("extract-extra");
        let (_base, bytes) = single_entry_zip(&dir);
        let eocd = eocd_offset(&bytes);
        let cd = cd_offset_of(&bytes);

        // Non-Unix origin with no reparse attrs is accepted (covers Windows-origin success branch).
        let mut win = bytes.clone();
        win[cd + 4..cd + 6].copy_from_slice(&0u16.to_le_bytes());
        win[cd + 38..cd + 42].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(try_extract(&dir, "win-normal", &win).unwrap().len(), 1);

        // Valid extra fields in both local and central headers are skipped correctly.
        let old_cd_size = u32::from_le_bytes(bytes[eocd + 12..eocd + 16].try_into().unwrap()) as usize;
        let local_end = 30 + "manifest.json".len();
        let mut local = bytes[..local_end].to_vec();
        local[28..30].copy_from_slice(&4u16.to_le_bytes());
        let payload_and_cd = &bytes[local_end..cd];
        let mut central = bytes[cd..eocd].to_vec();
        central[30..32].copy_from_slice(&4u16.to_le_bytes());
        let mut eocd_bytes = bytes[eocd..].to_vec();
        eocd_bytes[12..16].copy_from_slice(&((old_cd_size + 4) as u32).to_le_bytes());
        eocd_bytes[16..20].copy_from_slice(&((cd + 4) as u32).to_le_bytes());
        let mut with_extra = Vec::new();
        with_extra.extend_from_slice(&local);
        with_extra.extend_from_slice(b"EXT1");
        with_extra.extend_from_slice(payload_and_cd);
        with_extra.extend_from_slice(&central);
        with_extra.extend_from_slice(b"EXTC");
        with_extra.extend_from_slice(&eocd_bytes);
        assert_eq!(try_extract(&dir, "extra", &with_extra).unwrap().len(), 1);

        // Declared payload larger than remaining bytes -> truncated payload error.
        let mut trunc_payload = bytes.clone();
        for range in [
            (18..22, 1000u32),
            (22..26, 1000u32),
            (cd + 20..cd + 24, 1000u32),
            (cd + 24..cd + 28, 1000u32),
        ] {
            trunc_payload[range.0].copy_from_slice(&range.1.to_le_bytes());
        }
        let err = try_extract(&dir, "payload-trunc", &trunc_payload).unwrap_err();
        assert!(err.message.contains("payload is truncated"), "{}", err.message);

        // Extra byte between central directory and EOCD -> trailing/unindexed bytes error.
        let mut trailing_cd = bytes.clone();
        trailing_cd.insert(eocd, b'X');
        let new_eocd = eocd + 1;
        let old_cd_size = u32::from_le_bytes(bytes[eocd + 12..eocd + 16].try_into().unwrap());
        trailing_cd[new_eocd + 12..new_eocd + 16]
            .copy_from_slice(&(old_cd_size + 1).to_le_bytes());
        let err = try_extract(&dir, "cd-trailing", &trailing_cd).unwrap_err();
        assert!(err.message.contains("trailing or unindexed bytes"), "{}", err.message);

        // Pre-existing symlink in staging dir escaping staging root is rejected.
        let escape_zip = dir.join("escape.zip");
        let mut escape_entries = BTreeMap::new();
        escape_entries.insert(
            "link/evil.txt".to_owned(),
            ArchiveSource::Bytes(b"bad".to_vec()),
        );
        write_zip_archive(&escape_zip, &escape_entries, ArchiveLimits::default()).unwrap();
        let stage_sym = dir.join("stage-sym");
        let outside = dir.join("outside");
        fs::create_dir_all(&stage_sym).unwrap();
        fs::create_dir_all(&outside).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, stage_sym.join("link")).unwrap();
        #[cfg(unix)]
        {
            let err = extract_zip_archive(&escape_zip, &stage_sym, ArchiveLimits::default()).unwrap_err();
            assert!(err.message.contains("escapes staging directory"), "{}", err.message);
        }

        // Pre-existing destination file -> create_new fails.
        let base_zip = dir.join("base-file.zip");
        fs::write(&base_zip, &bytes).unwrap();
        let stage_file = dir.join("stage-file");
        fs::create_dir_all(&stage_file).unwrap();
        fs::write(stage_file.join("manifest.json"), b"old").unwrap();
        let err = extract_zip_archive(&base_zip, &stage_file, ArchiveLimits::default()).unwrap_err();
        assert!(err.message.contains("failed to extract backup entry"), "{}", err.message);

        // Parent path blocked by a regular file triggers io_err.
        let nested_zip = dir.join("nested.zip");
        let mut nested = BTreeMap::new();
        nested.insert(
            "a/b.txt".to_owned(),
            ArchiveSource::Bytes(b"nested".to_vec()),
        );
        write_zip_archive(&nested_zip, &nested, ArchiveLimits::default()).unwrap();
        let stage_block = dir.join("stage-block");
        fs::create_dir_all(&stage_block).unwrap();
        fs::write(stage_block.join("a"), b"block").unwrap();
        let err = extract_zip_archive(&nested_zip, &stage_block, ArchiveLimits::default()).unwrap_err();
        assert!(err.message.contains("backup I/O failed"), "{}", err.message);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_crc_and_size_surfaces_read_errors() {
        // /proc/self/mem is a regular file whose read fails with EIO.
        let err = file_crc_and_size(Path::new("/proc/self/mem")).unwrap_err();
        assert!(err.message.contains("failed to read backup source file"));
    }
}
