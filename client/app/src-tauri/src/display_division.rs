use tauri::{Runtime, plugin::TauriPlugin, webview::PageLoadEvent};

unsafe extern "C" {
    fn situate_observe_display(webview: *mut std::ffi::c_void);
}

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::new("display-division")
        .on_page_load(|webview, payload| {
            if webview.label() == "main" && payload.event() == PageLoadEvent::Finished {
                let _ = webview.with_webview(|platform| {
                    // Tauri supplies a live WKWebView on the main thread for this callback.
                    unsafe { situate_observe_display(platform.inner()) };
                });
            }
        })
        .build()
}
