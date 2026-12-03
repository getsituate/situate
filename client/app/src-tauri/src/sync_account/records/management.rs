use situate_sync_protocol::{
    CopyManagementAction, CopyManagementReply, CopyManagementRequest, Id, ManagementCode,
    RestartVerificationReply, RestartVerificationRequest, Scope, VerificationDeadline,
};

use super::{RecordError, Records, unconfirmed};

const MAX_MANAGEMENT_REPLY_BYTES: usize = 160;

impl Records<'_> {
    pub(in crate::sync_account) async fn request_deletion_code(
        &self,
        scope: Scope,
    ) -> Result<VerificationDeadline, RecordError> {
        let request = CopyManagementRequest::StartDeletion { scope };
        match self
            .management_exchange(request, request.encode(), true)
            .await?
        {
            CopyManagementReply::VerificationIssued(deadline) => Ok(deadline),
            _ => Err(RecordError::Indeterminate),
        }
    }

    pub(in crate::sync_account) async fn check_deletion_code(
        &self,
        scope: Scope,
        transaction: Id,
        code: ManagementCode,
    ) -> Result<(), RecordError> {
        match self
            .restart_verification(&RestartVerificationRequest::Verify {
                scope,
                transaction,
                code,
            })
            .await?
        {
            RestartVerificationReply::Checked => Ok(()),
            _ => Err(RecordError::Indeterminate),
        }
    }

    pub(in crate::sync_account) async fn read_management_receipt(
        &self,
        scope: Scope,
        action: CopyManagementAction,
        operation: Id,
    ) -> Result<CopyManagementReply, RecordError> {
        let request = CopyManagementRequest::ReadReceipt {
            scope,
            action,
            operation,
        };
        self.management_exchange(request, request.encode(), false)
            .await
    }

    pub(in crate::sync_account) async fn post_management_packet(
        &self,
        request: CopyManagementRequest,
        bytes: Vec<u8>,
    ) -> Result<CopyManagementReply, RecordError> {
        if !matches!(
            request,
            CopyManagementRequest::Fence { .. } | CopyManagementRequest::Delete { .. }
        ) || request.encode() != bytes
        {
            return Err(RecordError::InvalidInput);
        }
        self.management_exchange(request, bytes, true).await
    }

    async fn management_exchange(
        &self,
        request: CopyManagementRequest,
        bytes: Vec<u8>,
        mutation: bool,
    ) -> Result<CopyManagementReply, RecordError> {
        let reply = self
            .post(
                request.scope().service,
                bytes,
                mutation,
                MAX_MANAGEMENT_REPLY_BYTES,
            )
            .await?;
        request
            .decode_reply(&reply)
            .map_err(|_| unconfirmed(mutation))
    }
}
