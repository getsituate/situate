use super::{UNAVAILABLE, run};
use reqwest::{Client, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};
use situate_core::diagnostics::ReportLog;
use std::{collections::VecDeque, io, time::Duration};
use uuid::Uuid;

const ENDPOINT: &str = "https://sync.getsituate.com/v1/account/diagnostic-reports";

#[derive(Clone, Serialize)]
pub(crate) struct Preview {
    token: String,
    details: Value,
}

#[derive(Default)]
pub(super) struct Previews(VecDeque<(String, Preview)>);

impl Previews {
    fn insert(&mut self, window: String, details: Value) -> Preview {
        let preview = Preview {
            token: Uuid::new_v4().to_string(),
            details,
        };
        self.0.retain(|(label, _)| label != &window);
        self.0.push_front((window, preview.clone()));
        self.0.truncate(16);
        preview
    }

    fn details(&self, window: &str, token: &str) -> io::Result<Value> {
        self.0
            .iter()
            .find(|(label, preview)| label == window && preview.token == token)
            .map(|(_, preview)| preview.details.clone())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn details(log: ReportLog, _log_version: &str) -> Value {
    // Desktop logs may carry a kernel release rather than the installed OS version.
    #[cfg(target_os = "macos")]
    let platform_version = crate::diagnostics::macos_version();
    #[cfg(windows)]
    let platform_version = {
        let version = windows_version::OsVersion::current();
        format!("{}.{}.{}", version.major, version.minor, version.build)
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let platform_version = _log_version;
    let mut details = json!(log);
    details["appVersion"] = json!(situate_core::application_version());
    details["platform"] = json!(std::env::consts::OS);
    details["platformVersion"] = json!(platform_version);
    details["architecture"] = json!(std::env::consts::ARCH);
    details
}

#[tauri::command]
pub(crate) async fn diagnostic_report_preview(
    window: tauri::WebviewWindow,
) -> Result<Preview, &'static str> {
    let label = window.label().to_owned();
    run(window, move |app, state| {
        let (log, version) = match crate::diagnostics::directories(app) {
            Ok((path, _, version)) => (ReportLog::read(&path).unwrap_or_default(), version),
            Err(_) => (ReportLog::default(), "unknown".into()),
        };
        Ok(state.reports.insert(label, details(log, &version)))
    })
    .await
}

#[tauri::command]
pub(crate) async fn diagnostic_report_send(
    window: tauri::WebviewWindow,
    token: String,
    id: String,
    description: String,
) -> Result<(), &'static str> {
    if token.len() != 36
        || id.len() != 36
        || description.contains('\0')
        || description.encode_utf16().count() > 4000
    {
        return Err(UNAVAILABLE);
    }
    let label = window.label().to_owned();
    let details = run(window, move |_, state| {
        state.reports.details(&label, &token)
    })
    .await?;
    let body = json!({"id": id, "description": description, "details": details});
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| UNAVAILABLE)?;
    submit(client.post(ENDPOINT), &body).await
}

async fn submit(request: reqwest::RequestBuilder, body: &Value) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec(body).map_err(|_| UNAVAILABLE)?;
    if bytes.len() > 64 * 1024 {
        return Err(UNAVAILABLE);
    }
    let response = request
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(bytes)
        .send()
        .await
        .map_err(|_| UNAVAILABLE)?;
    if response.status() == StatusCode::NO_CONTENT {
        Ok(())
    } else {
        Err(UNAVAILABLE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[cfg(target_os = "macos")]
    #[test]
    fn report_identifies_macos_instead_of_the_darwin_release() {
        let version = std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .unwrap();
        assert!(version.status.success());
        let installed = String::from_utf8(version.stdout).unwrap();
        let data = details(ReportLog::default(), "unknown");
        let reported = data["platformVersion"].as_str().unwrap();
        assert!(reported == installed.trim() || reported == format!("{}.0", installed.trim()));
    }

    #[cfg(windows)]
    #[test]
    fn report_includes_the_windows_build() {
        let data = details(ReportLog::default(), "unknown");
        let version = data["platformVersion"].as_str().unwrap();
        let parts: Vec<u32> = version
            .split('.')
            .map(|part| part.parse().unwrap())
            .collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[0] >= 10 && parts[2] >= 19045);
    }

    #[test]
    fn only_the_current_preview_in_the_requesting_window_can_be_sent() {
        let mut previews = Previews::default();
        let data = details(ReportLog::default(), "26.0");
        assert_eq!(data["events"], json!([]));
        assert_eq!(data["incidents"], json!([]));
        #[cfg(not(any(target_os = "macos", windows)))]
        assert_eq!(data["platformVersion"], "26.0");
        let preview = previews.insert("main".into(), data.clone());
        assert_eq!(previews.details("main", &preview.token).unwrap(), data);
        assert!(previews.details("workspace-1", &preview.token).is_err());
        previews.insert("main".into(), data);
        assert!(previews.details("main", &preview.token).is_err());
    }

    #[tokio::test]
    async fn sends_only_the_reviewed_payload_and_requires_confirmation() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/v1/account/diagnostic-reports",
            listener.local_addr().unwrap()
        );
        let client = Client::builder().no_proxy().build().unwrap();
        for status in [204, 503] {
            let body = json!({"id": Uuid::new_v4(), "description":"Blank view", "details":details(ReportLog::default(), "26")});
            let socket = listener.try_clone().unwrap();
            let received = std::thread::spawn(move || {
                let (mut stream, _) = socket.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut lines = reader.by_ref().lines().map(Result::unwrap);
                assert_eq!(
                    lines.next().unwrap(),
                    "POST /v1/account/diagnostic-reports HTTP/1.1"
                );
                let headers = lines
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>();
                let length = headers
                    .iter()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap();
                let mut buffer = vec![0; length.parse().unwrap()];
                reader.read_exact(&mut buffer).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 {status} Reply\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                )
                .unwrap();
                serde_json::from_slice::<Value>(&buffer).unwrap()
            });
            assert_eq!(
                submit(client.post(&url), &body).await.is_ok(),
                status == 204
            );
            assert_eq!(received.join().unwrap(), body);
        }
    }
}
