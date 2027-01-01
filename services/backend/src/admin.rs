mod details;
mod tokens;
pub use tokens::{ReportAccess, TokenAction, TokenOwner, TokenResponse};
#[cfg(all(test, feature = "postgres-tests"))]
mod tests;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use postgres::Transaction;
use serde::Serialize;
use situate_sync_protocol::canonical_account_email;
use uuid::Uuid;

use crate::{Error, Result, Store, sync::quota::account_usage};

const PAGE_SIZE: usize = 25;
const FETCH: i64 = PAGE_SIZE as i64 + 1;

#[derive(Serialize)]
pub struct Page<T> {
    items: Vec<T>,
    next: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSummary {
    id: String,
    received_at: u64,
    app_version: String,
    platform: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    id: String,
    received_at: u64,
    description: String,
    details: details::Details,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSummary {
    id: String,
    masked_email: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    id: String,
    email: String,
    devices: i64,
    sessions: i64,
    active_copies: i64,
    used_bytes: i64,
    staged_bytes: i64,
    limit_bytes: i64,
}

fn cursor<const N: usize>(value: &str) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    if value.len() != (N * 8).div_ceil(6)
        || URL_SAFE_NO_PAD.decode_slice(value, &mut bytes) != Ok(N)
    {
        return Err(Error::Invalid("cursor"));
    }
    Ok(bytes)
}

fn report_position(value: &str) -> Result<(SystemTime, String)> {
    let bytes = cursor::<24>(value)?;
    let (time, id) = bytes
        .split_first_chunk::<8>()
        .ok_or(Error::Invalid("cursor"))?;
    let micros = u64::from_be_bytes(*time);
    if micros > i64::MAX as u64 {
        return Err(Error::Invalid("cursor"));
    }
    let timestamp = UNIX_EPOCH
        .checked_add(Duration::from_micros(micros))
        .ok_or(Error::Invalid("cursor"))?;
    let id = Uuid::from_slice(id).map_err(|_| Error::Invalid("cursor"))?;
    Ok((timestamp, id.to_string()))
}

fn received_micros(time: SystemTime) -> Result<u64> {
    time.duration_since(UNIX_EPOCH)
        .map_err(|_| Error::CorruptData)?
        .as_micros()
        .try_into()
        .map_err(|_| Error::CorruptData)
}

fn mask(email: &str) -> String {
    if let Some((local, domain)) = email.rsplit_once('@')
        && let Some(first) = local.chars().next()
        && first.len_utf8() < local.len()
    {
        return format!("{first}***@{domain}");
    }
    "***".to_owned()
}

impl Store {
    fn admin_read(&mut self) -> Result<Transaction<'_>> {
        let mut tx = self.read()?;
        tx.batch_execute("SET LOCAL statement_timeout = '2s'")?;
        Ok(tx)
    }

    pub fn admin_reports(
        &mut self,
        access: ReportAccess,
        after: Option<&str>,
    ) -> Result<Page<ReportSummary>> {
        let (time, id) = after.map(report_position).transpose()?.unzip();
        let rows = self.report_read(access)?.query(
            "SELECT id::text, received_at, (details->'appVersion')::text, (details->'platform')::text
             FROM diagnostics.reports
             WHERE received_at >= now() - interval '30 days'
               AND ($1::timestamptz IS NULL OR (received_at, id) < ($1, $2::text::uuid))
             ORDER BY received_at DESC, id DESC LIMIT $3",
            &[&time, &id, &FETCH],
        )?;
        let mut items = Vec::new();
        let mut next = None;
        for row in rows.iter().take(PAGE_SIZE) {
            let id: String = row.try_get(0)?;
            let micros = received_micros(row.try_get(1)?)?;
            if items.len() + 1 == PAGE_SIZE && rows.len() > PAGE_SIZE {
                let uuid = Uuid::parse_str(&id).map_err(|_| Error::CorruptData)?;
                next = Some(
                    URL_SAFE_NO_PAD
                        .encode([micros.to_be_bytes().as_slice(), uuid.as_bytes()].concat()),
                );
            }
            items.push(ReportSummary {
                id,
                received_at: micros / 1000,
                app_version: serde_json::from_str(row.try_get(2)?)
                    .map_err(|_| Error::CorruptData)?,
                platform: serde_json::from_str(row.try_get(3)?).map_err(|_| Error::CorruptData)?,
            });
        }
        Ok(Page { items, next })
    }

