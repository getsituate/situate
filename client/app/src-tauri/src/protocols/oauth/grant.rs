use super::*;

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    token_type: String,
    expires_in: u32,
    scope: Option<String>,
    error: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Tokens {
    pub binding: String,
    pub client: Client,
    pub access: String,
    pub refresh: Option<String>,
    pub expires_at: u64,
    pub refresh_pending: bool,
}

fn secret(value: &str) -> bool {
    !value.is_empty() && value.len() <= 7168 && value.bytes().all(|c| c.is_ascii_graphic())
}

impl Tokens {
    pub fn encoded(&self) -> Result<String, String> {
        let value = serde_json::to_string(self).map_err(|_| INVALID)?;
        if value.len() > 16_384 {
            return Err("native.plugins.tooLarge".into());
        }
        Ok(value)
    }

    pub fn decode(value: &str) -> Result<Self, String> {
        let tokens: Self = serde_json::from_str(value).map_err(|_| INVALID)?;
        if tokens.binding != tokens.client.binding()?
            || !secret(&tokens.access)
            || tokens.refresh.as_deref().is_some_and(|s| !secret(s))
        {
            return Err(INVALID.into());
        }
        Ok(tokens)
    }

    pub fn parse(client: &Client, status: u16, body: &[u8], started: u64) -> Result<Self, String> {
        if status != 200 {
            return Err(FAILED.into());
        }
        let token: TokenResponse = serde_json::from_slice(body).map_err(|_| FAILED)?;
        if token.error.is_some()
            || !token.token_type.eq_ignore_ascii_case("bearer")
            || !secret(&token.access_token)
            || token.refresh_token.as_deref().is_some_and(|s| !secret(s))
            || token.expires_in == 0
            || token.scope.is_some_and(|s| {
                s.split_ascii_whitespace().collect::<HashSet<_>>()
                    != client.scopes.iter().map(String::as_str).collect()
            })
        {
            return Err(FAILED.into());
        }
        let expires_at = started + u64::from(token.expires_in);
        if expires_at <= now()? {
            return Err(EXPIRED.into());
        }
        Ok(Self {
            binding: client.binding()?,
            client: client.clone(),
            access: token.access_token,
            refresh: token.refresh_token,
            expires_at,
            refresh_pending: false,
        })
    }

    pub async fn refresh(http: &Http<'_>, client: &Client, refresh: &str) -> Result<Self, String> {
        let started = now()?;
        let (status, body) = http
            .form(
                &client.token_url,
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", &client.client_id),
                    ("refresh_token", refresh),
                ],
            )
            .await?;
        let mut tokens = Self::parse(client, status, &body, started)?;
        tokens.refresh.get_or_insert_with(|| refresh.into());
        Ok(tokens)
    }

    pub async fn revoke(&self, http: &Http<'_>, client: &Client) -> Result<(), String> {
        let url = client.revocation_url.as_ref().ok_or(INVALID)?;
        let (token, hint) = match &self.refresh {
            Some(refresh) => (refresh, "refresh_token"),
            None => (&self.access, "access_token"),
        };
        let (status, _) = http
            .form(
                url,
                &[
                    ("token", token),
                    ("token_type_hint", hint),
                    ("client_id", &client.client_id),
                ],
            )
            .await?;
        if status != 200 {
            return Err(FAILED.into());
        }
        Ok(())
    }

    pub async fn send(
        &self,
        http: &Http<'_>,
        request: reqwest::RequestBuilder,
    ) -> Result<Value, String> {
        let (status, body) = http
            .send(request.bearer_auth(&self.access), MAX_BYTES)
            .await?;
        for token in [Some(&self.access), self.refresh.as_ref()]
            .into_iter()
            .flatten()
        {
            if !secret(token) || body.windows(token.len()).any(|w| w == token.as_bytes()) {
                return Err(FAILED.into());
            }
        }
        Ok(json!({"status":status,"bodyBase64":STANDARD.encode(body)}))
    }
}

#[derive(Deserialize)]
struct DeviceResponse {
    device_code: String,
    user_code: String,
    #[serde(alias = "verification_url")]
    verification_uri: String,
    interval: Option<u32>,
    expires_in: u32,
}

pub(super) struct Device {
    pub attempt: String,
    pub deadline: Instant,
    reply: DeviceResponse,
    interval: Duration,
    next: Instant,
}

impl Device {
    pub async fn begin(http: &Http<'_>, client: &Client) -> Result<Self, String> {
        let started = Instant::now();
        let url = client.device_url.as_ref().ok_or(INVALID)?;
        let (status, body) = http
            .form(
                url,
                &[
                    ("client_id", &client.client_id),
                    ("scope", &client.scopes.join(" ")),
                ],
            )
            .await?;
        if status != 200 {
            return Err(FAILED.into());
        }
        let reply: DeviceResponse = serde_json::from_slice(&body).map_err(|_| FAILED)?;
        if !secret(&reply.device_code)
            || !secret(&reply.user_code)
            || reply.user_code.len() > 128
            || https(&reply.verification_uri).is_err()
            || reply.user_code.contains(&reply.device_code)
            || reply.verification_uri.contains(&reply.device_code)
        {
            return Err(FAILED.into());
        }
        let deadline = started + WINDOW.min(Duration::from_secs(reply.expires_in.into()));
        let interval = Duration::from_secs(reply.interval.unwrap_or(5).max(1).into());
        let next = Instant::now() + interval;
        if next >= deadline {
            return Err(EXPIRED.into());
        }
        Ok(Self {
            attempt: uuid::Uuid::new_v4().to_string(),
            deadline,
            reply,
            interval,
            next,
        })
    }

    pub fn prompt(&self) -> Value {
        json!({"attempt":self.attempt,"verificationUrl":self.reply.verification_uri,"userCode":self.reply.user_code,"expiresIn":self.deadline.saturating_duration_since(Instant::now()).as_secs()})
    }

    pub async fn poll(mut self, http: &Http<'_>, client: &Client) -> Result<Tokens, String> {
        loop {
            if http.responses.is_none() {
                tokio::time::sleep_until(self.next).await;
            }
            if Instant::now() >= self.deadline {
                return Err(EXPIRED.into());
            }
            let started = now()?;
            let (status, body) = http
                .form(
                    &client.token_url,
                    &[
                        ("client_id", &client.client_id),
                        ("device_code", &self.reply.device_code),
                        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ],
                )
                .await?;
            if status != 400 {
                return Tokens::parse(client, status, &body, started);
            }
            let error: Value = serde_json::from_slice(&body).map_err(|_| FAILED)?;
            match error["error"].as_str() {
                Some("authorization_pending") => (),
                Some("slow_down") => self.interval += Duration::from_secs(5),
                Some("expired_token") => return Err(EXPIRED.into()),
                _ => return Err(FAILED.into()),
            }
            if http.responses.is_some() {
                return Err(FAILED.into());
            }
            self.next = Instant::now() + self.interval;
        }
    }
}
