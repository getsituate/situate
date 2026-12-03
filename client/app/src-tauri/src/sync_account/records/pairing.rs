use situate_sync_protocol::{
    EntryReceipt, MAX_PAIRING_REQUEST_BYTES, MAX_RECOVERY_LOG_BYTES, PairingAction,
    PairingLogRequest, PairingRequest, PairingResponse, PairingView, RecoveryLogPage,
};

use super::{RecordError, Records, unconfirmed};

const MAX_INBOX_BYTES: usize = 40 * 1024;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Pairing is not exposed through IPC.")
)]
impl Records<'_> {
    pub(in crate::sync_account) async fn pairing(
        &self,
        request: &PairingRequest,
    ) -> Result<PairingResponse, RecordError> {
        let (mutation, limit) = match request.action {
            PairingAction::Admit(_) => return Err(RecordError::InvalidInput),
            PairingAction::Inbox { .. } => (false, MAX_INBOX_BYTES),
            PairingAction::Open { .. }
            | PairingAction::Write { .. }
            | PairingAction::Cancel { .. } => (true, MAX_PAIRING_REQUEST_BYTES),
            _ => (false, MAX_PAIRING_REQUEST_BYTES),
        };
        let packet = request.encode().map_err(|_| RecordError::InvalidInput)?;
        self.exchange_pairing(request, packet, mutation, limit)
            .await
    }

    /// Only dispatch the exact packet saved to the admission journal.
    pub(in crate::sync_account) async fn post_pairing_admission(
        &self,
        request: &PairingRequest,
        packet: &[u8],
    ) -> Result<EntryReceipt, RecordError> {
        if !matches!(request.action, PairingAction::Admit(_))
            || request.encode().map_err(|_| RecordError::InvalidInput)? != packet
        {
            return Err(RecordError::InvalidInput);
        }
        match self
            .exchange_pairing(request, packet.to_vec(), true, MAX_PAIRING_REQUEST_BYTES)
            .await?
        {
            PairingResponse::Admission(receipt) => Ok(receipt),
            _ => Err(RecordError::Indeterminate),
        }
    }

    pub(in crate::sync_account) async fn read_pairing_log(
        &self,
        request: PairingLogRequest,
        view: &PairingView,
    ) -> Result<RecoveryLogPage, RecordError> {
        if request.scope() != view.scope || request.attempt() != view.context.attempt {
            return Err(RecordError::InvalidInput);
        }
        let bytes = self
            .post(
                request.scope().service,
                request.encode(),
                false,
                MAX_RECOVERY_LOG_BYTES,
            )
            .await?;
        request
            .decode_page(view, &bytes)
            .map_err(|_| RecordError::ReadFailed)
    }

    async fn exchange_pairing(
        &self,
        request: &PairingRequest,
        packet: Vec<u8>,
        mutation: bool,
        limit: usize,
    ) -> Result<PairingResponse, RecordError> {
        let reply = self
            .post(request.scope.service, packet, mutation, limit)
            .await?;
        request
            .decode_response(&reply)
            .map_err(|_| unconfirmed(mutation))
    }
}
