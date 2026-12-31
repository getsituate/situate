use std::{fs, io, path::Path, sync::Arc};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{State, rejection::JsonRejection},
    http::header,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use situate_backend::{Store, admin::ReportAccess};
use tokio::sync::Mutex;

use crate::http::{HttpError, HttpResult, json_body, worker};

fn report_error(error: situate_backend::Error) -> HttpError {
    match error {
        situate_backend::Error::Denied => HttpError(axum::http::StatusCode::UNAUTHORIZED),
        other => other.into(),
    }
}

pub(in crate::http) type Reader = Arc<Mutex<Store>>;

#[derive(Clone)]
pub(in crate::http) struct Portal {
    pub reader: Reader,
    pub(super) router: Router,
}

type Input<T> = Result<Json<T>, JsonRejection>;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
                   font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; \
                   frame-ancestors 'none'";

pub(super) async fn headers(response: Response) -> impl IntoResponse {
    (
        [
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        response,
    )
}

pub(in crate::http) fn open(store: &Store, url: &str) -> io::Result<Portal> {
    let files = assets(Path::new("/usr/share/situate-admin"))?;
    let mut portal = data(store, url)?;
    portal.router = portal.router.merge(files);
    Ok(portal)
}

pub(in crate::http) fn data(store: &Store, url: &str) -> io::Result<Portal> {
    let reader = store
        .open_record_reader(url)
        .map_err(|error| io::Error::other(error.diagnostic_code()))?;
    let reader = Arc::new(Mutex::new(reader));
    let router = Router::new()
        .route("/api/reports", post(reports))
        .route("/api/report", post(report))
        .route("/api/accounts", post(accounts))
        .route("/api/account", post(account))
        .with_state(reader.clone());
    Ok(Portal { reader, router })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    query: String,
}

async fn reports(
    State(reader): State<Reader>,
    Extension(access): Extension<ReportAccess>,
    body: Input<Page>,
) -> HttpResult<impl IntoResponse> {
    let page = json_body(body)?;
    worker(reader.lock_owned().await, move |store| {
        Ok(Json(
            store
                .admin_reports(access, page.after.as_deref())
                .map_err(report_error)?,
        ))
    })
    .await
}

async fn report(
    State(reader): State<Reader>,
    Extension(access): Extension<ReportAccess>,
    body: Input<Report>,
) -> HttpResult<impl IntoResponse> {
    let report = json_body(body)?;
    worker(reader.lock_owned().await, move |store| {
        Ok(Json(
            store
                .admin_report(access, &report.id)
                .map_err(report_error)?,
        ))
    })
    .await
}

async fn accounts(
    State(reader): State<Reader>,
    body: Input<Page>,
) -> HttpResult<impl IntoResponse> {
    let page = json_body(body)?;
    worker(reader.lock_owned().await, move |store| {
        Ok(Json(store.admin_accounts(page.after.as_deref())?))
    })
    .await
}

async fn account(
    State(reader): State<Reader>,
    body: Input<Account>,
) -> HttpResult<impl IntoResponse> {
    let account = json_body(body)?;
    worker(reader.lock_owned().await, move |store| {
        Ok(Json(store.admin_account(&account.query)?))
    })
    .await
}

// Register the immutable bundle at startup. No request path is used for filesystem access.
fn assets(root: &Path) -> io::Result<Router> {
    let index = Bytes::from(fs::read(root.join("index.html"))?);
    let mut router = Router::new().route(
        "/",
        get(move || async move { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], index) }),
    );
    for entry in fs::read_dir(root.join("assets"))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !entry.file_type()?.is_file()
            || name.starts_with('.')
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        {
            continue;
        }
        let mime = match name.rsplit_once('.') {
            Some((_, "js")) => "text/javascript; charset=utf-8",
            Some((_, "css")) => "text/css; charset=utf-8",
            Some((_, "svg")) => "image/svg+xml",
            Some((_, "woff2")) => "font/woff2",
            Some((_, "png")) => "image/png",
            Some((_, "webp")) => "image/webp",
            Some((_, "ico")) => "image/x-icon",
            Some(("licenses", "txt")) => "text/plain; charset=utf-8",
            _ => continue,
        };
        let bytes = Bytes::from(fs::read(entry.path())?);
        router = router.route(
            &format!("/assets/{name}"),
            get(move || async move { ([(header::CONTENT_TYPE, mime)], bytes) }),
        );
    }
    Ok(router)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn only_built_public_assets_are_routable() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("index.html"), "<html></html>").unwrap();
        let bundle = dir.path().join("assets");
        fs::create_dir(&bundle).unwrap();
        for file in [
            "index-123.js",
            "index.js.map",
            "licenses.txt",
            "other.txt",
            ".hidden.js",
        ] {
            fs::write(bundle.join(file), "fixture").unwrap();
        }
        let router = assets(dir.path()).unwrap();
        for (path, status) in [
            ("/", StatusCode::OK),
            ("/assets/index-123.js", StatusCode::OK),
            ("/assets/licenses.txt", StatusCode::OK),
            ("/index.html", StatusCode::NOT_FOUND),
            ("/assets/index.js.map", StatusCode::NOT_FOUND),
            ("/assets/other.txt", StatusCode::NOT_FOUND),
            ("/assets/.hidden.js", StatusCode::NOT_FOUND),
            ("/assets/../index.html", StatusCode::NOT_FOUND),
        ] {
            let response = router
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), status, "{path}");
        }
    }
}
