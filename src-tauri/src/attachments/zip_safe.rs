//! Bounded, read-only pure-Rust ZIP archive reader for OOXML containers (`.xlsx`, `.docx`).
//!
//! Security guarantees:
//! - Strictly in-memory (zero file extraction to disk, zero zip-slip risk).
//! - Rejects path traversal (`..`), absolute/UNC/drive paths, NUL bytes, duplicate entries.
//! - Rejects encrypted entries, Unix symlinks, ZIP64 overflows, unknown compression methods.
//! - Enforces entry-count cap, per-entry expanded byte cap, cumulative archive expanded
//!   byte cap, compression-ratio zip-bomb check, and CRC-32 verification.

use crate::attachments::limits::{
    check_expansion_budget, validate_archive_relative_path, MAX_ZIP_COMPRESSION_RATIO,
    MAX_ZIP_ENTRIES, MAX_ZIP_ENTRY_BYTES, MAX_ZIP_TOTAL_EXPANDED_BYTES,
};
use crate::contract::{AppError, AppResult};
use flate2::read::DeflateDecoder;
use std::collections::HashSet;
use std::io::Read;

const EOCD_SIG: &[u8] = b"PK\x05\x06";
const CD_SIG: &[u8] = b"PK\x01\x02";
const LFH_SIG: &[u8] = b"PK\x03\x04";
const MAX_EOCD_SCAN: usize = 22 + 65_535;
const UNIX_IFMT: u32 = 0o170000;
const UNIX_IFLNK: u32 = 0o120000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntryInfo {
    pub name: String,
    pub method: u16,
    pub flags: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
}

