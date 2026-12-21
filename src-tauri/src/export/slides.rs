//! Editable OOXML PPTX exporter for Slides artifacts (E06).
//! Builds a standards-compliant ZIP container with editable `<p:sp>` text/shape elements,
//! optional speaker notes (`notesSlideN.xml`), fontMap metadata, and rasterization warnings.

use crate::backup::archive::{write_zip_archive_with_overwrite, ArchiveLimits, ArchiveSource};
use crate::contract::{
    AppError, AppResult, ArtifactExportMode, ArtifactExportResult, SlideDeckSpec,
    SlidesExportOptions,
};
use crate::export::path_guard::validate_export_path;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn export_slides_pptx(
    deck: &SlideDeckSpec,
    options: &SlidesExportOptions,
    target_path: &str,
    allow_overwrite: bool,
) -> AppResult<ArtifactExportResult> {
    if deck.pages.is_empty() {
        return Err(AppError::invalid("演示文稿至少需要包含 1 页幻灯片"));
    }
    let validated = validate_export_path(target_path, allow_overwrite)?;
    let mut warnings = Vec::new();
    let include_notes = options.notes_mode != "none";
    let (cx, cy) = if options.page_size == "4:3" {
        (9144000i64, 6858000i64)
    } else {
        (12192000i64, 6858000i64)
    };

    let mut content_overrides = String::new();
    let mut pres_sld_ids = String::new();
    let mut pres_rels = String::new();
    let mut entries: BTreeMap<String, ArchiveSource> = BTreeMap::new();

    // Standards-compliant slideMaster1 + slideLayout1 + theme1 parts required by PowerPoint/Keynote/LibreOffice (E06)
    content_overrides.push_str(
        "<Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>\
         <Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>",
    );
    pres_rels.push_str(
        "<Relationship Id=\"rIdMaster1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>",
    );
    let slide_master_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:sldMaster xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn=\"l\"><a:defRPr sz=\"3200\"/></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr><a:defRPr sz=\"1800\"/></a:lvl1pPr></p:bodyStyle><p:otherStyle><a:lvl1pPr><a:defRPr sz=\"1800\"/></a:lvl1pPr></p:otherStyle></p:txStyles></p:sldMaster>";
    let slide_master_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme\" Target=\"../theme/theme1.xml\"/></Relationships>";
    let slide_layout_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:sldLayout xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" type=\"blank\"><p:cSld name=\"Blank\"><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>";
    let slide_layout_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/></Relationships>";
    let theme_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"MuseCanvas\"><a:themeElements><a:clrScheme name=\"MuseCanvas\"><a:dk1><a:srgbClr val=\"1F2937\"/></a:dk1><a:lt1><a:srgbClr val=\"FFFFFF\"/></a:lt1><a:dk2><a:srgbClr val=\"111827\"/></a:dk2><a:lt2><a:srgbClr val=\"F3F4F6\"/></a:lt2><a:accent1><a:srgbClr val=\"C8553D\"/></a:accent1><a:accent2><a:srgbClr val=\"2F6FED\"/></a:accent2><a:accent3><a:srgbClr val=\"10B981\"/></a:accent3><a:accent4><a:srgbClr val=\"F59E0B\"/></a:accent4><a:accent5><a:srgbClr val=\"8B5CF6\"/></a:accent5><a:accent6><a:srgbClr val=\"EC4899\"/></a:accent6><a:hlink><a:srgbClr val=\"2F6FED\"/></a:hlink><a:folHlink><a:srgbClr val=\"7C3AED\"/></a:folHlink></a:clrScheme><a:fontScheme name=\"MuseCanvas\"><a:majorFont><a:latin typeface=\"Aptos Display\"/><a:ea typeface=\"Microsoft YaHei\"/><a:cs typeface=\"\"/></a:majorFont><a:minorFont><a:latin typeface=\"Aptos\"/><a:ea typeface=\"Microsoft YaHei\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme><a:fmtScheme name=\"MuseCanvas\"><a:fillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w=\"9525\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln w=\"19050\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln w=\"28575\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>";
    entries.insert("ppt/slideMasters/slideMaster1.xml".into(), ArchiveSource::Bytes(slide_master_xml.as_bytes().to_vec()));
    entries.insert("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), ArchiveSource::Bytes(slide_master_rels.as_bytes().to_vec()));
    entries.insert("ppt/slideLayouts/slideLayout1.xml".into(), ArchiveSource::Bytes(slide_layout_xml.as_bytes().to_vec()));
    entries.insert("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), ArchiveSource::Bytes(slide_layout_rels.as_bytes().to_vec()));
    entries.insert("ppt/theme/theme1.xml".into(), ArchiveSource::Bytes(theme_xml.as_bytes().to_vec()));

    for (idx, page) in deck.pages.iter().enumerate() {
        let n = idx + 1;
        content_overrides.push_str(&format!(
            "<Override PartName=\"/ppt/slides/slide{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
        ));
        pres_sld_ids.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"rId{n}\"/>",
            256 + idx
        ));
        pres_rels.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"slides/slide{n}.xml\"/>"
        ));

        let title_cx = (cx - 914_400).max(1_219_200);
        let mut shapes_xml = format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"457200\" y=\"274638\"/><a:ext cx=\"{title_cx}\" cy=\"1143000\"/></a:xfrm></p:spPr><p:txBody><a:bodyPr anchor=\"ctr\"/><a:lstStyle/><a:p><a:r><a:rPr lang=\"zh-CN\" sz=\"3200\"/><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp>",
            xml_escape(&page.title)
        );
        for (si, shape) in page.shapes.iter().enumerate() {
            if shape.rasterized {
                warnings.push(format!(
                    "第 {n} 页元素「{}」将以栅格化形式导出，无法在外部编辑矢量路径",
                    shape.id
                ));
            }
            let x_emu = (shape.x * 9525.0).round() as i64;
            let y_emu = (shape.y * 9525.0).round() as i64;
            let cx_emu = (shape.width * 9525.0).round().max(9525.0) as i64;
            let cy_emu = (shape.height * 9525.0).round().max(9525.0) as i64;
            let txt = xml_escape(shape.text.as_deref().unwrap_or(""));
            shapes_xml.push_str(&format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"{}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{x_emu}\" y=\"{y_emu}\"/><a:ext cx=\"{cx_emu}\" cy=\"{cy_emu}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{txt}</a:t></a:r></a:p></p:txBody></p:sp>",
                si + 3,
                xml_escape(&shape.id)
            ));
        }

        let slide_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes_xml}</p:spTree></p:cSld></p:sld>"
        );
        entries.insert(
            format!("ppt/slides/slide{n}.xml"),
            ArchiveSource::Bytes(slide_xml.into_bytes()),
        );

        let mut slide_rels_body = String::from(
            "<Relationship Id=\"rIdLayout\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>",
        );

        if include_notes && !page.notes.trim().is_empty() {
            content_overrides.push_str(&format!(
                "<Override PartName=\"/ppt/notesSlides/notesSlide{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml\"/>"
            ));
            slide_rels_body.push_str(&format!(
                "<Relationship Id=\"rIdNotes\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide\" Target=\"../notesSlides/notesSlide{n}.xml\"/>"
            ));
            let notes_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:notes xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Notes Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"zh-CN\"/><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>",
                xml_escape(&page.notes)
            );
            entries.insert(
                format!("ppt/notesSlides/notesSlide{n}.xml"),
                ArchiveSource::Bytes(notes_xml.into_bytes()),
            );
            entries.insert(
                format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
                ArchiveSource::Bytes(
                    format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"../slides/slide{n}.xml\"/></Relationships>"
                    )
                    .into_bytes(),
                ),
            );
        }

        let slide_rels_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{slide_rels_body}</Relationships>"
        );
        entries.insert(
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            ArchiveSource::Bytes(slide_rels_xml.into_bytes()),
        );
    }

    if !options.font_map.is_empty() {
        content_overrides.push_str(
            "<Override PartName=\"/docProps/fontMap.json\" ContentType=\"application/json\"/>",
        );
    }
    let content_types = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>{content_overrides}</Types>"
    );
    let root_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/></Relationships>";
    let presentation_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:presentation xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rIdMaster1\"/></p:sldMasterIdLst><p:sldIdLst>{pres_sld_ids}</p:sldIdLst><p:sldSz cx=\"{cx}\" cy=\"{cy}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/><p:defaultTextStyle><a:lvl1pPr><a:defRPr sz=\"1800\"/></a:lvl1pPr></p:defaultTextStyle></p:presentation>"
    );
    let presentation_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{pres_rels}</Relationships>"
    );

    entries.insert("[Content_Types].xml".into(), ArchiveSource::Bytes(content_types.into_bytes()));
    entries.insert("_rels/.rels".into(), ArchiveSource::Bytes(root_rels.as_bytes().to_vec()));
    entries.insert("ppt/presentation.xml".into(), ArchiveSource::Bytes(presentation_xml.into_bytes()));
    entries.insert("ppt/_rels/presentation.xml.rels".into(), ArchiveSource::Bytes(presentation_rels.into_bytes()));

    if !options.font_map.is_empty() {
        let meta = serde_json::to_vec_pretty(&options.font_map)?;
        entries.insert("docProps/fontMap.json".into(), ArchiveSource::Bytes(meta));
    }

    write_zip_archive_with_overwrite(
        Path::new(&validated.target_path),
        &entries,
        ArchiveLimits::default(),
        allow_overwrite,
    )?;
    let written = std::fs::read(&validated.target_path)
        .map_err(|e| AppError::internal(format!("回读导出的 PPTX 失败：{e}")))?;
    let sha256 = format!("{:x}", Sha256::digest(&written));

    Ok(ArtifactExportResult {
        path: validated.target_path.to_string_lossy().into_owned(),
        bytes_written: written.len() as u64,
        sha256,
        mode: ArtifactExportMode::Pptx,
        sidecar_path: None,
        warnings,
    })
}

