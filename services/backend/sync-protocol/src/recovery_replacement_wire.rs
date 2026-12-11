use crate::cbor::{self, Decoder};
use crate::{
    EntryReceipt, Error, Id, RECOVERY_CIPHERTEXT_BYTES, RecoveryAttachment, RecoveryRecord, Scope,
    SignedEntry, Transition,
};

const REPLACE_RECOVERY: u64 = 3;
const READ_RECEIPT: u64 = 51;

pub const MAX_RECOVERY_REPLACEMENT_REQUEST_BYTES: usize = 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryReplacementRequest {
    scope: Scope,
    form: Form,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Form {
    Submit(Box<Submission>),
    ReadReceipt(Id),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Submission {
    entry: SignedEntry,
    record: RecoveryRecord,
    ciphertext: [u8; RECOVERY_CIPHERTEXT_BYTES],
}

impl Submission {
    fn attachment(&self) -> RecoveryAttachment<'_> {
        RecoveryAttachment {
            record: self.record,
            ciphertext: &self.ciphertext,
        }
    }
}

impl RecoveryReplacementRequest {
    pub fn submit(
        scope: Scope,
        entry: SignedEntry,
        attachment: RecoveryAttachment<'_>,
    ) -> Result<Self, Error> {
        let Transition::RecoveryReplacement { record_hash, .. } = entry.body().transition else {
            return Err(Error::UnsupportedEntryKind);
        };
        if record_hash != attachment.record.hash(&scope) {
            return Err(Error::InvalidRecord);
        }
        attachment.verify_ciphertext(&scope)?;
        Ok(Self {
            scope,
            form: Form::Submit(Box::new(Submission {
                entry,
                record: attachment.record,
                ciphertext: *attachment.ciphertext,
            })),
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
            Form::Submit(submission) => submission.entry.body().operation,
            Form::ReadReceipt(operation) => *operation,
        }
    }

    pub fn submission(&self) -> Option<(&SignedEntry, RecoveryAttachment<'_>)> {
        let Form::Submit(submission) = &self.form else {
            return None;
        };
        Some((&submission.entry, submission.attachment()))
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope, self.action());
        cbor::array(&mut out, 2);
        match &self.form {
            Form::Submit(submission) => {
                out.extend(submission.entry.encode());
                out.extend(submission.attachment().encode());
            }
            Form::ReadReceipt(operation) => {
                cbor::uint(&mut out, REPLACE_RECOVERY);
                cbor::bytes(&mut out, operation);
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_RECOVERY_REPLACEMENT_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        input.array(2)?;
        let request = match action {
            REPLACE_RECOVERY => Self::submit(
                scope,
                SignedEntry::read(&mut input, Some(REPLACE_RECOVERY))?,
                RecoveryAttachment::read(&mut input)?,
            )?,
            READ_RECEIPT if input.uint()? == REPLACE_RECOVERY => {
                Self::read_receipt(scope, input.bytes_fixed()?)
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(request)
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
            Form::Submit(_) => REPLACE_RECOVERY,
            Form::ReadReceipt(_) => READ_RECEIPT,
        }
    }

    fn check_receipt(&self, receipt: EntryReceipt) -> Result<(), Error> {
        if let Some((entry, _)) = self.submission() {
            receipt.check_submission(entry, &self.scope)?;
        }
        Ok(())
    }
}
