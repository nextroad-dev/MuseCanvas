//! Offscreen HTML-to-PDF renderer for Composition Artifact exports.
//!
//! Security invariants:
//! - Input HTML is sanitized through `safe_static::sanitize_print_html` (stripping all scripts,
//!   event handlers, iframes, external links, and CSS imports) before registration.
//! - Registered under `artifact_preview::register_static_print` with a zero-script, zero-network
//!   CSP (`script-src 'none'; connect-src 'none'; frame-src 'none'`).
//! - Loaded inside a hidden ephemeral `WebviewWindow` whose label is NOT listed in
//!   `capabilities/default.json` (zero Tauri IPC privileges).
//! - Always destroys the hidden window, drops the in-memory preview entry, and removes any
//!   temporary file on both success and failure.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, WebviewUrl, WebviewWindowBuilder};
use uuid::Uuid;

use crate::artifact_preview;
use crate::contract::{AppError, AppResult};
use crate::export::format::validate_pdf_bytes;
use crate::export::safe_static::sanitize_print_html;

const MAX_PRINT_HTML_BYTES: usize = 24 * 1024 * 1024;
const PAGE_LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const PRINT_TIMEOUT: Duration = Duration::from_secs(30);

struct PreviewGuard {
    id: String,
}

impl Drop for PreviewGuard {
    fn drop(&mut self) {
        artifact_preview::release(&self.id);
    }
}

struct WindowGuard {
    window: Option<tauri::WebviewWindow>,
}

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if let Some(win) = self.window.take() {
            let _ = win.destroy();
        }
    }
}
#[cfg(target_os = "windows")]
struct TempFileGuard(std::path::PathBuf);

#[cfg(target_os = "windows")]
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(target_os = "windows")]
fn windows_pdf_temp_path() -> AppResult<(std::path::PathBuf, String)> {
    let tmp_path = std::env::temp_dir().join(format!("musecanvas-pdf-{}.pdf", Uuid::now_v7()));
    let tmp_str = tmp_path
        .to_str()
        .ok_or_else(|| AppError::internal("临时 PDF 路径包含无效字符"))?
        .to_owned();
    Ok((tmp_path, tmp_str))
}

#[cfg(target_os = "windows")]
fn print_to_pdf_outcome(result: Result<(), String>, ok: bool) -> AppResult<()> {
    match result {
        Ok(()) if ok => Ok(()),
        Ok(()) => Err(AppError::internal("WebView2 PDF 打印未成功完成")),
        Err(err) => Err(AppError::internal(format!("WebView2 PDF 打印失败：{err}"))),
    }
}

/// Validates, sanitizes, registers the static print document, and builds its preview URL.
fn prepare_print_document(raw_html: &str) -> AppResult<(tauri::Url, PreviewGuard)> {
    let trimmed = raw_html.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("PDF 打印内容为空"));
    }
    if trimmed.len() > MAX_PRINT_HTML_BYTES {
        return Err(AppError::invalid("PDF 打印内容超出 24 MiB 限制"));
    }

    let cleaned = sanitize_print_html(trimmed);
    let preview_id = artifact_preview::register_static_print(cleaned.content)?;
    let preview_guard = PreviewGuard {
        id: preview_id.clone(),
    };

    let url_str = artifact_preview::preview_url(&preview_id);
    let url = tauri::Url::parse(&url_str)
        .map_err(|_| AppError::internal("PDF 打印预览地址构造失败"))?;
    Ok((url, preview_guard))
}

fn validate_rendered_pdf(bytes: Vec<u8>) -> AppResult<Vec<u8>> {
    validate_pdf_bytes(&bytes)?;
    Ok(bytes)
}

/// Renders a self-contained static HTML document to verified PDF bytes using a hidden
/// platform-native WebView (Windows WebView2 `PrintToPdf` / macOS `WKWebView.createPDF`).
pub async fn render_html_to_pdf_bytes(app: &AppHandle, raw_html: &str) -> AppResult<Vec<u8>> {
    let (url, _preview_guard) = prepare_print_document(raw_html)?;

    let (loaded_tx, loaded_rx) = tokio::sync::oneshot::channel::<()>();
    let loaded_tx = Arc::new(Mutex::new(Some(loaded_tx)));
    let label = format!("pdf-export-{}", Uuid::now_v7());

    let window = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .title("MuseCanvas PDF Export")
        .inner_size(794.0, 1123.0)
        .visible(false)
        .decorations(false)
        .skip_taskbar(true)
        .focused(false)
        .on_page_load(move |_win, payload| {
            if matches!(payload.event(), PageLoadEvent::Finished) {
                if let Ok(mut slot) = loaded_tx.lock() {
                    if let Some(tx) = slot.take() {
                        let _ = tx.send(());
                    }
                }
            }
        })
        .build()
        .map_err(|e| AppError::internal(format!("无法创建离屏 PDF 打印窗口：{e}")))?;

    let window_guard = WindowGuard {
        window: Some(window.clone()),
    };

    tokio::time::timeout(PAGE_LOAD_TIMEOUT, loaded_rx)
        .await
        .map_err(|_| AppError::internal("PDF 打印内容加载超时"))?
        .map_err(|_| AppError::internal("PDF 打印窗口加载意外中断"))?;

    // Allow one layout/paint frame so images and fonts settle cleanly before printing.
    tokio::time::sleep(Duration::from_millis(80)).await;

    let bytes = print_webview_to_pdf(&window).await?;
    drop(window_guard);

    validate_rendered_pdf(bytes)
}

