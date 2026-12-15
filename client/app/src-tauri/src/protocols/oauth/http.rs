use super::*;

pub(super) struct Auth<'a> {
    pub client: &'a Client,
    secret: Option<String>,
}

impl<'a> Auth<'a> {
    pub async fn load(client: &'a Client, store: &impl Credentials) -> Result<Self, String> {
        let secret = if let Some(config) = &client.client_auth {
            let value = store.password(&config.credential).await?;
            if value.is_empty() || value.chars().any(char::is_control) {
                return Err(INVALID.into());
            }
            Some(value)
        } else {
            None
        };
        Ok(Self { client, secret })
    }

    pub fn echoes_secret(&self, text: &str) -> bool {
        self.secret.as_ref().is_some_and(|secret| {
            let encoded = encode(secret);
            let basic = base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{encoded}", encode(&self.client.client_id)));
            text.contains(secret) || text.contains(&encoded) || text.contains(&basic)
        })
    }
}

fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

pub(super) struct Http<'a> {
    client: reqwest::Client,
    pub responses: Option<&'a HashMap<String, HttpFixture>>,
}

impl<'a> Http<'a> {
    pub fn new(responses: Option<&'a HashMap<String, HttpFixture>>) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| FAILED)?;
        Ok(Self { client, responses })
    }

    pub(super) fn form_request(
        &self,
        auth: &Auth<'_>,
        url: &str,
        fields: &[(&str, &str)],
    ) -> Result<reqwest::Request, String> {
        let mut request = self.client.post(url).header("Accept", "application/json");
        let mut body = fields.to_vec();
        let client = auth.client;
        match (&client.client_auth, &auth.secret) {
            (Some(config), Some(secret))
                if config.method == extensions::Method::ClientSecretBasic =>
            {
                request = request.basic_auth(encode(&client.client_id), Some(encode(secret)));
            }
            (Some(_), Some(secret)) => {
                body.push(("client_id", &client.client_id));
                body.push(("client_secret", secret));
            }
            (None, None) => body.push(("client_id", &client.client_id)),
            _ => return Err(INVALID.into()),
        }
        request.form(&body).build().map_err(|_| INVALID.into())
    }

    pub async fn revoke_status(
        &self,
        store: &impl Credentials,
        auth: &Auth<'_>,
        url: &str,
        fields: &[(&str, &str)],
    ) -> Result<u16, String> {
        let request = self.form_request(auth, url, fields)?;
        if let Some(responses) = self.responses {
            let fixture = responses
                .get(request.url().as_str())
                .ok_or("native.plugins.checkInvalid")?;
            store.set_revoking(true);
            return Ok(fixture.status);
        }
        store.set_revoking(true);
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|_| REVOKE_UNCERTAIN)?;
        Ok(response.status().as_u16())
    }

    pub async fn token(
        &self,
        auth: &Auth<'_>,
        fields: &[(&str, &str)],
    ) -> Result<(u16, Vec<u8>), String> {
        let mut body = fields.to_vec();
        body.extend(
            auth.client
                .token_params
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        );
        self.form(auth, &auth.client.token_url, &body).await
    }

    pub async fn form(
        &self,
        auth: &Auth<'_>,
        url: &str,
        fields: &[(&str, &str)],
    ) -> Result<(u16, Vec<u8>), String> {
        self.send(self.form_request(auth, url, fields)?).await
    }

    pub async fn get(&self, url: Url) -> Result<(u16, Vec<u8>), String> {
        let request = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .build()
            .map_err(|_| INVALID)?;
        self.send(request).await
    }

    async fn send(&self, request: reqwest::Request) -> Result<(u16, Vec<u8>), String> {
        const LIMIT_BYTES: usize = 65536;
        if let Some(responses) = self.responses {
            let fixture = responses
                .get(request.url().as_str())
                .ok_or("native.plugins.checkInvalid")?;
            if fixture.body.len() > LIMIT_BYTES {
                return Err(LIMIT.into());
            }
            return Ok((fixture.status, fixture.body.as_bytes().to_vec()));
        }
        let mut response = self.client.execute(request).await.map_err(|_| FAILED)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
            if bytes.len() + chunk.len() > LIMIT_BYTES {
                return Err(LIMIT.into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((response.status().as_u16(), bytes))
    }
}
