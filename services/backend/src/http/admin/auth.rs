use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    time::Duration,
};

use sha2::{Digest as _, Sha256};
use situate_backend::{
    Digest, RollingBudget,
    account::{AdminCode, Secret},
};
use tokio::time::Instant;

use super::Failure;
use situate_backend::admin::{ReportAccess, TokenOwner};

pub(super) const SESSION_SECONDS: u64 = 30 * 60;
pub(super) const MAX_REQUESTS: usize = 256;
pub(super) const REQUESTS: RollingBudget = RollingBudget {
    kind: "staff_requests",
    window: AdminCode::WINDOW,
    total: MAX_REQUESTS,
    per_source: 20,
    per_recipient: AdminCode::ADDRESS_LIMIT,
    cooldown: AdminCode::COOLDOWN,
};
pub(super) const GUESSES: RollingBudget = RollingBudget {
    kind: "staff_guesses",
    window: AdminCode::LIFETIME,
    total: 300,
    per_source: 30,
    per_recipient: 15,
    cooldown: Duration::ZERO,
};

pub(super) const REPORT_READS: RollingBudget = RollingBudget {
    kind: "staff_report_reads",
    window: Duration::from_secs(60),
    total: 600,
    per_source: 120,
    per_recipient: 60,
    cooldown: Duration::ZERO,
};

