//! Safe OOXML XML guard helpers built on `quick-xml`.
//!
//! Rejects DTD / `<!ENTITY` / XXE constructs up front, enforces nesting depth
//! and event count caps, and validates `.rels` relationships against external
//! active links, `file://`, UNC paths, OLE embeddings, and macro templates.

use crate::attachments::limits::{validate_archive_relative_path, MAX_XML_DEPTH, MAX_XML_EVENTS};
use crate::contract::{AppError, AppResult};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

/// Rejects any XML containing DTD or entity declarations (belt-and-suspenders XXE /
/// billion-laughs defense on top of `quick-xml` not resolving external entities).
pub fn reject_dtd_and_entities(xml: &str, entry_name: &str) -> AppResult<()> {
    let upper = xml.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return Err(AppError::invalid(format!(
            "拒绝包含 DTD 或实体声明的 XML（{entry_name}），防止 XXE/实体膨胀攻击"
        )));
    }
    Ok(())
}

/// Returns the local element name without namespace prefix (e.g. `w:p` -> `p`).
pub fn local_name(raw: &str) -> &str {
    match raw.rfind(':') {
        Some(idx) => &raw[idx + 1..],
        None => raw,
    }
}

/// Reads an attribute value (matching either full name or local name) decoded cleanly.
pub fn attr_value(e: &BytesStart<'_>, key: &str) -> AppResult<Option<String>> {
    for attr in e.attributes() {
        let attr = attr.map_err(|err| AppError::invalid(format!("XML 属性解析失败：{err}")))?;
        let attr_key = attr.key.as_ref();
        if attr_key == key || local_name(attr_key) == key {
            let val = attr
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|err| AppError::invalid(format!("XML 属性反转义失败：{err}")))?;
            return Ok(Some(val.into_owned()));
        }
    }
    Ok(None)
}

/// Creates a bounded `quick-xml` reader after rejecting DTD/entities.
pub fn safe_reader<'a>(xml: &'a str, entry_name: &str) -> AppResult<Reader<&'a [u8]>> {
    reject_dtd_and_entities(xml, entry_name)?;
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    reader.config_mut().expand_empty_elements = false;
    Ok(reader)
}

/// Tracks XML nesting depth and event count caps while iterating.
#[derive(Default)]
pub struct XmlGuard {
    pub depth: usize,
    pub events: usize,
}

impl XmlGuard {
    pub fn tick(&mut self, entry_name: &str) -> AppResult<()> {
        self.events += 1;
        if self.events > MAX_XML_EVENTS {
            return Err(AppError::invalid(format!(
                "XML 节点数量超过安全上限（{entry_name}）"
            )));
        }
        Ok(())
    }

