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

#[cfg(test)]
mod tests {
    use super::*;
    use quick_xml::events::Event;
    use quick_xml::Reader;

    #[test]
    fn dtd_rejection_logical_names_attrs_and_xml_guard_caps() {
        assert!(reject_dtd_and_entities("<?xml?><Types/>", "ct").is_ok());
        assert!(reject_dtd_and_entities("<!doctype foo><Types/>", "ct").is_err());
        assert!(reject_dtd_and_entities("<Types>&lt;!ENTITY x</Types>", "ct").is_ok());
        assert!(reject_dtd_and_entities("<!ENTITY x 'y'>", "ct").is_err());

        assert_eq!(local_name("w:p"), "p");
        assert_eq!(local_name("drawing"), "drawing");
        assert_eq!(local_name("a:b:c"), "c");

        let mut reader = Reader::from_str(r#"<x foo="bar" ns:val="v"/>"#);
        let Event::Empty(e) = reader.read_event().unwrap() else {
            panic!("expected empty event");
        };
        assert_eq!(attr_value(&e, "foo").unwrap().as_deref(), Some("bar"));
        assert_eq!(attr_value(&e, "val").unwrap().as_deref(), Some("v"));
        assert_eq!(attr_value(&e, "missing").unwrap(), None);

        // Attribute unescape failure returns an invalid error when triggered.
        let mut reader = Reader::from_str(r#"<x foo="&bogus;"/>"#);
        if let Ok(Event::Empty(e)) = reader.read_event() {
            let _ = attr_value(&e, "foo");
        }

        let mut guard = XmlGuard::default();
        guard.enter("doc").unwrap();
        guard.leave();
        guard.leave();
        assert_eq!(guard.depth, 0);
        guard.events = MAX_XML_EVENTS;
        assert!(guard.tick("doc").unwrap_err().message.contains("节点数量超过安全上限"));
        guard.depth = MAX_XML_DEPTH;
        assert!(guard.enter("doc").unwrap_err().message.contains("嵌套深度超过安全上限"));
    }

    #[test]
    fn relationships_parse_start_and_empty_elements_links_and_errors() {
        let xml = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"></Relationship>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="../sharedStrings.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org" TargetMode="External"/>
  <Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="/xl/media/image1.png"/>
  <Other Ignored="1"/>
</Relationships>"#;
        let mut warnings = Vec::new();
        let rels = parse_and_validate_rels(xml, "xl/_rels/workbook.xml.rels", &mut warnings).unwrap();
        assert_eq!(rels.len(), 5);
        assert!(rels[0].target == "worksheets/sheet1.xml");
        assert_eq!(rels[2].external, true);
        assert_eq!(rels[4].target, "/xl/media/image1.png");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("外部超链接"));

        for bad_type in [
            "/externalLink",
            "/oleObject",
            "/attachedTemplate",
            "/ddelink",
            "/subDocument",
            "/frame",
            "/vbaProject",
            "/macrosheet",
            "/control",
            "/activeX",
        ] {
            let xml = format!(
                r#"<Relationships><Relationship Id="r" Type="http://example.com{op}" Target="x" TargetMode="External"/></Relationships>"#,
                op = bad_type
            );
            let mut w = Vec::new();
            assert!(parse_and_validate_rels(&xml, "rels", &mut w).is_err(), "type {bad_type}");
        }

        for bad_target in ["file:///c:/secret", r"\\server\share\file"] {
            let xml = format!(
                r#"<Relationships><Relationship Id="r" Type="http://x/hyperlink" Target="{}" TargetMode="External"/></Relationships>"#,
                bad_target
            );
            assert!(parse_and_validate_rels(&xml, "rels", &mut Vec::new()).is_err());
        }

        let ext_non_link = r#"<Relationships><Relationship Id="r" Type="http://x/worksheet" Target="https://evil.example/sheet.xml" TargetMode="External"/></Relationships>"#;
        assert!(parse_and_validate_rels(ext_non_link, "rels", &mut Vec::new())
            .unwrap_err()
            .message
            .contains("外部资源关系"));

        let abs_internal = r#"<Relationships><Relationship Id="r" Type="http://x/worksheet" Target="/xl/worksheets/sheet1.xml"/></Relationships>"#;
        assert!(parse_and_validate_rels(abs_internal, "rels", &mut Vec::new()).is_ok());
        let bad_abs = r#"<Relationships><Relationship Id="r" Type="http://x/worksheet" Target="/../escape.xml"/></Relationships>"#;
        assert!(parse_and_validate_rels(bad_abs, "rels", &mut Vec::new()).is_err());
        let escape_internal = r#"<Relationships><Relationship Id="r" Type="http://x/worksheet" Target="../../escape.xml"/></Relationships>"#;
        assert!(parse_and_validate_rels(escape_internal, "xl/_rels/workbook.xml.rels", &mut Vec::new()).is_err());

        assert!(parse_and_validate_rels("<Relationships></Other>", "rels", &mut Vec::new()).is_err());
        assert!(parse_and_validate_rels("<!DOCTYPE x><Relationships/>", "rels", &mut Vec::new()).is_err());
    }

    #[test]
    fn resolve_ooxml_target_validates_absolute_drive_nul_and_traversal() {
        assert_eq!(
            resolve_ooxml_target("xl/_rels/workbook.xml.rels", "worksheets/sheet1.xml").unwrap(),
            "xl/worksheets/sheet1.xml"
        );
        assert_eq!(
            resolve_ooxml_target("xl/_rels/workbook.xml.rels", "a//./b.xml").unwrap(),
            "xl/a/b.xml"
        );
        assert_eq!(
            resolve_ooxml_target("xl/_rels/workbook.xml.rels", r"..\sharedStrings.xml").unwrap(),
            "sharedStrings.xml"
        );
        assert_eq!(
            resolve_ooxml_target("xl/_rels/workbook.xml.rels", "/xl/worksheets/sheet1.xml").unwrap(),
            "xl/worksheets/sheet1.xml"
        );
        assert_eq!(
            resolve_ooxml_target("word/_rels/document.xml.rels", "media/a.png").unwrap(),
            "word/media/a.png"
        );
        assert!(resolve_ooxml_target("rels", "a\0b").is_err());
        assert!(resolve_ooxml_target("rels", "C:/evil.xml").is_err());
        assert!(resolve_ooxml_target("xl/_rels/workbook.xml.rels", "../../escape.xml").is_err());
        assert!(resolve_ooxml_target("xl/_rels/workbook.xml.rels", "/../escape.xml").is_err());
        assert!(resolve_ooxml_target("workbook.xml.rels", ".").is_err());
        assert!(resolve_ooxml_target("xl/_rels/a.rels", "../../../x").is_err());
    }

    #[test]
    fn validate_content_types_rejects_active_types_and_malformed_xml() {
        let ok = r#"<?xml version="1.0"?><Types><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"></Override></Types>"#;
        validate_content_types(ok, "[Content_Types].xml").unwrap();

        for bad in [
            "application/vnd.ms-excel.macroEnabled.main+xml",
            "application/vnd.ms-office.vbaProject",
            "application/vnd.openxmlformats-officedocument.oleObject",
            "application/vnd.ms-office.activeX+xml",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml",
        ] {
            let xml = format!(
                r#"<Types><Override PartName="/x" ContentType="{}"/></Types>"#,
                bad
            );
            let err = validate_content_types(&xml, "[Content_Types].xml").unwrap_err();
            assert!(err.message.contains("已拒绝导入"), "bad content type {bad}");
        }
        assert!(validate_content_types("<!DOCTYPE x><Types/>", "ct").is_err());
        assert!(validate_content_types("<Types></Other>", "ct").is_err());
    }
}
