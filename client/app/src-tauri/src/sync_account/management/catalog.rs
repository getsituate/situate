use reqwest::StatusCode;
use situate_sync_protocol::{
    AccountScope, CopyCatalogRequest, CopyCatalogState, CopyDeviceStatus, UuidV4,
};

use super::{ManagementSelection, RecordError, Records};

pub(in crate::sync_account) async fn eligible_devices(
    records: Records<'_>,
    selection: ManagementSelection,
) -> Result<Vec<UuidV4>, RecordError> {
    let records = records
        .select_owner(selection.scope, selection.actor)
        .await?;
    let scope = AccountScope {
        service: selection.scope.service,
        account: selection.scope.account,
    };
    let mut after = None;
    for _ in 0..64 {
        let request =
            CopyCatalogRequest::new(scope, after, 128).map_err(|_| RecordError::InvalidInput)?;
        let page = records.list_copies(request).await?;
        for row in &page.rows {
            match row.copy.as_bytes().cmp(selection.scope.copy.as_bytes()) {
                std::cmp::Ordering::Less => (),
                std::cmp::Ordering::Equal => {
                    let CopyCatalogState::Active { devices, .. } = &row.state else {
                        return Err(not_found());
                    };
                    return Ok(devices
                        .iter()
                        .filter_map(|(id, status)| {
                            (*status == CopyDeviceStatus::Eligible).then_some(*id)
                        })
                        .collect());
                }
                std::cmp::Ordering::Greater => return Err(not_found()),
            }
        }
        if page.rows.len() < 128 {
            return Err(not_found());
        }
        after = page.rows.last().map(|row| row.copy);
    }
    Err(not_found())
}

fn not_found() -> RecordError {
    RecordError::Rejected(StatusCode::NOT_FOUND)
}
