use postgres::{Row, Transaction};
use situate_sync_protocol::{
    DeviceRecord, EntryReceipt, Error as ProtocolError, OperationBinding, PairingAction,
    PairingAdmissionContext, PairingCancellationReceipt, PairingContext, PairingLogRequest,
    PairingMailbox, PairingRequest, PairingResponse, PairingRole, PairingView, RecoveryLogPage,
    ReservationRejection, Scope, SessionIdentity, SignedEntry, Transition, UuidV4,
};

use crate::{
    Digest, Error, Result, Session, Store,
    genesis::OrdinaryReservation,
    read_digest,
    v1_recovery::{PublishedCopy, page, proof_time},
    v1_restart::copy_text,
};

const ADMISSION: i16 = 1;
const CANCELLATION: i16 = 34;
const PENDING: &str = "v1 pairing attempt";
const EVIDENCE: &str = "v1 pairing evidence";

impl Store {
    pub fn v1_pairing(
        &mut self,
        session: &Session,
        request: &PairingRequest,
    ) -> Result<PairingResponse> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = PairingCopy::load(&mut tx, session, request.scope, namespace)?;
        let reply = copy.handle(&mut tx, request);
        finish(tx, reply)
    }

    pub fn read_v1_pairing_log(
        &mut self,
        session: &Session,
        request: PairingLogRequest,
    ) -> Result<(PairingView, RecoveryLogPage)> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = PairingCopy::load(&mut tx, session, request.scope(), namespace)?;
        let reply = copy.candidate_page(&mut tx, request);
        finish(tx, reply)
    }

    pub fn expire_pairing_batch(&mut self) -> Result<()> {
        let mut tx = self.write_with_timeout(Some("1s"))?;
        if let Some(now) = proof_time(&mut tx)? {
            tx.execute(
                "WITH expired AS (
                    SELECT copy_id, id FROM v1_pairing_attempts WHERE context IS NOT NULL AND expires_at <= $1
                    ORDER BY expires_at, copy_id, id LIMIT 64
                 ), ended AS (
                    UPDATE v1_pairing_attempts a SET context = NULL FROM expired e
                    WHERE (a.copy_id, a.id) = (e.copy_id, e.id) RETURNING a.copy_id, a.id
                 ) DELETE FROM v1_pairing_phases p USING ended e
                    WHERE (p.copy_id, p.attempt_id) = (e.copy_id, e.id)",
                &[&now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn finish<T>(tx: Transaction<'_>, reply: Result<T>) -> Result<T> {
    // These refusals may carry a clock observation or a durable mailbox invalidation.
    if matches!(
        &reply,
        Ok(_)
            | Err(Error::Denied
                | Error::NotFound
                | Error::Conflict
                | Error::InvalidClock
                | Error::Invalid(_)
                | Error::Capacity(_))
    ) {
        tx.commit()?;
    }
    reply
}

struct PairingCopy<'a> {
    copy: OrdinaryReservation,
    published: PublishedCopy,
    session: &'a Session,
    caller: SessionIdentity,
}

impl<'a> PairingCopy<'a> {
    fn load(
        tx: &mut Transaction<'_>,
        session: &'a Session,
        scope: Scope,
        namespace: Digest,
    ) -> Result<Self> {
        let copy = OrdinaryReservation::load_scoped(tx, session, scope, namespace)?;
        let published = PublishedCopy::load(tx, &copy)?;
        let caller = SessionIdentity {
            account: scope.account,
            device: session.device.parse().map_err(|_| Error::CorruptData)?,
        };
        Ok(Self {
            copy,
            published,
            session,
            caller,
        })
    }

    fn handle(
        mut self,
        tx: &mut Transaction<'_>,
        request: &PairingRequest,
    ) -> Result<PairingResponse> {
        use {PairingAction as A, PairingResponse as R};
        match &request.action {
            A::Open {
                approver,
                recipient,
            } => self.open(tx, *approver, *recipient).map(R::Opened),
            A::Inbox { after, limit } => self.inbox(tx, *after, *limit).map(R::Inbox),
            A::Write {
                attempt,
                phase,
                value,
            } => {
                let (mut mailbox, now) = self.live_mailbox(tx, *attempt)?;
                if let Err(error) =
                    mailbox.record(&self.published.log, self.caller, now, *phase, value.clone())
                {
                    if mailbox.is_poisoned() {
                        self.invalidate_attempt(tx, *attempt)?;
                    }
                    return Err(protocol(error));
                }
                self.ensure_live_time(tx, mailbox.view())?;
                let message = request.encode().map_err(protocol)?;
                tx.execute(
                    "INSERT INTO v1_pairing_phases (copy_id, attempt_id, phase, message)
                     VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
                    &[&self.copy.copy, &&attempt[..], &(*phase as i16), &message],
                )?;
                Ok(R::Written)
            }
            A::Read { attempt, phase } => {
                let (mailbox, _) = self.live_mailbox(tx, *attempt)?;
                let now = self.ensure_live_time(tx, mailbox.view())?;
                let value = mailbox
                    .read(&self.published.log, self.caller, now, *phase)
                    .map_err(protocol)?;
                Ok(R::Phase(value.cloned()))
            }
            A::Cancel { operation, attempt } => {
                let digest = request
                    .cancellation_hash(self.caller.device)
                    .ok_or(Error::CorruptData)?;
                self.cancel(tx, *operation, *attempt, digest)
                    .map(R::Cancellation)
            }
            A::Admit(entry) => self.admit(tx, entry).map(R::Admission),
            A::AdmissionReceipt { operation } => {
                self.admission_receipt(tx, *operation).map(R::Admission)
            }
            A::CancellationReceipt { operation } => Ok(R::Cancellation(
                match self.receipt(tx, CANCELLATION, *operation)? {
                    Some(receipt) => receipt.cancellation(),
                    None => PairingCancellationReceipt::NotRecorded,
                },
            )),
        }
    }

    fn open(
        &self,
        tx: &mut Transaction<'_>,
        approver: UuidV4,
        recipient: DeviceRecord,
    ) -> Result<PairingContext> {
        if recipient.device != self.caller.device {
            return Err(Error::Denied);
        }
        self.published
            .log
            .check_recovery_candidate(&recipient)
            .map_err(protocol)?;
        if self.published.log.device(approver).is_none() {
            return Err(Error::Denied);
        }
        self.require_registered_unfenced(tx, approver)?;
        let now = current_time(tx)?;
        if let Some(row) = tx.query_opt(
            "SELECT id, requester, approver, pin, expires_at, context FROM v1_pairing_attempts
             WHERE copy_id = $1 AND requester = $2 AND context IS NOT NULL",
            &[&self.copy.copy, &self.session.device],
        )? {
            let attempt = Attempt::read(&row)?;
            if attempt.expires > now && attempt.pin == self.published.log.tip().1 {
                let context = attempt.context.ok_or(Error::CorruptData)?;
                if context.recipient != recipient || context.approver.device != approver {
                    return Err(Error::Conflict);
                }
                self.require_current(&context)?;
                return Ok(context);
            }
            self.invalidate_attempt(tx, attempt.id)?;
        }
        let mut id = [0; 32];
        getrandom::fill(&mut id).map_err(|_| Error::RandomUnavailable)?;
        let mailbox = PairingMailbox::open(
            &self.published.log,
            self.caller,
            approver,
            recipient,
            id,
            now,
        )
        .map_err(protocol)?;
        let context = mailbox.view().context;
        let deadline = i64::try_from(context.expires).map_err(|_| Error::InvalidClock)?;
        if tx.execute(
            "INSERT INTO v1_pairing_attempts (copy_id, id, requester, approver, pin, expires_at, context)
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
            &[&self.copy.copy, &&id[..], &self.session.device, &copy_text(approver), &&context.pin[..], &deadline, &context.encode()],
        )? != 1 {
            return Err(Error::Conflict);
        }
        Ok(context)
    }

    fn inbox(
        &self,
        tx: &mut Transaction<'_>,
        after: Option<Digest>,
        limit: u8,
    ) -> Result<Vec<PairingContext>> {
        if !(1..=128).contains(&limit) {
            return Err(Error::Invalid("v1 pairing inbox limit"));
        }
        if self.published.log.device(self.caller.device).is_none() {
            return Err(Error::Denied);
        }
        let now = current_time(tx)? as i64;
        let tip = self.published.log.tip().1;
        let rows = tx.query(
            "SELECT a.id, a.requester, a.approver, a.pin, a.expires_at, a.context
               FROM v1_pairing_attempts a JOIN devices d ON d.id = a.requester AND d.account_id = $2
              WHERE a.copy_id = $1 AND a.approver = $3 AND a.context IS NOT NULL
                AND a.pin = $4 AND a.expires_at > $5 AND ($6::bytea IS NULL OR a.id > $6)
                AND NOT EXISTS (SELECT 1 FROM v1_device_fences f WHERE (f.copy_id, f.device_id) = (a.copy_id, a.requester))
              ORDER BY a.id LIMIT $7",
            &[&self.copy.copy, &self.session.account, &self.session.device, &&tip[..], &now, &after.as_ref().map(|id| &id[..]), &i64::from(limit)],
        )?;
        let mut contexts = Vec::with_capacity(rows.len());
        for row in rows {
            let context = Attempt::read(&row)?.context.ok_or(Error::CorruptData)?;
            self.require_current(&context)?;
            contexts.push(context);
        }
        let now = current_time(tx)?;
        contexts.retain(|context| context.expires > now);
        Ok(contexts)
    }

    fn candidate_page(
        mut self,
        tx: &mut Transaction<'_>,
        request: PairingLogRequest,
    ) -> Result<(PairingView, RecoveryLogPage)> {
        let attempt = self.load_attempt(tx, request.attempt())?;
        if attempt.requester != self.caller.device {
            return Err(Error::Denied);
        }
        let (context, _) = self.require_live_context(tx, attempt)?;
        let view = PairingView {
            scope: self.copy.scope,
            context,
        };
        let page = page(
            self.copy.scope,
            &self.published.log,
            std::mem::take(&mut self.published.entries),
            request.anchor(),
            request.limit().into(),
        )?;
        let now = current_time(tx)?;
        if now >= context.expires {
            self.invalidate_attempt(tx, context.attempt)?;
            return Err(Error::Denied);
        }
        Ok((
            view,
            RecoveryLogPage {
                tip: page.tip.hash,
                entries: page.entries,
            },
        ))
    }

    fn live_mailbox(&self, tx: &mut Transaction<'_>, id: Digest) -> Result<(PairingMailbox, u64)> {
        let attempt = self.load_attempt(tx, id)?;
        if self.caller.device != attempt.requester && self.caller.device != attempt.approver {
            return Err(Error::Denied);
        }
        let (context, now) = self.require_live_context(tx, attempt)?;
        let view = PairingView {
            scope: self.copy.scope,
            context,
        };
        Ok((self.mailbox(tx, view, now)?, now))
    }

    fn require_live_context(
        &self,
        tx: &mut Transaction<'_>,
        attempt: Attempt,
    ) -> Result<(PairingContext, u64)> {
        let context = attempt.context.ok_or(Error::Denied)?;
        let view = PairingView {
            scope: self.copy.scope,
            context,
        };
        let now = self.ensure_live_time(tx, &view)?;
        self.require_current(&context)?;
        self.require_peers(tx, &context)?;
        Ok((context, now))
    }

    fn ensure_live_time(&self, tx: &mut Transaction<'_>, view: &PairingView) -> Result<u64> {
        let now = current_time(tx)?;
        if now >= view.context.expires {
            self.invalidate_attempt(tx, view.context.attempt)?;
            return Err(Error::Denied);
        }
        Ok(now)
    }

    fn require_current(&self, context: &PairingContext) -> Result<()> {
        self.published
            .log
            .check_pairing_view(&PairingView {
                scope: self.copy.scope,
                context: *context,
            })
            .map_err(protocol)
    }

    fn require_peers(&self, tx: &mut Transaction<'_>, context: &PairingContext) -> Result<()> {
        let other = if context.recipient.device == self.caller.device {
            context.approver.device
        } else {
            context.recipient.device
        };
        self.require_registered_unfenced(tx, other)
    }

    fn require_registered_unfenced(&self, tx: &mut Transaction<'_>, device: UuidV4) -> Result<()> {
        if !tx.query_one(
            "SELECT EXISTS (SELECT 1 FROM devices d WHERE d.id = $1 AND d.account_id = $2
               AND NOT EXISTS (SELECT 1 FROM v1_device_fences f WHERE f.copy_id = $3 AND f.device_id = d.id))",
            &[&copy_text(device), &self.session.account, &self.copy.copy],
        )?.try_get::<_, bool>(0)? {
            return Err(Error::Denied);
        }
        Ok(())
    }

    fn mailbox(
        &self,
        tx: &mut Transaction<'_>,
        view: PairingView,
        now: u64,
    ) -> Result<PairingMailbox> {
        let mut mailbox = PairingMailbox::new(view).map_err(|_| Error::CorruptData)?;
        for row in tx.query(
            "SELECT phase, message FROM v1_pairing_phases WHERE copy_id = $1 AND attempt_id = $2 ORDER BY phase",
            &[&self.copy.copy, &&view.context.attempt[..]],
        )? {
            let request = PairingRequest::decode(row.try_get(1)?).map_err(|_| Error::CorruptData)?;
            let PairingAction::Write { attempt, phase, value } = request.action else { return Err(Error::CorruptData) };
            if request.scope != view.scope || attempt != view.context.attempt || phase as i16 != row.try_get::<_, i16>(0)? {
                return Err(Error::CorruptData);
            }
            let device = match phase.sender() {
                PairingRole::Approver => view.context.approver.device,
                PairingRole::Recipient => view.context.recipient.device,
            };
            let sender = SessionIdentity { device, ..self.caller };
            mailbox.record(&self.published.log, sender, now, phase, value).map_err(|_| Error::CorruptData)?;
        }
        Ok(mailbox)
    }

    fn load_attempt(&self, tx: &mut Transaction<'_>, id: Digest) -> Result<Attempt> {
        let row = tx.query_opt(
            "SELECT id, requester, approver, pin, expires_at, context FROM v1_pairing_attempts WHERE copy_id = $1 AND id = $2",
            &[&self.copy.copy, &&id[..]],
        )?.ok_or(Error::Denied)?;
        Attempt::read(&row)
    }

    fn invalidate_attempt(&self, tx: &mut Transaction<'_>, id: Digest) -> Result<()> {
        tx.execute(
            "WITH ended AS (UPDATE v1_pairing_attempts SET context = NULL WHERE copy_id = $1 AND id = $2
                 AND context IS NOT NULL RETURNING copy_id, id)
             DELETE FROM v1_pairing_phases p USING ended e WHERE (p.copy_id, p.attempt_id) = (e.copy_id, e.id)",
            &[&self.copy.copy, &&id[..]],
        )?;
        Ok(())
    }

    fn cancel(
        &self,
        tx: &mut Transaction<'_>,
        operation: Digest,
        id: Digest,
        digest: Digest,
    ) -> Result<PairingCancellationReceipt> {
        if let Some(receipt) = self.receipt(tx, CANCELLATION, operation)? {
            receipt.require_exact(digest)?;
            return Ok(receipt.cancellation());
        }
        let attempt = self.load_attempt(tx, id)?;
        if self.caller.device != attempt.requester && self.caller.device != attempt.approver {
            return Err(Error::Denied);
        }
        if self.published.entries.iter().any(|(entry, _)| {
            matches!(&entry.body().transition, Transition::PairingAdmission { approval, .. }
                if approval.context().attempt == id)
        }) {
            return Err(Error::Denied);
        }
        let now = current_time(tx)?;
        let reason = if attempt.context.is_none() || now >= attempt.expires {
            Some(ReservationRejection::UnusableProof)
        } else if attempt.pin != self.published.log.tip().1 {
            Some(ReservationRejection::StaleState)
        } else {
            None
        };
        self.invalidate_attempt(tx, id)?;
        let receipt = SavedReceipt { digest, reason };
        self.save_receipt(tx, CANCELLATION, operation, receipt)?;
        Ok(receipt.cancellation())
    }

    fn admit(&mut self, tx: &mut Transaction<'_>, entry: &SignedEntry) -> Result<EntryReceipt> {
        let Transition::PairingAdmission {
            counter,
            previous,
            approval,
            ..
        } = &entry.body().transition
        else {
            return Err(Error::Invalid(EVIDENCE));
        };
        let context = approval.context();
        if entry.body().actor != self.caller.device
            || context.recipient.device != self.caller.device
        {
            return Err(Error::Denied);
        }
        let digest = entry.hash(&self.copy.scope);
        let operation = entry.body().operation;
        if let Some(saved) = self.committed(operation) {
            return if saved == entry {
                Ok(EntryReceipt::Committed { entry_hash: digest })
            } else {
                Err(Error::Conflict)
            };
        }
        if let Some(receipt) = self.receipt(tx, ADMISSION, operation)? {
            receipt.require_exact(digest)?;
            return Ok(EntryReceipt::Rejected(
                receipt.reason.ok_or(Error::CorruptData)?,
            ));
        }
        if self.published.log.device(self.caller.device).is_some() {
            return Err(Error::Denied);
        }
        let attempt = self.load_attempt(tx, context.attempt)?;
        if attempt.requester != self.caller.device
            || attempt.approver != context.approver.device
            || attempt.pin != context.pin
            || attempt.expires != context.expires
            || attempt.context.is_some_and(|stored| stored != *context)
        {
            return Err(Error::Denied);
        }
        let now = current_time(tx)?;
        let reason = if *previous != self.published.log.tip().1 {
            Some(ReservationRejection::StaleState)
        } else if attempt.context.is_none() || now >= attempt.expires {
            Some(ReservationRejection::UnusableProof)
        } else {
            None
        };
        if let Some(reason) = reason {
            self.published.verify_at(entry, None, *previous, EVIDENCE)?;
            return self.reject_admission(tx, context.attempt, operation, digest, reason);
        }
        self.require_peers(tx, context)?;
        let view = PairingView {
            scope: self.copy.scope,
            context: *context,
        };
        self.require_current(context)?;
        let mailbox = self.mailbox(tx, view, now)?;
        self.published.require_following_slot()?;
        self.published
            .log
            .admit_pairing(
                entry,
                PairingAdmissionContext {
                    caller: self.caller,
                    operation: OperationBinding::Unused,
                    pending_mailbox: &mailbox,
                    now,
                    // Scoped loading denies superseded copies and fences; this store does not implement cuts.
                    copy_current: true,
                    cut_open: false,
                    candidate_eligible: true,
                    approver_unfenced: true,
                },
            )
            .map_err(protocol)?;
        if current_time(tx)? >= context.expires {
            return self.reject_admission(
                tx,
                context.attempt,
                operation,
                digest,
                ReservationRejection::UnusableProof,
            );
        }
        let counter = i64::try_from(counter.get()).map_err(|_| Error::CorruptData)?;
        let deadline = i64::try_from(context.expires).map_err(|_| Error::CorruptData)?;
        let mut admission = tx.transaction()?;
        admission.execute(
            "INSERT INTO v1_pairing_admissions (copy_id, counter, device_id, attempt_id, operation, entry_hash, entry)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &[&self.copy.copy, &counter, &self.session.device, &&context.attempt[..], &&operation[..], &&digest[..], &entry.encode()],
        )?;
        crate::v1_restart::invalidate_for_changed_tip(&mut admission, &self.copy.copy)?;
        invalidate_pairing(&mut admission, Some(&self.copy.copy))?;
        admission.execute(
            "DELETE FROM v1_recovery_challenges WHERE copy_id = $1",
            &[&self.copy.copy],
        )?;
        let observed = proof_time(&mut admission)?;
        if observed.is_some_and(|now| now < deadline) {
            admission.commit()?;
            return Ok(EntryReceipt::Committed { entry_hash: digest });
        }
        admission.rollback()?;
        // Keep the clock observation even when the admission writes are rolled back.
        if let Some(now) = observed {
            tx.execute(
                "UPDATE v1_deployment SET clock_floor = $1 WHERE id = 1",
                &[&now],
            )?;
        } else {
            tx.execute("DELETE FROM v1_recovery_challenges", &[])?;
            invalidate_pairing(tx, None)?;
        }
        self.reject_admission(
            tx,
            context.attempt,
            operation,
            digest,
            ReservationRejection::UnusableProof,
        )
    }

    fn reject_admission(
        &self,
        tx: &mut Transaction<'_>,
        attempt: Digest,
        operation: Digest,
        digest: Digest,
        reason: ReservationRejection,
    ) -> Result<EntryReceipt> {
        self.invalidate_attempt(tx, attempt)?;
        self.save_receipt(
            tx,
            ADMISSION,
            operation,
            SavedReceipt {
                digest,
                reason: Some(reason),
            },
        )?;
        Ok(EntryReceipt::Rejected(reason))
    }

    fn committed(&self, operation: Digest) -> Option<&SignedEntry> {
        self.published
            .entries
            .iter()
            .map(|(entry, _)| entry)
            .find(|entry| {
                matches!(entry.body().transition, Transition::PairingAdmission { .. })
                    && entry.body().actor == self.caller.device
                    && entry.body().operation == operation
            })
    }

    fn admission_receipt(
        &self,
        tx: &mut Transaction<'_>,
        operation: Digest,
    ) -> Result<EntryReceipt> {
        if let Some(entry) = self.committed(operation) {
            return Ok(EntryReceipt::Committed {
                entry_hash: entry.hash(&self.copy.scope),
            });
        }
        Ok(match self.receipt(tx, ADMISSION, operation)? {
            Some(receipt) => EntryReceipt::Rejected(receipt.reason.ok_or(Error::CorruptData)?),
            None => EntryReceipt::NotRecorded,
        })
    }

    fn receipt(
        &self,
        tx: &mut Transaction<'_>,
        action: i16,
        operation: Digest,
    ) -> Result<Option<SavedReceipt>> {
        tx.query_opt(
            "SELECT input_digest, rejection FROM v1_pairing_receipts WHERE copy_id = $1 AND device_id = $2 AND action = $3 AND operation = $4",
            &[&self.copy.copy, &self.session.device, &action, &&operation[..]],
        )?.map(|row| SavedReceipt::read(&row)).transpose()
    }

    fn save_receipt(
        &self,
        tx: &mut Transaction<'_>,
        action: i16,
        operation: Digest,
        receipt: SavedReceipt,
    ) -> Result<()> {
        tx.execute(
            "INSERT INTO v1_pairing_receipts (copy_id, device_id, action, operation, input_digest, rejection)
             VALUES ($1, $2, $3, $4, $5, $6)",
            &[&self.copy.copy, &self.session.device, &action, &&operation[..], &&receipt.digest[..], &receipt.reason.map(|reason| reason as i16)],
        )?;
        Ok(())
    }
}

