//! Offline, bounded pure-Rust text PDF parser.
//!
//! Supports classic xref tables, xref streams (`/Type /XRef`), object streams
//! (`/Type /ObjStm`), `/FlateDecode` streams, `/ToUnicode` CMaps (`bfchar`/`bfrange`),
//! WinAnsi / PDFDocEncoding / UTF-16BE strings, and explicit 1-based page selection.
//!
//! Safety & honesty guarantees:
//! - Detects `/Encrypt` -> returns `PdfParseStatus::Encrypted` (never fakes text).
//! - Detects scanned/image-only PDFs -> returns `PdfParseStatus::ScannedNoText`
//!   (never fakes OCR text).
//! - `render_pdf_page_image` fails explicitly when no offline PDF renderer is bundled.
//! - Enforces page count, object count, per-stream, total expansion, compression ratio,
//!   and `CancellationToken` caps.

use crate::attachments::limits::{
    check_expansion_budget, MAX_PDF_COMPRESSION_RATIO, MAX_PDF_OBJECTS, MAX_PDF_PAGES,
    MAX_PDF_STREAM_BYTES, MAX_PDF_TOTAL_EXPANDED_BYTES,
};
use crate::contract::{AppError, AppResult};
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PdfParseStatus {
    Ok,
    Encrypted,
    ScannedNoText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageInfo {
    /// 1-based page number.
    pub page: usize,
    pub char_count: usize,
    pub has_images: bool,
    pub sample_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPreview {
    pub status: PdfParseStatus,
    pub page_count: usize,
    pub total_chars: usize,
    pub can_render_page_images: bool,
    pub pages: Vec<PdfPageInfo>,
    pub message: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageSlice {
    pub page_start: usize,
    pub page_end: usize,
    pub total_pages: usize,
    pub pages: Vec<(usize, String)>,
    pub content: String,
    pub char_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
enum PdfObj {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Name(String),
    Str(Vec<u8>),
    Array(Vec<PdfObj>),
    Dict(HashMap<String, PdfObj>),
    Stream {
        dict: HashMap<String, PdfObj>,
        data: Vec<u8>,
    },
    Ref(u32, u16),
}

impl PdfObj {
    fn as_dict(&self) -> Option<&HashMap<String, PdfObj>> {
        match self {
            Self::Dict(d) | Self::Stream { dict: d, .. } => Some(d),
            _ => None,
        }
    }
    fn as_name(&self) -> Option<&str> {
        match self {
            Self::Name(n) => Some(n.as_str()),
            _ => None,
        }
    }
    fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            Self::Real(f) if f.is_finite() => Some(*f as i64),
            _ => None,
        }
    }
    fn as_real(&self) -> Option<f64> {
        match self {
            Self::Real(f) => Some(*f),
            Self::Int(i) => Some(*i as f64),
            _ => None,
        }
    }
    fn as_array(&self) -> Option<&[PdfObj]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }
    fn as_ref(&self) -> Option<(u32, u16)> {
        match self {
            Self::Ref(num, gen) => Some((*num, *gen)),
            _ => None,
        }
    }
    fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Str(b) => Some(b.as_slice()),
            _ => None,
        }
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, b'\0' | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8], pos: usize) -> Self {
        Self { buf, pos }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.buf.len() {
            let b = self.buf[self.pos];
            if is_ws(b) {
                self.pos += 1;
            } else if b == b'%' {
                while self.pos < self.buf.len() && !matches!(self.buf[self.pos], b'\n' | b'\r') {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn read_token(&mut self) -> Option<&'a [u8]> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.buf.len() && !is_ws(self.buf[self.pos]) && !is_delim(self.buf[self.pos]) {
            self.pos += 1;
        }
        if self.pos > start {
            Some(&self.buf[start..self.pos])
        } else {
            None
        }
    }

    fn parse_obj(&mut self, depth: usize) -> Option<PdfObj> {
        if depth > 48 {
            return None;
        }
        self.skip_ws();
        if self.pos >= self.buf.len() {
            return None;
        }
        let b = self.buf[self.pos];
        match b {
            b'/' => {
                self.pos += 1;
                let start = self.pos;
                while self.pos < self.buf.len()
                    && !is_ws(self.buf[self.pos])
                    && !is_delim(self.buf[self.pos])
                {
                    self.pos += 1;
                }
                let raw = &self.buf[start..self.pos];
                Some(PdfObj::Name(decode_pdf_name(raw)))
            }
            b'(' => Some(PdfObj::Str(self.parse_literal_string()?)),
            b'<' => {
                if self.buf.get(self.pos + 1) == Some(&b'<') {
                    self.pos += 2;
                    let mut dict = HashMap::new();
                    loop {
                        self.skip_ws();
                        if self.pos + 1 < self.buf.len()
                            && self.buf[self.pos] == b'>'
                            && self.buf[self.pos + 1] == b'>'
                        {
                            self.pos += 2;
                            break;
                        }
                        if self.pos >= self.buf.len() {
                            return None;
                        }
                        let key = match self.parse_obj(depth + 1)? {
                            PdfObj::Name(n) => n,
                            _ => return None,
                        };
                        let val = self.parse_obj(depth + 1)?;
                        dict.insert(key, val);
                    }
                    // Check for following `stream` keyword.
                    let saved = self.pos;
                    self.skip_ws();
                    if self.buf[self.pos..].starts_with(b"stream")
                        && self
                            .buf
                            .get(self.pos + 6)
                            .is_some_and(|&c| c == b'\r' || c == b'\n')
                    {
                        self.pos += 6;
                        if self.buf.get(self.pos) == Some(&b'\r') {
                            self.pos += 1;
                        }
                        if self.buf.get(self.pos) == Some(&b'\n') {
                            self.pos += 1;
                        }
                        let data_start = self.pos;
                        let length_hint = dict
                            .get("Length")
                            .and_then(PdfObj::as_int)
                            .and_then(|n| usize::try_from(n).ok());
                        let data_end = if let Some(len) = length_hint {
                            let candidate = data_start.saturating_add(len);
                            if candidate <= self.buf.len()
                                && self.buf[candidate..].trim_ascii_start().starts_with(b"endstream")
                            {
                                candidate
                            } else {
                                find_endstream(self.buf, data_start)?
                            }
                        } else {
                            find_endstream(self.buf, data_start)?
                        };
                        let raw_data = self.buf[data_start..data_end].to_vec();
                        self.pos = data_end;
                        self.skip_ws();
                        if self.buf[self.pos..].starts_with(b"endstream") {
                            self.pos += 9;
                        }
                        Some(PdfObj::Stream {
                            dict,
                            data: raw_data,
                        })
                    } else {
                        self.pos = saved;
                        Some(PdfObj::Dict(dict))
                    }
                } else {
                    Some(PdfObj::Str(self.parse_hex_string()?))
                }
            }
            b'[' => {
                self.pos += 1;
                let mut arr = Vec::new();
                loop {
                    self.skip_ws();
                    if self.buf.get(self.pos) == Some(&b']') {
                        self.pos += 1;
                        break;
                    }
                    if self.pos >= self.buf.len() {
                        return None;
                    }
                    arr.push(self.parse_obj(depth + 1)?);
                }
                Some(PdfObj::Array(arr))
            }
            _ => {
                let tok = self.read_token()?;
                match tok {
                    b"true" => Some(PdfObj::Bool(true)),
                    b"false" => Some(PdfObj::Bool(false)),
                    b"null" => Some(PdfObj::Null),
                    _ => {
                        let s = std::str::from_utf8(tok).ok()?;
                        if let Ok(i) = s.parse::<i64>() {
                            // Peek ahead for `<gen> R` indirect reference.
                            let saved = self.pos;
                            if i >= 0 {
                                if let Some(gen_tok) = self.read_token() {
                                    if let Ok(gen) =
                                        std::str::from_utf8(gen_tok).ok().unwrap_or("").parse::<u16>()
                                    {
                                        if self.read_token() == Some(b"R") {
                                            return Some(PdfObj::Ref(i as u32, gen));
                                        }
                                    }
                                }
                            }
                            self.pos = saved;
                            Some(PdfObj::Int(i))
                        } else if let Ok(f) = s.parse::<f64>() {
                            Some(PdfObj::Real(f))
                        } else {
                            None
                        }
                    }
                }
            }
        }
    }

    fn parse_literal_string(&mut self) -> Option<Vec<u8>> {
        if self.buf.get(self.pos) != Some(&b'(') {
            return None;
        }
        self.pos += 1;
        let mut out = Vec::new();
        let mut depth = 1usize;
        while self.pos < self.buf.len() && depth > 0 {
            let b = self.buf[self.pos];
            self.pos += 1;
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b'(');
                }
                b')' => {
                    depth -= 1;
                    if depth > 0 {
                        out.push(b')');
                    }
                }
                b'\\' => {
                    let esc = *self.buf.get(self.pos)?;
                    self.pos += 1;
                    match esc {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'(' | b')' | b'\\' => out.push(esc),
                        b'\r' => {
                            if self.buf.get(self.pos) == Some(&b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut val = (esc - b'0') as u16;
                            for _ in 0..2 {
                                if let Some(&d) = self.buf.get(self.pos) {
                                    if (b'0'..=b'7').contains(&d) {
                                        val = (val << 3) | (d - b'0') as u16;
                                        self.pos += 1;
                                    } else {
                                        break;
                                    }
                                }
                            }
                            out.push((val & 0xFF) as u8);
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
        Some(out)
    }

    fn parse_hex_string(&mut self) -> Option<Vec<u8>> {
        if self.buf.get(self.pos) != Some(&b'<') {
            return None;
        }
        self.pos += 1;
        let mut nibbles = Vec::new();
        while self.pos < self.buf.len() {
            let b = self.buf[self.pos];
            self.pos += 1;
            if b == b'>' {
                break;
            }
            if is_ws(b) {
                continue;
            }
            let nib = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return None,
            };
            nibbles.push(nib);
        }
        if nibbles.len() % 2 == 1 {
            nibbles.push(0);
        }
        let mut out = Vec::with_capacity(nibbles.len() / 2);
        for pair in nibbles.chunks_exact(2) {
            out.push((pair[0] << 4) | pair[1]);
        }
        Some(out)
    }
}

fn find_endstream(buf: &[u8], start: usize) -> Option<usize> {
    let needle = b"endstream";
    let idx = buf[start..]
        .windows(needle.len())
        .position(|w| w == needle)?;
    let mut end = start + idx;
    while end > start && matches!(buf[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    Some(end)
}

fn decode_pdf_name(raw: &[u8]) -> String {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'#' && i + 2 < raw.len() {
            let hex = std::str::from_utf8(&raw[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|s| u8::from_str_radix(s, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct PdfDoc<'a> {
    raw: &'a [u8],
    objects: HashMap<u32, PdfObj>,
    total_expanded: u64,
    warnings: Vec<String>,
}

impl<'a> PdfDoc<'a> {
    fn parse(raw: &'a [u8], cancel: Option<&CancellationToken>) -> AppResult<(Self, Option<u32>)> {
        let mut objects = HashMap::new();
        let mut pos = 0usize;
        let mut obj_count = 0usize;
        let mut root_ref: Option<u32> = None;
        let mut encrypted = false;

        // Linear indirect-object scan handles both classic xref and xref-stream PDFs
        // reliably while remaining resilient to minor offset skew in synthetic fixtures.
        while pos < raw.len() {
            if let Some(tok) = cancel {
                if obj_count & 0x01FF == 0 && tok.is_cancelled() {
                    return Err(AppError::invalid("PDF 解析已取消"));
                }
            }
            if let Some(next_offset) = find_obj_header(raw, pos) {
                let (obj_num, body_start) = next_offset;
                obj_count += 1;
                if obj_count > MAX_PDF_OBJECTS {
                    return Err(AppError::invalid(format!(
                        "PDF 对象数超过安全上限（最大 {MAX_PDF_OBJECTS}）"
                    )));
                }
                let mut cur = Cursor::new(raw, body_start);
                if let Some(obj) = cur.parse_obj(0) {
                    if let Some(d) = obj.as_dict() {
                        if d.contains_key("Encrypt") {
                            encrypted = true;
                        }
                        if d.get("Type").and_then(PdfObj::as_name) == Some("Catalog") {
                            root_ref = Some(obj_num);
                        } else if d.get("Type").and_then(PdfObj::as_name) == Some("XRef") {
                            if let Some((r, _)) = d.get("Root").and_then(PdfObj::as_ref) {
                                root_ref.get_or_insert(r);
                            }
                        }
                    }
                    objects.insert(obj_num, obj);
                    pos = cur.pos.max(body_start + 1);
                } else {
                    pos = body_start + 1;
                }
            } else {
                break;
            }
        }

        // Also inspect classic `trailer << ... >>` dictionaries for `/Encrypt` and `/Root`.
        let mut search = 0usize;
        while let Some(rel) = raw[search..].windows(7).position(|w| w == b"trailer") {
            let after = search + rel + 7;
            let mut cur = Cursor::new(raw, after);
            if let Some(PdfObj::Dict(d)) = cur.parse_obj(0) {
                if d.contains_key("Encrypt") {
                    encrypted = true;
                }
                if let Some((r, _)) = d.get("Root").and_then(PdfObj::as_ref) {
                    root_ref = Some(r);
                }
            }
            search = after;
        }

        let mut doc = Self {
            raw,
            objects,
            total_expanded: 0,
            warnings: Vec::new(),
        };

        if encrypted {
            return Err(AppError::invalid("__PDF_ENCRYPTED__"));
        }

        // Expand any `/Type /ObjStm` object streams (bounded).
        let objstm_ids: Vec<u32> = doc
            .objects
            .iter()
            .filter_map(|(&id, obj)| match obj {
                PdfObj::Stream { dict, .. }
                    if dict.get("Type").and_then(PdfObj::as_name) == Some("ObjStm") =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect();
        for id in objstm_ids {
            if let Some(tok) = cancel {
                if tok.is_cancelled() {
                    return Err(AppError::invalid("PDF 解析已取消"));
                }
            }
            let _ = doc.unpack_obj_stream(id, &mut root_ref);
        }

        // Fallback: if header lacked trailer/XRef Root pointer, find Catalog object.
        if root_ref.is_none() {
            for (&id, obj) in &doc.objects {
                if obj
                    .as_dict()
                    .and_then(|d| d.get("Type"))
                    .and_then(PdfObj::as_name)
                    == Some("Catalog")
                {
                    root_ref = Some(id);
                    break;
                }
            }
        }
        let _ = doc.raw;
        Ok((doc, root_ref))
    }

    fn unpack_obj_stream(&mut self, obj_id: u32, root_ref: &mut Option<u32>) -> AppResult<()> {
        let Some(PdfObj::Stream { dict, data }) = self.objects.get(&obj_id).cloned() else {
            return Ok(());
        };
        let n = dict.get("N").and_then(PdfObj::as_int).unwrap_or(0) as usize;
        let first = dict.get("First").and_then(PdfObj::as_int).unwrap_or(0) as usize;
        if n == 0 || first == 0 || n > 10_000 {
            return Ok(());
        }
        let decoded = self.decode_stream(&dict, &data, "ObjStm")?;
        if first > decoded.len() {
            return Ok(());
        }
        let header = String::from_utf8_lossy(&decoded[..first]);
        let nums: Vec<usize> = header
            .split_whitespace()
            .filter_map(|s| s.parse::<usize>().ok())
            .collect();
        if nums.len() < n * 2 {
            return Ok(());
        }
        for pair in nums[..n * 2].chunks_exact(2) {
            let embedded_id = pair[0] as u32;
            let offset = first.saturating_add(pair[1]);
            if offset >= decoded.len() {
                continue;
            }
            let mut cur = Cursor::new(&decoded, offset);
            if let Some(obj) = cur.parse_obj(0) {
                if obj
                    .as_dict()
                    .and_then(|d| d.get("Type"))
                    .and_then(PdfObj::as_name)
                    == Some("Catalog")
                {
                    *root_ref = Some(embedded_id);
                }
                if obj.as_dict().is_some_and(|d| d.contains_key("Encrypt")) {
                    return Err(AppError::invalid("__PDF_ENCRYPTED__"));
                }
                self.objects.entry(embedded_id).or_insert(obj);
            }
        }
        Ok(())
    }

    fn resolve<'b>(&'b self, obj: &'b PdfObj) -> Option<&'b PdfObj> {
        let mut current = obj;
        for _ in 0..8 {
            match current {
                PdfObj::Ref(id, _) => current = self.objects.get(id)?,
                other => return Some(other),
            }
        }
        None
    }

    fn decode_stream(
        &mut self,
        dict: &HashMap<String, PdfObj>,
        data: &[u8],
        label: &str,
    ) -> AppResult<Vec<u8>> {
        let filter_name = match dict.get("Filter") {
            Some(PdfObj::Name(n)) => Some(n.as_str()),
            Some(PdfObj::Array(arr)) if arr.len() == 1 => arr[0].as_name(),
            Some(PdfObj::Array(arr)) if arr.is_empty() => None,
            Some(_) => {
                self.warnings
                    .push(format!("PDF 流（{label}）使用多重或未知过滤器，已跳过"));
                return Ok(Vec::new());
            }
            None => None,
        };
        match filter_name {
            None => {
                let next_total = self.total_expanded.saturating_add(data.len() as u64);
                check_expansion_budget(
                    data.len() as u64,
                    data.len() as u64,
                    next_total,
                    MAX_PDF_STREAM_BYTES,
                    MAX_PDF_TOTAL_EXPANDED_BYTES,
                    MAX_PDF_COMPRESSION_RATIO,
                    label,
                )?;
                self.total_expanded = next_total;
                Ok(data.to_vec())
            }
            Some("FlateDecode") | Some("Fl") => {
                let remaining = MAX_PDF_TOTAL_EXPANDED_BYTES.saturating_sub(self.total_expanded);
                let allowed = MAX_PDF_STREAM_BYTES.min(remaining);
                let mut decoder = ZlibDecoder::new(data).take(allowed + 1);
                let mut out = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = match decoder.read(&mut buf) {
                        Ok(n) => n,
                        Err(e) => {
                            return Err(AppError::invalid(format!(
                                "PDF FlateDecode 解压失败（{label}）：{e}"
                            )));
                        }
                    };
                    if n == 0 {
                        break;
                    }
                    let next_len = (out.len() as u64).saturating_add(n as u64);
                    let next_total = self.total_expanded.saturating_add(next_len);
                    check_expansion_budget(
                        data.len() as u64,
                        next_len,
                        next_total,
                        MAX_PDF_STREAM_BYTES,
                        MAX_PDF_TOTAL_EXPANDED_BYTES,
                        MAX_PDF_COMPRESSION_RATIO,
                        label,
                    )?;
                    out.extend_from_slice(&buf[..n]);
                }
                self.total_expanded = self.total_expanded.saturating_add(out.len() as u64);
                Ok(out)
            }
            Some(other) => {
                self.warnings
                    .push(format!("PDF 流（{label}）使用暂不支持的压缩过滤器 {other}"));
                Ok(Vec::new())
            }
        }
    }

    fn collect_pages(
        &self,
        node_id: u32,
        inherited_resources: Option<HashMap<String, PdfObj>>,
        visited: &mut HashSet<u32>,
        out: &mut Vec<(u32, HashMap<String, PdfObj>)>,
    ) -> AppResult<()> {
        if !visited.insert(node_id) {
            return Err(AppError::invalid("PDF 页面树存在循环引用，已拒绝"));
        }
        let Some(node_obj) = self.objects.get(&node_id) else {
            return Ok(());
        };
        let Some(dict) = node_obj.as_dict() else {
            return Ok(());
        };
        let merged_resources = match dict.get("Resources").and_then(|r| self.resolve(r)).and_then(PdfObj::as_dict) {
            Some(r) => r.clone(),
            None => inherited_resources.unwrap_or_default(),
        };
        let node_type = dict.get("Type").and_then(PdfObj::as_name);
        if node_type == Some("Page") || (!dict.contains_key("Kids") && dict.contains_key("Contents")) {
            out.push((node_id, merged_resources));
            if out.len() > MAX_PDF_PAGES {
                return Err(AppError::invalid(format!(
                    "PDF 页数超过安全上限（最大 {MAX_PDF_PAGES} 页）"
                )));
            }
            return Ok(());
        }
        if let Some(kids) = dict.get("Kids").and_then(|k| self.resolve(k)).and_then(PdfObj::as_array) {
            for kid in kids {
                if let Some((kid_id, _)) = kid.as_ref() {
                    self.collect_pages(kid_id, Some(merged_resources.clone()), visited, out)?;
                }
            }
        }
        Ok(())
    }

    fn build_font_cmaps(
        &mut self,
        resources: &HashMap<String, PdfObj>,
    ) -> HashMap<String, ToUnicodeMap> {
        let mut maps = HashMap::new();
        let font_dict = resources
            .get("Font")
            .and_then(|f| self.resolve(f))
            .and_then(PdfObj::as_dict)
            .cloned();
        let Some(font_dict) = font_dict else {
            return maps;
        };
        for (font_name, font_val) in font_dict {
            let to_unicode_ref = self
                .resolve(&font_val)
                .and_then(PdfObj::as_dict)
                .and_then(|fd| fd.get("ToUnicode"))
                .cloned();
            let Some(tu_obj) = to_unicode_ref else {
                continue;
            };
            let stream_pair = match self.resolve(&tu_obj) {
                Some(PdfObj::Stream { dict, data }) => Some((dict.clone(), data.clone())),
                _ => None,
            };
            if let Some((sdict, sdata)) = stream_pair {
                if let Ok(decoded) = self.decode_stream(&sdict, &sdata, "ToUnicode") {
                    if let Ok(text) = std::str::from_utf8(&decoded) {
                        maps.insert(font_name, ToUnicodeMap::parse(text));
                    }
                }
            }
        }
        maps
    }

    fn page_has_images(&self, resources: &HashMap<String, PdfObj>) -> bool {
        let Some(xobjs) = resources
            .get("XObject")
            .and_then(|x| self.resolve(x))
            .and_then(PdfObj::as_dict)
        else {
            return false;
        };
        xobjs.values().any(|v| {
            self.resolve(v)
                .and_then(PdfObj::as_dict)
                .and_then(|d| d.get("Subtype"))
                .and_then(PdfObj::as_name)
                == Some("Image")
        })
    }

    fn extract_page_text(
        &mut self,
        page_id: u32,
        resources: &HashMap<String, PdfObj>,
    ) -> AppResult<String> {
        let font_maps = self.build_font_cmaps(resources);
        let contents = self
            .objects
            .get(&page_id)
            .and_then(PdfObj::as_dict)
            .and_then(|d| d.get("Contents"))
            .cloned();
        let Some(contents) = contents else {
            return Ok(String::new());
        };
        let stream_refs: Vec<(HashMap<String, PdfObj>, Vec<u8>)> = match contents {
            PdfObj::Ref(id, _) => match self.objects.get(&id) {
                Some(PdfObj::Stream { dict, data }) => vec![(dict.clone(), data.clone())],
                Some(PdfObj::Array(arr)) => arr
                    .iter()
                    .filter_map(|item| match self.resolve(item) {
                        Some(PdfObj::Stream { dict, data }) => Some((dict.clone(), data.clone())),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            },
            PdfObj::Array(arr) => arr
                .iter()
                .filter_map(|item| match self.resolve(item) {
                    Some(PdfObj::Stream { dict, data }) => Some((dict.clone(), data.clone())),
                    _ => None,
                })
                .collect(),
            PdfObj::Stream { dict, data } => vec![(dict, data)],
            _ => Vec::new(),
        };

        let mut combined = Vec::new();
        for (dict, data) in stream_refs {
            let chunk = self.decode_stream(&dict, &data, "PageContent")?;
            if !chunk.is_empty() {
                if !combined.is_empty() {
                    combined.push(b'\n');
                }
                combined.extend_from_slice(&chunk);
            }
        }
        Ok(interpret_text_stream(&combined, &font_maps))
    }
}

fn find_obj_header(buf: &[u8], start: usize) -> Option<(u32, usize)> {
    let mut pos = start;
    while pos < buf.len() {
        // Must sit at start of file or after whitespace/delimiter.
        if pos > 0 && !is_ws(buf[pos - 1]) && !is_delim(buf[pos - 1]) {
            pos += 1;
            continue;
        }
        if !buf[pos].is_ascii_digit() {
            pos += 1;
            continue;
        }
        let num_start = pos;
        while pos < buf.len() && buf[pos].is_ascii_digit() {
            pos += 1;
        }
        let obj_num_slice = &buf[num_start..pos];
        let mut p = pos;
        if p >= buf.len() || !is_ws(buf[p]) {
            continue;
        }
        while p < buf.len() && is_ws(buf[p]) {
            p += 1;
        }
        let gen_start = p;
        while p < buf.len() && buf[p].is_ascii_digit() {
            p += 1;
        }
        if p == gen_start || p >= buf.len() || !is_ws(buf[p]) {
            continue;
        }
        while p < buf.len() && is_ws(buf[p]) {
            p += 1;
        }
        if buf[p..].starts_with(b"obj")
            && buf.get(p + 3).is_some_and(|&c| is_ws(c) || is_delim(c))
        {
            if let Ok(obj_num) = std::str::from_utf8(obj_num_slice).unwrap_or("").parse::<u32>() {
                return Some((obj_num, p + 3));
            }
        }
    }
    None
}

#[derive(Default)]
struct ToUnicodeMap {
    single_byte: HashMap<u8, String>,
    two_byte: HashMap<u16, String>,
}

impl ToUnicodeMap {
    fn parse(cmap: &str) -> Self {
        let mut map = Self::default();
        let tokens: Vec<&str> = cmap.split_whitespace().collect();
        let mut i = 0usize;
        while i < tokens.len() {
            if tokens[i] == "beginbfchar" {
                i += 1;
                while i + 1 < tokens.len() && tokens[i] != "endbfchar" {
                    if let (Some(src), Some(dst)) =
                        (parse_cmap_hex(tokens[i]), parse_cmap_hex(tokens[i + 1]))
                    {
                        let text = decode_utf16be(&dst);
                        map.insert(&src, text);
                    }
                    i += 2;
                }
            } else if tokens[i] == "beginbfrange" {
                i += 1;
                while i + 2 < tokens.len() && tokens[i] != "endbfrange" {
                    if tokens[i + 2].starts_with('[') {
                        // Array form: <start> <end> [ <u1> <u2> ... ]
                        let start_bytes = parse_cmap_hex(tokens[i]);
                        i += 2;
                        let mut offset = 0u32;
                        while i < tokens.len() {
                            let tok = tokens[i];
                            i += 1;
                            let inner = tok.trim_matches(['[', ']']);
                            if !inner.is_empty() {
                                if let (Some(ref sb), Some(ub)) =
                                    (&start_bytes, parse_cmap_hex(inner))
                                {
                                    let text = decode_utf16be(&ub);
                                    map.insert_offset(sb, offset, text);
                                    offset += 1;
                                }
                            }
                            if tok.contains(']') {
                                break;
                            }
                        }
                    } else {
                        if let (Some(start_b), Some(end_b), Some(dst_b)) = (
                            parse_cmap_hex(tokens[i]),
                            parse_cmap_hex(tokens[i + 1]),
                            parse_cmap_hex(tokens[i + 2]),
                        ) {
                            if start_b.len() == end_b.len() && start_b.len() <= 2 {
                                let start_code = bytes_to_u32(&start_b);
                                let end_code = bytes_to_u32(&end_b);
                                let mut dst_code = bytes_to_u32(&dst_b);
                                let span = end_code.saturating_sub(start_code).min(4096);
                                for delta in 0..=span {
                                    if let Some(ch) = char::from_u32(dst_code) {
                                        map.insert_offset(&start_b, delta, ch.to_string());
                                    }
                                    dst_code = dst_code.saturating_add(1);
                                }
                            }
                        }
                        i += 3;
                    }
                }
            } else {
                i += 1;
            }
        }
        map
    }

    fn insert(&mut self, src: &[u8], val: String) {
        if src.len() == 1 {
            self.single_byte.insert(src[0], val);
        } else if src.len() == 2 {
            self.two_byte.insert(u16::from_be_bytes([src[0], src[1]]), val);
        }
    }

    fn insert_offset(&mut self, start: &[u8], delta: u32, val: String) {
        if start.len() == 1 {
            if let Ok(code) = u8::try_from(u32::from(start[0]) + delta) {
                self.single_byte.insert(code, val);
            }
        } else if start.len() == 2 {
            let base = u32::from(u16::from_be_bytes([start[0], start[1]]));
            if let Ok(code) = u16::try_from(base + delta) {
                self.two_byte.insert(code, val);
            }
        }
    }

    fn decode(&self, bytes: &[u8]) -> Option<String> {
        if !self.two_byte.is_empty() && bytes.len() % 2 == 0 {
            let mut out = String::new();
            let mut matched = false;
            for pair in bytes.chunks_exact(2) {
                let code = u16::from_be_bytes([pair[0], pair[1]]);
                if let Some(s) = self.two_byte.get(&code) {
                    out.push_str(s);
                    matched = true;
                } else {
                    out.push(' ');
                }
            }
            if matched {
                return Some(out);
            }
        }
        if !self.single_byte.is_empty() {
            let mut out = String::new();
            for &b in bytes {
                if let Some(s) = self.single_byte.get(&b) {
                    out.push_str(s);
                } else if (0x20..=0x7E).contains(&b) {
                    out.push(b as char);
                }
            }
            return Some(out);
        }
        None
    }
}

fn parse_cmap_hex(token: &str) -> Option<Vec<u8>> {
    let trimmed = token.trim().strip_prefix('<')?.strip_suffix('>')?;
    if trimmed.is_empty() || trimmed.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    for i in (0..trimmed.len()).step_by(2) {
        out.push(u8::from_str_radix(&trimmed[i..i + 2], 16).ok()?);
    }
    Some(out)
}

fn bytes_to_u32(bytes: &[u8]) -> u32 {
    let mut v = 0u32;
    for &b in bytes {
        v = (v << 8) | u32::from(b);
    }
    v
}

fn decode_utf16be(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|p| u16::from_be_bytes([p[0], p[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn decode_pdf_string(bytes: &[u8], font_map: Option<&ToUnicodeMap>) -> String {
    if let Some(map) = font_map {
        if let Some(decoded) = map.decode(bytes) {
            return decoded;
        }
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16be(rest);
    }
    // Try UTF-8 if valid, otherwise fall back to Windows-1252 (WinAnsiEncoding subset).
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    cow.into_owned()
}

fn interpret_text_stream(stream: &[u8], font_maps: &HashMap<String, ToUnicodeMap>) -> String {
    let mut cur = Cursor::new(stream, 0);
    let mut operands: Vec<PdfObj> = Vec::new();
    let mut current_font: Option<String> = None;
    let mut in_text = false;
    let mut out = String::new();
    let mut last_y: Option<f64> = None;

    let push_newline = |s: &mut String| {
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
    };

    while cur.pos < cur.buf.len() {
        cur.skip_ws();
        if cur.pos >= cur.buf.len() {
            break;
        }
        let b = cur.buf[cur.pos];
        if matches!(b, b'/' | b'(' | b'<' | b'[' | b'0'..=b'9' | b'-' | b'+' | b'.') {
            if let Some(obj) = cur.parse_obj(0) {
                operands.push(obj);
                if operands.len() > 256 {
                    operands.drain(..128);
                }
            } else {
                cur.pos += 1;
            }
            continue;
        }
        let Some(op) = cur.read_token() else {
            cur.pos += 1;
            continue;
        };
        match op {
            b"BT" => {
                in_text = true;
                last_y = None;
            }
            b"ET" => {
                in_text = false;
                push_newline(&mut out);
            }
            b"Tf" if in_text => {
                if operands.len() >= 2 {
                    current_font = operands[operands.len() - 2].as_name().map(str::to_owned);
                }
            }
            b"Td" | b"TD" if in_text => {
                if operands.len() >= 2 {
                    let ty = operands[operands.len() - 1].as_real().unwrap_or(0.0);
                    if ty.abs() > 1.0 {
                        push_newline(&mut out);
                    }
                }
            }
            b"Tm" if in_text => {
                if operands.len() >= 6 {
                    let y = operands[operands.len() - 1].as_real().unwrap_or(0.0);
                    if let Some(prev) = last_y {
                        if (y - prev).abs() > 1.0 {
                            push_newline(&mut out);
                        }
                    }
                    last_y = Some(y);
                }
            }
            b"T*" if in_text => push_newline(&mut out),
            b"Tj" if in_text => {
                if let Some(bytes) = operands.last().and_then(PdfObj::as_bytes) {
                    let map = current_font.as_deref().and_then(|f| font_maps.get(f));
                    out.push_str(&decode_pdf_string(bytes, map));
                }
            }
            b"'" | b"\"" if in_text => {
                push_newline(&mut out);
                if let Some(bytes) = operands.last().and_then(PdfObj::as_bytes) {
                    let map = current_font.as_deref().and_then(|f| font_maps.get(f));
                    out.push_str(&decode_pdf_string(bytes, map));
                }
            }
            b"TJ" if in_text => {
                if let Some(items) = operands.last().and_then(PdfObj::as_array) {
                    let map = current_font.as_deref().and_then(|f| font_maps.get(f));
                    for item in items {
                        match item {
                            PdfObj::Str(bytes) => out.push_str(&decode_pdf_string(bytes, map)),
                            PdfObj::Int(n) if *n < -150 => {
                                if !out.ends_with(' ') && !out.ends_with('\n') {
                                    out.push(' ');
                                }
                            }
                            PdfObj::Real(n) if *n < -150.0 => {
                                if !out.ends_with(' ') && !out.ends_with('\n') {
                                    out.push(' ');
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        operands.clear();
    }
    out.trim().to_owned()
}

fn load_pages(
    bytes: &[u8],
    cancel: Option<&CancellationToken>,
) -> AppResult<Result<(Vec<(usize, String, bool)>, Vec<String>), PdfParseStatus>> {
    if !bytes[..bytes.len().min(1024)]
        .windows(5)
        .any(|w| w == b"%PDF-")
    {
        return Err(AppError::invalid("文件不包含合法的 %PDF- 文件头"));
    }
    let (mut doc, root_ref) = match PdfDoc::parse(bytes, cancel) {
        Ok(res) => res,
        Err(e) if e.message == "__PDF_ENCRYPTED__" => {
            return Ok(Err(PdfParseStatus::Encrypted));
        }
        Err(e) => return Err(e),
    };
    let Some(catalog_id) = root_ref else {
        return Err(AppError::invalid("PDF 缺少 Catalog 根节点，无法读取页面"));
    };
    let pages_id = doc
        .objects
        .get(&catalog_id)
        .and_then(PdfObj::as_dict)
        .and_then(|d| d.get("Pages"))
        .and_then(PdfObj::as_ref)
        .map(|(id, _)| id)
        .ok_or_else(|| AppError::invalid("PDF Catalog 缺少 /Pages 引用"))?;
    let mut visited = HashSet::new();
    let mut page_nodes = Vec::new();
    doc.collect_pages(pages_id, None, &mut visited, &mut page_nodes)?;
    if page_nodes.is_empty() {
        return Err(AppError::invalid("PDF 未包含任何页面"));
    }

    let mut pages = Vec::with_capacity(page_nodes.len());
    for (idx, (page_id, resources)) in page_nodes.into_iter().enumerate() {
        if let Some(tok) = cancel {
            if tok.is_cancelled() {
                return Err(AppError::invalid("PDF 解析已取消"));
            }
        }
        let has_images = doc.page_has_images(&resources);
        let text = doc.extract_page_text(page_id, &resources)?;
        pages.push((idx + 1, text, has_images));
    }
    Ok(Ok((pages, doc.warnings)))
}

pub fn parse_preview(bytes: &[u8], cancel: Option<&CancellationToken>) -> AppResult<PdfPreview> {
    match load_pages(bytes, cancel)? {
        Err(PdfParseStatus::Encrypted) => Ok(PdfPreview {
            status: PdfParseStatus::Encrypted,
            page_count: 0,
            total_chars: 0,
            can_render_page_images: false,
            pages: Vec::new(),
            message: Some("该 PDF 已加密，暂不支持离线文本提取。请先解除密码保护后重新导入。".to_owned()),
            warnings: vec!["encryptedPdfUnsupported".to_owned()],
        }),
        Ok((pages, mut warnings)) => {
            let total_chars: usize = pages.iter().map(|(_, text, _)| text.chars().count()).sum();
            let page_infos: Vec<PdfPageInfo> = pages
                .into_iter()
                .map(|(page, text, has_images)| {
                    let sample_text: String = text.chars().take(160).collect();
                    PdfPageInfo {
                        page,
                        char_count: text.chars().count(),
                        has_images,
                        sample_text,
                    }
                })
                .collect();
            if total_chars == 0 {
                warnings.push("scannedPdfNoText".to_owned());
                Ok(PdfPreview {
                    status: PdfParseStatus::ScannedNoText,
                    page_count: page_infos.len(),
                    total_chars: 0,
                    can_render_page_images: false,
                    pages: page_infos,
                    message: Some(
                        "该 PDF 未包含可提取文本（可能为扫描件或纯图片 PDF）。当前构建未内置离线 PDF 页面渲染器，无法直接将页面转为图片；请先将需要分析的页面导出为 PNG/JPEG/WebP 后导入。"
                            .to_owned(),
                    ),
                    warnings,
                })
            } else {
                Ok(PdfPreview {
                    status: PdfParseStatus::Ok,
                    page_count: page_infos.len(),
                    total_chars,
                    can_render_page_images: false,
                    pages: page_infos,
                    message: None,
                    warnings,
                })
            }
        }
        Err(_) => unreachable!(),
    }
}

/// Extracts explicit 1-based inclusive PDF pages. Never fakes text for encrypted/scanned PDFs.
pub fn extract_page_range(
    bytes: &[u8],
    page_start: usize,
    page_end: usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<PdfPageSlice> {
    if page_start == 0 || page_end < page_start {
        return Err(AppError::invalid(format!(
            "PDF 页码范围无效：{page_start}-{page_end}（从 1 开始）"
        )));
    }
    match load_pages(bytes, cancel)? {
        Err(PdfParseStatus::Encrypted) => Err(AppError::invalid(
            "该 PDF 已加密，暂不支持离线文本提取",
        )),
        Ok((pages, warnings)) => {
            let total_pages = pages.len();
            if page_start > total_pages {
                return Err(AppError::invalid(format!(
                    "起始页码 {page_start} 超出总页数 {total_pages}"
                )));
            }
            let actual_end = page_end.min(total_pages);
            let selected: Vec<(usize, String)> = pages
                .into_iter()
                .filter(|(p, _, _)| *p >= page_start && *p <= actual_end)
                .map(|(p, t, _)| (p, t))
                .collect();
            let content = selected
                .iter()
                .map(|(p, t)| format!("[第 {p} 页]\n{t}"))
                .collect::<Vec<_>>()
                .join("\n\n");
            let char_count = content.chars().count();
            if content.trim().is_empty()
                || selected.iter().all(|(_, t)| t.trim().is_empty())
            {
                return Err(AppError::invalid(format!(
                    "所选第 {page_start}-{actual_end} 页未包含可提取文本（可能为扫描页）。当前构建未内置离线 PDF 页面渲染器，请将该页导出为 PNG/JPEG/WebP 后导入。"
                )));
            }
            Ok(PdfPageSlice {
                page_start,
                page_end: actual_end,
                total_pages,
                pages: selected,
                content,
                char_count,
                warnings,
            })
        }
        Err(_) => unreachable!(),
    }
}

/// Explicit honesty stub for PDF page rasterization: no offline PDF renderer (PDFium/PDF.js)
/// is bundled in this desktop build, so we fail cleanly instead of faking an image or text.
pub fn render_pdf_page_image(_bytes: &[u8], page: usize) -> AppResult<Vec<u8>> {
    Err(AppError::invalid(format!(
        "当前构建未内置离线 PDF 页面渲染器，无法将第 {page} 页渲染为图片；请先将所需页面导出为 PNG、JPEG 或 WebP 后导入（不会伪造文本或图像）。"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    fn deflate(data: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn stream_obj(dict: HashMap<String, PdfObj>, data: &[u8]) -> PdfObj {
        PdfObj::Stream {
            dict,
            data: data.to_vec(),
        }
    }

    fn filter_dict(filter: PdfObj) -> HashMap<String, PdfObj> {
        HashMap::from([("Filter".to_owned(), filter)])
    }

    fn empty_doc(raw: &[u8]) -> PdfDoc<'_> {
        PdfDoc {
            raw,
            objects: HashMap::new(),
            total_expanded: 0,
            warnings: Vec::new(),
        }
    }

    fn doc_from(objects: Vec<(u32, PdfObj)>) -> PdfDoc<'static> {
        PdfDoc {
            raw: b"",
            objects: objects.into_iter().collect(),
            total_expanded: 0,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn pdf_obj_accessors_cover_all_variants_and_invalid_values() {
        let name = PdfObj::Name("N".to_owned());
        let dict = PdfObj::Dict(HashMap::new());
        let stream = stream_obj(HashMap::new(), b"abc");

        assert!(dict.as_dict().is_some());
        assert!(stream.as_dict().is_some());
        assert!(name.as_dict().is_none());
        assert_eq!(name.as_name(), Some("N"));
        assert!(dict.as_name().is_none());

        assert_eq!(PdfObj::Int(5).as_int(), Some(5));
        assert_eq!(PdfObj::Real(2.9).as_int(), Some(2));
        assert_eq!(PdfObj::Real(f64::NAN).as_int(), None);
        assert_eq!(name.as_int(), None);

        assert_eq!(PdfObj::Real(1.25).as_real(), Some(1.25));
        assert_eq!(PdfObj::Int(3).as_real(), Some(3.0));
        assert_eq!(name.as_real(), None);

        assert_eq!(PdfObj::Array(vec![PdfObj::Int(1)]).as_array().unwrap().len(), 1);
        assert!(dict.as_array().is_none());
        assert_eq!(PdfObj::Ref(4, 2).as_ref(), Some((4, 2)));
        assert_eq!(dict.as_ref(), None);
        assert_eq!(PdfObj::Str(b"hi".to_vec()).as_bytes().unwrap(), b"hi");
        assert_eq!(name.as_bytes(), None);
    }

    #[test]
    fn cursor_parses_primitives_containers_escapes_and_streams() {
        // Dict / array / literal / hex / name primitives.
        assert!(Cursor::new(b"   ", 0).parse_obj(0).is_none());
        assert!(Cursor::new(b"1", 0).parse_obj(49).is_none());
        assert_eq!(Cursor::new(b"true", 0).parse_obj(0).unwrap().as_ref(), None);
        assert!(matches!(Cursor::new(b"true", 0).parse_obj(0), Some(PdfObj::Bool(true))));
        assert!(matches!(Cursor::new(b"false", 0).parse_obj(0), Some(PdfObj::Bool(false))));
        assert!(matches!(Cursor::new(b"null", 0).parse_obj(0), Some(PdfObj::Null)));
        assert!(matches!(Cursor::new(b"7", 0).parse_obj(0), Some(PdfObj::Int(7))));
        assert!(matches!(Cursor::new(b"-5", 0).parse_obj(0), Some(PdfObj::Int(-5))));
        assert!(matches!(Cursor::new(b"3.5", 0).parse_obj(0), Some(PdfObj::Real(_))));
        assert!(Cursor::new(b"not-a-number", 0).parse_obj(0).is_none());
        assert!(matches!(
            Cursor::new(b"12 0 R", 0).parse_obj(0),
            Some(PdfObj::Ref(12, 0))
        ));
        assert!(matches!(Cursor::new(b"1 2 X", 0).parse_obj(0), Some(PdfObj::Int(1))));
        match Cursor::new(b"/A#20B", 0).parse_obj(0) {
            Some(PdfObj::Name(n)) => assert_eq!(n, "A B"),
            other => panic!("unexpected {other:?}"),
        }

        assert_eq!(decode_pdf_name(b"A#20B#ZZ"), "A B#ZZ");
        assert_eq!(decode_pdf_name(b"#4"), "#4");

        // Nested literal string with every escape form.
        let mut lit = Vec::new();
        lit.extend_from_slice(b"(a(");
        lit.extend_from_slice(b")");
        lit.extend_from_slice(b"\\n\\r\\t\\b\\f\\(\\)\\\\");
        lit.extend_from_slice(b"\\\r\n");
        lit.extend_from_slice(b"\\\n");
        lit.extend_from_slice(b"\\101\\7x\\q");
        lit.push(b')');
        match Cursor::new(&lit, 0).parse_obj(0) {
            Some(PdfObj::Str(bytes)) => {
                assert_eq!(bytes, b"a()\n\r\t\x08\x0c()\\A\x07xq");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cursor::new(b"(abc\\", 0).parse_obj(0).is_none());
        assert!(Cursor::new(b"x", 0).parse_literal_string().is_none());

        // Hex strings: whitespace, odd nibble padding, invalid chars, missing terminator.
        match Cursor::new(b"<48 65 6c 6c 6f>", 0).parse_obj(0) {
            Some(PdfObj::Str(bytes)) => assert_eq!(bytes, b"Hello"),
            other => panic!("unexpected {other:?}"),
        }
        match Cursor::new(b"<414>", 0).parse_obj(0) {
            Some(PdfObj::Str(bytes)) => assert_eq!(bytes, vec![0x41, 0x40]),
            other => panic!("unexpected {other:?}"),
        }
        match Cursor::new(b"<4142", 0).parse_obj(0) {
            Some(PdfObj::Str(bytes)) => assert_eq!(bytes, vec![0x41, 0x42]),
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cursor::new(b"<4G>", 0).parse_obj(0).is_none());
        assert!(Cursor::new(b"x", 0).parse_hex_string().is_none());

        // Dictionaries, arrays, and invalid forms.
        match Cursor::new(b"<< /A 1 /B (x) >>", 0).parse_obj(0) {
            Some(PdfObj::Dict(d)) => assert_eq!(d.len(), 2),
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cursor::new(b"<< /A 1", 0).parse_obj(0).is_none());
        assert!(Cursor::new(b"<< 1 2 >>", 0).parse_obj(0).is_none());
        match Cursor::new(b"[1 2 true (x)]", 0).parse_obj(0) {
            Some(PdfObj::Array(a)) => assert_eq!(a.len(), 4),
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cursor::new(b"[1 2", 0).parse_obj(0).is_none());
        assert!(Cursor::new(b"[bad]", 0).parse_obj(0).is_none());

        // Streams: explicit length with CRLF, stale length fallback, missing length,
        // and a non-stream dict whose body merely starts with `stream`.
        match Cursor::new(b"<< /Length 5 >> stream\r\nhello\r\nendstream", 0).parse_obj(0) {
            Some(PdfObj::Stream { data, .. }) => assert_eq!(data, b"hello"),
            other => panic!("unexpected {other:?}"),
        }
        match Cursor::new(b"<< /Length 99 >> stream\nhello\nendstream", 0).parse_obj(0) {
            Some(PdfObj::Stream { data, .. }) => assert_eq!(data, b"hello"),
            other => panic!("unexpected {other:?}"),
        }
        match Cursor::new(b"<< /A 1 >> stream\nhi\nendstream", 0).parse_obj(0) {
            Some(PdfObj::Stream { data, .. }) => assert_eq!(data, b"hi"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            Cursor::new(b"<< /A 1 >> streamX", 0).parse_obj(0),
            Some(PdfObj::Dict(_))
        ));
        assert_eq!(find_endstream(b"no marker", 0), None);
        assert_eq!(find_endstream(b"a\r\nendstream", 0), Some(1));
    }

    #[test]
    fn find_obj_header_scans_boundaries_and_rejects_malformed_headers() {
        assert_eq!(find_obj_header(b"12 0 obj << >>", 0), Some((12, 8)));
        assert_eq!(find_obj_header(b"  obj << >>", 0), None);
        assert_eq!(find_obj_header(b"12abc", 0), None);
        assert_eq!(find_obj_header(b"12 x obj", 0), None);
        assert_eq!(find_obj_header(b"12 3x obj", 0), None);
        assert_eq!(find_obj_header(b"12 0 objX", 0), None);
        assert_eq!(find_obj_header(b"12 0 obj ", 0), Some((12, 8)));
        // Header at nonzero offset after a delimiter.
        assert_eq!(find_obj_header(b"x 5 0 obj ", 0), Some((5, 9)));
    }

    #[test]
    fn decode_stream_handles_filters_budgets_warnings_and_corruption() {
        let mut doc = empty_doc(b"");
        let plain = doc.decode_stream(&HashMap::new(), b"plain", "P").unwrap();
        assert_eq!(plain, b"plain");

        let encoded = deflate(b"hello flate");
        let flate = doc
            .decode_stream(&filter_dict(PdfObj::Name("FlateDecode".to_owned())), &encoded, "F")
            .unwrap();
        assert_eq!(flate, b"hello flate");
        let fl = doc
            .decode_stream(&filter_dict(PdfObj::Name("Fl".to_owned())), &encoded, "F")
            .unwrap();
        assert_eq!(fl, b"hello flate");
        let single_array = doc
            .decode_stream(
                &filter_dict(PdfObj::Array(vec![PdfObj::Name("FlateDecode".to_owned())])),
                &encoded,
                "F",
            )
            .unwrap();
        assert_eq!(single_array, b"hello flate");
        let empty_array = doc
            .decode_stream(&filter_dict(PdfObj::Array(Vec::new())), b"raw", "F")
            .unwrap();
        assert_eq!(empty_array, b"raw");

        let multi = doc
            .decode_stream(
                &filter_dict(PdfObj::Array(vec![
                    PdfObj::Name("FlateDecode".to_owned()),
                    PdfObj::Name("Other".to_owned()),
                ])),
                b"x",
                "F",
            )
            .unwrap();
        assert!(multi.is_empty());
        assert!(doc.warnings.iter().any(|w| w.contains("多重或未知过滤器")));

        let unsupported = doc
            .decode_stream(&filter_dict(PdfObj::Name("DCTDecode".to_owned())), b"x", "F")
            .unwrap();
        assert!(unsupported.is_empty());
        assert!(doc.warnings.iter().any(|w| w.contains("暂不支持的压缩过滤器")));

        let bad_filter_type = doc
            .decode_stream(&filter_dict(PdfObj::Int(3)), b"x", "F")
            .unwrap();
        assert!(bad_filter_type.is_empty());

        let corrupt = doc.decode_stream(
            &filter_dict(PdfObj::Name("FlateDecode".to_owned())),
            b"not-zlib",
            "Bad",
        );
        assert!(corrupt.is_err());
        assert!(corrupt.unwrap_err().message.contains("FlateDecode 解压失败"));
    }

    #[test]
    fn object_streams_unpack_catalog_encryption_and_error_cases() {
        let mut empty_objects = doc_from(vec![(1, PdfObj::Int(9))]);
        let mut root = None;
        empty_objects.unpack_obj_stream(99, &mut root).unwrap();
        empty_objects.unpack_obj_stream(1, &mut root).unwrap();
        assert_eq!(root, None);

        let mut no_entries = doc_from(vec![(
            2,
            stream_obj(
                HashMap::from([
                    ("Type".to_owned(), PdfObj::Name("ObjStm".to_owned())),
                    ("N".to_owned(), PdfObj::Int(0)),
                    ("First".to_owned(), PdfObj::Int(5)),
                ]),
                b"1 0 ",
            ),
        )]);
        no_entries.unpack_obj_stream(2, &mut root).unwrap();

        let mut first_too_large = doc_from(vec![(
            3,
            stream_obj(
                HashMap::from([
                    ("N".to_owned(), PdfObj::Int(1)),
                    ("First".to_owned(), PdfObj::Int(999)),
                ]),
                b"1 0",
            ),
        )]);
        first_too_large.unpack_obj_stream(3, &mut root).unwrap();

        let mut short_header = doc_from(vec![(
            4,
            stream_obj(
                HashMap::from([
                    ("N".to_owned(), PdfObj::Int(2)),
                    ("First".to_owned(), PdfObj::Int(4)),
                ]),
                b"10 0 x",
            ),
        )]);
        short_header.unpack_obj_stream(4, &mut root).unwrap();

        // Valid object stream: Catalog sets root_ref, normal/int objects insert, out-of-range
        // offset skips, invalid token is ignored.
        let bodies = [
            b"<< /Type /Catalog >>".to_vec(),
            b"42".to_vec(),
            b")".to_vec(),
            b"<< /Type /Foo >>".to_vec(),
        ];
        let mut decoded = Vec::new();
        let mut offsets = Vec::new();
        for body in &bodies {
            offsets.push(decoded.len());
            decoded.extend_from_slice(body);
            decoded.push(b' ');
        }
        let header = format!(
            "10 {} 11 {} 12 {} 13 99999 14 {}",
            offsets[0], offsets[1], offsets[2], offsets[3]
        );
        let first = header.len() as i64;
        let mut data = header.into_bytes();
        data.extend_from_slice(&decoded);
        let mut doc = doc_from(vec![(
            7,
            stream_obj(
                HashMap::from([
                    ("Type".to_owned(), PdfObj::Name("ObjStm".to_owned())),
                    ("N".to_owned(), PdfObj::Int(5)),
                    ("First".to_owned(), PdfObj::Int(first)),
                ]),
                &data,
            ),
        )]);
        let mut root = None;
        doc.unpack_obj_stream(7, &mut root).unwrap();
        assert_eq!(root, Some(10));
        assert!(doc.objects.contains_key(&11));
        assert!(!doc.objects.contains_key(&12));
        assert!(!doc.objects.contains_key(&13));
        assert!(doc.objects.contains_key(&14));

        // Embedded Encrypt object rejects the archive.
        let enc_bodies = b"<< /Encrypt 5 0 R >> ";
        let enc_header = "20 0 ";
        let log_header = b"20 0 "; // header length prefix only for clarity
        let mut enc_data = enc_header.as_bytes().to_vec();
        enc_data.extend_from_slice(enc_bodies);
        let enc_doc_stream = stream_obj(
            HashMap::from([
                ("N".to_owned(), PdfObj::Int(1)),
                ("First".to_owned(), PdfObj::Int(enc_header.len() as i64)),
            ]),
            &{
                // Use "20 0 " (5 bytes) header before the object body.
                let mut d = log_header.to_vec();
                d.extend_from_slice(enc_bodies);
                d
            },
        );
        let mut enc_doc = doc_from(vec![(8, enc_doc_stream)]);
        let err = enc_doc.unpack_obj_stream(8, &mut root).unwrap_err();
        assert_eq!(err.message, "__PDF_ENCRYPTED__");
    }

    #[test]
    fn resolve_collect_pages_and_font_cmaps_handle_limits_and_inheritance() {
        let mut refs = Vec::new();
        for i in 1..=8u32 {
            refs.push((i, PdfObj::Ref(i + 1, 0)));
        }
        refs.push((9, PdfObj::Int(1)));
        let doc = doc_from(refs);
        assert_eq!(doc.resolve(&PdfObj::Ref(9, 0)).and_then(PdfObj::as_int), Some(1));
        assert!(doc.resolve(&PdfObj::Ref(1, 0)).is_none());

        // Missing and non-dict nodes are tolerated; cycles error; non-ref kids skipped.
        let docs = doc_from(vec![
            (1, PdfObj::Int(1)),
            (2, PdfObj::Dict(HashMap::from([(
                "Type".to_owned(),
                PdfObj::Name("Pages".to_owned()),
            )]))),
        ]);
        let mut visited = HashSet::new();
        let mut out = Vec::new();
        docs.collect_pages(99, None, &mut visited, &mut out).unwrap();
        assert!(out.is_empty());
        let mut visited2 = HashSet::new();
        docs.collect_pages(1, None, &mut visited2, &mut out).unwrap();
        assert!(out.is_empty());

        let cycle = doc_from(vec![(
            1,
            PdfObj::Dict(HashMap::from([
                ("Type".to_owned(), PdfObj::Name("Pages".to_owned())),
                (
                    "Kids".to_owned(),
                    PdfObj::Array(vec![PdfObj::Ref(1, 0)]),
                ),
            ])),
        )]);
        let err = cycle
            .collect_pages(1, None, &mut HashSet::new(), &mut Vec::new())
            .unwrap_err();
        assert!(err.message.contains("循环引用"));

        // Page tree cap: 501 pages exceeds MAX_PDF_PAGES.
        let mut cap_objects = Vec::new();
        let mut kids = Vec::new();
        for id in 1..=MAX_PDF_PAGES as u32 + 1 {
            kids.push(PdfObj::Ref(id, 0));
            cap_objects.push((
                id,
                PdfObj::Dict(HashMap::from([(
                    "Type".to_owned(),
                    PdfObj::Name("Page".to_owned()),
                )])),
            ));
        }
        cap_objects.push((
            10_000,
            PdfObj::Dict(HashMap::from([
                ("Type".to_owned(), PdfObj::Name("Pages".to_owned())),
                ("Kids".to_owned(), PdfObj::Array(kids)),
            ])),
        ));
        let big = doc_from(cap_objects);
        let err = big
            .collect_pages(10_000, None, &mut HashSet::new(), &mut Vec::new())
            .unwrap_err();
        assert!(err.message.contains("页数超过安全上限"));

        // Non-ref kids skipped and inherited resources flow to pages.
        let page_tree = doc_from(vec![
            (
                1,
                PdfObj::Dict(HashMap::from([
                    ("Type".to_owned(), PdfObj::Name("Pages".to_owned())),
                    (
                        "Resources".to_owned(),
                        PdfObj::Dict(HashMap::from([(
                            "Font".to_owned(),
                            PdfObj::Name("ResourceEntry".to_owned()),
                        )])),
                    ),
                    (
                        "Kids".to_owned(),
                        PdfObj::Array(vec![
                            PdfObj::Int(3),
                            PdfObj::Ref(2, 0),
                        ]),
                    ),
                ])),
            ),
            (
                2,
                PdfObj::Dict(HashMap::from([(
                    "Type".to_owned(),
                    PdfObj::Name("Page".to_owned()),
                )])),
            ),
        ]);
        let mut nodes = Vec::new();
        page_tree
            .collect_pages(1, None, &mut HashSet::new(), &mut nodes)
            .unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(nodes[0].1.contains_key("Font"));

        // Font ToUnicode maps: valid single-byte map, missing key, non-stream, invalid UTF-8,
        // and decode failure are all handled.
        let cmap = b"beginbfchar <01> <0041> endbfchar".to_vec();
        let mut font_objects = vec![
            (
                10,
                PdfObj::Dict(HashMap::from([(
                    "ToUnicode".to_owned(),
                    PdfObj::Ref(20, 0),
                )])),
            ),
            (11, PdfObj::Dict(HashMap::new())),
            (
                12,
                PdfObj::Dict(HashMap::from([(
                    "ToUnicode".to_owned(),
                    PdfObj::Ref(21, 0),
                )])),
            ),
            (
                13,
                PdfObj::Dict(HashMap::from([(
                    "ToUnicode".to_owned(),
                    PdfObj::Ref(22, 0),
                )])),
            ),
            (
                14,
                PdfObj::Dict(HashMap::from([(
                    "ToUnicode".to_owned(),
                    PdfObj::Ref(23, 0),
                )])),
            ),
            (20, stream_obj(HashMap::new(), &cmap)),
            (21, PdfObj::Dict(HashMap::new())),
            (22, stream_obj(HashMap::new(), &[0xFF, 0xFE])),
            (
                23,
                stream_obj(filter_dict(PdfObj::Name("FlateDecode".to_owned())), b"bad"),
            ),
        ];
        font_objects.push((
            30,
            PdfObj::Dict(HashMap::from([(
                "Font".to_owned(),
                PdfObj::Dict(HashMap::from([
                    ("F1".to_owned(), PdfObj::Ref(10, 0)),
                    ("F2".to_owned(), PdfObj::Ref(11, 0)),
                    ("F3".to_owned(), PdfObj::Ref(12, 0)),
                    ("F4".to_owned(), PdfObj::Ref(13, 0)),
                    ("F5".to_owned(), PdfObj::Ref(14, 0)),
                ])),
            )])),
        ));
        let mut font_doc = doc_from(font_objects);
        let resources = font_doc
            .objects
            .get(&30)
            .and_then(PdfObj::as_dict)
            .unwrap()
            .clone();
        let maps = font_doc.build_font_cmaps(&resources);
        assert_eq!(maps.len(), 1);
        assert_eq!(maps["F1"].decode(&[0x01]), Some("A".to_owned()));
        assert!(font_doc.build_font_cmaps(&HashMap::new()).is_empty());
    }

    #[test]
    fn page_text_extraction_handles_all_contents_shapes_and_cmap_decode() {
        fn contents_dict(obj: PdfObj) -> PdfObj {
            PdfObj::Dict(HashMap::from([("Contents".to_owned(), obj)]))
        }
        let stream = |text: &[u8]| stream_obj(HashMap::new(), text);
        let mut objects: Vec<(u32, PdfObj)> = Vec::new();
        objects.push((30, stream(b"BT /F1 12 Tf (A) Tj ET")));
        objects.push((
            31,
            PdfObj::Array(vec![
                PdfObj::Ref(32, 0),
                PdfObj::Int(9),
                PdfObj::Ref(33, 0),
            ]),
        ));
        objects.push((32, stream(b"BT (A) Tj ET")));
        objects.push((33, stream(b"BT (B) Tj ET")));
        objects.push((34, PdfObj::Dict(HashMap::new())));
        objects.push((35, PdfObj::Array(vec![PdfObj::Ref(30, 0)])));
        objects.push((1, contents_dict(PdfObj::Ref(30, 0))));
        objects.push((2, contents_dict(PdfObj::Ref(31, 0))));
        objects.push((
            3,
            contents_dict(PdfObj::Array(vec![
                stream(b"BT (C) Tj ET"),
                PdfObj::Int(1),
                stream(b""),
            ])),
        ));
        objects.push((4, contents_dict(PdfObj::Ref(34, 0))));
        objects.push((5, contents_dict(PdfObj::Ref(35, 0))));
        objects.push((6, contents_dict(stream(b"BT (D) Tj ET"))));
        objects.push((7, contents_dict(PdfObj::Int(9))));
        objects.push((8, PdfObj::Dict(HashMap::new())));

        let mut doc = doc_from(objects);
        let empty_resources = HashMap::new();
        assert!(doc.extract_page_text(1, &empty_resources).unwrap().contains('A'));
        let combined = doc.extract_page_text(2, &empty_resources).unwrap();
        assert!(combined.contains('A') && combined.contains('B'));
        assert!(doc.extract_page_text(3, &empty_resources).unwrap().contains('C'));
        assert!(doc.extract_page_text(4, &empty_resources).unwrap().is_empty());
        assert!(doc.extract_page_text(5, &empty_resources).unwrap().contains('A'));
        assert!(doc.extract_page_text(6, &empty_resources).unwrap().contains('D'));
        assert!(doc.extract_page_text(7, &empty_resources).unwrap().is_empty());
        assert!(doc.extract_page_text(8, &empty_resources).unwrap().is_empty());
        assert!(doc.extract_page_text(999, &empty_resources).unwrap().is_empty());
    }

    #[test]
    fn cmap_parsing_bfchar_bfrange_array_forms_and_decode_helpers() {
        let cmap = "begincmap 1 beginbfchar <01> <0041> <02> bad endbfchar \
                    beginbfrange <0020> <0022> [<0041> <0042> <0043>] endbfrange \
                    beginbfrange <0041> <0043> <0061> endbfrange \
                    beginbfrange bad bad bad endbfrange \
                    beginbfrange <000041> <000043> <0061> endbfrange \
                    endcmap";
        let map = ToUnicodeMap::parse(cmap);
        assert_eq!(map.decode(&[0x01]), Some("A".to_owned()));
        assert_eq!(
            map.decode(&[0x00, 0x20, 0x00, 0x21]),
            Some("AB".to_owned())
        );
        assert_eq!(map.decode(&[0x00, 0x41, 0x00, 0x42]), Some("ab".to_owned()));
        // Unmatched two-byte entries become spaces when at least one maps.
        assert_eq!(map.decode(&[0x00, 0x41, 0x00, 0x99]), Some("a ".to_owned()));
        // Odd byte length skips two-byte branch and uses single-byte map.
        assert_eq!(map.decode(&[0x01]), Some("A".to_owned()));
        // Unmapped printable ASCII is preserved; unmapped non-printables are dropped.
        assert_eq!(map.decode(&[0x7E]), Some("~".to_owned()));
        assert_eq!(map.decode(&[0x05]), Some(String::new()));
        // Bad tokens in array form are ignored.
        let bad_array = ToUnicodeMap::parse(
            "beginbfrange <0020> <0021> [bad <0041>] endbfrange",
        );
        assert_eq!(bad_array.decode(&[0x00, 0x20]), Some("A".to_owned()));

        let empty = ToUnicodeMap::default();
        assert_eq!(empty.decode(&[0x01, 0x02]), None);
        let mut single = ToUnicodeMap::default();
        single.insert(&[0x01], "A".to_owned());
        assert_eq!(single.decode(&[0xFF]), Some(String::new()));
        single.insert_offset(&[0xFF], 1, "B".to_owned()); // overflow ignored
        single.insert_offset(&[0x02], 1, "C".to_owned());
        assert_eq!(single.decode(&[0x03]), Some("C".to_owned()));
        let mut two = ToUnicodeMap::default();
        two.insert(&[0x00, 0x41], "A".to_owned());
        two.insert_offset(&[0xFF, 0xFF], 5, "X".to_owned());
        two.insert_offset(&[0x00, 0x41], 1, "B".to_owned());
        assert_eq!(two.decode(&[0x00, 0x41, 0x00, 0x42]), Some("AB".to_owned()));

        assert_eq!(parse_cmap_hex("<0041>").unwrap(), vec![0x00, 0x41]);
        assert!(parse_cmap_hex("< >").is_none());
        assert!(parse_cmap_hex("<004>").is_none());
        assert!(parse_cmap_hex("<0g>").is_none());
        assert!(parse_cmap_hex("0041").is_none());
        assert_eq!(bytes_to_u32(b"\x01\x02\x03"), 0x010203);
        assert_eq!(bytes_to_u32(b""), 0);

        // decode_pdf_string: map success, UTF-16BE BOM, valid UTF-8, WinAnsi fallback.
        assert_eq!(decode_pdf_string(&[0x01], Some(&map)), "A");
        assert_eq!(decode_pdf_string(&[0xFE, 0xFF, 0x00, 0x41], None), "A");
        assert_eq!(decode_pdf_string(b"plain", None), "plain");
        assert_eq!(decode_pdf_string(&[0xE9], None), "é");
    }

    #[test]
    fn interpret_text_stream_covers_all_text_operators_and_limits() {
        let mut numbers = String::new();
        for _ in 0..300 {
            numbers.push_str("1 ");
        }
        let stream = format!(
            "{numbers} BT /F1 12 Tf 1 20 Td (A) Tj \
             1 1 Td (B) Tj 1 0 TD (C) Tj Tf \
             1 0 0 1 10 100 Tm (D) Tj \
             1 0 0 1 10 101 Tm (E) Tj \
             1 0 0 1 10 250 Tm (F) Tj Tm \
             (G) Tj T* (H) ' (I) \" \
             [(J) -200 (K) -50 (L) -200.5 (M)] TJ [] TJ \
             Q > - (N) Tj ET   "
        );
        let mut maps = HashMap::new();
        maps.insert(
            "F1".to_owned(),
            ToUnicodeMap::parse("beginbfchar <5B63> <5B63> endbfchar"),
        );
        let out = interpret_text_stream(stream.as_bytes(), &maps);
        for letter in ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N"] {
            assert!(out.contains(letter), "missing {letter} in {out:?}");
        }
        assert!(out.contains("J K"));
        assert!(out.contains("M"));

        // Fonts with custom ToUnicode map decode two-byte strings; unmapped produce spaces.
        let stream2 = b"BT /F1 12 Tf <5B63> Tj /F2 12 Tf <000100020001> Tj ET";
        let mut maps2 = HashMap::new();
        maps2.insert(
            "F1".to_owned(),
            ToUnicodeMap::parse("beginbfchar <5B63> <5B63> endbfchar"),
        );
        maps2.insert(
            "F2".to_owned(),
            ToUnicodeMap::parse("beginbfchar <0001> <0041> endbfchar"),
        );
        let out2 = interpret_text_stream(stream2, &maps2);
        assert!(out2.contains('季'));
        assert!(out2.contains("A A"));
    }

    #[test]
    fn parse_preview_and_extract_errors_encryption_xref_and_garbage_objects() {
        assert!(parse_preview(b"not a pdf", None).is_err());

        let no_catalog = b"%PDF-1.4\n1 0 obj << /Type /Other >> endobj\n%%EOF\n";
        let err = parse_preview(no_catalog, None).unwrap_err();
        assert!(err.message.contains("缺少 Catalog"));

        let no_pages = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\n%%EOF\n";
        assert!(parse_preview(no_pages, None)
            .unwrap_err()
            .message
            .contains("/Pages"));

        let empty_pages = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [] >> endobj\n%%EOF\n";
        assert!(parse_preview(empty_pages, None)
            .unwrap_err()
            .message
            .contains("任何页面"));

        let cycle_pdf = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [2 0 R] >> endobj\n%%EOF\n";
        assert!(parse_preview(cycle_pdf, None)
            .unwrap_err()
            .message
            .contains("循环引用"));

        // Object dict containing /Encrypt marks the document encrypted.
        let encrypted_obj = b"%PDF-1.4\n1 0 obj << /Encrypt 9 0 R >> endobj\n%%EOF\n";
        assert_eq!(
            parse_preview(encrypted_obj, None).unwrap().status,
            PdfParseStatus::Encrypted
        );

        // XRef stream supplies /Root; ObjStm object is discovered; garbage object is skipped;
        // multiple trailers are scanned; page content is extracted.
        let body_stream = b"BT /F1 12 Tf (XRef Text) Tj ET";
        let mut xref_pdf = Vec::new();
        xref_pdf.extend_from_slice(b"%PDF-1.5\n");
        xref_pdf.extend_from_slice(b"0 0 obj notanumber endobj\n");
        xref_pdf.extend_from_slice(b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n");
        xref_pdf.extend_from_slice(b"2 0 obj << /Type /Pages /Kids [3 0 R] >> endobj\n");
        xref_pdf.extend_from_slice(b"3 0 obj << /Type /Page /Contents 4 0 R >> endobj\n");
        xref_pdf.extend_from_slice(
            format!("4 0 obj << /Length {} >> stream\n", body_stream.len()).as_bytes(),
        );
        xref_pdf.extend_from_slice(body_stream);
        xref_pdf.extend_from_slice(b"\nendstream endobj\n");
        xref_pdf.extend_from_slice(
            b"5 0 obj << /Type /XRef /Root 1 0 R >> endobj\n",
        );
        xref_pdf.extend_from_slice(
            b"6 0 obj << /Type /ObjStm /N 1 /First 0 /Length 0 >> stream\n\nendstream endobj\n",
        );
        xref_pdf.extend_from_slice(b"trailer << /Info 1 0 R >>\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let preview = parse_preview(&xref_pdf, None).unwrap();
        assert_eq!(preview.status, PdfParseStatus::Ok);
        assert_eq!(preview.page_count, 1);
        assert!(preview.total_chars > 0);
        let page = extract_page_range(&xref_pdf, 1, 1, None).unwrap();
        assert!(page.content.contains("XRef Text"));

        // Page without Contents yields an empty page and extraction errors cleanly.
        let no_contents = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R >> endobj\n%%EOF\n";
        let prev = parse_preview(no_contents, None).unwrap();
        assert_eq!(prev.page_count, 1);
        assert!(extract_page_range(no_contents, 1, 1, None).is_err());

        // Extracted page range parameter validation.
        let valid_pdf = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] >> endobj\n3 0 obj << /Type /Page /Contents 4 0 R >> endobj\n4 0 obj << /Length 16 >> stream\nBT (Hello) Tj ET\nendstream endobj\n%%EOF\n";
        assert!(extract_page_range(valid_pdf, 0, 1, None)
            .unwrap_err()
            .message
            .contains("页码范围无效"));
        assert!(extract_page_range(valid_pdf, 1, 0, None).is_err());
        assert!(extract_page_range(valid_pdf, 5, 5, None)
            .unwrap_err()
            .message
            .contains("超出总页数"));

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(parse_preview(valid_pdf, Some(&cancelled)).is_err());
        assert!(extract_page_range(valid_pdf, 1, 1, Some(&cancelled)).is_err());
    }
}