#[cfg(target_os = "windows")]
async fn print_webview_to_pdf(window: &tauri::WebviewWindow) -> AppResult<Vec<u8>> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Environment6, ICoreWebView2_2, ICoreWebView2_7,
    };
    use webview2_com::PrintToPdfCompletedHandler;
    use windows_core::{Interface, HSTRING};

    let (tmp_path, tmp_str) = windows_pdf_temp_path()?;
    let _tmp_guard = TempFileGuard(tmp_path.clone());

    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<AppResult<()>>();
    let done_tx = Arc::new(Mutex::new(Some(done_tx)));
    let tx_err = Arc::clone(&done_tx);

    window
        .with_webview(move |webview| {
            let result: AppResult<()> = (|| unsafe {
                let core = webview
                    .controller()
                    .CoreWebView2()
                    .map_err(|e| AppError::internal(format!("获取 WebView2 实例失败：{e}")))?;
                let webview7: ICoreWebView2_7 = core
                    .cast()
                    .map_err(|e| AppError::internal(format!("当前 WebView2 不支持 PDF 打印：{e}")))?;

                let settings = core
                    .cast::<ICoreWebView2_2>()
                    .and_then(|w2| w2.Environment())
                    .and_then(|env| env.cast::<ICoreWebView2Environment6>())
                    .and_then(|env6| env6.CreatePrintSettings())
                    .map_err(|e| AppError::internal(format!("创建 PDF 打印设置失败：{e}")))?;

                // A4 portrait (8.27 x 11.69 inches) with crisp margins and backgrounds enabled.
                let _ = settings.SetPageWidth(8.27);
                let _ = settings.SetPageHeight(11.69);
                let _ = settings.SetMarginTop(0.45);
                let _ = settings.SetMarginBottom(0.45);
                let _ = settings.SetMarginLeft(0.45);
                let _ = settings.SetMarginRight(0.45);
                let _ = settings.SetShouldPrintBackgrounds(true);
                let _ = settings.SetShouldPrintHeaderAndFooter(false);

                let tx_cb = Arc::clone(&done_tx);
                let handler = PrintToPdfCompletedHandler::create(Box::new(move |res, ok| {
                    let outcome = print_to_pdf_outcome(res.map_err(|err| err.to_string()), ok);
                    if let Ok(mut slot) = tx_cb.lock() {
                        if let Some(tx) = slot.take() {
                            let _ = tx.send(outcome);
                        }
                    }
                    Ok(())
                }));

                let target_hstring = HSTRING::from(&tmp_str);
                webview7
                    .PrintToPdf(&target_hstring, &settings, &handler)
                    .map_err(|e| AppError::internal(format!("启动 PDF 打印失败：{e}")))?;
                Ok(())
            })();

            if let Err(err) = result {
                if let Ok(mut slot) = tx_err.lock() {
                    if let Some(tx) = slot.take() {
                        let _ = tx.send(Err(err));
                    }
                }
            }
        })
        .map_err(|e| AppError::internal(format!("调度 PDF 打印任务失败：{e}")))?;

    tokio::time::timeout(PRINT_TIMEOUT, done_rx)
        .await
        .map_err(|_| AppError::internal("PDF 打印超时"))?
        .map_err(|_| AppError::internal("PDF 打印回调通道关闭"))??;

    std::fs::read(&tmp_path)
        .map_err(|e| AppError::internal(format!("读取生成的 PDF 文件失败：{e}")))
}