pub(super) fn report_digest(bearer: Option<&str>) -> Option<Digest> {
    bearer
        .filter(|value| {
            value
                .strip_prefix("sreport_")
                .is_some_and(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .map(|value| Sha256::digest(value.as_bytes()).into())
}

pub(super) fn recipient(email: &str) -> Digest {
    Sha256::digest(email.as_bytes()).into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Right {
    Reports,
    Accounts,
}

pub(super) struct Staff {
    pub email: String,
    pub rights: &'static [Right],
}

pub(super) struct Auth {
    staff: Staff,
    key: [u8; 32],
    requests: Budget,
    guesses: Budget,
    owner: TokenOwner,
    report_reads: Budget,
    challenges: HashMap<String, Challenge>,
    session: Option<Session>,
}

struct Session {
    digest: Digest,
    expires: Instant,
}

struct Challenge {
    recipient: Digest,
    code: AdminCode,
    expires: Instant,
    remaining: i64,
    delivered: bool,
}

pub(super) struct Delivery {
    pub id: String,
    pub email: String,
    pub code: Secret,
}

impl Auth {
    pub fn new(staff: Staff, key: [u8; 32]) -> Self {
        Self {
            owner: TokenOwner::for_staff(&key, &staff.email),
            staff,
            key,
            requests: Budget::new(REQUESTS),
            guesses: Budget::new(GUESSES),
            report_reads: Budget::new(REPORT_READS),
            challenges: HashMap::new(),
            session: None,
        }
    }

    pub fn request(&mut self, source: IpAddr, email: String) -> Result<Delivery, Failure> {
        let now = Instant::now();
        let recipient = recipient(&email);
        self.requests.spend(now, source, Some(recipient))?;
        let (code, secret) =
            AdminCode::issue(&self.key, &email).map_err(|_| Failure::Unavailable)?;
        let id = code.id();
        // A request alone says nothing about whether a replacement can be sent.
        self.challenges.retain(|_, old| old.expires > now);
        self.challenges.insert(
            id.clone(),
            Challenge {
                recipient,
                code,
                expires: now + AdminCode::LIFETIME,
                remaining: AdminCode::ATTEMPTS,
                delivered: false,
            },
        );
        Ok(Delivery {
            id,
            email,
            code: secret,
        })
    }

    pub fn pending(&self, delivery: &Delivery) -> bool {
        self.staff.email == delivery.email
            && self.challenges.get(&delivery.id).is_some_and(|challenge| {
                challenge.expires > Instant::now() && challenge.remaining > 0
            })
    }

    pub fn delivered(&mut self, id: &str) {
        let Some(sent) = self.challenges.get(id) else {
            return;
        };
        let recipient = sent.recipient;
        if self.challenges.values().any(|other| {
            other.recipient == recipient && other.delivered && other.expires > sent.expires
        }) {
            return;
        }
        for (key, challenge) in &mut self.challenges {
            if challenge.recipient == recipient {
                challenge.delivered = key == id;
            }
        }
    }

    pub fn guess_recipient(&self, id: &str) -> Option<Digest> {
        self.challenges
            .get(id)
            .filter(|c| c.expires > Instant::now())
            .map(|c| c.recipient)
    }

    pub fn verify(
        &mut self,
        source: IpAddr,
        id: &str,
        previous: Option<&str>,
        code: &str,
    ) -> Result<String, Failure> {
        let now = Instant::now();
        // Only a browser holding both challenge IDs can use the earlier delivery after
        // a resend. Check exactly one verifier, with its original deadline and attempts.
        let id = previous
            .filter(|prior| {
                let Some(current) = self.challenges.get(id) else {
                    return false;
                };
                self.challenges.get(*prior).is_some_and(|old| {
                    !current.delivered
                        && old.delivered
                        && old.recipient == current.recipient
                        && now < old.expires
                        && old.expires < current.expires
                })
            })
            .unwrap_or(id);
        let challenge = self.challenges.get_mut(id).filter(|c| c.expires > now);
        self.guesses
            .spend(now, source, challenge.as_ref().map(|c| c.recipient))?;
        let challenge = challenge.ok_or(Failure::Unauthorized)?;
        if challenge.remaining == 0 {
            return Err(Failure::Unauthorized);
        }
        challenge.remaining -= 1;
        let valid = challenge.code.matches(&self.key, &self.staff.email, code);
        if !valid || !challenge.delivered {
            return Err(Failure::Unauthorized);
        }
        let recipient = challenge.recipient;
        self.challenges
            .retain(|_, entry| entry.recipient != recipient);
        let mut token = [0; 32];
        getrandom::fill(&mut token).map_err(|_| Failure::Unavailable)?;
        let token = hex::encode(token);
        self.session = Some(Session {
            digest: Sha256::digest(token.as_bytes()).into(),
            expires: now + Duration::from_secs(SESSION_SECONDS),
        });
        Ok(token)
    }

    pub fn authorize(&self, token: &str, right: Option<Right>) -> Result<u64, Failure> {
        let now = Instant::now();
        let digest: Digest = Sha256::digest(token.as_bytes()).into();
        let session = self
            .session
            .as_ref()
            .filter(|s| s.expires > now && s.digest == digest)
            .ok_or(Failure::Unauthorized)?;
        if right.is_some_and(|required| !self.staff.rights.contains(&required)) {
            return Err(Failure::Forbidden);
        }
        Ok((session.expires - now).as_secs_f64().ceil() as u64)
    }

    pub fn token_owner(&self, cookie: &str) -> Result<TokenOwner, Failure> {
        self.authorize(cookie, Some(Right::Reports))?;
        Ok(self.owner)
    }

    pub fn report_access(
        &mut self,
        source: IpAddr,
        digest: Option<Digest>,
    ) -> Result<ReportAccess, Failure> {
        self.report_reads.spend(Instant::now(), source, digest)?;
        if !self.staff.rights.contains(&Right::Reports) {
            return Err(Failure::Forbidden);
        }
        Ok(ReportAccess::Bearer {
            owner: self.owner,
            digest: digest.ok_or(Failure::Unauthorized)?,
        })
    }

    pub fn logout(&mut self, token: &str) {
        if self.authorize(token, None).is_ok() {
            self.session = None;
        }
    }
}

struct Attempt {
    at: Instant,
    source: IpAddr,
    recipient: Option<Digest>,
}

// The global limit also bounds memory, even with a different source and address on every request.
struct Budget {
    attempts: VecDeque<Attempt>,
    limits: RollingBudget,
}

impl Budget {
    fn new(limits: RollingBudget) -> Self {
        Self {
            attempts: VecDeque::new(),
            limits,
        }
    }

    fn spend(
        &mut self,
        now: Instant,
        source: IpAddr,
        recipient: Option<Digest>,
    ) -> Result<(), Failure> {
        let limits = self.limits;
        while self
            .attempts
            .front()
            .is_some_and(|a| a.at + limits.window <= now)
        {
            self.attempts.pop_front();
        }
        let mut next = now;
        if self.attempts.len() >= limits.total {
            next = self.attempts[0].at + limits.window;
        }
        let latest = self.attempts.iter().rev();
        if let Some(a) = latest
            .clone()
            .filter(|a| a.source == source)
            .nth(limits.per_source - 1)
        {
            next = next.max(a.at + limits.window);
        }
        if recipient.is_some() {
            let mut same = latest.filter(|a| a.recipient == recipient);
            if let Some(a) = same.clone().next() {
                next = next.max(a.at + limits.cooldown);
            }
            if let Some(a) = same.nth(limits.per_recipient - 1) {
                next = next.max(a.at + limits.window);
            }
        }
        if next > now {
            return Err(Failure::Throttled((next - now).as_secs_f64().ceil() as u64));
        }
        self.attempts.push_back(Attempt {
            at: now,
            source,
            recipient,
        });
        Ok(())
    }
}