    pub fn admin_report(&mut self, access: ReportAccess, id: &str) -> Result<Report> {
        let id = Uuid::try_parse(id)
            .map_err(|_| Error::Invalid("report ID"))?
            .to_string();
        let row = self
            .report_read(access)?
            .query_opt(
                "SELECT received_at, description, details::text FROM diagnostics.reports
                 WHERE id = $1::text::uuid AND received_at >= now() - interval '30 days'",
                &[&id],
            )?
            .ok_or(Error::NotFound)?;
        Ok(Report {
            id,
            received_at: received_micros(row.try_get(0)?)? / 1000,
            description: row.try_get(1)?,
            details: serde_json::from_str(row.try_get(2)?).map_err(|_| Error::CorruptData)?,
        })
    }

    pub fn admin_accounts(&mut self, after: Option<&str>) -> Result<Page<AccountSummary>> {
        let start = after
            .map(cursor)
            .transpose()?
            .map(Uuid::from_bytes)
            .map(|id| id.to_string());
        let rows = self.admin_read()?.query(
            "SELECT id, email FROM accounts WHERE id > $1 ORDER BY id LIMIT $2",
            &[&start.unwrap_or_default(), &FETCH],
        )?;
        let items = rows
            .iter()
            .take(PAGE_SIZE)
            .map(|row| {
                Ok(AccountSummary {
                    id: row.try_get(0)?,
                    masked_email: mask(row.try_get(1)?),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next = if rows.len() > PAGE_SIZE {
            let id = Uuid::parse_str(&items[PAGE_SIZE - 1].id).map_err(|_| Error::CorruptData)?;
            Some(URL_SAFE_NO_PAD.encode(id.as_bytes()))
        } else {
            None
        };
        Ok(Page { items, next })
    }

    pub fn admin_account(&mut self, query: &str) -> Result<Account> {
        let query = canonical_account_email(query).ok_or(Error::Invalid("account query"))?;
        let (id, email) = match Uuid::try_parse(&query) {
            Ok(id) => (Some(id.to_string()), None),
            Err(_) if query.parse::<lettre::Address>().is_ok() => (None, Some(query)),
            Err(_) => return Err(Error::Invalid("account query")),
        };
        let limit_bytes = self.limits.account_bytes;
        let mut tx = self.admin_read()?;
        let row = tx.query_opt(
            "SELECT a.id, a.email,
                    (SELECT count(*) FROM devices WHERE account_id = a.id),
                    (SELECT count(*) FROM sessions WHERE account_id = a.id),
                    (SELECT count(*) FROM workspaces w JOIN workspace_log p USING (copy_id)
                     WHERE w.account_id = a.id AND NOT w.deleted AND p.counter = 1
                       AND NOT EXISTS (SELECT 1 FROM restarts r
                                       WHERE r.old_copy_id = w.copy_id AND r.entry_hash IS NOT NULL))
             FROM accounts a WHERE a.id = $1 OR a.email = $2",
            &[&id, &email],
        )?.ok_or(Error::NotFound)?;
        let id: String = row.try_get(0)?;
        let (used_bytes, staged_bytes) = account_usage(&mut tx, &id, None)?;
        Ok(Account {
            id,
            email: row.try_get(1)?,
            devices: row.try_get(2)?,
            sessions: row.try_get(3)?,
            active_copies: row.try_get(4)?,
            used_bytes,
            staged_bytes,
            limit_bytes,
        })
    }
}
