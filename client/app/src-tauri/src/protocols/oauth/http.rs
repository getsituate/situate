use super::*;

pub(super) struct Http<'a> {
    pub client: reqwest::Client,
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

    pub async fn form(&self, url: &str, fields: &[(&str, &str)]) -> Result<(u16, Vec<u8>), String> {
        self.send(
            self.client
                .post(url)
                .header("Accept", "application/json")
                .form(fields),
            65536,
        )
        .await
    }

    pub async fn send(
        &self,
        request: reqwest::RequestBuilder,
        limit: usize,
    ) -> Result<(u16, Vec<u8>), String> {
        let request = request.build().map_err(|_| INVALID)?;
        if let Some(responses) = self.responses {
            let fixture = responses
                .get(request.url().as_str())
                .ok_or("native.plugins.checkInvalid")?;
            if fixture.body.len() > limit {
                return Err(LIMIT.into());
            }
            return Ok((fixture.status, fixture.body.as_bytes().to_vec()));
        }
        let mut response = self.client.execute(request).await.map_err(|_| FAILED)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
            if bytes.len() + chunk.len() > limit {
                return Err(LIMIT.into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((response.status().as_u16(), bytes))
    }
}