struct Attempt {
    id: Digest,
    requester: UuidV4,
    approver: UuidV4,
    pin: Digest,
    expires: u64,
    context: Option<PairingContext>,
}

impl Attempt {
    fn read(row: &Row) -> Result<Self> {
        let result = Self {
            id: read_digest(row, 0)?,
            requester: row
                .try_get::<_, &str>(1)?
                .parse()
                .map_err(|_| Error::CorruptData)?,
            approver: row
                .try_get::<_, &str>(2)?
                .parse()
                .map_err(|_| Error::CorruptData)?,
            pin: read_digest(row, 3)?,
            expires: u64::try_from(row.try_get::<_, i64>(4)?).map_err(|_| Error::CorruptData)?,
            context: row
                .try_get::<_, Option<&[u8]>>(5)?
                .map(PairingContext::decode)
                .transpose()
                .map_err(|_| Error::CorruptData)?,
        };
        if result.context.is_some_and(|context| {
            context.attempt != result.id
                || context.pin != result.pin
                || context.expires != result.expires
                || context.approver.device != result.approver
                || context.recipient.device != result.requester
        }) {
            return Err(Error::CorruptData);
        }
        Ok(result)
    }
}

#[derive(Clone, Copy)]
struct SavedReceipt {
    digest: Digest,
    reason: Option<ReservationRejection>,
}

