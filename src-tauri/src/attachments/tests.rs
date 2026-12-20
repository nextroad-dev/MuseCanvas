//! Focused security, parser, storage, budget, vision-gate, and citation tests for `attachments`.

use super::*;
use crate::attachments::limits::{
    validate_archive_relative_path, validate_batch, MAX_BATCH_BYTES, MAX_BATCH_ITEMS,
    MAX_ITEM_BYTES,
};
use crate::attachments::parse_pdf::PdfParseStatus;
use crate::attachments::zip_safe::SafeZipReader;
use crate::contract::{AuthMode, CapabilityState, Protocol};
use flate2::write::{DeflateEncoder, ZlibEncoder};
use flate2::Compression;
use std::io::Write;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------- test archive & fixture builders

struct ZipSpec<'a> {
    name: &'a str,
    data: &'a [u8],
    method: u16,
    flags: u16,
    version_made_by: u16,
    ext_attr: u32,
}

impl<'a> ZipSpec<'a> {
    fn store(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            data,
            method: 0,
            flags: 0,
            version_made_by: 20,
            ext_attr: 0,
        }
    }
    fn deflate(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            data,
            method: 8,
            flags: 0,
            version_made_by: 20,
            ext_attr: 0,
        }
    }
}

fn build_zip(specs: &[ZipSpec<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for spec in specs {
        let mut crc_hasher = crc32fast::Hasher::new();
        crc_hasher.update(spec.data);
        let crc = crc_hasher.finalize();
        let compressed = if spec.method == 8 {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
            enc.write_all(spec.data).unwrap();
            enc.finish().unwrap()
        } else {
            spec.data.to_vec()
        };
        let lfh_offset = out.len() as u32;
        let name_bytes = spec.name.as_bytes();

        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&spec.flags.to_le_bytes());
        out.extend_from_slice(&spec.method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&(spec.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&compressed);

        // Central directory header
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&spec.version_made_by.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&spec.flags.to_le_bytes());
        cd.extend_from_slice(&spec.method.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(spec.data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        cd.extend_from_slice(&spec.ext_attr.to_le_bytes());
        cd.extend_from_slice(&lfh_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    // End of central directory
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(specs.len() as u16).to_le_bytes());
    out.extend_from_slice(&(specs.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn build_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13u32.to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    let mut h = crc32fast::Hasher::new();
    h.update(&ihdr);
    out.extend_from_slice(&ihdr);
    out.extend_from_slice(&h.finalize().to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND\xAE\x42\x60\x82");
    out
}

fn build_jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    out.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
    out
}

fn build_webp_vp8l(width: u32, height: u32) -> Vec<u8> {
    let wm = width - 1;
    let hm = height - 1;
    let b1 = (wm & 0xFF) as u8;
    let b2 = (((wm >> 8) & 0x3F) | ((hm & 0x03) << 6)) as u8;
    let b3 = ((hm >> 2) & 0xFF) as u8;
    let b4 = ((hm >> 10) & 0x0F) as u8;
    let payload = [0x2F, b1, b2, b3, b4, 0, 0, 0];
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    let riff_size = (4 + 8 + payload.len()) as u32;
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8L");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

fn build_minimal_xlsx() -> Vec<u8> {
    let ct = br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#;
    let wb = br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="&#x5B63;&#x5EA6;&#x6536;&#x5165;" sheetId="1" r:id="rId1"/><sheet name="Notes" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
    let wb_rels = br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#;
    let ss = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><sst><si><t>指标</t></si><si><t>数值</t></si><si><t>营收</t></si><si><t>备注</t></si></sst>".as_bytes();
    let s1 = br#"<?xml version="1.0" encoding="UTF-8"?><worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>1200</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>Cached</t></is></c><c r="B3"><f>SUM(B2:B2)</f><v>1200</v></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>NoCache</t></is></c><c r="B4"><f>1+2</f></c></row></sheetData></worksheet>"#;
    let s2 = br#"<?xml version="1.0" encoding="UTF-8"?><worksheet><sheetData><row r="1"><c r="A1" t="s"><v>3</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>ReadOnly</t></is></c></row></sheetData></worksheet>"#;
    build_zip(&[
        ZipSpec::store("[Content_Types].xml", ct),
        ZipSpec::store("xl/workbook.xml", wb),
        ZipSpec::store("xl/_rels/workbook.xml.rels", wb_rels),
        ZipSpec::store("xl/sharedStrings.xml", ss),
        ZipSpec::store("xl/worksheets/sheet1.xml", s1),
        ZipSpec::store("xl/worksheets/sheet2.xml", s2),
    ])
}

fn build_minimal_docx() -> Vec<u8> {
    let ct = br#"<?xml version="1.0" encoding="UTF-8"?><Types><Default Extension="xml" ContentType="application/xml"/></Types>"#;
    let rels = br#"<?xml version="1.0" encoding="UTF-8"?><Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/></Relationships>"#;
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>季度经营总结</w:t></w:r></w:p><w:p><w:r><w:t>第一段正文包含中文与 &amp; 符号。</w:t></w:r><w:del><w:r><w:t>已删除内容</w:t></w:r></w:del></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>表内单元格</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>".as_bytes();
    build_zip(&[
        ZipSpec::store("[Content_Types].xml", ct),
        ZipSpec::store("word/_rels/document.xml.rels", rels),
        ZipSpec::store("word/document.xml", doc),
    ])
}

fn build_text_pdf_with_cjk() -> Vec<u8> {
    let cmap = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n2 beginbfchar\n<0001> <5B63>\n<0002> <5EA6>\nendbfchar\nendcmap\n";
    let mut enc_cmap = ZlibEncoder::new(Vec::new(), Compression::default());
    enc_cmap.write_all(cmap).unwrap();
    let cmap_z = enc_cmap.finish().unwrap();

    let page1_stream = b"BT /F1 12 Tf (Page One Q3 Revenue 1200) Tj ET";
    let mut enc_p1 = ZlibEncoder::new(Vec::new(), Compression::default());
    enc_p1.write_all(page1_stream).unwrap();
    let p1_z = enc_p1.finish().unwrap();

    let page2_stream = b"BT /F2 12 Tf <00010002> Tj ET";

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.5\n");
    out.extend_from_slice(b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n");
    out.extend_from_slice(b"2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj\n");
    out.extend_from_slice(b"3 0 obj << /Type /Page /Parent 2 0 R /Contents 5 0 R >> endobj\n");
    out.extend_from_slice(
        b"4 0 obj << /Type /Page /Parent 2 0 R /Resources << /Font << /F2 6 0 R >> >> /Contents 7 0 R >> endobj\n",
    );
    out.extend_from_slice(format!("5 0 obj << /Length {} /Filter /FlateDecode >> stream\n", p1_z.len()).as_bytes());
    out.extend_from_slice(&p1_z);
    out.extend_from_slice(b"\nendstream endobj\n");
    out.extend_from_slice(b"6 0 obj << /Type /Font /Subtype /Type0 /ToUnicode 8 0 R >> endobj\n");
    out.extend_from_slice(format!("7 0 obj << /Length {} >> stream\n", page2_stream.len()).as_bytes());
    out.extend_from_slice(page2_stream);
    out.extend_from_slice(b"\nendstream endobj\n");
    out.extend_from_slice(format!("8 0 obj << /Length {} /Filter /FlateDecode >> stream\n", cmap_z.len()).as_bytes());
    out.extend_from_slice(&cmap_z);
    out.extend_from_slice(b"\nendstream endobj\n");
    out.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
    out
}

fn build_scanned_pdf() -> Vec<u8> {
    b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /Resources << /XObject << /Im1 4 0 R >> >> >> endobj\n4 0 obj << /Type /XObject /Subtype /Image /Width 10 /Height 10 >> stream\n\0\0\0\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n".to_vec()
}

fn build_encrypted_pdf() -> Vec<u8> {
    b"%PDF-1.6\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [] /Count 0 >> endobj\n3 0 obj << /Filter /Standard /V 4 /R 4 >> endobj\ntrailer << /Root 1 0 R /Encrypt 3 0 R >>\n%%EOF\n".to_vec()
}

// ---------------------------------------------------------------- tests

#[test]
fn batch_limits_enforce_count_item_and_total_caps() {
    assert!(validate_batch(&[100; MAX_BATCH_ITEMS]).is_ok());
    assert!(validate_batch(&[]).is_err());
    assert!(validate_batch(&[100; MAX_BATCH_ITEMS + 1]).is_err());
    assert!(validate_batch(&[0]).is_err());
    assert!(validate_batch(&[MAX_ITEM_BYTES + 1]).is_err());
    assert!(validate_batch(&[
        MAX_ITEM_BYTES,
        MAX_ITEM_BYTES,
        MAX_BATCH_BYTES - (MAX_ITEM_BYTES * 2) + 1
    ])
    .is_err());
}

#[test]
fn path_validation_blocks_traversal_absolute_drive_unc_and_nul() {
    for bad in [
        "../secret.txt",
        "xl/../../secret.xml",
        "/etc/passwd",
        "\\windows\\system32\\cmd.exe",
        "//server/share/file",
        "C:\\temp\\a.xlsx",
        "a\0b.xml",
        "",
    ] {
        assert!(validate_archive_relative_path(bad).is_err(), "should reject {bad}");
    }
    assert_eq!(
        validate_archive_relative_path("xl/worksheets/sheet1.xml").unwrap(),
        "xl/worksheets/sheet1.xml"
    );
}

#[test]
fn sniff_checks_magic_and_blocks_macros_execs_external_links_and_disguises() {
    assert_eq!(sniff_attachment(&build_png(4, 4), "a.png").unwrap().kind, AssetKind::Png);
    assert_eq!(sniff_attachment(&build_jpeg(4, 4), "a.jpg").unwrap().kind, AssetKind::Jpeg);
    assert_eq!(sniff_attachment(&build_webp_vp8l(4, 4), "a.webp").unwrap().kind, AssetKind::Webp);
    assert_eq!(sniff_attachment(&build_minimal_xlsx(), "r.xlsx").unwrap().kind, AssetKind::Xlsx);
    assert_eq!(sniff_attachment(&build_minimal_docx(), "r.docx").unwrap().kind, AssetKind::Docx);
    assert_eq!(sniff_attachment(&build_text_pdf_with_cjk(), "r.pdf").unwrap().kind, AssetKind::Pdf);

    // Renamed executable / script / SVG / HTML / macro extension
    assert!(sniff_attachment(b"MZ\x90\x00exe", "report.pdf").is_err());
    assert!(sniff_attachment(b"\x7FELFbin", "notes.txt").is_err());
    assert!(sniff_attachment(b"#!/bin/sh\necho hi", "notes.txt").is_err());
    assert!(sniff_attachment(b"<svg></svg>", "fake.svg").is_err());
    assert!(sniff_attachment(b"<svg></svg>", "fake.png").is_err());
    assert!(sniff_attachment(b"not a pdf", "fake.pdf").is_err());
    assert!(sniff_attachment(b"PK\x03\x04", "book.xlsm").is_err());
    assert!(sniff_attachment(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1legacy", "old.xlsx").is_err());

    // Macro inside `.xlsx` extension -> rejected!
    let macro_xlsx = build_zip(&[
        ZipSpec::store("xl/workbook.xml", b"<workbook/>"),
        ZipSpec::store("xl/vbaProject.bin", b"vba"),
    ]);
    assert!(sniff_attachment(&macro_xlsx, "clean_name.xlsx").is_err());

    // External workbook link inside `.xlsx` -> rejected!
    let ext_xlsx = build_zip(&[
        ZipSpec::store("xl/workbook.xml", b"<workbook/>"),
        ZipSpec::store("xl/externalLinks/externalLink1.xml", b"<externalLink/>"),
    ]);
    assert!(sniff_attachment(&ext_xlsx, "linked.xlsx").is_err());

    // Generic non-OOXML zip -> rejected!
    let generic_zip = build_zip(&[ZipSpec::store("hello.txt", b"hi")]);
    assert!(sniff_attachment(&generic_zip, "archive.xlsx").is_err());
}

#[test]
fn image_parser_validates_headers_crc_and_pixel_caps() {
    let png = build_png(120, 80);
    let meta = parse_image::parse_image_meta(&png, AssetKind::Png).unwrap();
    assert_eq!((meta.width, meta.height, meta.has_alpha), (120, 80, Some(true)));

    // Corrupt IHDR CRC must fail.
    let mut bad_crc = png.clone();
    bad_crc[30] ^= 0xFF;
    assert!(parse_image::parse_image_meta(&bad_crc, AssetKind::Png).is_err());

    // Oversized image dimensions rejected (decompression bomb defense).
    assert!(parse_image::parse_image_meta(&build_png(9000, 100), AssetKind::Png).is_err());
    assert!(parse_image::parse_image_meta(&build_png(7000, 7000), AssetKind::Png).is_err());

    let jpg = build_jpeg(640, 480);
    let jmeta = parse_image::parse_image_meta(&jpg, AssetKind::Jpeg).unwrap();
    assert_eq!((jmeta.width, jmeta.height), (640, 480));

    let webp = build_webp_vp8l(320, 240);
    let wmeta = parse_image::parse_image_meta(&webp, AssetKind::Webp).unwrap();
    assert_eq!((wmeta.width, wmeta.height), (320, 240));
}

#[test]
fn zip_safe_blocks_traversal_encryption_symlink_crc_and_zip_bomb() {
    let traversal = build_zip(&[ZipSpec::store("../evil.xml", b"x")]);
    assert!(SafeZipReader::open(&traversal).is_err());

    let encrypted = build_zip(&[ZipSpec {
        name: "xl/workbook.xml",
        data: b"x",
        method: 0,
        flags: 0x0001,
        version_made_by: 20,
        ext_attr: 0,
    }]);
    assert!(SafeZipReader::open(&encrypted).is_err());

    let symlink = build_zip(&[ZipSpec {
        name: "xl/link.xml",
        data: b"/etc/passwd",
        method: 0,
        flags: 0,
        version_made_by: (3u16 << 8) | 20,
        ext_attr: 0o120777u32 << 16,
    }]);
    assert!(SafeZipReader::open(&symlink).is_err());

    let dup = build_zip(&[
        ZipSpec::store("xl/A.xml", b"1"),
        ZipSpec::store("xl/a.xml", b"2"),
    ]);
    assert!(SafeZipReader::open(&dup).is_err());

    // Zip bomb: 2 MiB of zeros compresses > 1000:1 -> rejected!
    let zeros = vec![0u8; 2 * 1024 * 1024];
    let bomb = build_zip(&[ZipSpec::deflate("xl/bomb.xml", &zeros)]);
    let mut reader = SafeZipReader::open(&bomb).unwrap();
    assert!(reader.read_entry_ci("xl/bomb.xml").is_err());
}

#[test]
fn xlsx_and_docx_reject_xxe_and_external_active_links_and_do_not_execute_formulas() {
    let xlsx = build_minimal_xlsx();
    let preview = parse_xlsx::parse_preview(&xlsx, 10, None).unwrap();
    assert_eq!(preview.sheets.len(), 2);
    assert_eq!(preview.sheets[0].name, "季度收入");
    assert_eq!(preview.formula_cell_count, 2);
    assert!(preview.warnings.iter().any(|w| w.contains("绝不执行公式")));

    let slice = parse_xlsx::extract_sheet_slice(&xlsx, 0, 1, 4, 1, 2, None).unwrap();
    assert_eq!(slice.rows[2][1], "1200");
    assert_eq!(slice.rows[3][1], "[公式未计算]");
    assert!(slice.markdown_table.contains("营收"));

    // XXE / DOCTYPE inside XLSX must fail.
    let xxe = build_zip(&[
        ZipSpec::store("[Content_Types].xml", br#"<!DOCTYPE x [<!ENTITY e SYSTEM "file:///etc/passwd">]><Types/>"#),
        ZipSpec::store("xl/workbook.xml", b"<workbook/>"),
    ]);
    assert!(parse_xlsx::parse_preview(&xxe, 5, None).is_err());

    // External rel other than hyperlink must fail.
    let ext_rel = build_zip(&[
        ZipSpec::store("xl/workbook.xml", b"<workbook/>"),
        ZipSpec::store(
            "xl/_rels/workbook.xml.rels",
            br#"<Relationships><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="https://evil.example/t.xltm" TargetMode="External"/></Relationships>"#,
        ),
    ]);
    assert!(parse_xlsx::parse_preview(&ext_rel, 5, None).is_err());

    // DOCX extracts heading + paragraph, skips w:del, warns (not fetches) hyperlink.
    let docx = build_minimal_docx();
    let dprev = parse_docx::parse_preview(&docx, 10, None).unwrap();
    assert_eq!(dprev.total_paragraphs, 3);
    assert_eq!(dprev.table_count, 1);
    assert!(dprev.warnings.iter().any(|w| w.contains("外部超链接")));
    let dslice = parse_docx::extract_paragraph_range(&docx, 1, 2, None).unwrap();
    assert!(dslice.content.contains("# 季度经营总结"));
    assert!(dslice.content.contains("第一段正文包含中文与 & 符号。"));
    assert!(!dslice.content.contains("已删除内容"));
}

#[test]
fn text_and_csv_handle_utf8_bom_gb18030_cjk_and_formula_literals() {
    let md = "\u{FEFF}# 总览\r\n```md\r\n# 非标题\r\n```\r\n正文第一行\r\n正文第二行";
    let prev = parse_text::parse_preview(md.as_bytes(), true, 10).unwrap();
    assert_eq!(prev.encoding, "UTF-8-BOM");
    assert_eq!(prev.headings.len(), 1);
    assert_eq!(prev.headings[0].title, "总览");
    let slice = parse_text::extract_line_range(md.as_bytes(), 5, 6).unwrap();
    assert_eq!(slice.content, "正文第一行\n正文第二行");

    let (gb_bytes, _, _) = encoding_rs::GB18030.encode("中文报表\n第二行");
    let gb_prev = parse_text::parse_preview(&gb_bytes, false, 5).unwrap();
    assert_eq!(gb_prev.encoding, "GB18030");
    assert_eq!(gb_prev.sample_lines[0], "中文报表");

    let csv = "科目,金额,备注\n营收,1200,\"含,逗号和\"\"引号\"\"\"\n公式,=SUM(B2:B2),+cmd\n";
    let cprev = parse_csv::parse_preview(csv.as_bytes(), "q3.csv", 10, None).unwrap();
    assert_eq!(cprev.formula_literal_count, 2);
    assert!(cprev.warnings.iter().any(|w| w.contains("不执行公式")));
    let cslice = parse_csv::extract_slice(csv.as_bytes(), "q3.csv", 2, 3, 1, 3, None).unwrap();
    assert_eq!(cslice.rows[1][1], "=SUM(B2:B2)");
    assert!(cslice.markdown_table.contains("=SUM(B2:B2)"));
}

#[test]
fn pdf_handles_cjk_tounicode_encrypted_scanned_cancel_and_missing_renderer() {
    let pdf = build_text_pdf_with_cjk();
    let prev = parse_pdf::parse_preview(&pdf, None).unwrap();
    assert_eq!(prev.status, PdfParseStatus::Ok);
    assert_eq!(prev.page_count, 2);
    let p1 = parse_pdf::extract_page_range(&pdf, 1, 1, None).unwrap();
    assert!(p1.content.contains("Page One Q3 Revenue 1200"));
    let p2 = parse_pdf::extract_page_range(&pdf, 2, 2, None).unwrap();
    assert!(p2.content.contains("季度"), "got: {}", p2.content);

    let enc = parse_pdf::parse_preview(&build_encrypted_pdf(), None).unwrap();
    assert_eq!(enc.status, PdfParseStatus::Encrypted);
    assert!(parse_pdf::extract_page_range(&build_encrypted_pdf(), 1, 1, None).is_err());

    let scanned = parse_pdf::parse_preview(&build_scanned_pdf(), None).unwrap();
    assert_eq!(scanned.status, PdfParseStatus::ScannedNoText);
    assert!(!scanned.can_render_page_images);
    assert!(parse_pdf::extract_page_range(&build_scanned_pdf(), 1, 1, None).is_err());
    assert!(parse_pdf::render_pdf_page_image(&build_scanned_pdf(), 1).is_err());

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(parse_pdf::parse_preview(&pdf, Some(&cancel)).is_err());
}

#[test]
fn content_addressed_store_prevents_overwrite_verifies_hash_and_rejects_escape() {
    let tmp = TestTempDir::new();
    let a = store_bytes(tmp.path(), b"report version A", AssetKind::Text).unwrap();
    let b = store_bytes(tmp.path(), b"report version B", AssetKind::Text).unwrap();
    assert_ne!(a.sha256, b.sha256);
    assert_ne!(a.relative_path, b.relative_path);
    assert!(!a.deduplicated);

    let dup = store_bytes(tmp.path(), b"report version A", AssetKind::Text).unwrap();
    assert!(dup.deduplicated);
    assert_eq!(dup.sha256, a.sha256);

    assert_eq!(
        read_object_bytes(tmp.path(), &a.relative_path, &a.sha256).unwrap(),
        b"report version A"
    );
    // Tampering hash must fail loudly.
    assert!(read_object_bytes(tmp.path(), &a.relative_path, &"0".repeat(64)).is_err());
    // Escape outside attachments/objects/ must be rejected.
    assert!(delete_object_if_present(tmp.path(), "../outside.txt").is_err());

    // Orphan temp sweep removes `.part` files cleanly.
    let tmp_dir = tmp.path().join("attachments").join("tmp");
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(tmp_dir.join("stale.part"), b"partial").unwrap();
    assert_eq!(sweep_orphan_temps(tmp.path()).unwrap(), 1);

    assert!(delete_object_if_present(tmp.path(), &a.relative_path).unwrap());
    assert!(!delete_object_if_present(tmp.path(), &a.relative_path).unwrap());
}

#[test]
fn budget_never_silently_truncates_vision_gates_codex_and_search_is_isolated() {
    let codex_target = VisionTarget {
        protocol: Protocol::OpenAiResponses,
        auth_mode: AuthMode::CodexOAuth,
        preset_id: Some("openai".into()),
        base_url: "https://chatgpt.com/backend-api/codex".into(),
        remote_model_id: "gpt-5.4".into(),
        capability_vision: None,
    };
    let codex_decision = evaluate_vision_support(&codex_target);
    assert_eq!(codex_decision.state, CapabilityState::Unknown);
    assert!(!codex_decision.allowed);

    let custom_target = VisionTarget {
        protocol: Protocol::OpenAiChat,
        auth_mode: AuthMode::ApiKey,
        preset_id: None,
        base_url: "https://my-gateway.example/v1".into(),
        remote_model_id: "gpt-4o".into(),
        capability_vision: None,
    };
    assert!(!evaluate_vision_support(&custom_target).allowed);

    let official_vision = VisionTarget {
        protocol: Protocol::OpenAiChat,
        auth_mode: AuthMode::ApiKey,
        preset_id: Some("openai".into()),
        base_url: "https://api.openai.com/v1".into(),
        remote_model_id: "gpt-4o".into(),
        capability_vision: None,
    };
    assert!(evaluate_vision_support(&official_vision).allowed);

    // Over-budget text selection MUST fail loudly (zero silent truncation).
    let item = SendPreviewItem {
        asset_id: "a1".into(),
        original_name: "big.txt".into(),
        kind: AssetKind::Text,
        sha256: "f".repeat(64),
        is_image: false,
        locator: AttachmentLocator {
            kind: "text".into(),
            page_start: None,
            page_end: None,
            sheet_index: None,
            sheet_name: None,
            row_start: None,
            row_end: None,
            col_start: None,
            col_end: None,
            line_start: Some(1),
            line_end: Some(50),
            para_start: None,
            para_end: None,
            width: None,
            height: None,
        },
        text_content: Some("甲".repeat(500)),
        char_count: 500,
        estimated_tokens: 334,
        image_bytes: 0,
        warnings: Vec::new(),
    };
    let over = build_send_preview(&official_vision, vec![item.clone()], Some(100));
    assert!(over.over_budget);
    assert!(enforce_send_preview(&over).is_err());

    // Search query leak guard catches verbatim attachment text in query.
    let secret_excerpt = "公司内部机密财务数据二零二六年第三季度毛利率为百分之四十八点二";
    assert!(check_search_query_isolated("行业公开增长趋势", &[secret_excerpt]).is_ok());
    assert!(check_search_query_isolated(
        "查询 公司内部机密财务数据二零二六年第三季度毛利率为百分之四十八点二",
        &[secret_excerpt]
    )
    .is_err());

    // Immutable citation preserves assetId, sha256, locator, and UTF-8 safe snippet.
    let cit = build_citation(
        "asset-1",
        &"a".repeat(64),
        "营收.csv",
        AssetKind::Csv,
        item.locator,
        &"中".repeat(900),
        "F1",
        vec![],
    );
    assert_eq!(cit.source_kind, "tableRow");
    assert_eq!(cit.snippet_basis, "tableRow");
    assert_eq!(cit.snippet.chars().count(), limits::MAX_CITATION_SNIPPET_CHARS + 1);
}

struct TestTempDir(std::path::PathBuf);

impl TestTempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("mc-att-test-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
