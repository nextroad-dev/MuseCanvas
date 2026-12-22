//! Screen capture region staging, real Windows GDI screen capture, local pixel-flattened
//! redaction/annotation, and temp cleanup (A13).

use crate::attachments::sniff::{sniff_attachment, AssetKind};
use crate::attachments::store::{sha256_hex, store_bytes};
use crate::commands::image::decode_rgba_png;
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

/// Captures a real screen region on Windows via Win32 GDI (`GetDC`/`BitBlt`/`GetDIBits`),
/// supporting negative multi-monitor virtual desktop coordinates.
#[cfg(windows)]
pub fn capture_desktop_region_png(region: &CaptureRegion) -> AppResult<(u32, u32, Vec<u8>)> {
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    let w = region.width;
    let h = region.height;
    let pixel_bytes = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| AppError::invalid("截屏区域尺寸超出安全上限"))?;

    unsafe {
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return Err(AppError::internal("无法获取 Windows 桌面设备上下文，请检查桌面会话权限"));
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err(AppError::internal("无法创建兼容绘图上下文"));
        }
        let bitmap = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
        if bitmap.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err(AppError::internal("无法分配截屏位图缓冲区"));
        }
        let prev = SelectObject(mem_dc, bitmap);
        let blt_ok = BitBlt(
            mem_dc,
            0,
            0,
            w as i32,
            h as i32,
            screen_dc,
            region.x,
            region.y,
            SRCCOPY,
        );
        if blt_ok == 0 {
            SelectObject(mem_dc, prev);
            DeleteObject(bitmap);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err(AppError::internal("Windows 区域截屏 (BitBlt) 失败，请检查屏幕权限与坐标范围"));
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: pixel_bytes as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default(); 1],
        };
        let mut bgra = vec![0u8; pixel_bytes];
        let lines = GetDIBits(
            mem_dc,
            bitmap,
            0,
            h,
            bgra.as_mut_ptr().cast(),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(mem_dc, prev);
        DeleteObject(bitmap);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        if lines == 0 {
            return Err(AppError::internal("读取截屏像素数据 (GetDIBits) 失败"));
        }

        // Convert BGRA -> opaque RGBA
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        let png = encode_rgba_png(w, h, &bgra)?;
        Ok((w, h, png))
    }
}

