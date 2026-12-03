use serde_json::Value;
use sha2::{Digest, Sha256};

use super::*;
use crate::sync_account::{Reason, client::body};

pub(in crate::sync_account) enum DeletionRequest {
    EmailCode,
    VerifyCode,
    Confirm,
}

impl Records<'_> {
    pub(in crate::sync_account) async fn bearer_binding(&self) -> Result<[u8; 32], RecordError> {
        let slot = self
            .selected
            .as_ref()
            .ok_or(RecordError::InvalidInput)?
            .lock()
            .await;
        let admission = slot.as_ref().ok_or(RecordError::SessionExpired)?;
        Ok(Sha256::digest(admission.bearer.as_bytes()).into())
    }

    pub(in crate::sync_account) async fn account_deletion(
        &self,
        action: DeletionRequest,
        request: Value,
    ) -> Result<(Vec<u8>, bool), Reason> {
        let mut slot = self
            .selected
            .as_ref()
            .ok_or(Reason::InvalidInput)?
            .lock()
            .await;
        let admission = slot.take().ok_or(Reason::SessionExpired)?;
        if self.dispatch_allowed.is_some_and(|check| !check()) {
            return Err(Reason::Unavailable);
        }
        let (path, status) = match action {
            DeletionRequest::EmailCode => ("/v1/account/deletion/email-code", StatusCode::OK),
            DeletionRequest::VerifyCode => {
                ("/v1/account/deletion/verify-code", StatusCode::NO_CONTENT)
            }
            DeletionRequest::Confirm => ("/v1/account/deletion/confirm", StatusCode::NO_CONTENT),
        };
        let response = body(
            self.http
                .request(Method::POST, path)
                .bearer_auth(&admission.bearer)
                .json(&request),
            status,
        )
        .await;
        if matches!(action, DeletionRequest::Confirm) {
            let response = response.map_err(|_| Reason::DeletionUnconfirmed)?;
            let cleanup_pending = self
                .session
                .retire(admission.lock, admission.permit)
                .await
                .is_err();
            Ok((response, cleanup_pending))
        } else {
            *slot = Some(admission);
            response.map(|bytes| (bytes, false))
        }
    }
}
