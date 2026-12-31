use hmac::{Hmac, KeyInit, Mac};
use postgres::Transaction;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::received_micros;
use crate::{Digest, Error, Result, Store};

#[derive(Clone, Copy)]
pub struct TokenOwner(Digest);

impl TokenOwner {
    pub fn for_staff(key: &Digest, email: &str) -> Self {
        let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(b"situate-admin/report-owner/v1\0");
        mac.update(email.as_bytes());
        Self(mac.finalize().into_bytes().into())
    }
}

#[derive(Clone, Copy)]
pub enum ReportAccess {
    Browser,
    Bearer { owner: TokenOwner, digest: Digest },
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum TokenAction {
    ListTokens {},
    CreateToken {},
    RevokeToken { id: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenInfo {
    id: String,
    created_at: u64,
    expires_at: u64,
}

#[derive(Serialize)]
struct CreatedToken {
    id: String,
    secret: String,
}

#[derive(Serialize)]
pub struct TokenResponse {
    tokens: Vec<TokenInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created: Option<CreatedToken>,
}

impl Store {
    pub(super) fn report_read(&mut self, access: ReportAccess) -> Result<Transaction<'_>> {
        let mut tx = self.admin_read()?;
        if let ReportAccess::Bearer { owner, digest } = access {
            let id: String = tx
                .query_opt(
                    "SELECT id::text FROM support.report_tokens
                 WHERE owner_digest = $1 AND token_digest = $2 AND expires_at > now()",
                    &[&owner.0.as_slice(), &digest.as_slice()],
                )?
                .ok_or(Error::Denied)?
                .try_get(0)?;
            tracing::Span::current().record("report_key_id", id.as_str());
        }
        Ok(tx)
    }

    pub fn retain_report_tokens(&mut self, owner: Option<TokenOwner>) -> Result<()> {
        let mut tx = self.write_with_timeout(Some("2s"))?;
        tx.execute(
            "DELETE FROM support.report_tokens WHERE expires_at <= now() OR owner_digest IS DISTINCT FROM $1",
            &[&owner.as_ref().map(|value| value.0.as_slice())],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn report_tokens(
        &mut self,
        owner: TokenOwner,
        action: TokenAction,
    ) -> Result<TokenResponse> {
        let owner = owner.0.as_slice();
        let mut tx = match action {
            TokenAction::ListTokens {} => self.admin_read()?,
            _ => self.write_with_timeout(Some("2s"))?,
        };
        let mut created = None;
        match action {
            TokenAction::ListTokens {} => {}
            TokenAction::CreateToken {} => {
                tx.execute(
                    "DELETE FROM support.report_tokens WHERE expires_at <= now()",
                    &[],
                )?;
                let mut random = [0; 32];
                getrandom::fill(&mut random).map_err(|_| Error::RandomUnavailable)?;
                let value = format!("sreport_{}", hex::encode(random));
                let digest: Digest = Sha256::digest(value.as_bytes()).into();
                let id = Uuid::new_v4().to_string();
                if tx.execute(
                    "INSERT INTO support.report_tokens (id, owner_digest, token_digest)
                     SELECT $1::text::uuid, $2, $3 WHERE
                     (SELECT count(*) FROM support.report_tokens WHERE owner_digest = $2) < 16",
                    &[&id, &owner, &digest.as_slice()],
                )? == 0
                {
                    return Err(Error::Capacity("report tokens"));
                }
                tracing::Span::current().record("report_key_id", id.as_str());
                created = Some(CreatedToken { id, secret: value });
            }
            TokenAction::RevokeToken { id } => {
                let id = Uuid::try_parse(&id)
                    .map_err(|_| Error::Invalid("token ID"))?
                    .to_string();
                if tx.execute(
                    "DELETE FROM support.report_tokens WHERE owner_digest = $1 AND id = $2::text::uuid",
                    &[&owner, &id],
                )? != 0 {
                    tracing::Span::current().record("report_key_id", id.as_str());
                }
            }
        }
        let tokens = tx
            .query(
                "SELECT id::text, created_at, expires_at FROM support.report_tokens
             WHERE owner_digest = $1 AND expires_at > now() ORDER BY created_at DESC, id",
                &[&owner],
            )?
            .iter()
            .map(|row| {
                Ok(TokenInfo {
                    id: row.try_get(0)?,
                    created_at: received_micros(row.try_get(1)?)? / 1000,
                    expires_at: received_micros(row.try_get(2)?)? / 1000,
                })
            })
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(TokenResponse { tokens, created })
    }
}
