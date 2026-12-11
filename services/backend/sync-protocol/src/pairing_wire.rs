use sha2::{Digest as _, Sha256};

use crate::{
    DeviceRecord, Digest, EntryReceipt, Error, Id, PairingContext, PairingEnvelope, PairingRole,
    PairingView, RecoveryLogPage, RecoveryLogRequest, ReservationRejection, Scope, SignedEntry,
    Transition, UuidV4,
    cbor::{self, Decoder},
};

const ADMIT: u64 = 1;
const CANCEL: u64 = 34;
const LOG: u64 = 41;
const OPEN: u64 = 45;
const INBOX: u64 = 46;
const WRITE: u64 = 47;
const READ: u64 = 48;
const RECEIPT: u64 = 51;
const MAX_LIMIT: u8 = 128;
const MAX_INBOX_BYTES: usize = 40 * 1024;
pub const MAX_PAIRING_REQUEST_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum PairingPhase {
    ApproverCommitment = 0,
    RecipientCommitment = 1,
    ApproverSalt = 2,
    RecipientSalt = 3,
    Confirmation = 4,
    Grant = 5,
}

impl PairingPhase {
    pub fn sender(self) -> PairingRole {
        match self {
            Self::ApproverCommitment | Self::ApproverSalt | Self::Grant => PairingRole::Approver,
            Self::RecipientCommitment | Self::RecipientSalt | Self::Confirmation => {
                PairingRole::Recipient
            }
        }
    }

    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        match input.uint()? {
            0 => Ok(Self::ApproverCommitment),
            1 => Ok(Self::RecipientCommitment),
            2 => Ok(Self::ApproverSalt),
            3 => Ok(Self::RecipientSalt),
            4 => Ok(Self::Confirmation),
            5 => Ok(Self::Grant),
            _ => Err(Error::InvalidCbor),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PairingValue {
    Commitment(Digest),
    Salt(Digest),
    Confirmation([u8; 64]),
    Grant(Box<PairingEnvelope>),
}

impl PairingValue {
    fn write(&self, out: &mut Vec<u8>, phase: PairingPhase, attempt: Id) -> Result<(), Error> {
        use PairingPhase as P;
        match (phase, self) {
            (P::ApproverCommitment | P::RecipientCommitment, Self::Commitment(value))
            | (P::ApproverSalt | P::RecipientSalt, Self::Salt(value)) => cbor::bytes(out, value),
            (P::Confirmation, Self::Confirmation(value)) => cbor::bytes(out, value),
            (P::Grant, Self::Grant(envelope))
                if envelope.approval().context().attempt == attempt =>
            {
                envelope.write(out)
            }
            _ => return Err(Error::PairingViewMismatch),
        }
        Ok(())
    }

    fn read(input: &mut Decoder<'_>, phase: PairingPhase, attempt: Id) -> Result<Self, Error> {
        use PairingPhase as P;
        Ok(match phase {
            P::ApproverCommitment | P::RecipientCommitment => {
                Self::Commitment(input.bytes_fixed()?)
            }
            P::ApproverSalt | P::RecipientSalt => Self::Salt(input.bytes_fixed()?),
            P::Confirmation => Self::Confirmation(input.bytes_fixed()?),
            P::Grant => {
                let envelope = PairingEnvelope::read(input)?;
                if envelope.approval().context().attempt != attempt {
                    return Err(Error::PairingViewMismatch);
                }
                Self::Grant(Box::new(envelope))
            }
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PairingAction {
    Admit(Box<SignedEntry>),
    Cancel {
        operation: Id,
        attempt: Id,
    },
    Open {
        approver: UuidV4,
        recipient: DeviceRecord,
    },
    Inbox {
        after: Option<Id>,
        limit: u8,
    },
    Write {
        attempt: Id,
        phase: PairingPhase,
        value: PairingValue,
    },
    Read {
        attempt: Id,
        phase: PairingPhase,
    },
    AdmissionReceipt {
        operation: Id,
    },
    CancellationReceipt {
        operation: Id,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairingRequest {
    pub scope: Scope,
    pub action: PairingAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingCancellationReceipt {
    Committed,
    Rejected(ReservationRejection),
    NotRecorded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PairingResponse {
    Admission(EntryReceipt),
    Cancellation(PairingCancellationReceipt),
    Opened(PairingContext),
    Inbox(Vec<PairingContext>),
    Written,
    Phase(Option<PairingValue>),
}

impl PairingRequest {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        use PairingAction as A;
        let mut out = cbor::record_envelope(self.scope, self.action_number());
        match &self.action {
            A::Admit(entry) => {
                if !matches!(entry.body().transition, Transition::PairingAdmission { .. }) {
                    return Err(Error::UnsupportedEntryKind);
                }
                cbor::array(&mut out, 2);
                out.extend(entry.encode());
                cbor::array(&mut out, 0);
            }
            A::Cancel { operation, attempt } => {
                cbor::array(&mut out, 2);
                cbor::bytes(&mut out, operation);
                write_attempt_argument(&mut out, attempt);
            }
            A::Open {
                approver,
                recipient,
            } => {
                cbor::array(&mut out, 2);
                cbor::bytes(&mut out, approver.as_bytes());
                recipient.write(&mut out);
            }
            A::Inbox { after, limit } => {
                check_limit(*limit)?;
                cbor::array(&mut out, 2);
                write_optional_id(&mut out, *after);
                cbor::uint(&mut out, u64::from(*limit));
            }
            A::Write {
                attempt,
                phase,
                value,
            } => {
                cbor::array(&mut out, 3);
                cbor::bytes(&mut out, attempt);
                cbor::uint(&mut out, *phase as u64);
                value.write(&mut out, *phase, *attempt)?;
            }
            A::Read { attempt, phase } => {
                cbor::array(&mut out, 2);
                cbor::bytes(&mut out, attempt);
                cbor::uint(&mut out, *phase as u64);
            }
            A::AdmissionReceipt { operation } | A::CancellationReceipt { operation } => {
                cbor::array(&mut out, 2);
                cbor::uint(
                    &mut out,
                    if matches!(self.action, A::AdmissionReceipt { .. }) {
                        ADMIT
                    } else {
                        CANCEL
                    },
                );
                cbor::bytes(&mut out, operation);
            }
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PAIRING_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        use PairingAction as A;
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        input.array(if action == WRITE { 3 } else { 2 })?;
        let action = match action {
            ADMIT => {
                let entry = SignedEntry::read(&mut input, Some(ADMIT))?;
                input.array(0)?;
                A::Admit(Box::new(entry))
            }
            CANCEL => {
                let operation = input.bytes_fixed()?;
                input.array(1)?;
                A::Cancel {
                    operation,
                    attempt: input.bytes_fixed()?,
                }
            }
            OPEN => A::Open {
                approver: UuidV4::from_bytes(input.bytes_fixed()?)?,
                recipient: DeviceRecord::read(&mut input)?,
            },
            INBOX => A::Inbox {
                after: read_optional_id(&mut input)?,
                limit: read_limit(&mut input)?,
            },
            WRITE => {
                let attempt = input.bytes_fixed()?;
                let phase = PairingPhase::read(&mut input)?;
                let value = PairingValue::read(&mut input, phase, attempt)?;
                A::Write {
                    attempt,
                    phase,
                    value,
                }
            }
            READ => A::Read {
                attempt: input.bytes_fixed()?,
                phase: PairingPhase::read(&mut input)?,
            },
            RECEIPT => match input.uint()? {
                ADMIT => A::AdmissionReceipt {
                    operation: input.bytes_fixed()?,
                },
                CANCEL => A::CancellationReceipt {
                    operation: input.bytes_fixed()?,
                },
                _ => return Err(Error::InvalidCbor),
            },
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(Self { scope, action })
    }

    pub fn action_number(&self) -> u64 {
        use PairingAction as A;
        match self.action {
            A::Admit(_) => ADMIT,
            A::Cancel { .. } => CANCEL,
            A::Open { .. } => OPEN,
            A::Inbox { .. } => INBOX,
            A::Write { .. } => WRITE,
            A::Read { .. } => READ,
            A::AdmissionReceipt { .. } | A::CancellationReceipt { .. } => RECEIPT,
        }
    }

    /// The caller comes from the authenticated session, not the carrier.
    pub fn cancellation_hash(&self, caller: UuidV4) -> Option<Digest> {
        let PairingAction::Cancel { operation, attempt } = self.action else {
            return None;
        };
        let mut out = cbor::binding(23, &self.scope);
        cbor::array(&mut out, 4);
        cbor::uint(&mut out, CANCEL);
        cbor::bytes(&mut out, caller.as_bytes());
        cbor::bytes(&mut out, &operation);
        write_attempt_argument(&mut out, &attempt);
        Some(Sha256::digest(out).into())
    }

    pub fn encode_response(&self, response: &PairingResponse) -> Result<Vec<u8>, Error> {
        self.check_response(response)?;
        use PairingResponse as R;
        let mut out = cbor::record_envelope(self.scope, self.action_number());
        match response {
            R::Admission(receipt) => receipt.write(&mut out),
            R::Cancellation(receipt) => receipt.write(&mut out),
            R::Opened(context) => context.write(&mut out),
            R::Inbox(contexts) => {
                cbor::array(&mut out, contexts.len() as u64);
                for context in contexts {
                    context.write(&mut out);
                }
            }
            R::Written | R::Phase(None) => cbor::array(&mut out, 0),
            R::Phase(Some(value)) => {
                let PairingAction::Read { phase, attempt } = self.action else {
                    return Err(Error::InvalidCbor);
                };
                cbor::array(&mut out, 1);
                value.write(&mut out, phase, attempt)?;
            }
        }
        Ok(out)
    }

    pub fn decode_response(&self, bytes: &[u8]) -> Result<PairingResponse, Error> {
        let max = if matches!(self.action, PairingAction::Inbox { .. }) {
            MAX_INBOX_BYTES
        } else {
            MAX_PAIRING_REQUEST_BYTES
        };
        if bytes.len() > max {
            return Err(Error::InvalidLength);
        }
        use {PairingAction as A, PairingResponse as R};
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (self.scope, self.action_number()) {
            return Err(Error::InvalidCbor);
        }
        let response = match self.action {
            A::Admit(_) | A::AdmissionReceipt { .. } => {
                R::Admission(EntryReceipt::read(&mut input)?)
            }
            A::Cancel { .. } | A::CancellationReceipt { .. } => {
                R::Cancellation(PairingCancellationReceipt::read(&mut input)?)
            }
            A::Open { .. } => R::Opened(PairingContext::read(&mut input)?),
            A::Inbox { limit, .. } => {
                check_limit(limit)?;
                let count = input.array_len()?;
                if count > u64::from(limit) {
                    return Err(Error::InvalidLength);
                }
                let contexts = (0..count)
                    .map(|_| PairingContext::read(&mut input))
                    .collect::<Result<_, _>>()?;
                R::Inbox(contexts)
            }
            A::Write { .. } => {
                input.array(0)?;
                R::Written
            }
            A::Read { phase, attempt } => R::Phase(match input.array_len()? {
                0 => None,
                1 => Some(PairingValue::read(&mut input, phase, attempt)?),
                _ => return Err(Error::InvalidCbor),
            }),
        };
        input.finish()?;
        self.check_response(&response)?;
        Ok(response)
    }

    fn check_response(&self, response: &PairingResponse) -> Result<(), Error> {
        use {PairingAction as A, PairingResponse as R};
        match (&self.action, response) {
            (A::Admit(entry), R::Admission(receipt)) => {
                receipt.check_submission(entry, &self.scope)
            }
            (A::Cancel { .. }, R::Cancellation(PairingCancellationReceipt::NotRecorded)) => {
                Err(Error::InvalidCbor)
            }
            (A::CancellationReceipt { .. } | A::Cancel { .. }, R::Cancellation(_))
            | (A::AdmissionReceipt { .. }, R::Admission(_))
            | (A::Write { .. }, R::Written)
            | (A::Read { .. }, R::Phase(_)) => Ok(()),
            (
                A::Open {
                    approver,
                    recipient,
                },
                R::Opened(context),
            ) if context.approver.device == *approver && context.recipient == *recipient => Ok(()),
            (A::Inbox { after, limit }, R::Inbox(contexts)) => {
                check_limit(*limit)?;
                if contexts.len() > usize::from(*limit) {
                    return Err(Error::InvalidLength);
                }
                let mut previous = *after;
                for context in contexts {
                    if previous.is_some_and(|id| id >= context.attempt) {
                        return Err(Error::InvalidCbor);
                    }
                    previous = Some(context.attempt);
                }
                Ok(())
            }
            _ => Err(Error::InvalidCbor),
        }
    }
}

impl PairingCancellationReceipt {
    fn write(self, out: &mut Vec<u8>) {
        match self {
            Self::Committed => {
                cbor::array(out, 2);
                cbor::uint(out, 0);
                cbor::null(out);
            }
            Self::Rejected(reason) => {
                cbor::array(out, 2);
                cbor::uint(out, 1);
                reason.write(out);
            }
            Self::NotRecorded => {
                cbor::array(out, 1);
                cbor::uint(out, 2);
            }
        }
    }

    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        match (input.array_len()?, input.uint()?) {
            (2, 0) if input.consume_null() => Ok(Self::Committed),
            (2, 1) => Ok(Self::Rejected(ReservationRejection::read(input)?)),
            (1, 2) => Ok(Self::NotRecorded),
            _ => Err(Error::InvalidCbor),
        }
    }
}

/// Action 41, purpose 0. Only the exact attempt's fixed tip is a valid response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingLogRequest {
    page: RecoveryLogRequest,
    attempt: Id,
}

impl PairingLogRequest {
    pub fn new(
        scope: Scope,
        anchor: Option<Digest>,
        limit: u8,
        attempt: Id,
    ) -> Result<Self, Error> {
        Ok(Self {
            page: RecoveryLogRequest::new(scope, anchor, limit, None)?,
            attempt,
        })
    }

    pub fn scope(self) -> Scope {
        self.page.scope()
    }
    pub fn anchor(self) -> Option<Digest> {
        self.page.anchor()
    }
    pub fn limit(self) -> u8 {
        self.page.limit()
    }
    pub fn attempt(self) -> Id {
        self.attempt
    }

    pub fn encode(self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope(), LOG);
        cbor::array(&mut out, 4);
        write_optional_id(&mut out, self.anchor());
        cbor::uint(&mut out, u64::from(self.limit()));
        cbor::uint(&mut out, 0);
        cbor::bytes(&mut out, &self.attempt);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        if action != LOG {
            return Err(Error::InvalidCbor);
        }
        input.array(4)?;
        let anchor = read_optional_id(&mut input)?;
        let limit = read_limit(&mut input)?;
        if input.uint()? != 0 {
            return Err(Error::InvalidCbor);
        }
        let attempt = input.bytes_fixed()?;
        input.finish()?;
        Self::new(scope, anchor, limit, attempt)
    }

    pub fn encode_page(self, view: &PairingView, page: &RecoveryLogPage) -> Result<Vec<u8>, Error> {
        if page.tip != self.fixed_tip(view)? {
            return Err(Error::PinMismatch);
        }
        page.encode(self.page)
    }

    pub fn decode_page(self, view: &PairingView, bytes: &[u8]) -> Result<RecoveryLogPage, Error> {
        let expected_tip = self.fixed_tip(view)?;
        RecoveryLogPage::decode_at_tip(self.page, bytes, Some(expected_tip))
    }

    fn fixed_tip(self, view: &PairingView) -> Result<Digest, Error> {
        if self.scope() != view.scope || self.attempt != view.context.attempt {
            return Err(Error::PairingViewMismatch);
        }
        Ok(view.context.pin)
    }
}

fn write_attempt_argument(out: &mut Vec<u8>, attempt: &Id) {
    cbor::array(out, 1);
    cbor::bytes(out, attempt);
}

fn write_optional_id(out: &mut Vec<u8>, id: Option<Id>) {
    if let Some(id) = id {
        cbor::bytes(out, &id)
    } else {
        cbor::null(out)
    }
}

fn read_optional_id(input: &mut Decoder<'_>) -> Result<Option<Id>, Error> {
    if input.consume_null() {
        Ok(None)
    } else {
        Ok(Some(input.bytes_fixed()?))
    }
}

fn check_limit(limit: u8) -> Result<(), Error> {
    if (1..=MAX_LIMIT).contains(&limit) {
        Ok(())
    } else {
        Err(Error::InvalidLength)
    }
}

fn read_limit(input: &mut Decoder<'_>) -> Result<u8, Error> {
    let limit = u8::try_from(input.uint()?).map_err(|_| Error::InvalidLength)?;
    check_limit(limit)?;
    Ok(limit)
}
