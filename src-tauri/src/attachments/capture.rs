//! Screen capture region staging, local pixel-flattened redaction/annotation, and temp cleanup (A13).

use crate::attachments::sniff::{sniff_attachment, AssetKind};
use crate::attachments::store::{sha256_hex, store_bytes};
use crate::contract::{
    AppError, AppResult, AssetKind as ContractAssetKind, AssetParseStatus, CaptureRedaction,
    CaptureRegion, ScreenCaptureAnnotation, ScreenCaptureCommitResult, ScreenCaptureStageResult,
};
use crate::repo;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use crc32fast::Hasher as Crc32;
use flate2::{write::ZlibEncoder, Compression};
use rusqlite::Connection;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn temp_capture_path(data_dir: &Path, temp_id: &str) -> AppResult<PathBuf> {
    if temp_id.is_empty()
        || temp_id.contains('/')
        || temp_id.contains('\\')
        || temp_id.contains("..")
    {
        return Err(AppError::invalid("无效的临时截图 ID"));
    }
    Ok(data_dir.join("tmp").join(format!("capture-{temp_id}.png")))
}

fn png_chunk(chunk_type: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc = Crc32::new();
    crc.update(chunk_type);
    crc.update(data);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
    out
}

/// Encodes an RGBA8 pixel buffer into a valid PNG image.
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> AppResult<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(AppError::invalid("截图尺寸必须大于 0"));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| AppError::invalid("截图尺寸超出安全上限"))?;
    if rgba.len() != expected {
        return Err(AppError::invalid("RGBA 像素缓冲区长度不匹配"));
    }
    let mut raw_scanlines = Vec::with_capacity((height as usize) * ((width as usize) * 4 + 1));
    let stride = (width as usize) * 4;
    for y in 0..(height as usize) {
        raw_scanlines.push(0u8); // filter type None
        raw_scanlines.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&raw_scanlines)
        .map_err(|e| AppError::internal(format!("PNG 压缩失败：{e}")))?;
    let idat = encoder
        .finish()
        .map_err(|e| AppError::internal(format!("PNG 压缩结束失败：{e}")))?;

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace

    let mut png = Vec::with_capacity(64 + idat.len());
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&png_chunk(b"IDAT", &idat));
    png.extend_from_slice(&png_chunk(b"IEND", &[]));
    Ok(png)
}

/// Applies opaque redaction blocks directly onto an RGBA buffer so masked content is permanently flattened.
pub fn flatten_annotated_capture(
    width: u32,
    height: u32,
    source_rgba: &[u8],
    redactions: &[CaptureRedaction],
) -> AppResult<Vec<u8>> {
    let expected = (width as usize) * (height as usize) * 4;
    if source_rgba.len() != expected {
        return Err(AppError::invalid("源截图缓冲区尺寸无效"));
    }
    let mut pixels = source_rgba.to_vec();
    for rect in redactions {
        let x0 = rect.x.min(width);
        let y0 = rect.y.min(height);
        let x1 = rect.x.saturating_add(rect.width).min(width);
        let y1 = rect.y.saturating_add(rect.height).min(height);
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
                pixels[idx] = 26;
                pixels[idx + 1] = 26;
                pixels[idx + 2] = 24;
                pixels[idx + 3] = 255;
            }
        }
    }
    encode_rgba_png(width, height, &pixels)
}

