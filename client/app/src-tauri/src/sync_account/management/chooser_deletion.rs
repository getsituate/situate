use reqwest::StatusCode;
use situate_sync_protocol::SessionIdentity;

use super::*;

/// The slot is discoverable only with the same authenticated service, account and device.
pub(in crate::sync_account) async fn lookup_chooser_deletion(
    records: Records<'_>,
    data: &Path,
    service: Id,
    expected_owner: SessionIdentity,
    expected_copy: Option<UuidV4>,
) -> Result<Option<(UuidV4, ManagementState)>, ManagementError> {
    let (records, owner) = records.select_session(service).await?;
    if owner != expected_owner {
        return Err(ManagementError::InvalidIntent);
    }
    let binding = chooser_deletion_binding(service, owner.account, owner.device);
    let data = data.to_owned();
    let Some(original) = records
        .prepare_selected(move || MutationJournal::open(&data, binding)?.pending())
        .await??
    else {
        return Ok(None);
    };
    let copy = original.key().copy.ok_or(ManagementError::InvalidIntent)?;
    let copy = UuidV4::from_bytes(*copy.as_bytes()).map_err(|_| ManagementError::InvalidIntent)?;
    let selection = ManagementSelection::new(
        Scope {
            service,
            account: owner.account,
            copy,
        },
        owner.device,
    )
    .for_chooser_deletion();
    let (_, action, operation) = decode_pending(selection, &original)?;
    if expected_copy.is_some_and(|expected| expected != copy) {
        return Ok(None);
    }
    let result = match records
        .read_management_receipt(selection.scope, action, operation.operation)
        .await
    {
        Ok(CopyManagementReply::Committed) => ManagementResult::Committed,
        Ok(CopyManagementReply::Rejected(reason)) => ManagementResult::Rejected(reason),
        Err(
            error @ (RecordError::AdmissionClosed
            | RecordError::SessionExpired
            | RecordError::Rejected(StatusCode::UNAUTHORIZED)
            | RecordError::SessionRetirementFailed),
        ) => return Err(error.into()),
        _ => return Ok(Some((copy, ManagementState::Pending(operation)))),
    };
    Ok(Some((
        copy,
        ManagementState::Resolved(Box::new(ManagementReceipt {
            selection,
            original,
            operation,
            result,
        })),
    )))
}
