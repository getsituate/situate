use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use reqwest::{Method, RequestBuilder, Url};

#[derive(Clone)]
pub(crate) struct LocalHttp {
    origin: Url,
    http: reqwest::Client,
}

impl LocalHttp {
    pub(super) fn capture() -> Option<Self> {
        #[cfg(all(dev, debug_assertions))]
        let url = std::env::var("SITUATE_DEV_SYNC_API_URL").ok();
        #[cfg(not(all(dev, debug_assertions)))]
        let url: Option<String> = None;
        Self::new(url.as_deref()?)
    }

    pub(crate) fn new(raw: &str) -> Option<Self> {
        let digits = raw.strip_prefix("http://127.0.0.1:")?;
        let port = digits.parse::<u16>().ok().filter(|port| {
            *port != 0 && digits.len() <= 5 && digits.bytes().all(|b| b.is_ascii_digit())
        })?;
        let endpoint = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let origin = Url::parse(&format!("http://{endpoint}")).ok()?;
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .http1_only()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(12))
            .build()
            .ok()?;
        Some(Self { origin, http })
    }

    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut url = self.origin.clone();
        url.set_path(path);
        self.http.request(method, url)
    }
}