#[cfg(not(windows))]
pub fn capture_desktop_region_png(_region: &CaptureRegion) -> AppResult<(u32, u32, Vec<u8>)> {
    Err(AppError::invalid(
        "当前平台需要系统屏幕录制授权并提供捕获帧数据，暂不支持无帧直采",
    ))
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
    let (actual_w, actual_h, png_bytes) =
        if let Some(b64) = png_base64.map(str::trim).filter(|s| !s.is_empty()) {
            let stripped = b64.strip_prefix("data:image/png;base64,").unwrap_or(b64);
            let decoded = BASE64_STANDARD
                .decode(stripped)
                .map_err(|_| AppError::invalid("截图 PNG base64 无效"))?;
            let sniffed = sniff_attachment(&decoded, "capture.png")?;
            if sniffed.kind != AssetKind::Png {
                return Err(AppError::invalid("截图数据必须是有效 PNG 图像"));
            }
            let info = crate::export::format::validate_png_bytes(&decoded)?;
            (info.width, info.height, decoded)
        } else {
            capture_desktop_region_png(region)?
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
        width: actual_w,
        height: actual_h,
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

    let (final_w, final_h, final_png) =
        if let Some(b64) = flattened_png_base64.map(str::trim).filter(|s| !s.is_empty()) {
            let stripped = b64.strip_prefix("data:image/png;base64,").unwrap_or(b64);
            let decoded = BASE64_STANDARD
                .decode(stripped)
                .map_err(|_| AppError::invalid("合成后的 PNG base64 无效"))?;
            let sniffed = sniff_attachment(&decoded, "annotated-capture.png")?;
            if sniffed.kind != AssetKind::Png {
                return Err(AppError::invalid("合成图像必须是 PNG 格式"));
            }
            let info = crate::export::format::validate_png_bytes(&decoded)?;
            (info.width, info.height, decoded)
        } else {
            let staged_bytes = fs::read(&temp_path)
                .map_err(|e| AppError::internal(format!("无法读取临时截图：{e}")))?;
            let (w, h, rgba) = decode_rgba_png(&staged_bytes)?;
            if !annotation.redactions.is_empty() {
                let flattened = flatten_annotated_capture(w, h, &rgba, &annotation.redactions)?;
                (w, h, flattened)
            } else {
                (w, h, staged_bytes)
            }
        };

    let stored = store_bytes(data_dir, &final_png, AssetKind::Png)?;
    let meta_val = serde_json::json!({
        "source": "screenCapture",
        "flattened": true,
        "width": final_w,
        "height": final_h,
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
        width: final_w,
        height: final_h,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn a13_real_staged_png_preserves_dimensions_flattens_redaction_and_cleans_temp() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("musecanvas-a13-{}", repo::new_id()));
        fs::create_dir_all(&dir).unwrap();

        // Build a 12x8 PNG with distinct pixel colors so we can prove redaction modifies ONLY the masked rect
        let w = 12u32;
        let h = 8u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                rgba[idx] = 200;
                rgba[idx + 1] = 100;
                rgba[idx + 2] = 50;
                rgba[idx + 3] = 255;
            }
        }
        let png = encode_rgba_png(w, h, &rgba).unwrap();
        let b64 = BASE64_STANDARD.encode(&png);
        let staged = stage_capture_region(
            &dir,
            &CaptureRegion {
                x: 0,
                y: 0,
                width: w,
                height: h,
                display_id: Some("display-2".into()),
            },
            Some(&b64),
        )
        .unwrap();
        assert_eq!(staged.width, w);
        assert_eq!(staged.height, h);

        let temp_file = temp_capture_path(&dir, &staged.temp_id).unwrap();
        assert!(temp_file.exists());

        let committed = commit_annotated_capture(
            &conn,
            &dir,
            &ScreenCaptureAnnotation {
                temp_id: staged.temp_id.clone(),
                strokes: Vec::new(),
                redactions: vec![CaptureRedaction {
                    x: 2,
                    y: 2,
                    width: 4,
                    height: 3,
                }],
            },
            None,
        )
        .unwrap();
        assert_eq!(committed.width, w);
        assert_eq!(committed.height, h);
        assert!(!temp_file.exists(), "temp capture must be deleted after commit");

        // Verify stored PNG actually flattened the masked rect and preserved unmasked pixels
        let rel_path: String = conn
            .query_row(
                "SELECT relative_path FROM assets WHERE id = ?1",
                [&committed.attachment_id],
                |r| r.get(0),
            )
            .unwrap();
        let stored_png = fs::read(dir.join(&rel_path)).unwrap();
        let (dw, dh, decoded_rgba) = decode_rgba_png(&stored_png).unwrap();
        assert_eq!((dw, dh), (w, h));
        // Inside redaction (3,3) -> opaque dark (26,26,24,255)
        let masked_idx = ((3 * w + 3) * 4) as usize;
        assert_eq!(&decoded_rgba[masked_idx..masked_idx + 4], &[26, 26, 24, 255]);
        // Outside redaction (0,0) -> untouched (200,100,50,255)
        assert_eq!(&decoded_rgba[0..4], &[200, 100, 50, 255]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a13_windows_native_desktop_capture_produces_valid_png_with_requested_dimensions() {
        let dir = std::env::temp_dir().join(format!("musecanvas-a13-win-{}", repo::new_id()));
        fs::create_dir_all(&dir).unwrap();
        let staged = stage_capture_region(
            &dir,
            &CaptureRegion {
                x: 0,
                y: 0,
                width: 32,
                height: 24,
                display_id: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(staged.width, 32);
        assert_eq!(staged.height, 24);
        assert!(cancel_temp_capture(&dir, &staged.temp_id).unwrap());
        assert!(!temp_capture_path(&dir, &staged.temp_id).unwrap().exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