#[cfg(test)]
mod e06 {
    use super::*;
    use crate::contract::{ArtifactExportMode, SlidePageSpec, SlideShapeSpec};
    use std::collections::BTreeMap;

    #[test]
    fn gap_editable_ooxml_pptx_export_mode_and_generator() {
        assert!(
            serde_json::from_str::<ArtifactExportMode>("\"pptx\"").is_ok(),
            "RE06 gap: ArtifactExportMode 尚未包含 Pptx 模式，且 export/slides.rs 尚未实现原生可编辑 OOXML PPTX（文本框/形状/备注/字体映射与栅格化预警）"
        );
        let dir = std::env::temp_dir().join(format!("musecanvas-e06-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("deck.pptx");
        let deck = SlideDeckSpec {
            slide_ids: vec!["s1".into(), "s2".into()],
            theme: "editorial".into(),
            pages: vec![
                SlidePageSpec {
                    id: "s1".into(),
                    title: "第一页".into(),
                    shapes: vec![SlideShapeSpec {
                        id: "box-1".into(),
                        kind: "textbox".into(),
                        x: 40.0,
                        y: 80.0,
                        width: 400.0,
                        height: 120.0,
                        text: Some("可编辑正文".into()),
                        rasterized: false,
                    }],
                    notes: "讲者备注一".into(),
                    script: "隐藏讲稿".into(),
                    slide_revision: 1,
                    content_hash: "h1".into(),
                },
                SlidePageSpec {
                    id: "s2".into(),
                    title: "第二页".into(),
                    shapes: vec![SlideShapeSpec {
                        id: "img-1".into(),
                        kind: "image".into(),
                        x: 20.0,
                        y: 20.0,
                        width: 300.0,
                        height: 200.0,
                        text: None,
                        rasterized: true,
                    }],
                    notes: "讲者备注二".into(),
                    script: "".into(),
                    slide_revision: 1,
                    content_hash: "h2".into(),
                },
            ],
        };
        let res = export_slides_pptx(
            &deck,
            &SlidesExportOptions {
                page_size: "16:9".into(),
                shapes: Vec::new(),
                notes_mode: "speaker".into(),
                font_map: BTreeMap::from([("heading".into(), "Noto Sans SC".into())]),
            },
            out.to_str().unwrap(),
            true,
        )
        .unwrap();
        assert!(res.bytes_written > 0);
        assert!(res.warnings.iter().any(|w| w.contains("栅格化")));
        let extracted = dir.join("unzipped");
        std::fs::create_dir_all(&extracted).unwrap();
        crate::backup::archive::extract_zip_archive(
            &out,
            &extracted,
            crate::backup::archive::ArchiveLimits::default(),
        )
        .unwrap();
        let s1_xml = std::fs::read_to_string(extracted.join("ppt/slides/slide1.xml")).unwrap();
        assert!(s1_xml.contains("<p:sp>"));
        assert!(s1_xml.contains("可编辑正文"));
        let n1_xml = std::fs::read_to_string(extracted.join("ppt/notesSlides/notesSlide1.xml")).unwrap();
        assert!(n1_xml.contains("讲者备注一"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod q02r2_04_ooxml_tests {
    use super::*;
    use crate::contract::{SlideDeckSpec, SlidePageSpec, SlideShapeSpec, SlidesExportOptions};
    use std::collections::BTreeMap;

    #[test]
    fn q02r2_04_pptx_contains_required_ooxml_theme_master_notes_and_title_xfrm() {
        let dir = std::env::temp_dir().join(format!("musecanvas-q02r2-04-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("deck.pptx");
        let deck = SlideDeckSpec {
            slide_ids: vec!["s1".into()],
            theme: "editorial".into(),
            pages: vec![SlidePageSpec {
                id: "s1".into(),
                title: "Title One".into(),
                shapes: vec![SlideShapeSpec {
                    id: "box-1".into(),
                    kind: "textbox".into(),
                    x: 40.0,
                    y: 80.0,
                    width: 400.0,
                    height: 120.0,
                    text: Some("Body Text".into()),
                    rasterized: false,
                }],
                notes: "Speaker Notes One".into(),
                script: "".into(),
                slide_revision: 1,
                content_hash: "h1".into(),
            }],
        };
        export_slides_pptx(
            &deck,
            &SlidesExportOptions {
                page_size: "16:9".into(),
                shapes: Vec::new(),
                notes_mode: "speaker".into(),
                font_map: BTreeMap::from([("heading".into(), "Noto Sans SC".into())]),
            },
            out.to_str().unwrap(),
            true,
        )
        .unwrap();
        let extracted = dir.join("unzipped");
        std::fs::create_dir_all(&extracted).unwrap();
        crate::backup::archive::extract_zip_archive(
            &out,
            &extracted,
            crate::backup::archive::ArchiveLimits::default(),
        )
        .unwrap();
        let read = |p: &str| std::fs::read_to_string(extracted.join(p)).unwrap_or_default();

        let master = read("ppt/slideMasters/slideMaster1.xml");
        assert!(master.contains("<p:clrMap"), "master missing clrMap: {master}");
        assert!(master.contains("<p:txStyles>"), "master missing txStyles: {master}");
        let master_rels = read("ppt/slideMasters/_rels/slideMaster1.xml.rels");
        assert!(master_rels.contains("../theme/theme1.xml"));
        let theme = read("ppt/theme/theme1.xml");
        assert!(theme.contains("<a:clrScheme"));
        assert!(theme.contains("<a:fontScheme"));
        assert!(theme.contains("<a:fmtScheme"));
        let layout = read("ppt/slideLayouts/slideLayout1.xml");
        assert!(layout.contains("<p:clrMapOvr>"));
        let slide1 = read("ppt/slides/slide1.xml");
        assert!(slide1.contains("<a:xfrm>"), "title shape must carry visible xfrm: {slide1}");
        assert!(slide1.contains("<p:ph type=\"title\""));
        let slide1_rels = read("ppt/slides/_rels/slide1.xml.rels");
        assert!(slide1_rels.contains("../notesSlides/notesSlide1.xml"));
        let notes = read("ppt/notesSlides/notesSlide1.xml");
        assert!(notes.contains("<p:nvSpPr>"));
        assert!(notes.contains("<p:ph type=\"body\""));
        assert!(notes.contains("<p:clrMapOvr>"));
        assert!(notes.contains("Speaker Notes One"));
        let notes_rels = read("ppt/notesSlides/_rels/notesSlide1.xml.rels");
        assert!(notes_rels.contains("../slides/slide1.xml"));
        let pres = read("ppt/presentation.xml");
        assert!(pres.contains("<p:notesSz"));
        assert!(pres.contains("<p:defaultTextStyle>"));
        let types = read("[Content_Types].xml");
        assert!(types.contains("/ppt/theme/theme1.xml"));
        assert!(types.contains("/ppt/slideMasters/slideMaster1.xml"));
        assert!(types.contains("/ppt/slideLayouts/slideLayout1.xml"));
        assert!(types.contains("/ppt/notesSlides/notesSlide1.xml"));
        assert!(types.contains("/docProps/fontMap.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
