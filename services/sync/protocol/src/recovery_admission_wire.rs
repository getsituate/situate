use crate::cbor::{self, Decoder};
use crate::{EntryReceipt, Error, Id, ReservationRejection, Scope, SignedEntry, Transition};

const ADMIT_RECOVERY: u64 = 2;
const READ_RECEIPT: u64 = 51;

// The entry has fixed-width byte strings and at most five u64 fields.
pub const MAX_RECOVERY_ADMISSION_REQUEST_BYTES: usize = 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryAdmissionRequest {
    scope: Scope,
    form: Form,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Form {
    Admit(Box<SignedEntry>),
    ReadReceipt(Id),
}

impl RecoveryAdmissionRequest {
    pub fn admit(scope: Scope, entry: SignedEntry) -> Result<Self, Error> {
        if !matches!(
            entry.body().transition,
            Transition::RecoveryAdmission { .. }
        ) {
            return Err(Error::UnsupportedEntryKind);
        }
        Ok(Self {
            scope,
            form: Form::Admit(Box::new(entry)),
        })
    }

    pub fn read_receipt(scope: Scope, operation: Id) -> Self {
        Self {
            scope,
            form: Form::ReadReceipt(operation),
        }
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn operation(&self) -> Id {
        match &self.form {
            Form::Admit(entry) => entry.body().operation,
            Form::ReadReceipt(operation) => *operation,
        }
    }

    pub fn entry(&self) -> Option<&SignedEntry> {
        match &self.form {
            Form::Admit(entry) => Some(entry),
            Form::ReadReceipt(_) => None,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope, self.action());
        cbor::array(&mut out, 2);
        match &self.form {
            Form::Admit(entry) => {
                out.extend(entry.encode());
                cbor::array(&mut out, 0);
            }
            Form::ReadReceipt(operation) => {
                cbor::uint(&mut out, ADMIT_RECOVERY);
                cbor::bytes(&mut out, operation);
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_RECOVERY_ADMISSION_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        input.array(2)?;
        let form = match action {
            ADMIT_RECOVERY => {
                let entry = SignedEntry::read(&mut input, Some(ADMIT_RECOVERY))?;
                input.array(0)?;
                Form::Admit(Box::new(entry))
            }
            READ_RECEIPT if input.uint()? == ADMIT_RECOVERY => {
                Form::ReadReceipt(input.bytes_fixed()?)
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(Self { scope, form })
    }

    pub fn encode_receipt(&self, receipt: EntryReceipt) -> Result<Vec<u8>, Error> {
        self.check_receipt(receipt)?;
        let mut out = cbor::record_envelope(self.scope, self.action());
        receipt.write(&mut out);
        Ok(out)
    }

    pub fn decode_receipt(&self, bytes: &[u8]) -> Result<EntryReceipt, Error> {
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (self.scope, self.action()) {
            return Err(Error::InvalidCbor);
        }
        let receipt = EntryReceipt::read(&mut input)?;
        input.finish()?;
        self.check_receipt(receipt)?;
        Ok(receipt)
    }

    fn action(&self) -> u64 {
        match self.form {
            Form::Admit(_) => ADMIT_RECOVERY,
            Form::ReadReceipt(_) => READ_RECEIPT,
        }
    }

    fn check_receipt(&self, receipt: EntryReceipt) -> Result<(), Error> {
        match (self.entry(), receipt) {
            (Some(_), EntryReceipt::Rejected(ReservationRejection::UnusableProof)) => Ok(()),
            (_, EntryReceipt::Rejected(_)) => Err(Error::InvalidCbor),
            (Some(entry), _) => receipt.check_submission(entry, &self.scope),
            (None, _) => Ok(()),
        }
    }
}
