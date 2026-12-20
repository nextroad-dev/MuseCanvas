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
