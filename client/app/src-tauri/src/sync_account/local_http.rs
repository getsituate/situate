#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos")
))]
use base64::{Engine as _, engine::general_purpose::STANDARD};
#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos")
))]
use reqwest::Certificate;
use reqwest::{Method, RequestBuilder, Url};
#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos")
))]
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos")
))]
const MAX_CA_DER_BYTES: usize = 4096;

#[derive(Clone)]
pub(crate) struct LocalHttp {
    origin: Url,
    http: reqwest::Client,
    service_namespace: [u8; 32],
    profile: Option<String>,
}

#[cfg(any(test, all(dev, debug_assertions)))]
fn is_desktop_profile(profile: &str) -> bool {
    matches!(profile, "primary" | "secondary")
        || profile
            .strip_prefix("client-")
            .is_some_and(|number| match number.as_bytes() {
                [b'3'..=b'9'] => true,
                [b'1'..=b'9', b'0'..=b'9', tail @ ..] => tail.iter().all(u8::is_ascii_digit),
                _ => false,
            })
}

impl LocalHttp {
    #[cfg(hosted_sync)]
    pub(super) fn capture() -> Option<Self> {
        Self::hosted(env!("SITUATE_SYNC_SERVICE_NAMESPACE"))
    }

    #[cfg(any(test, hosted_sync))]
    fn hosted(namespace: &str) -> Option<Self> {
        Some(Self {
            origin: Url::parse("https://sync.getsituate.com").ok()?,
            service_namespace: decode_namespace(namespace)?,
            profile: Some("hosted".into()),
            http: client_builder()
                .https_only(true)
                .tls_backend_rustls()
                .build()
                .ok()?,
        })
    }

    #[cfg(not(hosted_sync))]
    pub(super) fn capture() -> Option<Self> {
        #[cfg(all(dev, debug_assertions))]
        {
            let mut http = Self::from_handoff(
                std::env::var("SITUATE_DEV_SYNC_API_URL").ok().as_deref(),
                std::env::var("SITUATE_DEV_SYNC_API_CA").ok().as_deref(),
                std::env::var("SITUATE_DEV_SYNC_SERVICE_NAMESPACE")
                    .ok()
                    .as_deref(),
            )?;
            http.profile = match std::env::var("SITUATE_DEV_SYNC_PROFILE") {
                Ok(profile) if is_desktop_profile(&profile) => Some(profile),
                Err(std::env::VarError::NotPresent) => None,
                _ => return None,
            };
            Some(http)
        }
        #[cfg(not(all(dev, debug_assertions)))]
        None
    }

    #[cfg(any(
        test,
        all(dev, debug_assertions),
        all(feature = "native-smoke", target_os = "macos")
    ))]
    pub(crate) fn from_handoff(
        url: Option<&str>,
        ca: Option<&str>,
        namespace: Option<&str>,
    ) -> Option<Self> {
        let origin = https_origin(url?)?;
        let der = decode_ca(ca?)?;
        let service_namespace = decode_namespace(namespace?)?;
        let certificate = Certificate::from_der(&der).ok()?;
        // Building the Rustls trust store parses the DER. The HTTP/1 TLS path leaves early data disabled.
        let http = client_builder()
            .https_only(true)
            .tls_backend_rustls()
            .tls_certs_only([certificate])
            .build()
            .ok()?;
        Some(Self {
            origin,
            http,
            service_namespace,
            profile: None,
        })
    }

    #[cfg(test)]
    pub(super) fn test_plaintext(port: u16) -> Self {
        let endpoint = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        Self {
            origin: Url::parse(&format!("http://{endpoint}")).unwrap(),
            http: client_builder().build().unwrap(),
            service_namespace: [0; 32],
            profile: None,
        }
    }

    pub(super) fn is_https(&self) -> bool {
        self.origin.scheme() == "https"
    }

    pub(super) fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    pub(super) fn service_namespace(&self) -> [u8; 32] {
        self.service_namespace
    }

    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.build_request(method, path)
            .timeout(Duration::from_secs(12))
    }

    #[cfg(target_vendor = "apple")]
    pub(super) fn events(&self) -> RequestBuilder {
        self.build_request(Method::GET, "/v1/sync/events")
    }

    fn build_request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut url = self.origin.clone();
        url.set_path(path);
        self.http.request(method, url)
    }
}

#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos")
))]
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

#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos")
))]
fn decode_ca(raw: &str) -> Option<Vec<u8>> {
    if raw.is_empty() || raw.len() > MAX_CA_DER_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let der = STANDARD.decode(raw).ok()?;
    (der.len() <= MAX_CA_DER_BYTES && STANDARD.encode(&der) == raw).then_some(der)
}

