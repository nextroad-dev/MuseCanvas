//! Structural validation and dimension inspection for PNG, JPEG, and WebP images.
//!
//! Avoids full pixel decompression inside the parser so hostile image dimensions
//! (decompression bombs) are rejected directly from verified headers.

use crate::attachments::limits::{MAX_IMAGE_DIMENSION, MAX_IMAGE_PIXELS};
use crate::attachments::sniff::AssetKind;
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageMeta {
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub size_bytes: u64,
    pub has_alpha: Option<bool>,
}

fn check_dimensions(width: u32, height: u32, label: &str) -> AppResult<()> {
    if width == 0 || height == 0 {
        return Err(AppError::invalid(format!("{label} 图片尺寸无效（0）")));
    }
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(AppError::invalid(format!(
            "{label} 图片宽高超过安全上限（最大 {MAX_IMAGE_DIMENSION}px，当前 {width}×{height}）"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_IMAGE_PIXELS {
        return Err(AppError::invalid(format!(
            "{label} 图片像素总量超过安全上限（最大 {MAX_IMAGE_PIXELS} 像素，当前 {pixels}）"
        )));
    }
    Ok(())
}

/// Validates image headers strictly matching the sniffed kind.
pub fn parse_image_meta(bytes: &[u8], kind: AssetKind) -> AppResult<ImageMeta> {
    match kind {
        AssetKind::Png => parse_png(bytes),
        AssetKind::Jpeg => parse_jpeg(bytes),
        AssetKind::Webp => parse_webp(bytes),
        _ => Err(AppError::invalid("非图片附件无法按图片元数据解析")),
    }
}

fn parse_png(bytes: &[u8]) -> AppResult<ImageMeta> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || !bytes.starts_with(SIG) {
        return Err(AppError::invalid("PNG 文件头不完整或已损坏"));
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return Err(AppError::invalid("PNG 缺少合法的 IHDR 块"));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    let bit_depth = bytes[24];
    let color_type = bytes[25];
    let valid_depth = matches!(
        (color_type, bit_depth),
        (0, 1 | 2 | 4 | 8 | 16)
            | (2, 8 | 16)
            | (3, 1 | 2 | 4 | 8)
            | (4, 8 | 16)
            | (6, 8 | 16)
    );
    if !valid_depth {
        return Err(AppError::invalid("PNG 位深或色彩模式非法"));
    }
    let stored_crc = u32::from_be_bytes([bytes[29], bytes[30], bytes[31], bytes[32]]);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&bytes[12..29]);
    if hasher.finalize() != stored_crc {
        return Err(AppError::invalid("PNG IHDR 校验和失败"));
    }
    check_dimensions(width, height, "PNG")?;
    let has_alpha = matches!(color_type, 4 | 6);
    Ok(ImageMeta {
        width,
        height,
        mime: "image/png".to_owned(),
        size_bytes: bytes.len() as u64,
        has_alpha: Some(has_alpha),
    })
}

fn parse_jpeg(bytes: &[u8]) -> AppResult<ImageMeta> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err(AppError::invalid("JPEG 文件头不完整或已损坏"));
    }
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        // Skip fill bytes (0xFF).
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        // Standalone markers without length field.
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) || marker == 0xD8 {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            // EOI or SOS before SOF -> cannot trust dimensions.
            break;
        }
        if pos + 2 > bytes.len() {
            return Err(AppError::invalid("JPEG 段长度被截断"));
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return Err(AppError::invalid("JPEG 段长度非法"));
        }
        let is_sof = matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        );
        if is_sof {
            if seg_len < 7 {
                return Err(AppError::invalid("JPEG SOF 段过短"));
            }
            let height = u32::from(u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]));
            check_dimensions(width, height, "JPEG")?;
            return Ok(ImageMeta {
                width,
                height,
                mime: "image/jpeg".to_owned(),
                size_bytes: bytes.len() as u64,
                has_alpha: Some(false),
            });
        }
        pos += seg_len;
    }
    Err(AppError::invalid("JPEG 未找到合法的尺寸帧（SOF）"))
}

