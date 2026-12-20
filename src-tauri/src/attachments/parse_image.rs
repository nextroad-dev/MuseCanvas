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
