use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Certificate, ClientBuilder, Method, RequestBuilder, Url};

const MAX_CA_DER_BYTES: usize = 4096;

#[derive(Clone)]
pub(crate) struct LocalHttp {
    origin: Url,
    http: reqwest::Client,
}

impl LocalHttp {
    pub(super) fn capture() -> Option<Self> {
        #[cfg(all(dev, debug_assertions))]
        let (url, ca) = (
            std::env::var("SITUATE_DEV_SYNC_API_URL").ok(),
            std::env::var("SITUATE_DEV_SYNC_API_CA").ok(),
        );
        #[cfg(not(all(dev, debug_assertions)))]
        let (url, ca): (Option<String>, Option<String>) = (None, None);
        Self::from_handoff(url.as_deref(), ca.as_deref())
    }

    pub(super) fn from_handoff(url: Option<&str>, ca: Option<&str>) -> Option<Self> {
        let origin = https_origin(url?)?;
        let der = decode_ca(ca?)?;
        let certificate = Certificate::from_der(&der).ok()?;
        // Building the Rustls trust store parses the DER. The HTTP/1 TLS path leaves early data disabled.
        let http = client_builder()
            .https_only(true)
            .tls_backend_rustls()
            .tls_certs_only([certificate])
            .build()
            .ok()?;
        Some(Self { origin, http })
    }

    #[cfg(test)]
    pub(super) fn test_plaintext(port: u16) -> Self {
        let endpoint = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        Self {
            origin: Url::parse(&format!("http://{endpoint}")).unwrap(),
            http: client_builder().build().unwrap(),
        }
    }

    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut url = self.origin.clone();
        url.set_path(path);
        self.http.request(method, url)
    }
}

fn https_origin(raw: &str) -> Option<Url> {
    let digits = raw.strip_prefix("https://127.0.0.1:")?;
    if !(1..=5).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let port = digits.parse::<u16>().ok()?;
    if port == 0 || port.to_string() != digits {
        return None;
    }
    let endpoint = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    Url::parse(&format!("https://{endpoint}")).ok()
}

fn decode_ca(raw: &str) -> Option<Vec<u8>> {
    if raw.is_empty() || raw.len() > MAX_CA_DER_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let der = STANDARD.decode(raw).ok()?;
    (der.len() <= MAX_CA_DER_BYTES && STANDARD.encode(&der) == raw).then_some(der)
}

fn client_builder() -> ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .http1_only()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(12))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admits_only_an_exact_https_loopback_origin_with_explicit_port() {
        for raw in [
            "",
            "http://127.0.0.1:123",
            "https://127.0.0.1",
            "https://127.0.0.1:0",
            "https://127.0.0.1:00123",
            "https://127.0.0.1:65536",
            "https://127.0.0.1:123/",
            "https://127.0.0.1:123/v1",
            "https://127.0.0.1:123?",
            "https://127.0.0.1:123#x",
            "https://user@127.0.0.1:123",
            "https://127.0.0.1:123@localhost",
            "https://127.0.0.2:123",
            "https://127.1:123",
            "https://localhost:123",
            "https://[::1]:123",
            " https://127.0.0.1:123",
            "https://127.0.0.1:+123",
        ] {
            assert!(https_origin(raw).is_none(), "accepted {raw}");
        }
        let origin = https_origin("https://127.0.0.1:123").unwrap();
        assert_eq!(origin.as_str(), "https://127.0.0.1:123/");
        assert_eq!(
            https_origin("https://127.0.0.1:443")
                .unwrap()
                .port_or_known_default(),
            Some(443)
        );
    }

    #[test]
    fn handoff_requires_both_values_and_bounded_canonical_base64_with_certificate_der() {
        let url = Some("https://127.0.0.1:123");
        assert!(LocalHttp::from_handoff(None, Some("YWJjZA==")).is_none());
        assert!(LocalHttp::from_handoff(url, None).is_none());

        // These are correctly encoded bytes, but not an X.509 certificate.
        assert_eq!(decode_ca("YWJjZA=="), Some(b"abcd".to_vec()));
        assert!(LocalHttp::from_handoff(url, Some("YWJjZA==")).is_none());

        for raw in ["", "YWJjZA", "YWJjZA==\n", " YWJjZA==", "YR==", "_w=="] {
            assert!(decode_ca(raw).is_none(), "accepted {raw:?}");
        }
        assert!(decode_ca(&STANDARD.encode(vec![0; MAX_CA_DER_BYTES + 1])).is_none());
        assert!(decode_ca(&STANDARD.encode(vec![0; MAX_CA_DER_BYTES + 3])).is_none());
    }
}