fn parse_webp(bytes: &[u8]) -> AppResult<ImageMeta> {
    if bytes.len() < 20 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err(AppError::invalid("WebP 文件头不完整或已损坏"));
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if riff_size < 12 || riff_size.saturating_add(8) > bytes.len() + 1 {
        return Err(AppError::invalid("WebP RIFF 长度非法或文件被截断"));
    }
    let chunk_id = &bytes[12..16];
    let chunk_size = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;
    let payload_start = 20usize;
    if payload_start.saturating_add(chunk_size) > bytes.len() {
        return Err(AppError::invalid("WebP 数据块长度越界"));
    }
    let p = &bytes[payload_start..payload_start + chunk_size];

    let (width, height, has_alpha) = if chunk_id == b"VP8X" {
        if p.len() < 10 {
            return Err(AppError::invalid("WebP VP8X 头过短"));
        }
        let alpha = (p[0] & 0x10) != 0;
        let w = 1u32 + (u32::from(p[4]) | (u32::from(p[5]) << 8) | (u32::from(p[6]) << 16));
        let h = 1u32 + (u32::from(p[7]) | (u32::from(p[8]) << 8) | (u32::from(p[9]) << 16));
        (w, h, Some(alpha))
    } else if chunk_id == b"VP8L" {
        if p.len() < 5 || p[0] != 0x2F {
            return Err(AppError::invalid("WebP VP8L 头非法"));
        }
        let b1 = u32::from(p[1]);
        let b2 = u32::from(p[2]);
        let b3 = u32::from(p[3]);
        let b4 = u32::from(p[4]);
        let w = 1 + (b1 | ((b2 & 0x3F) << 8));
        let h = 1 + (((b2 >> 6) | (b3 << 2) | ((b4 & 0x0F) << 10)));
        let alpha = (b4 & 0x10) != 0;
        (w, h, Some(alpha))
    } else if chunk_id == b"VP8 " {
        if p.len() < 10 || p[3] != 0x9D || p[4] != 0x01 || p[5] != 0x2A {
            return Err(AppError::invalid("WebP VP8 帧签名非法"));
        }
        let w = u32::from(u16::from_le_bytes([p[6], p[7]]) & 0x3FFF);
        let h = u32::from(u16::from_le_bytes([p[8], p[9]]) & 0x3FFF);
        (w, h, Some(false))
    } else {
        return Err(AppError::invalid("WebP 缺少受支持的 VP8/VP8L/VP8X 图像块"));
    };

    check_dimensions(width, height, "WebP")?;
    Ok(ImageMeta {
        width,
        height,
        mime: "image/webp".to_owned(),
        size_bytes: bytes.len() as u64,
        has_alpha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.push(8);
        ihdr.push(6);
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

    fn build_webp_raw(chunk: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((4 + 8 + payload.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WEBP");
        out.extend_from_slice(chunk);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn build_webp_vp8x(width: u32, height: u32, alpha: bool) -> Vec<u8> {
        let wm = width - 1;
        let hm = height - 1;
        let mut p = vec![0u8; 10];
        p[0] = if alpha { 0x10 } else { 0x00 };
        p[4] = (wm & 0xFF) as u8;
        p[5] = ((wm >> 8) & 0xFF) as u8;
        p[6] = ((wm >> 16) & 0xFF) as u8;
        p[7] = (hm & 0xFF) as u8;
        p[8] = ((hm >> 8) & 0xFF) as u8;
        p[9] = ((hm >> 16) & 0xFF) as u8;
        build_webp_raw(b"VP8X", &p)
    }

    fn build_webp_vp8(width: u16, height: u16) -> Vec<u8> {
        let mut p = vec![0u8; 10];
        p[0] = 0x30;
        p[3] = 0x9D;
        p[4] = 0x01;
        p[5] = 0x2A;
        p[6..8].copy_from_slice(&width.to_le_bytes());
        p[8..10].copy_from_slice(&height.to_le_bytes());
        build_webp_raw(b"VP8 ", &p)
    }

    fn build_webp_vp8l(width: u32, height: u32) -> Vec<u8> {
        let wm = width - 1;
        let hm = height - 1;
        let payload = [
            0x2F,
            (wm & 0xFF) as u8,
            (((wm >> 8) & 0x3F) | ((hm & 0x03) << 6)) as u8,
            ((hm >> 2) & 0xFF) as u8,
            ((hm >> 10) & 0x0F) as u8,
            0,
            0,
            0,
        ];
        build_webp_raw(b"VP8L", &payload)
    }

    #[test]
    fn png_rejects_zero_dims_bad_ihdr_and_invalid_depth() {
        assert!(parse_image_meta(&[], AssetKind::Text).is_err());
        assert!(parse_image_meta(&build_png(4, 4), AssetKind::Png).is_ok());

        let zero = build_png(0, 10);
        assert!(parse_image_meta(&zero, AssetKind::Png)
            .unwrap_err()
            .message
            .contains("尺寸无效"));

        let mut bad_len = build_png(4, 4);
        bad_len[8..12].copy_from_slice(&12u32.to_be_bytes());
        assert!(parse_image_meta(&bad_len, AssetKind::Png).is_err());

        let mut bad_type = build_png(4, 4);
        bad_type[12..16].copy_from_slice(b"IHXX");
        assert!(parse_image_meta(&bad_type, AssetKind::Png).is_err());

        let mut bad_depth = build_png(4, 4);
        bad_depth[25] = 99;
        assert!(parse_image_meta(&bad_depth, AssetKind::Png)
            .unwrap_err()
            .message
            .contains("位深或色彩模式"));
    }

    #[test]
    fn jpeg_rejects_truncated_markers_bad_lengths_and_missing_sof() {
        assert!(parse_image_meta(&[0xFF, 0xD8, 0xFF], AssetKind::Jpeg).is_err());
        // Standalone marker (0x00) followed by EOI before SOF.
        assert!(parse_image_meta(
            &[0xFF, 0xD8, 0xFF, 0x00, 0xFF, 0xD9, 0xFF, 0xD8],
            AssetKind::Jpeg
        )
        .is_err());
        // Only fill bytes after SOS -> break.
        assert!(parse_image_meta(&[0xFF, 0xD8, 0xFF, 0xFF], AssetKind::Jpeg).is_err());
        // Truncated segment length field.
        assert!(parse_image_meta(&[0xFF, 0xD8, 0xFF, 0xE1], AssetKind::Jpeg)
            .unwrap_err()
            .message
            .contains("段长度被截断"));
        // Segment length < 2.
        assert!(parse_image_meta(
            &[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01],
            AssetKind::Jpeg
        )
        .is_err());
        // SOF segment shorter than 7 bytes.
        assert!(parse_image_meta(
            &[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x02],
            AssetKind::Jpeg
        )
        .unwrap_err()
        .message
        .contains("SOF 段过短"));
        // Valid segment with no SOF reaches end and errors.
        assert!(parse_image_meta(
            &[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x02],
            AssetKind::Jpeg
        )
        .unwrap_err()
        .message
        .contains("未找到合法的尺寸帧"));
    }

    #[test]
    fn webp_handles_vp8x_vp8_vp8l_bounds_and_chunk_errors() {
        assert!(parse_image_meta(&[b'R', b'I', b'F', b'F'], AssetKind::Webp).is_err());

        let vp8l = build_webp_vp8l(8, 6);
        let meta = parse_image_meta(&vp8l, AssetKind::Webp).unwrap();
        assert_eq!((meta.width, meta.height, meta.has_alpha), (8, 6, Some(false)));

        let mut short_riff = vp8l.clone();
        short_riff[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert!(parse_image_meta(&short_riff, AssetKind::Webp)
            .unwrap_err()
            .message
            .contains("RIFF 长度非法"));

        let mut huge_riff = vp8l.clone();
        huge_riff[4..8].copy_from_slice(&9999u32.to_le_bytes());
        assert!(parse_image_meta(&huge_riff, AssetKind::Webp).is_err());

        let mut bad_chunk_size = vp8l.clone();
        bad_chunk_size[16..20].copy_from_slice(&999u32.to_le_bytes());
        assert!(parse_image_meta(&bad_chunk_size, AssetKind::Webp)
            .unwrap_err()
            .message
            .contains("数据块长度越界"));

        let vp8x_a = build_webp_vp8x(100, 50, true);
        let meta = parse_image_meta(&vp8x_a, AssetKind::Webp).unwrap();
        assert_eq!((meta.width, meta.height, meta.has_alpha), (100, 50, Some(true)));
        let vp8x_b = build_webp_vp8x(7, 9, false);
        let meta = parse_image_meta(&vp8x_b, AssetKind::Webp).unwrap();
        assert_eq!((meta.width, meta.height, meta.has_alpha), (7, 9, Some(false)));
        assert!(parse_image_meta(&build_webp_raw(b"VP8X", &[0; 4]), AssetKind::Webp)
            .unwrap_err()
            .message
            .contains("VP8X 头过短"));

        assert!(parse_image_meta(&build_webp_raw(b"VP8L", &[0x2F, 1]), AssetKind::Webp).is_err());
        assert!(parse_image_meta(&build_webp_raw(b"VP8L", &[0, 1, 2, 3, 4]), AssetKind::Webp)
            .unwrap_err()
            .message
            .contains("VP8L 头非法"));

        let vp8 = build_webp_vp8(320, 240);
        let meta = parse_image_meta(&vp8, AssetKind::Webp).unwrap();
        assert_eq!((meta.width, meta.height, meta.has_alpha), (320, 240, Some(false)));
        assert!(parse_image_meta(&build_webp_raw(b"VP8 ", &[0; 10]), AssetKind::Webp)
            .unwrap_err()
            .message
            .contains("VP8 帧签名非法"));
        assert!(parse_image_meta(&build_webp_raw(b"VP8 ", &[0; 5]), AssetKind::Webp).is_err());

        assert!(parse_image_meta(&build_webp_raw(b"ZZZZ", &[0; 10]), AssetKind::Webp)
            .unwrap_err()
            .message
            .contains("缺少受支持的"));
    }
}
