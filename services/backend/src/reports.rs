use crate::{Error, Result, Store};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    id: String,
    description: String,
    details: Details,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Details {
    app_version: String,
    platform: String,
    platform_version: String,
    architecture: String,
    events: Vec<Event>,
    incidents: Vec<Incident>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Incident {
    occurred_at: u64,
    source: String,
    code: String,
    count: u32,
    app_version: String,
    events: Vec<Event>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Event {
    occurred_at: u64,
    event: String,
    level: String,
    category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    component: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_column: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<String>,
}

fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

impl Event {
    fn valid(&self) -> bool {
        token(&self.event)
            && token(&self.category)
            && matches!(
                self.level.as_str(),
                "error" | "warn" | "info" | "debug" | "trace"
            )
            && [
                &self.action,
                &self.component,
                &self.outcome,
                &self.code,
                &self.error_type,
                &self.stage,
            ]
            .iter()
            .all(|field| field.as_deref().is_none_or(token))
            && self
                .duration_ms
                .is_none_or(|ms| (0.0..=86_400_000.0).contains(&ms))
            && self
                .http_status
                .is_none_or(|status| (100..=599).contains(&status))
    }
}

impl Details {
    fn valid(&self) -> bool {
        [
            &self.app_version,
            &self.platform,
            &self.platform_version,
            &self.architecture,
        ]
        .iter()
        .all(|field| token(field))
            && self.events.len() <= 64
            && self.events.iter().all(Event::valid)
            && self.incidents.len() <= 8
            && self.incidents.iter().all(|incident| {
                token(&incident.source)
                    && token(&incident.code)
                    && token(&incident.app_version)
                    && incident.count > 0
                    && incident.events.len() <= 8
                    && incident.events.iter().all(Event::valid)
            })
    }
}

impl Store {
    pub fn save_report(&mut self, report: Report) -> Result<()> {
        let Report {
            id,
            description,
            details,
        } = report;
        if !Uuid::parse_str(&id)
            .is_ok_and(|uuid| uuid.to_string() == id && uuid.get_version_num() == 4)
            || description.contains('\0')
            || description.chars().count() > 4000
            || !details.valid()
        {
            return Err(Error::Invalid("report"));
        }
        let details = serde_json::to_string(&details).map_err(|_| Error::Invalid("report"))?;
        let mut tx = self.write_with_timeout(Some("2s"))?;
        // A lost response must not duplicate a report or overwrite an earlier submission.
        if let Some(row) = tx.query_opt(
            "SELECT description = $2 AND details = $3::text::jsonb
             FROM diagnostics.reports WHERE id = $1::text::uuid",
            &[&id, &description, &details],
        )? {
            return if row.get(0) {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        if tx
            .query_one("SELECT count(*) >= 10000 FROM diagnostics.reports", &[])?
            .get::<_, bool>(0)
        {
            return Err(Error::Capacity("reports"));
        }
        tx.execute(
            "INSERT INTO diagnostics.reports (id, description, details)
             VALUES ($1::text::uuid, $2, $3::text::jsonb)",
            &[&id, &description, &details],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn expire_reports(&mut self) -> Result<()> {
        let mut tx = self.write_with_timeout(Some("2s"))?;
        tx.execute(
            "DELETE FROM diagnostics.reports WHERE id IN
             (SELECT id FROM diagnostics.reports WHERE received_at < now() - interval '30 days'
              ORDER BY received_at LIMIT 500)",
            &[],
        )?;
        tx.commit()?;
        Ok(())
    }
}