#[cfg(target_os = "macos")]
async fn print_webview_to_pdf(window: &tauri::WebviewWindow) -> AppResult<Vec<u8>> {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_foundation::{NSData, NSError};
    use objc2_web_kit::{WKPDFConfiguration, WKWebView};

    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<AppResult<Vec<u8>>>();
    let done_tx = Arc::new(Mutex::new(Some(done_tx)));
    let tx_err = Arc::clone(&done_tx);

    window
        .with_webview(move |webview| {
            let result: AppResult<()> = (|| unsafe {
                let Some(wk) = webview.inner().cast::<WKWebView>().as_ref() else {
                    return Err(AppError::internal("无法获取 WKWebView 实例"));
                };
                let mtm = MainThreadMarker::new()
                    .ok_or_else(|| AppError::internal("WKWebView PDF 导出必须在主线程执行"))?;
                let config: Retained<WKPDFConfiguration> = WKPDFConfiguration::new(mtm);
                let tx_cb = Arc::clone(&done_tx);
                let block = RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
                    let outcome = if !error.is_null() {
                        let msg = (*error).localizedDescription().to_string();
                        Err(AppError::internal(format!("WKWebView PDF 导出失败：{msg}")))
                    } else if let Some(ns_data) = data.as_ref() {
                        Ok(ns_data.to_vec())
                    } else {
                        Err(AppError::internal("WKWebView 未返回有效 PDF 数据"))
                    };
                    if let Ok(mut slot) = tx_cb.lock() {
                        if let Some(tx) = slot.take() {
                            let _ = tx.send(outcome);
                        }
                    }
                });
                wk.createPDFWithConfiguration_completionHandler(Some(&config), &block);
                Ok(())
            })();

            if let Err(err) = result {
                if let Ok(mut slot) = tx_err.lock() {
                    if let Some(tx) = slot.take() {
                        let _ = tx.send(Err(err));
                    }
                }
            }
        })
        .map_err(|e| AppError::internal(format!("调度 macOS PDF 打印失败：{e}")))?;

    tokio::time::timeout(PRINT_TIMEOUT, done_rx)
        .await
        .map_err(|_| AppError::internal("PDF 导出超时"))?
        .map_err(|_| AppError::internal("PDF 导出回调通道关闭"))?
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
async fn print_webview_to_pdf(_window: &tauri::WebviewWindow) -> AppResult<Vec<u8>> {
    Err(AppError::invalid("当前操作系统暂不支持离屏 PDF 导出"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::http::{Method, Request, StatusCode};

    fn get(uri: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Vec::new())
            .unwrap()
    }

    #[test]
    fn prepare_print_document_validates_size_and_sanitizes_before_registering() {
        assert_eq!(
            prepare_print_document("   ").err().unwrap().message,
            "PDF 打印内容为空"
        );
        let oversized = "x".repeat(MAX_PRINT_HTML_BYTES + 1);
        assert_eq!(
            prepare_print_document(&oversized).err().unwrap().message,
            "PDF 打印内容超出 24 MiB 限制"
        );

        let dirty = "<!doctype html><html><head><script>alert(1)</script></head><body onload=\"x()\"><p>ok</p></body></html>";
        let (url, guard) = prepare_print_document(dirty).unwrap();
        assert!(url.as_str().ends_with(&guard.id));
        assert_eq!(url.path(), format!("/{}", guard.id));

        let response = artifact_preview::respond(&get(url.as_str()));
        assert_eq!(response.status(), StatusCode::OK);
        let csp = response
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(csp, artifact_preview::ARTIFACT_STATIC_PRINT_CSP);
        assert!(csp.contains("script-src 'none'"));
        let body = String::from_utf8(response.body().clone()).unwrap();
        assert!(!body.to_ascii_lowercase().contains("<script"));
        assert!(!body.contains("onload="));
        assert!(body.contains("ok"));

        let id = guard.id.clone();
        drop(guard);
        let after = artifact_preview::respond(&get(&artifact_preview::preview_url(&id)));
        assert_eq!(after.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn rendered_pdf_validation_accepts_valid_and_rejects_invalid_bytes() {
        let valid = b"%PDF-1.4\n%%EOF\n\n".to_vec();
        assert_eq!(validate_rendered_pdf(valid.clone()).unwrap(), valid);
        assert_eq!(
            validate_rendered_pdf(b"not a pdf".to_vec()).err().unwrap().message,
            "invalid PDF header signature"
        );
    }

    #[test]
    fn window_guard_without_window_drops_cleanly() {
        let guard = WindowGuard { window: None };
        drop(guard);
        let guard = PreviewGuard { id: "missing-id".into() };
        drop(guard);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_pdf_helpers_cover_temp_guard_outcomes_and_path() {
        let (path, text) = windows_pdf_temp_path().unwrap();
        assert!(path.starts_with(std::env::temp_dir()));
        assert_eq!(text, path.to_str().unwrap());
        assert!(text.ends_with(".pdf"));
        assert!(text.contains("musecanvas-pdf-"));

        std::fs::write(&path, b"temp").unwrap();
        {
            let _guard = TempFileGuard(path.clone());
        }
        assert!(!path.exists());

        assert!(print_to_pdf_outcome(Ok(()), true).is_ok());
        assert_eq!(
            print_to_pdf_outcome(Ok(()), false).unwrap_err().message,
            "WebView2 PDF 打印未成功完成"
        );
        assert_eq!(
            print_to_pdf_outcome(Err("boom".into()), true)
                .unwrap_err()
                .message,
            "WebView2 PDF 打印失败：boom"
        );
    }
}
