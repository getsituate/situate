use std::io;

use super::PendingMutation;

pub(super) const MAGIC: &[u8; 8] = b"SITSYNP\0";
pub(super) const MAX_GRANT_BYTES: usize = 1024;
const PAIRING_ADMISSION: u8 = 1;

impl PendingMutation {
    /// Keep the sealed envelope beside the exact action 1 packet so a
    /// committed admission can be opened after the service purges its mailbox.
    pub fn with_sealed_pairing_grant(mut self, envelope: Vec<u8>) -> io::Result<Self> {
        if self.key.action != PAIRING_ADMISSION || !(1..=MAX_GRANT_BYTES).contains(&envelope.len())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.sealed_attachment = Some(envelope);
        Ok(self)
    }

    pub fn sealed_pairing_grant(&self) -> Option<&[u8]> {
        if self.key.action == PAIRING_ADMISSION {
            self.sealed_attachment.as_deref()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_mutation_journal::{MutationJournal, MutationKey, Resolution};
    use uuid::Uuid;

    #[test]
    fn reopens_the_exact_packet_and_grant_without_accepting_a_conflicting_replacement() {
        let data = tempfile::tempdir().unwrap();
        let binding = Uuid::new_v4();
        let key = MutationKey {
            action: 1,
            operation: [7; 32],
            service: [8; 32],
            account: Uuid::new_v4(),
            copy: Some(Uuid::new_v4()),
            device: Uuid::new_v4(),
        };
        let request = |byte| {
            PendingMutation::new(binding, key, vec![1, 2, 3])
                .unwrap()
                .with_sealed_pairing_grant(vec![byte; 575])
                .unwrap()
        };
        let journal = MutationJournal::open(data.path(), binding).unwrap();
        journal.prepare(&request(42)).unwrap();
        drop(journal);
        let reopened = MutationJournal::open(data.path(), binding).unwrap();
        let pending = reopened.pending().unwrap().unwrap();
        assert_eq!(pending.body(), &[1, 2, 3]);
        assert_eq!(pending.sealed_pairing_grant(), Some([42; 575].as_slice()));
        assert!(pending.sealed_recovery().is_none());
        assert_eq!(
            reopened.prepare(&request(43)).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        reopened
            .resolve(&pending, Resolution::VerifiedAndPinnedCommit)
            .unwrap();
        assert!(reopened.pending().unwrap().is_none());
        assert!(
            PendingMutation::new(binding, MutationKey { action: 2, ..key }, vec![1])
                .unwrap()
                .with_sealed_pairing_grant(vec![1])
                .is_err()
        );
        assert!(
            PendingMutation::new(binding, key, vec![1])
                .unwrap()
                .with_sealed_pairing_grant(vec![0; MAX_GRANT_BYTES + 1])
                .is_err()
        );
    }
}
