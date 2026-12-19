use situate_sync_protocol::{
    MAX_PUBLICATION_REQUEST_BYTES, RestartReceipt, RestartRequest, RestartVerificationReply,
    RestartVerificationRequest, Transition,
};

use super::{RecordError, Records, unconfirmed};

const MAX_RESTART_REPLY_BYTES: usize = 256;

impl Records<'_> {
    pub(in crate::sync_account) async fn restart(
        &self,
        request: &RestartRequest,
    ) -> Result<RestartReceipt, RecordError> {
        self.post_restart_packet(request, request.encode()).await
    }

    pub(in crate::sync_account) async fn post_restart_packet(
        &self,
        request: &RestartRequest,
        bytes: Vec<u8>,
    ) -> Result<RestartReceipt, RecordError> {
        let mutation = !matches!(request, RestartRequest::ReadReceipt { .. });
        if let RestartRequest::Cutover {
            scope,
            successor,
            entry,
            ..
        } = request
            && (*successor == scope.copy
                || !matches!(
                    entry.body().transition,
                    Transition::Publication { counter, .. } if counter.get() == 1
                ))
        {
            return Err(RecordError::InvalidInput);
        }
        if bytes.len() > MAX_PUBLICATION_REQUEST_BYTES || bytes != request.encode() {
            return Err(RecordError::InvalidInput);
        }
        let reply = self
            .post(
                request.scope().service,
                bytes,
                mutation,
                MAX_RESTART_REPLY_BYTES,
            )
            .await?;
        request
            .decode_receipt(&reply)
            .map_err(|_| unconfirmed(mutation))
    }

    pub(in crate::sync_account) async fn restart_verification(
        &self,
        request: &RestartVerificationRequest,
    ) -> Result<RestartVerificationReply, RecordError> {
        let mutation = !matches!(request, RestartVerificationRequest::Status(_));
        let bytes = request.encode().map_err(|_| RecordError::InvalidInput)?;
        let reply = self
            .post(
                request.scope().service,
                bytes,
                mutation,
                MAX_RESTART_REPLY_BYTES,
            )
            .await?;
        RestartVerificationReply::decode(request, &reply).map_err(|_| unconfirmed(mutation))
    }
}
