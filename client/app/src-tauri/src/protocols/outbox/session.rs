use super::{
    AsyncSmtpConnection, Authenticated, FAILED, INVALID, Message, Settings, UNCERTAIN, deliver,
    field,
};
use lettre::transport::smtp::{
    commands::{Data, Ehlo},
    extension::ClientId,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

#[path = "envelope.rs"]
mod envelope;
pub(in super::super) use envelope::Envelope;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Fixture {
    capabilities: Vec<String>,
    recipient_codes: Vec<u16>,
    command_lines: Vec<String>,
}

enum Peer {
    Server(Box<AsyncSmtpConnection>),
    Check(u16, Fixture),
}

pub(in super::super) struct Session {
    peer: Peer,
    pub(in super::super) capabilities: Vec<String>,
    pub(super) failed: Arc<AtomicBool>,
}

impl Session {
    pub(in super::super) async fn connect(
        settings: Settings,
        access: &super::super::super::Access<'_>,
    ) -> Result<Self, String> {
        settings.validate_connection()?;
        if settings.envelope.is_some() {
            return Err(INVALID.into());
        }
        let failed = Arc::<AtomicBool>::default();
        let mut connection = match settings
            .open(access.responses, || settings.secret(access), failed.clone())
            .await?
        {
            Authenticated::Check(response) => {
                return Self::fixture(response.status, &response.body);
            }
            Authenticated::Server(connection) => connection,
        };
        // Authorization may change the extensions the server advertises.
        let reply = connection
            .command(Ehlo::new(ClientId::default()))
            .await
            .map_err(|_| FAILED)?;
        if !reply.has_code(250) {
            return Err(FAILED.into());
        }
        let capabilities = reply.message().skip(1).map(str::to_owned).collect();
        Ok(Self {
            peer: Peer::Server(connection),
            capabilities,
            failed,
        })
    }

    pub(in super::super) fn fixture(status: u16, body: &str) -> Result<Self, String> {
        if !matches!(status, 250 | 354 | 400..=599) {
            return Err(INVALID.into());
        }
        let mut fixture: Fixture = if body.is_empty() {
            Fixture::default()
        } else {
            serde_json::from_str(body).map_err(|_| INVALID)?
        };
        let capabilities = std::mem::take(&mut fixture.capabilities);
        Ok(Self {
            peer: Peer::Check(status, fixture),
            capabilities,
            failed: Arc::default(),
        })
    }

    pub(in super::super) fn check(&self) -> bool {
        matches!(self.peer, Peer::Check(..))
    }

    pub(in super::super) async fn control(&mut self, verb: &str) -> Result<Value, String> {
        if let Peer::Server(server) = &mut self.peer {
            let response = server
                .command(format!("{verb}\r\n"))
                .await
                .map_err(|_| FAILED)?;
            if !response.has_code(if verb == "QUIT" { 221 } else { 250 }) {
                return Err(FAILED.into());
            }
        }
        Ok(Value::Null)
    }

    pub(in super::super) async fn command(
        &mut self,
        verb: String,
        argument: Option<String>,
    ) -> Result<Value, String> {
        let verb = verb.to_ascii_uppercase();
        if !verb.starts_with(|c: char| c.is_ascii_alphabetic())
            || !verb.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || matches!(
                verb.as_str(),
                "HELO"
                    | "EHLO"
                    | "LHLO"
                    | "AUTH"
                    | "STARTTLS"
                    | "MAIL"
                    | "SEND"
                    | "SOML"
                    | "SAML"
                    | "RCPT"
                    | "DATA"
                    | "BDAT"
                    | "BURL"
                    | "TURN"
                    | "ATRN"
                    | "QUIT"
                    | "XCLIENT"
                    | "XFORWARD"
            )
        {
            return Err(INVALID.into());
        }
        let line = match argument {
            None => verb,
            Some(value) => format!("{verb} {value}"),
        };
        field(&line, 510)?;
        let (code, lines) = match &mut self.peer {
            Peer::Check(_, fixture) => (250, fixture.command_lines.clone()),
            Peer::Server(server) => match server.command(format!("{line}\r\n")).await {
                Ok(reply) if (200..300).contains(&u16::from(reply.code())) => (
                    u16::from(reply.code()),
                    reply.message().map(str::to_owned).collect(),
                ),
                Err(error) => (u16::from(error.status().ok_or(UNCERTAIN)?), vec![]),
                _ => return Err(UNCERTAIN.into()),
            },
        };
        Ok(json!({"code":code,"lines":lines}))
    }

    pub(super) async fn submit(
        &mut self,
        envelope: Envelope,
        message: Message<impl Iterator<Item = Vec<u8>>>,
        size: u64,
    ) -> Result<Value, String> {
        let commands = envelope.commands(
            &self.capabilities,
            size,
            message.eight_bit,
            message.utf8_headers,
        )?;
        if let Peer::Server(server) = &mut self.peer
            && !server
                .command(format!("{}\r\n", commands.mail))
                .await
                .map_err(|_| FAILED)?
                .has_code(250)
        {
            return Err(FAILED.into());
        }
        let mut recipients = Vec::new();
        let mut count = 0;
        for (index, (address, line)) in commands.recipients.iter().enumerate() {
            let code = match &mut self.peer {
                Peer::Check(_, fixture) => {
                    fixture.recipient_codes.get(index).copied().unwrap_or(250)
                }
                Peer::Server(server) => match server.command(format!("{line}\r\n")).await {
                    Ok(reply) => u16::from(reply.code()),
                    Err(error) => u16::from(error.status().ok_or(FAILED)?),
                },
            };
            match code {
                250..=252 => count += 1,
                421 => return Err(FAILED.into()),
                400..=599 => (),
                _ => return Err(FAILED.into()),
            }
            recipients.push(json!({"address":address,"code":code}));
        }
        let accepted = count > 0 && (envelope.allow_partial || count == recipients.len());
        if !accepted {
            self.control("RSET").await?;
        } else {
            match &mut self.peer {
                Peer::Check(250, _) => (),
                Peer::Check(354, _) => return Err(UNCERTAIN.into()),
                Peer::Check(_, _) => return Err(FAILED.into()),
                Peer::Server(server) => {
                    if !server
                        .command(Data)
                        .await
                        .map_err(|_| FAILED)?
                        .has_code(354)
                    {
                        return Err(FAILED.into());
                    }
                    deliver(server, message).await?;
                }
            }
        }
        Ok(json!({"accepted":accepted,"recipients":recipients}))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Guarded;
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::time::timeout;

    #[tokio::test]
    async fn reuses_one_transport_resets_before_partial_delivery_and_never_replays_a_lost_reply() {
        let (client, server) = tokio::io::duplex(8192);
        let wire = async {
            let mut socket = BufReader::new(server);
            socket.write_all(b"220 example.test\r\n").await.unwrap();
            let mut greeting = String::new();
            socket.read_line(&mut greeting).await.unwrap();
            assert!(greeting.starts_with("EHLO "));
            socket
                .write_all(b"250-example.test\r\n250 DSN\r\n")
                .await
                .unwrap();
            for (command, response) in [
                ("XINFO STATUS", "250-ready\r\n250 online"),
                ("MAIL FROM:<> RET=HDRS ENVID=job+2B1 X-KEY=one", "250 OK"),
                (
                    "RCPT TO:<a@example.test> NOTIFY=FAILURE,DELAY ORCPT=rfc822;a+2Btag@example.test X-FLAG",
                    "250 OK",
                ),
                ("RCPT TO:<b@example.test> NOTIFY=NEVER", "550 refused"),
                ("RSET", "250 reset"),
                ("MAIL FROM:<> RET=HDRS ENVID=job+2B1 X-KEY=one", "250 OK"),
                (
                    "RCPT TO:<a@example.test> NOTIFY=FAILURE,DELAY ORCPT=rfc822;a+2Btag@example.test X-FLAG",
                    "250 OK",
                ),
                ("RCPT TO:<b@example.test> NOTIFY=NEVER", "550 refused"),
                ("DATA", "354 go"),
            ] {
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(line, format!("{command}\r\n"));
                socket
                    .write_all(format!("{response}\r\n").as_bytes())
                    .await
                    .unwrap();
            }
            for expected in ["Subject: hi", "", "..test", "."] {
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(line, format!("{expected}\r\n"));
            }
            socket.shutdown().await.unwrap();
            let mut extra = String::new();
            assert_eq!(socket.read_line(&mut extra).await.unwrap(), 0);
        };
        let submit = async {
            let failed = Arc::<AtomicBool>::default();
            let transport = Guarded::new(client, "127.0.0.1:465".parse().unwrap(), failed.clone());
            let connection = AsyncSmtpConnection::connect_with_transport(
                Box::new(transport),
                &ClientId::default(),
            )
            .await
            .unwrap();
            let mut session = Session {
                peer: Peer::Server(Box::new(connection)),
                capabilities: vec!["DSN".into()],
                failed,
            };
            let reply = session
                .command("xinfo".into(), Some("STATUS".into()))
                .await
                .unwrap();
            assert_eq!(reply, json!({"code":250,"lines":["ready","online"]}));
            for partial in [false, true] {
                let envelope=serde_json::from_value(json!({
                    "from":null, "returnContent":"HDRS","envelopeId":"job+1","allowPartial":partial,
                    "parameters":[{"name":"X-KEY","value":"one"}],
                    "to":[{"address":"a@example.test","notify":["FAILURE","DELAY"],"originalRecipient":"a+tag@example.test","parameters":[{"name":"X-FLAG"}]},
                    {"address":"b@example.test","notify":"NEVER"}]
                })).unwrap();
                let message = Message {
                    chunks: std::iter::once(b"Subject: hi\r\n\r\n.test".to_vec()),
                    eight_bit: false,
                    utf8_headers: false,
                    failed: session.failed.clone(),
                };
                let result = session.submit(envelope, message, 22).await;
                if partial {
                    assert_eq!(result.unwrap_err(), UNCERTAIN);
                } else {
                    assert_eq!(result.unwrap()["accepted"], false);
                }
            }
        };
        timeout(Duration::from_secs(5), async { tokio::join!(wire, submit) })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn rejects_transaction_commands_injection_and_unavailable_dsn() {
        let mut session = Session::fixture(250, "").unwrap();
        for verb in [
            "DaTa",
            "BDAT",
            "AUTH",
            "STARTTLS",
            "RCPT",
            "MAIL FROM:<>",
            "X\r\nQUIT",
        ] {
            assert_eq!(
                session.command(verb.into(), None).await.unwrap_err(),
                INVALID
            );
        }
        assert_eq!(
            session
                .command("X".into(), Some("a\r\nDATA".into()))
                .await
                .unwrap_err(),
            INVALID
        );
        let envelope: Envelope = serde_json::from_value(
            json!({"from":null,"to":["a@example.test"],"returnContent":"FULL"}),
        )
        .unwrap();
        assert_eq!(
            envelope.commands(&[], 12, false, false).err().unwrap(),
            FAILED
        );
        for param in [
            json!({"name":"X-Opt","value":"\r\nDATA"}),
            json!({"name":"RET","value":"FULL"}),
            json!({"name":"X","value":"a b"}),
        ] {
            let envelope: Envelope = serde_json::from_value(
                json!({"from":null,"to":["a@example.test"],"parameters":[param]}),
            )
            .unwrap();
            assert_eq!(
                envelope.commands(&[], 12, false, false).err().unwrap(),
                INVALID
            );
        }
    }
}
