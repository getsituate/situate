use super::*;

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

    fn form_request(&self, url: &str, fields: &[(&str, &str)]) -> Result<reqwest::Request, String> {
        self.client
            .post(url)
            .header("Accept", "application/json")
            .form(fields)
            .build()
            .map_err(|_| INVALID.into())
    }

    pub async fn revoke_status(
        &self,
        store: &impl Credentials,
        url: &str,
        fields: &[(&str, &str)],
    ) -> Result<u16, String> {
        let request = self.form_request(url, fields)?;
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

    pub async fn form(&self, url: &str, fields: &[(&str, &str)]) -> Result<(u16, Vec<u8>), String> {
        const LIMIT_BYTES: usize = 65536;
        let request = self.form_request(url, fields)?;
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