fn read_u16_le(buf: &[u8], off: usize) -> AppResult<u16> {
    let slice = buf
        .get(off..off + 2)
        .ok_or_else(|| AppError::invalid("ZIP 结构被截断"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> AppResult<u32> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| AppError::invalid("ZIP 结构被截断"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Scans backwards from EOF to locate the End of Central Directory record.
fn find_eocd(data: &[u8]) -> AppResult<usize> {
    if data.len() < 22 {
        return Err(AppError::invalid("ZIP 文件过短，无法解析中央目录"));
    }
    let start = data.len().saturating_sub(MAX_EOCD_SCAN);
    for idx in (start..=data.len() - 22).rev() {
        if &data[idx..idx + 4] == EOCD_SIG {
            let comment_len = read_u16_le(data, idx + 20)? as usize;
            if idx + 22 + comment_len == data.len() {
                return Ok(idx);
            }
        }
    }
    Err(AppError::invalid("未找到合法的 ZIP 中央目录结束标记（EOCD）"))
}

/// Parses and validates all central directory entries without decompressing anything.
pub fn list_central_directory(data: &[u8]) -> AppResult<Vec<ZipEntryInfo>> {
    let eocd = find_eocd(data)?;
    let disk_no = read_u16_le(data, eocd + 4)?;
    let cd_disk = read_u16_le(data, eocd + 6)?;
    if disk_no != 0 || cd_disk != 0 {
        return Err(AppError::invalid("不支持分卷 ZIP 归档"));
    }
    let total_entries = read_u16_le(data, eocd + 10)?;
    let cd_size = read_u32_le(data, eocd + 12)?;
    let cd_offset = read_u32_le(data, eocd + 16)?;
    if total_entries == 0xFFFF || cd_size == 0xFFFFFFFF || cd_offset == 0xFFFFFFFF {
        return Err(AppError::invalid("不支持 ZIP64 超大归档，请缩小文件体积"));
    }
    if total_entries as usize > MAX_ZIP_ENTRIES {
        return Err(AppError::invalid(format!(
            "归档条目数超过安全上限（最大 {MAX_ZIP_ENTRIES}，当前 {total_entries}）"
        )));
    }
    let cd_start = cd_offset as usize;
    let cd_end = cd_start
        .checked_add(cd_size as usize)
        .ok_or_else(|| AppError::invalid("ZIP 中央目录偏移溢出"))?;
    if cd_end > eocd {
        return Err(AppError::invalid("ZIP 中央目录边界越界"));
    }

    let mut pos = cd_start;
    let mut entries = Vec::with_capacity(total_entries as usize);
    let mut seen_lower = HashSet::new();
    let mut declared_total: u64 = 0;

    for _ in 0..total_entries {
        if pos + 46 > cd_end || &data[pos..pos + 4] != CD_SIG {
            return Err(AppError::invalid("ZIP 中央目录条目损坏"));
        }
        let version_made_by = read_u16_le(data, pos + 4)?;
        let flags = read_u16_le(data, pos + 8)?;
        let method = read_u16_le(data, pos + 10)?;
        let crc32 = read_u32_le(data, pos + 16)?;
        let comp_size = u64::from(read_u32_le(data, pos + 20)?);
        let uncomp_size = u64::from(read_u32_le(data, pos + 24)?);
        let name_len = read_u16_le(data, pos + 28)? as usize;
        let extra_len = read_u16_le(data, pos + 30)? as usize;
        let comment_len = read_u16_le(data, pos + 32)? as usize;
        let ext_attr = read_u32_le(data, pos + 38)?;
        let lfh_offset = u64::from(read_u32_le(data, pos + 42)?);

        let header_end = pos + 46;
        let name_end = header_end + name_len;
        let entry_end = name_end + extra_len + comment_len;
        if entry_end > cd_end {
            return Err(AppError::invalid("ZIP 条目长度越界"));
        }

        // Encrypted entries (bit 0) are rejected outright.
        if flags & 0x0001 != 0 {
            return Err(AppError::invalid("不支持加密的 Office 文档或压缩包"));
        }
        // Only Store (0) and Deflate (8) are accepted.
        if method != 0 && method != 8 {
            return Err(AppError::invalid(format!(
                "不支持的 ZIP 压缩算法（method={method}）"
            )));
        }
        // Reject Unix symlinks inside archives.
        let creator_os = (version_made_by >> 8) as u8;
        if creator_os == 3 && ((ext_attr >> 16) & UNIX_IFMT) == UNIX_IFLNK {
            return Err(AppError::invalid("归档包含符号链接条目，已拒绝"));
        }

        let raw_name = std::str::from_utf8(&data[header_end..name_end])
            .map_err(|_| AppError::invalid("ZIP 条目文件名不是合法 UTF-8"))?;
        let is_dir = raw_name.ends_with('/') || raw_name.ends_with('\\');
        if !is_dir {
            let safe_name = validate_archive_relative_path(raw_name)?;
            let lower = safe_name.to_ascii_lowercase();
            if !seen_lower.insert(lower) {
                return Err(AppError::invalid(format!(
                    "归档存在重复条目路径（已拒绝）：{safe_name}"
                )));
            }
            if uncomp_size > MAX_ZIP_ENTRY_BYTES {
                return Err(AppError::invalid(format!(
                    "归档条目 {safe_name} 声称的解压体积超过上限"
                )));
            }
            declared_total = declared_total
                .checked_add(uncomp_size)
                .ok_or_else(|| AppError::invalid("归档解压总体积溢出"))?;
            if declared_total > MAX_ZIP_TOTAL_EXPANDED_BYTES {
                return Err(AppError::invalid(format!(
                    "归档声称的解压总体积超过安全上限（最大 {} MiB）",
                    MAX_ZIP_TOTAL_EXPANDED_BYTES / (1024 * 1024)
                )));
            }
            entries.push(ZipEntryInfo {
                name: safe_name,
                method,
                flags,
                crc32,
                compressed_size: comp_size,
                uncompressed_size: uncomp_size,
                local_header_offset: lfh_offset,
            });
        }
        pos = entry_end;
    }

    Ok(entries)
}

/// Safe bounded reader wrapping raw ZIP bytes with cumulative expansion tracking.
pub struct SafeZipReader<'a> {
    data: &'a [u8],
    entries: Vec<ZipEntryInfo>,
    total_expanded: u64,
}

impl<'a> SafeZipReader<'a> {
    pub fn open(data: &'a [u8]) -> AppResult<Self> {
        let entries = list_central_directory(data)?;
        Ok(Self {
            data,
            entries,
            total_expanded: 0,
        })
    }

    pub fn entries(&self) -> &[ZipEntryInfo] {
        &self.entries
    }

    pub fn contains_ci(&self, path: &str) -> bool {
        let target = path.to_ascii_lowercase();
        self.entries
            .iter()
            .any(|e| e.name.to_ascii_lowercase() == target)
    }

    /// Reads an entry by case-insensitive normalized archive path, enforcing all
    /// decompression size, ratio, and CRC-32 checks.
    pub fn read_entry_ci(&mut self, path: &str) -> AppResult<Option<Vec<u8>>> {
        let clean = validate_archive_relative_path(path)?;
        let target_lower = clean.to_ascii_lowercase();
        let Some(entry) = self
            .entries
            .iter()
            .find(|e| e.name.to_ascii_lowercase() == target_lower)
            .cloned()
        else {
            return Ok(None);
        };
        let bytes = self.read_entry(&entry)?;
        Ok(Some(bytes))
    }

    pub fn read_entry_utf8_ci(&mut self, path: &str) -> AppResult<Option<String>> {
        let Some(bytes) = self.read_entry_ci(path)? else {
            return Ok(None);
        };
        let text = String::from_utf8(bytes)
            .map_err(|_| AppError::invalid(format!("OOXML 条目不是合法 UTF-8：{path}")))?;
        Ok(Some(text))
    }

    fn read_entry(&mut self, entry: &ZipEntryInfo) -> AppResult<Vec<u8>> {
        let lfh = usize::try_from(entry.local_header_offset)
            .map_err(|_| AppError::invalid("ZIP 本地头偏移溢出"))?;
        if lfh + 30 > self.data.len() || &self.data[lfh..lfh + 4] != LFH_SIG {
            return Err(AppError::invalid(format!(
                "ZIP 本地文件头损坏：{}",
                entry.name
            )));
        }
        let lfh_flags = read_u16_le(self.data, lfh + 6)?;
        if lfh_flags & 0x0001 != 0 {
            return Err(AppError::invalid("不支持加密的 ZIP 条目"));
        }
        let lfh_method = read_u16_le(self.data, lfh + 8)?;
        if lfh_method != entry.method {
            return Err(AppError::invalid("ZIP 中央目录与本地头压缩方式不一致"));
        }
        let name_len = read_u16_le(self.data, lfh + 26)? as usize;
        let extra_len = read_u16_le(self.data, lfh + 28)? as usize;
        let data_start = lfh
            .checked_add(30)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .ok_or_else(|| AppError::invalid("ZIP 条目数据偏移溢出"))?;
        let comp_len = usize::try_from(entry.compressed_size)
            .map_err(|_| AppError::invalid("ZIP 压缩长度溢出"))?;
        let data_end = data_start
            .checked_add(comp_len)
            .ok_or_else(|| AppError::invalid("ZIP 条目数据结束偏移溢出"))?;
        if data_end > self.data.len() {
            return Err(AppError::invalid(format!(
                "ZIP 条目数据被截断：{}",
                entry.name
            )));
        }
        let compressed = &self.data[data_start..data_end];
        let remaining_total = MAX_ZIP_TOTAL_EXPANDED_BYTES.saturating_sub(self.total_expanded);
        let allowed_entry = MAX_ZIP_ENTRY_BYTES.min(remaining_total);

        let mut out = Vec::new();
        match entry.method {
            0 => {
                if compressed.len() as u64 > allowed_entry {
                    return Err(AppError::invalid(format!(
                        "归档条目 {} 超出解压上限",
                        entry.name
                    )));
                }
                out.extend_from_slice(compressed);
            }
            8 => {
                let mut decoder = DeflateDecoder::new(compressed).take(allowed_entry + 1);
                let mut buf = [0u8; 8192];
                loop {
                    let n = decoder.read(&mut buf).map_err(|e| {
                        AppError::invalid(format!("ZIP 条目 {} 解压失败：{e}", entry.name))
                    })?;
                    if n == 0 {
                        break;
                    }
                    let next_len = (out.len() as u64).saturating_add(n as u64);
                    let next_total = self.total_expanded.saturating_add(next_len);
                    check_expansion_budget(
                        entry.compressed_size,
                        next_len,
                        next_total,
                        MAX_ZIP_ENTRY_BYTES,
                        MAX_ZIP_TOTAL_EXPANDED_BYTES,
                        MAX_ZIP_COMPRESSION_RATIO,
                        &entry.name,
                    )?;
                    out.extend_from_slice(&buf[..n]);
                }
            }
            other => {
                return Err(AppError::invalid(format!(
                    "不支持的 ZIP 压缩方式：{other}"
                )));
            }
        }

        // Verify actual CRC-32 matches central directory (skip only zero CRC? no, enforce strictly).
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&out);
        let actual_crc = hasher.finalize();
        if actual_crc != entry.crc32 {
            return Err(AppError::invalid(format!(
                "ZIP 条目 {} CRC-32 校验失败，文件可能已损坏",
                entry.name
            )));
        }

        // If data-descriptor flag wasn't used, confirm uncompressed length matches.
        if (entry.flags & 0x0008) == 0 && out.len() as u64 != entry.uncompressed_size {
            return Err(AppError::invalid(format!(
                "ZIP 条目 {} 实际解压大小与声明不符",
                entry.name
            )));
        }

        self.total_expanded = self.total_expanded.saturating_add(out.len() as u64);
        check_expansion_budget(
            entry.compressed_size,
            out.len() as u64,
            self.total_expanded,
            MAX_ZIP_ENTRY_BYTES,
            MAX_ZIP_TOTAL_EXPANDED_BYTES,
            MAX_ZIP_COMPRESSION_RATIO,
            &entry.name,
        )?;
        Ok(out)
    }
}
