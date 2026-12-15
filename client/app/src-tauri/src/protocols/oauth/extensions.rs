use super::*;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Method {
    ClientSecretBasic,
    ClientSecretPost,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ClientAuth {
    pub method: Method,
    pub credential: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Format {
    Oauth,
    Openid,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Hint {
    AccessToken,
    RefreshToken,
}

fn parameter(value: &str) -> bool {
    !value.is_empty() && value.len() <= 2048 && !value.chars().any(char::is_control)
}

fn extension(key: &str) -> bool {
    (1..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !matches!(
            key.to_ascii_lowercase().as_str(),
            "client_id"
                | "client_secret"
                | "client_assertion"
                | "client_assertion_type"
                | "redirect_uri"
                | "response_type"
                | "response_mode"
                | "scope"
                | "state"
                | "code"
                | "code_challenge"
                | "code_challenge_method"
                | "code_verifier"
                | "grant_type"
                | "request"
                | "request_uri"
                | "device_code"
                | "refresh_token"
                | "access_token"
                | "id_token"
                | "token"
                | "password"
                | "assertion"
                | "subject_token"
                | "subject_token_type"
                | "actor_token"
                | "actor_token_type"
                | "requested_token_type"
        )
}

impl Client {
    pub(super) fn validate_extensions(&self) -> Result<(), String> {
        if let Some(auth) = &self.client_auth {
            crate::plugin_host::identifier(&auth.credential)?;
        }
        if self.additional_resource_origins.len() > 15
            || self.authorization_params.len() + self.token_params.len() > 64
        {
            return Err(INVALID.into());
        }
        for raw in &self.additional_resource_origins {
            let url = https(raw)?;
            if url.path() != "/" || url.query().is_some() {
                return Err(INVALID.into());
            }
        }
        for (key, value) in self.authorization_params.iter().chain(&self.token_params) {
            if !extension(key) || !parameter(value) {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }

    pub(super) fn trusts(&self, url: &Url) -> Result<bool, String> {
        let origin = https(url.as_str())?.origin();
        for raw in std::iter::once(&self.resource_origin).chain(&self.additional_resource_origins) {
            if https(raw)?.origin() == origin {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn extend_binding(
        &self,
        original: Vec<u8>,
    ) -> Result<(&'static str, Vec<u8>), String> {
        if self.client_auth.is_none()
            && self.introspection_url.is_none()
            && self.additional_resource_origins.is_empty()
            && self.authorization_params.is_empty()
            && self.token_params.is_empty()
        {
            return Ok(("v1", original));
        }
        let mut bytes = original;
        serde_json::to_writer(
            &mut bytes,
            &(
                "oauth.v2",
                &self.client_auth,
                &self.introspection_url,
                &self.additional_resource_origins,
                &self.authorization_params,
                &self.token_params,
            ),
        )
        .map_err(|_| INVALID)?;
        Ok(("v2", bytes))
    }
}

#[derive(Deserialize)]
struct Metadata {
    issuer: String,
    token_endpoint: String,
    authorization_endpoint: Option<String>,
    device_authorization_endpoint: Option<String>,
    revocation_endpoint: Option<String>,
    introspection_endpoint: Option<String>,
    scopes_supported: Option<Vec<String>>,
    grant_types_supported: Option<Vec<String>>,
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
    code_challenge_methods_supported: Option<Vec<String>>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Status {
    active: bool,
    exp: Option<u64>,
    iat: Option<u64>,
    nbf: Option<u64>,
    error: Option<String>,
}

fn omit_null(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.retain(|_, v| !v.is_null());
    }
    value
}

impl Http<'_> {
    pub(super) async fn discover(&self, issuer: &str, format: Format) -> Result<Value, String> {
        let mut url = https(issuer)?;
        if url.query().is_some() {
            return Err(INVALID.into());
        }
        let path = url.path().strip_suffix('/').unwrap_or(url.path());
        let discovery = match format {
            Format::Oauth => format!("/.well-known/oauth-authorization-server{path}"),
            Format::Openid => format!("{path}/.well-known/openid-configuration"),
        };
        url.set_path(&discovery);
        let (status, body) = self.get(url).await?;
        if status != 200 {
            return Err(FAILED.into());
        }
        let metadata: Metadata = serde_json::from_slice(&body).map_err(|_| FAILED)?;
        if metadata.issuer != issuer || metadata.error.is_some() {
            return Err(FAILED.into());
        }
        for endpoint in [
            Some(&metadata.token_endpoint),
            metadata.authorization_endpoint.as_ref(),
            metadata.device_authorization_endpoint.as_ref(),
            metadata.revocation_endpoint.as_ref(),
            metadata.introspection_endpoint.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if https(endpoint).map_err(|_| FAILED)?.query().is_some() {
                return Err(FAILED.into());
            }
        }
        Ok(omit_null(json!({
            "issuer": issuer, "tokenUrl": metadata.token_endpoint,
            "authorizationUrl": metadata.authorization_endpoint,
            "deviceUrl": metadata.device_authorization_endpoint,
            "revocationUrl": metadata.revocation_endpoint,
            "introspectionUrl": metadata.introspection_endpoint,
            "scopesSupported": metadata.scopes_supported,
            "grantTypesSupported": metadata.grant_types_supported,
            "tokenEndpointAuthMethodsSupported": metadata.token_endpoint_auth_methods_supported,
            "codeChallengeMethodsSupported": metadata.code_challenge_methods_supported,
        })))
    }

    pub(super) async fn client_credentials(&self, auth: &Auth<'_>) -> Result<Tokens, String> {
        if auth.client.client_auth.is_none() {
            return Err(INVALID.into());
        }
        let started = now()?;
        let (status, body) = self
            .token(
                auth,
                &[
                    ("grant_type", "client_credentials"),
                    ("scope", &auth.client.scopes.join(" ")),
                ],
            )
            .await?;
        Tokens::parse(auth.client, status, &body, started)
    }

    pub(super) async fn introspect(
        &self,
        auth: &Auth<'_>,
        tokens: &Tokens,
        hint: Hint,
    ) -> Result<Value, String> {
        let url = auth.client.introspection_url.as_deref().ok_or(INVALID)?;
        let (token, kind) = match hint {
            Hint::AccessToken => (tokens.access.as_str(), "access_token"),
            Hint::RefreshToken => (tokens.refresh.as_deref().ok_or(EXPIRED)?, "refresh_token"),
        };
        let (status, body) = self
            .form(auth, url, &[("token", token), ("token_type_hint", kind)])
            .await?;
        if status != 200 {
            return Err(FAILED.into());
        }
        let result: Status = serde_json::from_slice(&body).map_err(|_| FAILED)?;
        if result.error.is_some() {
            return Err(FAILED.into());
        }
        if !result.active {
            return Ok(json!({"active":false}));
        }
        Ok(omit_null(
            json!({"active": true, "expiresAt":result.exp, "issuedAt":result.iat, "notBefore":result.nbf}),
        ))
    }
}

impl<C: Credentials> Session<'_, C> {
    pub(super) async fn exchange(
        &self,
        source: &str,
        auth: &Auth<'_>,
        audience: Option<&str>,
    ) -> Result<Tokens, String> {
        const ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";
        let client = auth.client;
        if audience.is_some_and(|s| !parameter(s))
            || client
                .token_params
                .keys()
                .any(|key| matches!(key.to_ascii_lowercase().as_str(), "resource" | "audience"))
        {
            return Err(INVALID.into());
        }
        let reservation = self.reserve(source)?;
        let name = &reservation.0.name;
        let tokens = Tokens::decode(&self.store.read(name).await?)?;
        let original = &tokens.client;
        if original.connection != source
            || original.token_url != client.token_url
            || original.client_id != client.client_id
            || original.issuer != client.issuer
            || original.client_auth != client.client_auth
        {
            return Err(INVALID.into());
        }
        let tokens = self.fresh(name, tokens).await?;
        let scope = client.scopes.join(" ");
        let mut fields = vec![
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", tokens.access.as_str()),
            ("subject_token_type", ACCESS),
            ("requested_token_type", ACCESS),
            ("resource", client.resource_origin.as_str()),
            ("scope", &scope),
        ];
        if let Some(value) = audience {
            fields.push(("audience", value));
        }
        let started = now()?;
        let (status, body) = self.http.token(auth, &fields).await?;
        let issued = Tokens::parse(client, status, &body, started)?;
        let reply: Value = serde_json::from_slice(&body).map_err(|_| FAILED)?;
        let mut output = std::iter::once(&issued.access).chain(&issued.refresh);
        if reply["issued_token_type"] != ACCESS
            || output.any(|value| {
                value.contains(&tokens.access)
                    || tokens.refresh.as_ref().is_some_and(|s| value.contains(s))
            })
        {
            return Err(FAILED.into());
        }
        Ok(issued)
    }
}