impl SavedReceipt {
    fn read(row: &Row) -> Result<Self> {
        let reason = match row.try_get::<_, Option<i16>>(1)? {
            None => None,
            Some(0) => Some(ReservationRejection::StaleState),
            Some(1) => Some(ReservationRejection::UnusableProof),
            _ => return Err(Error::CorruptData),
        };
        Ok(Self {
            digest: read_digest(row, 0)?,
            reason,
        })
    }

    fn require_exact(self, digest: Digest) -> Result<()> {
        if self.digest != digest {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn cancellation(self) -> PairingCancellationReceipt {
        self.reason.map_or(
            PairingCancellationReceipt::Committed,
            PairingCancellationReceipt::Rejected,
        )
    }
}

fn current_time(tx: &mut Transaction<'_>) -> Result<u64> {
    proof_time(tx)?
        .map(|now| u64::try_from(now).map_err(|_| Error::InvalidClock))
        .transpose()?
        .ok_or(Error::InvalidClock)
}

pub(crate) fn invalidate_pairing(tx: &mut Transaction<'_>, copy: Option<&str>) -> Result<()> {
    tx.execute(
        "WITH ended AS (UPDATE v1_pairing_attempts SET context = NULL
                 WHERE context IS NOT NULL AND ($1::text IS NULL OR copy_id = $1) RETURNING copy_id, id)
         DELETE FROM v1_pairing_phases p USING ended e WHERE (p.copy_id, p.attempt_id) = (e.copy_id, e.id)",
        &[&copy],
    )?;
    Ok(())
}

fn protocol(error: ProtocolError) -> Error {
    match error {
        ProtocolError::PairingRoleMismatch
        | ProtocolError::PairingStopped
        | ProtocolError::InvalidSigner
        | ProtocolError::DuplicatePairingAttempt => Error::Denied,
        ProtocolError::PairingPhaseConflict => Error::Conflict,
        ProtocolError::LogCapacityExceeded => Error::Capacity(PENDING),
        _ => Error::Invalid(EVIDENCE),
    }
}
