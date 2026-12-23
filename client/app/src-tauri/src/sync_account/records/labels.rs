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
            hostname: device_name(owner.device),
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

#[cfg(target_os = "ios")]
static FAMILY: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

// UIKit is main-thread only. Account and pairing requests run on worker threads.
#[cfg(target_os = "ios")]
pub(crate) fn capture_device_family() {
    use objc2_ui_kit::{UIDevice, UIUserInterfaceIdiom};
    if let Some(main) = objc2::MainThreadMarker::new() {
        let family = match UIDevice::currentDevice(main).userInterfaceIdiom() {
            UIUserInterfaceIdiom::Phone => "iPhone",
            UIUserInterfaceIdiom::Pad => "iPad",
            _ => "iOS",
        };
        let _ = FAMILY.set(family);
    }
}

// Sign-in precedes the service assigning a device ID. Publish the suffix when
// the authenticated session first updates its labels.
#[cfg(target_os = "ios")]
pub(crate) fn hostname() -> Option<String> {
    Some(FAMILY.get().copied().unwrap_or("iOS").to_owned())
}

fn device_name(device: super::UuidV4) -> Option<String> {
    #[cfg(target_os = "ios")]
    return Some(short_name(&hostname()?, device));
    #[cfg(not(target_os = "ios"))]
    Some(hostname().unwrap_or_else(|| short_name("Mac", device)))
}

fn short_name(family: &str, device: super::UuidV4) -> String {
    // Use 20 bits of the account's random device ID, never a hardware ID or credential.
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let bits = u32::from_be_bytes(device.as_bytes()[..4].try_into().unwrap());
    let suffix: String = [27, 22, 17, 12]
        .into_iter()
        .map(|shift| ALPHABET[((bits >> shift) & 31) as usize] as char)
        .collect();
    format!("{family} · {suffix}")
}

#[cfg(not(target_os = "ios"))]
pub(crate) fn hostname() -> Option<String> {
    let mut buffer = [0; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0)?;
    let hostname = std::str::from_utf8(&buffer[..end]).ok()?;
    desktop_name(hostname).map(str::to_owned)
}

#[cfg(any(test, not(target_os = "ios")))]
fn desktop_name(value: &str) -> Option<&str> {
    let host = value.trim().trim_end_matches('.');
    (situate_sync_protocol::valid_hostname(value)
        && !host.eq_ignore_ascii_case("localhost")
        && !host.eq_ignore_ascii_case("localhost.localdomain"))
    .then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_labels_use_a_stable_account_device_suffix() {
        let device = |prefix| {
            let mut bytes = [0; 16];
            bytes[0] = prefix;
            bytes[6] = 0x40;
            bytes[8] = 0x80;
            super::super::UuidV4::from_bytes(bytes).unwrap()
        };
        let iphone = short_name("iPhone", device(0x38));
        assert_eq!(iphone, "iPhone · 7000");
        assert_eq!(short_name("iPad", device(0x38)), "iPad · 7000");
        assert_ne!(short_name("iPhone", device(0x39)), iphone);
        assert!(situate_sync_protocol::valid_hostname(&iphone));
    }

    #[test]
    fn desktop_names_keep_real_hosts_but_not_loopback_labels() {
        assert_eq!(desktop_name("Studio.local"), Some("Studio.local"));
        for value in [
            "localhost",
            "LOCALHOST.",
            "localhost.localdomain",
            " ",
            "bad\nname",
        ] {
            assert_eq!(desktop_name(value), None);
        }
    }
}