    pub fn enter(&mut self, entry_name: &str) -> AppResult<()> {
        self.depth += 1;
        if self.depth > MAX_XML_DEPTH {
            return Err(AppError::invalid(format!(
                "XML 嵌套深度超过安全上限（最大 {MAX_XML_DEPTH}，{entry_name}）"
            )));
        }
        Ok(())
    }

    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relationship {
    pub id: String,
    pub rel_type: String,
    pub target: String,
    pub external: bool,
}

const BLOCKED_REL_TYPE_SUFFIXES: &[&str] = &[
    "/externallink",
    "/oleobject",
    "/attachedtemplate",
    "/ddelink",
    "/subdocument",
    "/frame",
    "/vbaproject",
    "/macrosheet",
    "/control",
    "/activex",
];

/// Parses an OOXML `.rels` file, rejecting dangerous external/active links while
/// recording benign external hyperlinks as warnings (never fetched!).
pub fn parse_and_validate_rels(
    xml: &str,
    entry_name: &str,
    warnings: &mut Vec<String>,
) -> AppResult<Vec<Relationship>> {
    let mut reader = safe_reader(xml, entry_name)?;
    let mut guard = XmlGuard::default();
    let mut buf = Vec::new();
    let mut rels = Vec::new();
    let mut hyperlink_warned = false;

    loop {
        guard.tick(entry_name)?;
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                guard.enter(entry_name)?;
                if local_name(e.name().as_ref()) == "Relationship" {
                    rels.push(inspect_rel(&e, entry_name, warnings, &mut hyperlink_warned)?);
                }
            }
            Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == "Relationship" {
                    rels.push(inspect_rel(&e, entry_name, warnings, &mut hyperlink_warned)?);
                }
            }
            Ok(Event::End(_)) => guard.leave(),
            Ok(Event::DocType(_)) => {
                return Err(AppError::invalid(format!(
                    "拒绝包含 DOCTYPE 的关系文件：{entry_name}"
                )));
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(AppError::invalid(format!(
                    "OOXML 关系文件解析失败（{entry_name}）：{e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(rels)
}

fn inspect_rel(
    e: &BytesStart<'_>,
    entry_name: &str,
    warnings: &mut Vec<String>,
    hyperlink_warned: &mut bool,
) -> AppResult<Relationship> {
    let id = attr_value(e, "Id")?.unwrap_or_default();
    let rel_type = attr_value(e, "Type")?.unwrap_or_default();
    let target = attr_value(e, "Target")?.unwrap_or_default();
    let mode = attr_value(e, "TargetMode")?.unwrap_or_default();
    let external = mode.eq_ignore_ascii_case("External");
    let lower_type = rel_type.to_ascii_lowercase();
    let lower_target = target.trim().to_ascii_lowercase();

    if BLOCKED_REL_TYPE_SUFFIXES
        .iter()
        .any(|suffix| lower_type.ends_with(suffix))
    {
        return Err(AppError::invalid(format!(
            "检测到受禁的外部链接或活动对象关系（{entry_name}: {rel_type}），已拒绝导入"
        )));
    }

    if lower_target.starts_with("file:") || lower_target.starts_with("\\\\") {
        return Err(AppError::invalid(format!(
            "检测到本地文件或 UNC 外部引用（{entry_name}），已拒绝导入"
        )));
    }

    if external {
        if lower_type.ends_with("/hyperlink") {
            if !*hyperlink_warned {
                warnings.push("文档包含外部超链接，已忽略且不会自动访问网络".to_owned());
                *hyperlink_warned = true;
            }
        } else {
            return Err(AppError::invalid(format!(
                "检测到外部资源关系（{entry_name}: {rel_type}），已拒绝导入"
            )));
        }
    } else if !target.is_empty() {
        // Internal targets must stay inside the package container.
        let clean_target = target.trim_start_matches('/');
        if target.starts_with('/') {
            validate_archive_relative_path(clean_target)?;
        } else {
            // Relative OOXML targets can legitimately step up inside `xl/` or `word/`
            // (e.g. `../sharedStrings.xml`), so resolve against the rels base folder first!
            let _ = resolve_ooxml_target(entry_name, &target)?;
        }
    }

    Ok(Relationship {
        id,
        rel_type,
        target,
        external,
    })
}

/// Resolves an internal OOXML relationship target relative to its `.rels` owner folder,
/// ensuring it never escapes the archive root.
pub fn resolve_ooxml_target(rels_path: &str, target: &str) -> AppResult<String> {
    if target.contains('\0') {
        return Err(AppError::invalid("OOXML 关系目标包含非法空字符"));
    }
    let normalized = target.replace('\\', "/");
    if normalized.starts_with('/') {
        return validate_archive_relative_path(normalized.trim_start_matches('/'));
    }
    if normalized.len() >= 2
        && normalized.as_bytes()[0].is_ascii_alphabetic()
        && normalized.as_bytes()[1] == b':'
    {
        return Err(AppError::invalid("OOXML 关系目标包含非法盘符"));
    }
    // Strip `_rels/<file>.rels` to recover owner directory.
    let owner_dir = rels_path
        .rsplit_once("/_rels/")
        .map(|(dir, _)| dir)
        .unwrap_or("");
    let mut stack: Vec<&str> = owner_dir
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if stack.pop().is_none() {
                return Err(AppError::invalid(format!(
                    "OOXML 关系目标越界逃逸包根目录：{target}"
                )));
            }
        } else {
            stack.push(seg);
        }
    }
    if stack.is_empty() {
        return Err(AppError::invalid(format!("OOXML 关系目标无效：{target}")));
    }
    Ok(stack.join("/"))
}

/// Rejects macro-enabled Content_Types declarations even if file extension was changed.
pub fn validate_content_types(xml: &str, entry_name: &str) -> AppResult<()> {
    let mut reader = safe_reader(xml, entry_name)?;
    let mut guard = XmlGuard::default();
    let mut buf = Vec::new();
    loop {
        guard.tick(entry_name)?;
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if let Some(ct) = attr_value(&e, "ContentType")? {
                    let lower = ct.to_ascii_lowercase();
                    if lower.contains("macroenabled")
                        || lower.contains("vbaproject")
                        || lower.contains("oleobject")
                        || lower.contains("activex")
                        || lower.contains("externallink")
                    {
                        return Err(AppError::invalid(format!(
                            "OOXML 内容类型包含宏、OLE 或外部链接（{ct}），已拒绝导入"
                        )));
                    }
                }
            }
            Ok(Event::DocType(_)) => {
                return Err(AppError::invalid("拒绝包含 DOCTYPE 的 Content_Types"));
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(AppError::invalid(format!("Content_Types XML 解析失败：{e}")));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}
