pub(crate) fn web_url(target: &str) -> Result<url::Url, String> {
    let url = url::Url::parse(target).map_err(|error| {
        situate_core::messages::supplied(error, "native.files.operation.failed")
    })?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("native.files.link.httpOnly".into());
    }
    Ok(url)
}

pub(crate) fn executable_signature(bytes: &[u8]) -> bool {
    [
        b"MZ".as_slice(),
        b"\x7fELF",
        b"\xfe\xed\xfa\xce",
        b"\xce\xfa\xed\xfe",
        b"\xfe\xed\xfa\xcf",
        b"\xcf\xfa\xed\xfe",
        b"\xca\xfe\xba\xbe",
        b"\xbe\xba\xfe\xca",
        b"\xca\xfe\xba\xbf",
        b"\xbf\xba\xfe\xca",
    ]
    .iter()
    .any(|magic| bytes.starts_with(magic))
}

const OPEN_FAILED: &str = "native.files.external.openFailed";

#[cfg(desktop)]
async fn open_desktop_link(url: url::Url) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        situate_host::external::open(url.as_str().as_ref())
    })
    .await
    .map_err(|_| OPEN_FAILED.to_string())?
    .map_err(|_| OPEN_FAILED.to_string())
}

#[tauri::command]
pub(crate) async fn open_web_link(href: String) -> Result<(), String> {
    let url = web_url(&href).map_err(|_| "native.files.link.httpOnly".to_string())?;
    #[cfg(desktop)]
    {
        open_desktop_link(url).await
    }
    #[cfg(mobile)]
    {
        let _ = url;
        Err(OPEN_FAILED.into())
    }
}

fn plugin_url(href: &str) -> Option<url::Url> {
    if href.chars().any(char::is_control) {
        return None;
    }
    let url = url::Url::parse(href).ok()?;
    if url.scheme().len() == 1 || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    match url.scheme() {
        "http" | "https" => web_url(href).ok(),
        "file" | "javascript" | "vbscript" | "data" | "blob" | "about" | "tauri" | "asset"
        | "shell" | "ms-msdt" | "search-ms" => None,
        _ => Some(url),
    }
}

#[tauri::command]
pub(crate) async fn open_plugin_link(app: tauri::AppHandle, href: String) -> Result<(), String> {
    let url = plugin_url(&href).ok_or(OPEN_FAILED)?;
    #[cfg(desktop)]
    {
        let _ = app;
        open_desktop_link(url).await
    }
    #[cfg(target_os = "ios")]
    {
        use tauri::Manager;
        app.state::<tauri_plugin_provider_platform::Platform>()
            .open_plugin_link(url.as_str())
            .await
            .map_err(|_| OPEN_FAILED.to_string())
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, url);
        Err(OPEN_FAILED.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permits_web_links_with_ports_queries_and_fragments() {
        for href in [
            "http://localhost:8080/docs?q=a%20b#part",
            "https://example.org/docs?q=a%20b#part",
        ] {
            assert_eq!(web_url(href).unwrap().as_str(), href);
        }
    }

    #[test]
    fn plugin_links_preserve_system_targets_but_exclude_local_and_embedded_content() {
        for href in [
            "https://example.org/map?q=roses#bed",
            "mailto:garden@example.org?subject=Garden%20plan",
            "tel:+15550100",
            "garden://beds/2",
        ] {
            assert_eq!(plugin_url(href).unwrap().as_str(), href);
        }
        for href in [
            "#part",
            "//example.org",
            "C:/notes.txt",
            "file:///tmp/notes.md",
            "JavaScript:void(0)",
            "data:text/html,hello",
            "tauri://localhost/",
            "https://user:pass@example.org/",
            "shell:AppsFolder",
        ] {
            assert!(plugin_url(href).is_none(), "{href}");
        }
    }

    #[tokio::test]
    async fn refuses_non_web_and_credential_links_before_launching() {
        for href in [
            "javascript:void(0)",
            "file:///tmp/notes.md",
            "mailto:someone@example.org",
            "my-app://action",
            "//example.org/path",
            "https://user:pass@example.org/",
        ] {
            assert_eq!(
                open_web_link(href.to_string()).await,
                Err("native.files.link.httpOnly".into()),
            );
        }
    }
}
