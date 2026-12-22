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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::limits::MAX_ZIP_ENTRIES;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write;

    struct Z<'a> {
        name: &'a [u8],
        data: &'a [u8],
        method: u16,
        flags: u16,
        made_by: u16,
        ext_attr: u32,
        crc: Option<u32>,
        uncomp_size: Option<u32>,
        comp_size: Option<u32>,
        raw: bool,
    }

    impl<'a> Z<'a> {
        fn store(name: &'a str, data: &'a [u8]) -> Self {
            Self {
                name: name.as_bytes(),
                data,
                method: 0,
                flags: 0,
                made_by: 20,
                ext_attr: 0,
                crc: None,
                uncomp_size: None,
                comp_size: None,
                raw: false,
            }
        }
        fn store_bytes(name: &'a [u8], data: &'a [u8]) -> Self {
            Self {
                name,
                data,
                method: 0,
                flags: 0,
                made_by: 20,
                ext_attr: 0,
                crc: None,
                uncomp_size: None,
                comp_size: None,
                raw: false,
            }
        }
        fn deflate(name: &'a str, data: &'a [u8]) -> Self {
            Self {
                name: name.as_bytes(),
                data,
                method: 8,
                flags: 0,
                made_by: 20,
                ext_attr: 0,
                crc: None,
                uncomp_size: None,
                comp_size: None,
                raw: false,
            }
        }
    }

    fn build(entries: &[Z<'_>]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for e in entries {
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(e.data);
            let crc = e.crc.unwrap_or_else(|| hasher.finalize());
            let compressed = if e.method == 8 && !e.raw {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
                enc.write_all(e.data).unwrap();
                enc.finish().unwrap()
            } else {
                e.data.to_vec()
            };
            let comp_size = e.comp_size.unwrap_or(compressed.len() as u32);
            let uncomp_size = e.uncomp_size.unwrap_or(e.data.len() as u32);
            let lfh_offset = out.len() as u32;

            out.extend_from_slice(LFH_SIG);
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&e.flags.to_le_bytes());
            out.extend_from_slice(&e.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&comp_size.to_le_bytes());
            out.extend_from_slice(&uncomp_size.to_le_bytes());
            out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(e.name);
            out.extend_from_slice(&compressed);

            cd.extend_from_slice(CD_SIG);
            cd.extend_from_slice(&e.made_by.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&e.flags.to_le_bytes());
            cd.extend_from_slice(&e.method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&comp_size.to_le_bytes());
            cd.extend_from_slice(&uncomp_size.to_le_bytes());
            cd.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&e.ext_attr.to_le_bytes());
            cd.extend_from_slice(&lfh_offset.to_le_bytes());
            cd.extend_from_slice(e.name);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(EOCD_SIG);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn find_from(hay: &[u8], needle: &[u8], from: usize) -> usize {
        from + hay[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .unwrap()
    }

    fn eocd_offset(zip: &[u8]) -> usize {
        let mut best = 0;
        for i in 0..=zip.len() - 4 {
            if &zip[i..i + 4] == EOCD_SIG {
                best = i;
            }
        }
        best
    }

    fn read_u16_at(zip: &[u8], off: usize) -> u16 {
        u16::from_le_bytes([zip[off], zip[off + 1]])
    }

    fn cd_offset(zip: &[u8]) -> usize {
        let eocd = eocd_offset(zip);
        u32::from_le_bytes([
            zip[eocd + 16],
            zip[eocd + 17],
            zip[eocd + 18],
            zip[eocd + 19],
        ]) as usize
    }

    fn cd_entry(zip: &[u8], index: usize) -> usize {
        let mut pos = cd_offset(zip);
        for i in 0..=index {
            if i == index {
                return pos;
            }
            let name_len = read_u16_at(zip, pos + 28) as usize;
            let extra = read_u16_at(zip, pos + 30) as usize;
            let comment = read_u16_at(zip, pos + 32) as usize;
            pos += 46 + name_len + extra + comment;
        }
        unreachable!()
    }

    fn patch_u16(zip: &mut [u8], off: usize, value: u16) {
        zip[off..off + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn patch_u32(zip: &mut [u8], off: usize, value: u32) {
        zip[off..off + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn reader_exposes_entries_contains_ci_and_reads_utf8_optionally() {
        let bytes = build(&[
            Z::store("xl/", b""),
            Z::store("xl/Workbook.xml", b"<workbook/>"),
            Z::store("xl/binary.dat", &[0xFF, 0xFE]),
        ]);
        let mut reader = SafeZipReader::open(&bytes).unwrap();
        assert_eq!(reader.entries().len(), 2);
        assert!(reader.contains_ci("xl/workbook.xml"));
        assert!(reader.contains_ci("XL/WORKBOOK.XML"));
        assert!(!reader.contains_ci("xl/missing.xml"));

        assert_eq!(
            reader.read_entry_ci("xl/workbook.xml").unwrap().as_deref(),
            Some(b"<workbook/>".as_slice())
        );
        assert_eq!(reader.read_entry_ci("xl/missing.xml").unwrap(), None);
        assert_eq!(reader.read_entry_utf8_ci("xl/missing.xml").unwrap(), None);
        assert_eq!(
            reader.read_entry_utf8_ci("xl/workbook.xml").unwrap().as_deref(),
            Some("<workbook/>")
        );
        let invalid_utf8 = reader.read_entry_utf8_ci("xl/binary.dat").unwrap_err();
        assert!(invalid_utf8.message.contains("不是合法 UTF-8"));
        assert_eq!(
            reader.read_entry_ci("xl/binary.dat").unwrap().as_deref(),
            Some([0xFFu8, 0xFE].as_slice())
        );
        let traversal = reader.read_entry_ci("../escape.txt").unwrap_err();
        assert!(traversal.message.contains("目录遍历") || traversal.message.contains("拒绝"));
    }

    #[test]
    fn central_directory_errors_cover_eocd_disk_zip64_limits_and_bad_entries() {
        assert!(list_central_directory(b"short").is_err());

        let base = build(&[Z::store("a.txt", b"a")]);
        let eocd = eocd_offset(&base);

        let mut bad_comment = base.clone();
        patch_u16(&mut bad_comment, eocd + 20, 1);
        assert!(list_central_directory(&bad_comment)
            .unwrap_err()
            .message
            .contains("未找到合法"));

        let mut multi_disk = base.clone();
        patch_u16(&mut multi_disk, eocd + 4, 1);
        assert!(list_central_directory(&multi_disk)
            .unwrap_err()
            .message
            .contains("分卷"));

        // ZIP64 sentinels in entry count or central directory size.
        let mut zip64_entries = base.clone();
        patch_u16(&mut zip64_entries, eocd + 10, 0xFFFF);
        assert!(list_central_directory(&zip64_entries)
            .unwrap_err()
            .message
            .contains("ZIP64"));
        let mut zip64_size = base.clone();
        patch_u32(&mut zip64_size, eocd + 12, 0xFFFF_FFFF);
        assert!(list_central_directory(&zip64_size)
            .unwrap_err()
            .message
            .contains("ZIP64"));
        let mut zip64_offset = base.clone();
        patch_u32(&mut zip64_offset, eocd + 16, 0xFFFF_FFFF);
        assert!(list_central_directory(&zip64_offset).is_err());

        let mut too_many = base.clone();
        patch_u16(&mut too_many, eocd + 10, MAX_ZIP_ENTRIES as u16 + 1);
        assert!(list_central_directory(&too_many)
            .unwrap_err()
            .message
            .contains("条目数超过安全上限"));

        let mut cd_oob = base.clone();
        patch_u32(&mut cd_oob, eocd + 12, 0xFFFF);
        assert!(list_central_directory(&cd_oob)
            .unwrap_err()
            .message
            .contains("边界越界"));

        let mut bad_cd_sig = base.clone();
        let cd = cd_offset(&bad_cd_sig);
        bad_cd_sig[cd] = b'X';
        assert!(list_central_directory(&bad_cd_sig)
            .unwrap_err()
            .message
            .contains("条目损坏"));

        let mut name_oob = base.clone();
        let entry = cd_entry(&name_oob, 0);
        patch_u16(&mut name_oob, entry + 28, 0xFFFF);
        assert!(list_central_directory(&name_oob)
            .unwrap_err()
            .message
            .contains("条目长度越界"));

        let dup = build(&[Z::store("xl/A.xml", b"1"), Z::store("xl/a.xml", b"2")]);
        assert!(list_central_directory(&dup)
            .unwrap_err()
            .message
            .contains("重复条目"));

        let unsupported = build(&[Z {
            name: b"a.bin",
            data: b"x",
            method: 12,
            flags: 0,
            made_by: 20,
            ext_attr: 0,
            crc: None,
            uncomp_size: None,
            comp_size: None,
            raw: true,
        }]);
        assert!(list_central_directory(&unsupported)
            .unwrap_err()
            .message
            .contains("不支持的 ZIP 压缩算法"));

        let symlink = build(&[Z {
            name: b"link",
            data: b"target",
            method: 0,
            flags: 0,
            made_by: (3u16 << 8) | 20,
            ext_attr: 0o120777u32 << 16,
            crc: None,
            uncomp_size: None,
            comp_size: None,
            raw: false,
        }]);
        assert!(list_central_directory(&symlink)
            .unwrap_err()
            .message
            .contains("符号链接"));

        let bad_name = build(&[Z::store_bytes(&[0xFF, b'a'], b"x")]);
        assert!(list_central_directory(&bad_name)
            .unwrap_err()
            .message
            .contains("不是合法 UTF-8"));

        let traversal = build(&[Z::store("../escape.txt", b"x")]);
        assert!(list_central_directory(&traversal).is_err());

        let huge_entry = build(&[Z {
            name: b"huge",
            data: b"x",
            method: 0,
            flags: 0,
            made_by: 20,
            ext_attr: 0,
            crc: None,
            uncomp_size: Some(MAX_ZIP_ENTRY_BYTES as u32 + 1),
            comp_size: None,
            raw: false,
        }]);
        assert!(list_central_directory(&huge_entry)
            .unwrap_err()
            .message
            .contains("声称的解压体积超过上限"));

        let names = ["a", "b", "c", "d", "e"];
        let mut big_entries = Vec::new();
        let datas = [b"1".as_slice(), b"2", b"3", b"4", b"5"];
        for (i, name) in names.iter().enumerate() {
            big_entries.push(Z {
                name: name.as_bytes(),
                data: datas[i],
                method: 0,
                flags: 0,
                made_by: 20,
                ext_attr: 0,
                crc: None,
                uncomp_size: Some(MAX_ZIP_ENTRY_BYTES as u32),
                comp_size: None,
                raw: false,
            });
        }
        let total_expanded = build(&big_entries);
        assert!(list_central_directory(&total_expanded)
            .unwrap_err()
            .message
            .contains("声称的解压总体积超过安全上限"));

        let empty = build(&[]);
        assert!(list_central_directory(&empty).unwrap().is_empty());
    }

    #[test]
    fn read_entry_validates_local_header_encryption_method_size_crc_and_deflate() {
        let base = build(&[Z::store("file.txt", b"abc")]);
        let mut reader = SafeZipReader::open(&base).unwrap();
        assert_eq!(reader.read_entry_ci("file.txt").unwrap().as_deref(), Some(b"abc".as_slice()));

        // Corrupt LFH signature.
        let mut bad_lfh = base.clone();
        bad_lfh[0] = b'X';
        let mut r = SafeZipReader::open(&bad_lfh).unwrap();
        assert!(r.read_entry_ci("file.txt")
            .unwrap_err()
            .message
            .contains("本地文件头损坏"));

        // LFH offset points out of range.
        let mut lfh_oob = base.clone();
        let entry = cd_entry(&lfh_oob, 0);
        patch_u32(&mut lfh_oob, entry + 42, 0xFFFF_FFF0);
        let mut r = SafeZipReader::open(&lfh_oob).unwrap();
        assert!(r.read_entry_ci("file.txt").is_err());

        // LFH encrypted flag set.
        let mut encrypted = base.clone();
        patch_u16(&mut encrypted, 6, 0x0001);
        let mut r = SafeZipReader::open(&encrypted).unwrap();
        assert!(r.read_entry_ci("file.txt")
            .unwrap_err()
            .message
            .contains("不支持加密的 ZIP 条目"));

        // LFH method differs from central directory method.
        let mut mismatch = base.clone();
        patch_u16(&mut mismatch, 8, 8);
        let mut r = SafeZipReader::open(&mismatch).unwrap();
        assert!(r.read_entry_ci("file.txt")
            .unwrap_err()
            .message
            .contains("压缩方式不一致"));

        // Central directory compressed_size exceeds available data.
        let mut truncated = base.clone();
        let entry = cd_entry(&truncated, 0);
        patch_u32(&mut truncated, entry + 20, 0xFFFF);
        let mut r = SafeZipReader::open(&truncated).unwrap();
        assert!(r.read_entry_ci("file.txt")
            .unwrap_err()
            .message
            .contains("数据被截断"));

        let bad_crc = build(&[Z {
            name: b"crc.txt",
            data: b"abc",
            method: 0,
            flags: 0,
            made_by: 20,
            ext_attr: 0,
            crc: Some(0xDEAD_BEEF),
            uncomp_size: None,
            comp_size: None,
            raw: false,
        }]);
        let mut r = SafeZipReader::open(&bad_crc).unwrap();
        assert!(r.read_entry_ci("crc.txt")
            .unwrap_err()
            .message
            .contains("CRC-32 校验失败"));

        let bad_size = build(&[Z {
            name: b"size.txt",
            data: b"abc",
            method: 0,
            flags: 0,
            made_by: 20,
            ext_attr: 0,
            crc: None,
            uncomp_size: Some(99),
            comp_size: None,
            raw: false,
        }]);
        let mut r = SafeZipReader::open(&bad_size).unwrap();
        assert!(r.read_entry_ci("size.txt")
            .unwrap_err()
            .message
            .contains("实际解压大小与声明不符"));

        let data_descriptor = build(&[Z {
            name: b"desc.txt",
            data: b"abc",
            method: 0,
            flags: 0x0008,
            made_by: 20,
            ext_attr: 0,
            crc: None,
            uncomp_size: Some(99),
            comp_size: None,
            raw: false,
        }]);
        let mut r = SafeZipReader::open(&data_descriptor).unwrap();
        assert_eq!(r.read_entry_ci("desc.txt").unwrap().as_deref(), Some(b"abc".as_slice()));

        let valid_deflate = build(&[Z::deflate("d.txt", b"hello deflate world")]);
        let mut r = SafeZipReader::open(&valid_deflate).unwrap();
        assert_eq!(
            r.read_entry_ci("d.txt").unwrap().as_deref(),
            Some(b"hello deflate world".as_slice())
        );

        let corrupt_deflate = build(&[Z {
            name: b"bad.bin",
            data: b"not-deflate",
            method: 8,
            flags: 0,
            made_by: 20,
            ext_attr: 0,
            crc: Some(0),
            uncomp_size: Some(10),
            comp_size: None,
            raw: true,
        }]);
        let mut r = SafeZipReader::open(&corrupt_deflate).unwrap();
        assert!(r.read_entry_ci("bad.bin")
            .unwrap_err()
            .message
            .contains("解压失败"));

        // Directly constructed reader with unsupported entry method hits read_entry's fallback arm.
        let mut lfh = Vec::new();
        lfh.extend_from_slice(LFH_SIG);
        lfh.extend_from_slice(&20u16.to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes());
        lfh.extend_from_slice(&12u16.to_le_bytes());
        lfh.extend_from_slice(&[0u8; 16]);
        lfh.extend_from_slice(&1u16.to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes());
        lfh.extend_from_slice(b"x");
        let mut r = SafeZipReader {
            data: &lfh,
            entries: vec![ZipEntryInfo {
                name: "x".to_owned(),
                method: 12,
                flags: 0,
                crc32: 0,
                compressed_size: 0,
                uncompressed_size: 0,
                local_header_offset: 0,
            }],
            total_expanded: 0,
        };
        assert!(r.read_entry_ci("x")
            .unwrap_err()
            .message
            .contains("不支持的 ZIP 压缩方式"));
        let _ = find_from(&lfh, LFH_SIG, 0);

        // Cumulative expanded budget leaves too little room for a stored entry.
        let small = build(&[Z::store("x", b"0123456789")]);
        let mut reader = SafeZipReader::open(&small).unwrap();
        reader.total_expanded = MAX_ZIP_TOTAL_EXPANDED_BYTES - 5;
        assert!(reader
            .read_entry_ci("x")
            .unwrap_err()
            .message
            .contains("超出解压上限"));
    }
}