#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos"),
    hosted_sync
))]
fn decode_namespace(raw: &str) -> Option<[u8; 32]> {
    if raw.len() != 64 || !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut namespace = [0; 32];
    for (index, byte) in namespace.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(namespace)
}

#[cfg(any(
    test,
    all(dev, debug_assertions),
    all(feature = "native-smoke", target_os = "macos"),
    hosted_sync
))]
fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .http1_only()
        .connect_timeout(Duration::from_secs(2))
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
    fn desktop_profiles_include_additional_instances_but_require_canonical_names() {
        for profile in ["primary", "secondary", "client-3", "client-300"] {
            assert!(is_desktop_profile(profile), "rejected {profile:?}");
        }
        for profile in [
            "client-2",
            "client-03",
            "client-+3",
            "client-3\n",
            "../primary",
        ] {
            assert!(!is_desktop_profile(profile), "accepted {profile:?}");
        }
    }

    #[test]
    fn handoff_requires_all_three_values_and_keeps_exact_namespace_bytes() {
        let url = Some("https://127.0.0.1:123");
        let ca = Some(
            include_str!("../../../../../tools/dev-tui/tests/fixtures/sync-first-ca.b64")
                .trim_end(),
        );
        let value = "0123456789abcdef".repeat(4);
        let namespace = Some(value.as_str());
        assert!(LocalHttp::from_handoff(None, ca, namespace).is_none());
        assert!(LocalHttp::from_handoff(url, None, namespace).is_none());
        assert!(LocalHttp::from_handoff(url, ca, None).is_none());
        let client = LocalHttp::from_handoff(url, ca, namespace).unwrap();
        assert_eq!(
            client.service_namespace().as_slice(),
            [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef].repeat(4)
        );
        for malformed in [
            "".into(),
            value[..63].into(),
            value.to_uppercase(),
            format!("{value}\n"),
            format!("g{}", &value[..63]),
            format!("é{}", &value[..62]),
        ] {
            assert!(LocalHttp::from_handoff(url, ca, Some(&malformed)).is_none());
        }
        assert!(LocalHttp::from_handoff(url, Some("YWJjZA=="), namespace).is_none());
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn only_the_event_stream_has_no_total_request_deadline() {
        let http = LocalHttp::test_plaintext(1234);
        let request = http
            .request(Method::POST, "/v1/sync/records")
            .build()
            .unwrap();
        assert_eq!(request.timeout(), Some(&Duration::from_secs(12)));
        assert_eq!(http.events().build().unwrap().timeout(), None);
    }

    #[cfg(hosted_sync)]
    #[test]
    fn release_uses_stable_credentials_and_the_build_time_namespace() {
        let client = LocalHttp::capture().unwrap();
        assert_eq!(client.profile(), Some("hosted"));
        assert_eq!(
            super::super::CREDENTIAL_SCOPE,
            b"com.getsituate.app.sync.v1"
        );
        assert_eq!(
            client.service_namespace(),
            decode_namespace(env!("SITUATE_SYNC_SERVICE_NAMESPACE")).unwrap()
        );
    }

    #[test]
    fn hosted_requests_use_the_official_origin_and_configured_namespace() {
        assert!(LocalHttp::hosted("").is_none());
        assert!(LocalHttp::hosted(&"AB".repeat(32)).is_none());
        let client = LocalHttp::hosted(&"ab".repeat(32)).unwrap();
        assert_eq!(client.service_namespace(), [0xab; 32]);
        assert_eq!(client.profile(), Some("hosted"));
        for path in [
            "/v1/account/email-code",
            "/v1/sync/records",
            "/v1/sync/events",
        ] {
            let request = client.request(Method::GET, path).build().unwrap();
            assert_eq!(
                request.url().as_str(),
                format!("https://sync.getsituate.com{path}")
            );
        }
    }

    #[test]
    fn ca_encoding_must_be_bounded_and_canonical() {
        for raw in ["", "YWJjZA", "YWJjZA==\n", " YWJjZA==", "YR==", "_w=="] {
            assert!(decode_ca(raw).is_none(), "accepted {raw:?}");
        }
        assert!(decode_ca(&STANDARD.encode(vec![0; MAX_CA_DER_BYTES + 1])).is_none());
        assert!(decode_ca(&STANDARD.encode(vec![0; MAX_CA_DER_BYTES + 3])).is_none());
    }
}
