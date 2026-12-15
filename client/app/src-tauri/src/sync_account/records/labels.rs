use std::collections::BTreeMap;

use serde::Serialize;
use situate_sync_protocol::{
    AccountScope, LabelRequest, Labels, MAX_LABEL_IDS, MAX_LABEL_REPLY_BYTES,
};
use uuid::Uuid;

use super::{RecordError, Records, SessionIdentity};

#[derive(Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayNames {
    pub(crate) workspace_names: BTreeMap<Uuid, String>,
    pub(crate) device_names: BTreeMap<Uuid, String>,
}

impl std::fmt::Debug for DisplayNames {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DisplayNames")
            .finish_non_exhaustive()
    }
}

impl Records<'_> {
    pub(crate) async fn names_for(
        &self,
        owner: SessionIdentity,
        copies: &[Uuid],
        devices: &[Uuid],
    ) -> DisplayNames {
        if self.update_labels(owner, None).await.is_err() {
            return DisplayNames::default();
        }
        self.display_names(owner, copies, devices)
            .await
            .unwrap_or_default()
    }

    pub(crate) async fn update_labels(
        &self,
        owner: SessionIdentity,
        workspace: Option<(Uuid, String)>,
    ) -> Result<(), RecordError> {
        let request = LabelRequest::Update {
            scope: AccountScope {
                service: self.http.service_namespace(),
                account: owner.account,
            },
            device: owner.device,
            hostname: hostname(),
            workspace: workspace
                .map(|(id, name)| Ok((id_for(id)?, name)))
                .transpose()?,
        };
        let bytes = request.encode().map_err(|_| RecordError::InvalidInput)?;
        self.post(request.scope().service, bytes, true, 0).await?;
        Ok(())
    }

    pub(crate) async fn display_names(
        &self,
        owner: SessionIdentity,
        copies: &[Uuid],
        devices: &[Uuid],
    ) -> Result<DisplayNames, RecordError> {
        let scope = AccountScope {
            service: self.http.service_namespace(),
            account: owner.account,
        };
        let mut labels = DisplayNames::default();
        let copies: Vec<_> = copies
            .iter()
            .copied()
            .map(id_for)
            .collect::<Result<_, _>>()?;
        let devices: Vec<_> = devices
            .iter()
            .copied()
            .map(id_for)
            .collect::<Result<_, _>>()?;
        for page in 0..copies.len().max(devices.len()).div_ceil(MAX_LABEL_IDS) {
            let start = page * MAX_LABEL_IDS;
            let batch = |ids: &[super::UuidV4]| {
                ids.get(start..ids.len().min(start + MAX_LABEL_IDS))
                    .unwrap_or_default()
                    .to_vec()
            };
            let request = LabelRequest::Read {
                scope,
                copies: batch(&copies),
                devices: batch(&devices),
            };
            let bytes = self
                .post(
                    scope.service,
                    request.encode().map_err(|_| RecordError::InvalidInput)?,
                    false,
                    MAX_LABEL_REPLY_BYTES,
                )
                .await?;
            let page = Labels::decode(&request, &bytes).map_err(|_| RecordError::ReadFailed)?;
            labels.workspace_names.extend(
                page.copies
                    .into_iter()
                    .map(|(id, name)| (Uuid::from_bytes(*id.as_bytes()), name)),
            );
            labels.device_names.extend(
                page.devices
                    .into_iter()
                    .map(|(id, name)| (Uuid::from_bytes(*id.as_bytes()), name)),
            );
        }
        Ok(labels)
    }
}

fn id_for(id: Uuid) -> Result<super::UuidV4, RecordError> {
    super::UuidV4::from_bytes(*id.as_bytes()).map_err(|_| RecordError::InvalidInput)
}

pub(in crate::sync_account) fn workspace_label(name: &str) -> Option<&str> {
    (!name.trim().is_empty() && !name.contains('/') && !name.chars().any(char::is_control))
        .then_some(name)
}

pub(crate) fn hostname() -> Option<String> {
    let mut buffer = [0; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0)?;
    let hostname = std::str::from_utf8(&buffer[..end]).ok()?;
    (!hostname.trim().is_empty() && !hostname.chars().any(char::is_control))
        .then(|| hostname.to_owned())
}