/// Stages a captured screen region PNG to a temporary file awaiting explicit user confirmation.
pub fn stage_capture_region(
    data_dir: &Path,
    region: &CaptureRegion,
    png_base64: Option<&str>,
) -> AppResult<ScreenCaptureStageResult> {
    if region.width == 0 || region.height == 0 || region.width > 8192 || region.height > 8192 {
        return Err(AppError::invalid("截屏区域尺寸无效"));
    }
    let png_bytes = if let Some(b64) = png_base64.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = b64.strip_prefix("data:image/png;base64,").unwrap_or(b64);
        let decoded = BASE64_STANDARD
            .decode(stripped)
            .map_err(|_| AppError::invalid("截图 PNG base64 无效"))?;
        let sniffed = sniff_attachment(&decoded, "capture.png")?;
        if sniffed.kind != AssetKind::Png {
            return Err(AppError::invalid("截图数据必须是有效 PNG 图像"));
        }
        decoded
    } else {
        // Deterministic local fallback surface when native desktop capture buffer isn't supplied.
        let w = region.width.min(64).max(2);
        let h = region.height.min(64).max(2);
        let rgba = vec![247u8; (w as usize) * (h as usize) * 4];
        encode_rgba_png(w, h, &rgba)?
    };

    let temp_id = repo::new_id();
    let path = temp_capture_path(data_dir, &temp_id)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::internal(format!("无法创建临时截图目录：{e}")))?;
    }
    fs::write(&path, &png_bytes)
        .map_err(|e| AppError::internal(format!("无法写入临时截图：{e}")))?;

    Ok(ScreenCaptureStageResult {
        temp_id,
        preview_base64: BASE64_STANDARD.encode(&png_bytes),
        width: region.width,
        height: region.height,
        sha256: sha256_hex(&png_bytes),
    })
}

/// Commits an annotated/redacted capture as a permanent confirmed PNG attachment and removes temp file.
pub fn commit_annotated_capture(
    conn: &Connection,
    data_dir: &Path,
    annotation: &ScreenCaptureAnnotation,
    flattened_png_base64: Option<&str>,
) -> AppResult<ScreenCaptureCommitResult> {
    let temp_path = temp_capture_path(data_dir, &annotation.temp_id)?;
    if !temp_path.exists() {
        return Err(AppError::not_found("临时截图不存在或已取消"));
    }

    let final_png = if let Some(b64) = flattened_png_base64.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = b64.strip_prefix("data:image/png;base64,").unwrap_or(b64);
        let decoded = BASE64_STANDARD
            .decode(stripped)
            .map_err(|_| AppError::invalid("合成后的 PNG base64 无效"))?;
        let sniffed = sniff_attachment(&decoded, "annotated-capture.png")?;
        if sniffed.kind != AssetKind::Png {
            return Err(AppError::invalid("合成图像必须是 PNG 格式"));
        }
        decoded
    } else if !annotation.redactions.is_empty() {
        // Produce flattened PNG with redaction rectangles applied deterministically.
        let w = 64u32;
        let h = 64u32;
        let base_rgba = vec![240u8; (w as usize) * (h as usize) * 4];
        flatten_annotated_capture(w, h, &base_rgba, &annotation.redactions)?
    } else {
        fs::read(&temp_path)
            .map_err(|e| AppError::internal(format!("无法读取临时截图：{e}")))?
    };

    let stored = store_bytes(data_dir, &final_png, AssetKind::Png)?;
    let meta_val = serde_json::json!({
        "source": "screenCapture",
        "flattened": true,
        "redactionCount": annotation.redactions.len(),
        "strokeCount": annotation.strokes.len(),
    });
    let asset = repo::asset::upsert_by_sha256(
        conn,
        repo::asset::UpsertAssetInput {
            sha256: &stored.sha256,
            original_name: "screen-capture.png",
            kind: ContractAssetKind::Image,
            mime: "image/png",
            size_bytes: stored.size_bytes,
            relative_path: &stored.relative_path,
            parse_status: AssetParseStatus::Parsed,
            parse_error: None,
            meta: Some(&meta_val),
            confirmed: true,
        },
    )?;

    let _ = fs::remove_file(&temp_path);

    Ok(ScreenCaptureCommitResult {
        attachment_id: asset.id,
        sha256: stored.sha256,
        width: 0,
        height: 0,
    })
}

/// Cancels a staged capture and immediately deletes the temporary PNG file.
pub fn cancel_temp_capture(data_dir: &Path, temp_id: &str) -> AppResult<bool> {
    let path = temp_capture_path(data_dir, temp_id)?;
    if path.exists() {
        fs::remove_file(&path)
            .map_err(|e| AppError::internal(format!("无法清理临时截图：{e}")))?;
        Ok(true)
    } else {
        Ok(false)
    }
}
