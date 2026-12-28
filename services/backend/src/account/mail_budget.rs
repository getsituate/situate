use postgres::Transaction;

use super::{
    AccountAuth, CODE_LIFETIME, REQUEST_WINDOW, REQUESTS_PER_ADDRESS, REQUESTS_PER_STORE,
    RESEND_DELAY, STAFF_RESERVE,
};
use crate::Result;

pub(super) enum MailPurpose {
    SignIn,
    Verification,
    Admin,
}

fn domain(email: &str) -> Option<&str> {
    email.rsplit_once('@').map(|(_, domain)| domain)
}

impl AccountAuth {
    pub fn with_admin_mailbox(mut self, email: Option<&str>) -> Self {
        self.staff_domain = email.and_then(domain).map(str::to_owned);
        self
    }

    pub(super) fn spend_email_request(
        &self,
        tx: &mut Transaction<'_>,
        email: &str,
        now: i64,
        purpose: MailPurpose,
    ) -> Result<Option<i64>> {
        // Canonical customer addresses cannot contain tabs. Keep both kinds of charge in
        // the same expiring ledger so older versions still enforce the store ceiling.
        let staff_key = format!("\t{email}");
        let row = tx.query_one(
            "SELECT array_agg(requested_at ORDER BY requested_at DESC)
                        FILTER (WHERE NOT starts_with(email, chr(9))) AS customers,
                    array_agg(requested_at ORDER BY requested_at DESC)
                        FILTER (WHERE email = $1) AS recipient,
                    array_agg(email) FILTER (WHERE starts_with(email, chr(9))) AS staff,
                    max(requested_at) FILTER (WHERE email = $2) AS last_staff_send,
                    (SELECT expires_at FROM email_challenges WHERE email = $1) AS sign_in_expiry
             FROM email_requests",
            &[&email, &staff_key],
        )?;
        let customers = row
            .try_get::<_, Option<Vec<i64>>>("customers")?
            .unwrap_or_default();
        let recipient = row
            .try_get::<_, Option<Vec<i64>>>("recipient")?
            .unwrap_or_default();
        let staff = row
            .try_get::<_, Option<Vec<String>>>("staff")?
            .unwrap_or_default();
        let mut next = now;
        let key = if matches!(purpose, MailPurpose::Admin) {
            // Activation can occur while customer sends from the preceding hour are still live.
            if self.staff_domain.is_none()
                || self.staff_domain.as_deref() != domain(email)
                || staff.len() >= STAFF_RESERVE
                || customers.len() + staff.len() >= REQUESTS_PER_STORE
                || recipient.len() + staff.iter().filter(|key| **key == staff_key).count()
                    >= REQUESTS_PER_ADDRESS
            {
                return Ok(Some(REQUEST_WINDOW));
            }
            if let Some(last) = row.try_get::<_, Option<i64>>("last_staff_send")? {
                next = next.max(last + RESEND_DELAY);
            }
            &staff_key
        } else {
            // Public Retry-After must not depend on which mailbox received a staff code.
            // Retain the partition across a restart or revocation until outstanding charges age out.
            let shared_store = self.staff_domain.is_some() || !staff.is_empty();
            let shared_domain = domain(email).is_some_and(|name| {
                self.staff_domain.as_deref() == Some(name)
                    || staff.iter().any(|key| domain(key) == Some(name))
            });
            for (sends, limit, shared) in [
                (&customers, REQUESTS_PER_STORE, shared_store),
                (&recipient, REQUESTS_PER_ADDRESS, shared_domain),
            ] {
                let available = if shared { limit - STAFF_RESERVE } else { limit };
                if let Some(sent) = sends.get(available - 1) {
                    next = next.max(sent + REQUEST_WINDOW);
                }
            }
            let previous = match purpose {
                MailPurpose::SignIn => row
                    .try_get::<_, Option<i64>>("sign_in_expiry")?
                    .map(|expires| expires - CODE_LIFETIME),
                _ => recipient.first().copied(),
            };
            if let Some(sent) = previous {
                next = next.max(sent + RESEND_DELAY);
            }
            email
        };
        if next > now {
            return Ok(Some(next - now));
        }
        tx.execute(
            "INSERT INTO email_requests (email, requested_at) VALUES ($1, $2)",
            &[&key, &now],
        )?;
        Ok(None)
    }
}
