use super::*;
use rand::{RngCore, rngs::OsRng};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

fn nonce() -> Result<String, String> {
    let mut bytes = [0; 32];
    OsRng.try_fill_bytes(&mut bytes).map_err(|_| FAILED)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub(super) async fn authorize(http: &Http<'_>, credentials: &Auth<'_>) -> Result<Tokens, String> {
    let client = credentials.client;
    let mut auth = https(client.authorization_url.as_ref().ok_or(INVALID)?)?;
    if client.issuer.is_none() && auth.origin() != https(&client.token_url)?.origin() {
        return Err(INVALID.into());
    }
    let state = nonce()?;
    let verifier = nonce()?;
    let listener = if http.responses.is_some() {
        None
    } else {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| FAILED)?;
        Some(listener)
    };
    let host = match &listener {
        Some(socket) => socket.local_addr().map_err(|_| FAILED)?.to_string(),
        None => "127.0.0.1:49152".to_owned(),
    };
    let redirect = format!("http://{host}/callback");
    auth.query_pairs_mut()
        .extend_pairs(&client.authorization_params)
        .append_pair("response_type", "code")
        .append_pair("client_id", &client.client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("scope", &client.scopes.join(" "))
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge(&verifier))
        .append_pair("code_challenge_method", "S256");
    if auth.as_str().len() > 8192 {
        return Err(INVALID.into());
    }
    let code = if let Some(listener) = listener {
        crate::external_links::open_web_link(auth.into()).await?;
        receive(listener, &host, &state, client.issuer.as_deref()).await?
    } else {
        "synthetic".into()
    };
    let started = now()?;
    let (status, body) = http
        .token(
            credentials,
            &[
                ("grant_type", "authorization_code"),
                ("redirect_uri", &redirect),
                ("code", &code),
                ("code_verifier", &verifier),
            ],
        )
        .await?;
    Tokens::parse(client, status, &body, started)
}

async fn receive(
    listener: TcpListener,
    host: &str,
    state: &str,
    issuer: Option<&str>,
) -> Result<String, String> {
    loop {
        let (mut socket, _) = listener.accept().await.map_err(|_| FAILED)?;
        let Ok(Some(outcome)) = timeout(
            Duration::from_secs(2),
            read(&mut socket, host, state, issuer),
        )
        .await
        else {
            continue;
        };
        let response = b"HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = timeout(Duration::from_secs(1), socket.write_all(response)).await;
        return outcome;
    }
}

async fn read(
    socket: &mut TcpStream,
    host: &str,
    state: &str,
    issuer: Option<&str>,
) -> Option<Result<String, String>> {
    let mut input = BufReader::new(socket.take(16384));
    let mut line = String::new();
    input.read_line(&mut line).await.ok()?;
    let query = line
        .strip_prefix("GET /callback?")?
        .strip_suffix(" HTTP/1.1\r\n")?
        .to_owned();
    let mut matched = false;
    loop {
        line.clear();
        if input.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("host") {
            if matched || value.trim() != host {
                return None;
            }
            matched = true;
        }
    }
    if !matched {
        return None;
    }
    callback(&query, state, issuer)
}

fn callback(query: &str, state: &str, issuer: Option<&str>) -> Option<Result<String, String>> {
    let mut fields = HashMap::new();
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if fields.insert(name, value).is_some() {
            return None;
        }
    }
    if fields.get("state")? != state || fields.get("iss").map(|v| v.as_ref()) != issuer {
        return None;
    }
    if fields.contains_key("error") {
        return Some(Err(FAILED.into()));
    }
    let code = fields.get("code")?;
    (!code.is_empty() && code.len() <= 8192).then(|| Ok(code.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_rfc7636_vector_and_unique_state() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(nonce().unwrap().len(), 43);
        assert_ne!(nonce().unwrap(), nonce().unwrap());
    }

    #[tokio::test]
    async fn only_accepts_code_on_bound_loopback_with_matching_state_and_issuer() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let send = async {
            for (authority, query) in [
                ("other", "state=expected&iss=issuer"),
                (&*host, "state=wrong&iss=issuer"),
                (&*host, "state=expected&iss=other"),
                (&*host, "state=expected&state=expected&iss=issuer"),
                (&*host, "state=expected&iss=issuer"),
            ] {
                let mut socket = TcpStream::connect(&host).await.unwrap();
                socket.write_all(format!("GET /callback?code=abc%2B1&{query} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes()).await.unwrap();
                let mut response = String::new();
                socket.read_to_string(&mut response).await.unwrap();
                if !response.is_empty() {
                    assert_eq!((authority, query), (&*host, "state=expected&iss=issuer"));
                    assert!(response.starts_with("HTTP/1.1 200"));
                    assert!(!response.contains("abc"));
                }
            }
        };
        let (result, ()) = tokio::join!(
            timeout(
                Duration::from_secs(5),
                receive(listener, &host, "expected", Some("issuer"))
            ),
            send
        );
        assert_eq!(result.unwrap().unwrap(), "abc+1");
    }
}
