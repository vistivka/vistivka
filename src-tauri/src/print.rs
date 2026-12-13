//! Saving a message as PDF. On Windows WebView2 prints a page of its own
//! (headers and body, made by the frontend) straight to a file, in a hidden
//! window. Elsewhere the frontend opens the print dialog instead, where
//! "Save as PDF" is one of the printers.

#[cfg(not(windows))]
pub async fn to_pdf(
    _app: &tauri::AppHandle,
    _page: &std::path::Path,
    _out: &std::path::Path,
) -> anyhow::Result<()> {
    anyhow::bail!("on this system a PDF is made from the print dialog")
}

#[cfg(windows)]
pub use windows_pdf::to_pdf;

#[cfg(windows)]
mod windows_pdf {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use anyhow::{anyhow, Result};
    use tauri::webview::{PageLoadEvent, PlatformWebview};
    use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Environment6, ICoreWebView2PrintSettings, ICoreWebView2_7,
    };
    use webview2_com::PrintToPdfCompletedHandler;
    use windows_core::{Interface, HSTRING};

    type Done = Arc<Mutex<Option<tokio::sync::oneshot::Sender<Result<(), String>>>>>;

    fn finish(done: &Done, r: Result<(), String>) {
        if let Some(tx) = done.lock().unwrap().take() {
            let _ = tx.send(r);
        }
    }

    pub async fn to_pdf(app: &AppHandle, page: &Path, out: &Path) -> Result<()> {
        let url = tauri::Url::from_file_path(page).map_err(|_| anyhow!("bad page path"))?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let done: Done = Arc::new(Mutex::new(Some(tx)));
        let started = Arc::new(AtomicBool::new(false));
        let label = format!("pdf-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let out: PathBuf = out.to_path_buf();
        let d = done.clone();
        let browser_args = app.state::<crate::AppState>().browser_args.clone();
        // The same engine options as the other windows: WebView2 refuses a
        // second, different set in one profile.
        let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
            .title("Vistivka")
            .visible(false)
            .focused(false)
            .skip_taskbar(true)
            .on_page_load(move |wv, payload| {
                if payload.event() != PageLoadEvent::Finished
                    || started.swap(true, Ordering::SeqCst)
                {
                    return;
                }
                let (d2, out) = (d.clone(), out.clone());
                let r = wv.with_webview(move |pw| {
                    // SAFETY: WebView2 calls made on the window's own thread,
                    // where with_webview runs this.
                    if let Err(e) = unsafe { start(&pw, &out, d2.clone()) } {
                        finish(&d2, Err(e.message()));
                    }
                });
                if let Err(e) = r {
                    finish(&d, Err(e.to_string()));
                }
            });
        let window = crate::with_browser_args(builder, &browser_args).build()?;
        let r = tokio::time::timeout(Duration::from_secs(60), rx).await;
        let _ = window.destroy();
        match r {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(e))) => Err(anyhow!("PDF: {e}")),
            Ok(Err(_)) => Err(anyhow!("PDF: the page was closed")),
            Err(_) => Err(anyhow!("PDF: timed out")),
        }
    }

    unsafe fn start(pw: &PlatformWebview, out: &Path, done: Done) -> windows_core::Result<()> {
        let core: ICoreWebView2_7 = pw.controller().CoreWebView2()?.cast()?;
        let env: ICoreWebView2Environment6 = pw.environment().cast()?;
        let settings: ICoreWebView2PrintSettings = env.CreatePrintSettings()?;
        // A4, margins of 1 cm; sizes are in inches.
        settings.SetPageWidth(8.27)?;
        settings.SetPageHeight(11.69)?;
        settings.SetMarginTop(0.4)?;
        settings.SetMarginBottom(0.4)?;
        settings.SetMarginLeft(0.4)?;
        settings.SetMarginRight(0.4)?;
        settings.SetShouldPrintBackgrounds(true)?;
        settings.SetShouldPrintHeaderAndFooter(false)?;
        let handler = PrintToPdfCompletedHandler::create(Box::new(move |hr, ok| {
            finish(
                &done,
                match hr {
                    Ok(()) if ok => Ok(()),
                    Ok(()) => Err("the file could not be written".into()),
                    Err(e) => Err(e.message()),
                },
            );
            Ok(())
        }));
        core.PrintToPdf(&HSTRING::from(out.as_os_str()), &settings, &handler)
    }
}
