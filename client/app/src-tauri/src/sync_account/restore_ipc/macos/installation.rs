use super::*;
use crate::sync_account::{
    recovery::{key_handoff, verified_download_key},
    setup::{binding::matches_restored, exchange::read_integrated},
};
use situate_core::sync_portable_inventory::{current_download, published_installation};

const CHANGED: &str = "syncRestore.installedRevisionChanged";

pub(super) struct Download {
    pub target: RecoveryTarget,
    previous: Option<Uuid>,
    published: Option<InstalledWorkspace>,
}

impl Download {
    pub async fn load(
        records: &Records<'_>,
        data: &Path,
        first: RecoveryTarget,
    ) -> Result<Self, String> {
        let data = data.to_owned();
        records
            .prepare_selected(move || {
                let active = current_download(&data, first.pin_scope()).map_err(|_| FAILED)?;
                let target = RecoveryTarget {
                    binding: active.scope.binding,
                    ..first
                };
                if active.previous.is_some() {
                    PinStore::open(&data, active.scope)
                        .and_then(|store| store.try_load_preserved())
                        .map_err(|_| FAILED)?;
                }
                let published = published_installation(&data, active.scope).map_err(|_| CHANGED)?;
                Ok(Self {
                    target,
                    previous: active.previous,
                    published,
                })
            })
            .await
            .map_err(record_failure)?
    }

    pub async fn existing(
        self,
        records: &Records<'_>,
        data: &Path,
        app: tauri::AppHandle,
        open: Option<Uuid>,
    ) -> Result<Option<Reply>, String> {
        let Some(installed) = self.published else {
            return Ok(None);
        };
        let target = self.target;
        let (saved, _, _) = verified_download_key(
            records,
            Arc::new(KEY_VAULT),
            data,
            target,
            Some(*installed.pin()),
        )
        .await
        .map_err(recovery_failure)?;
        let data = data.to_owned();
        records
            .prepare_selected(move || {
                installed
                    .with_authenticated_admission(&saved, |admission| {
                        if !registered(&app, &data, admission)? {
                            return Ok(None);
                        }
                        if let Some(binding) = open {
                            if binding != target.binding {
                                return Err(CHANGED.into());
                            }
                            open_sync_restore(&app, admission)?;
                            return Ok(Some(Reply::Opened));
                        }
                        Ok(Some(Reply::Existing {
                            binding: target.binding,
                            folder: admission.location()?.display,
                        }))
                    })
                    .map_err(|_| CHANGED)?
            })
            .await
            .map_err(record_failure)?
    }

    pub async fn destination(
        self,
        records: &Records<'_>,
        data: &Path,
        app: tauri::AppHandle,
        separate_from: Option<Uuid>,
        parent: &Path,
        name: &str,
    ) -> Result<RecoveryTarget, String> {
        let target = self.target;
        if separate_from.is_none() || (self.previous.is_some() && self.previous == separate_from) {
            if let Some(installed) = self.published {
                if installed.path() != parent.join(name) {
                    return Err("syncRestore.originalFolder".into());
                }
                let location = situate_core::workspaces::location(installed.path())?;
                if crate::workspaces::known_sync_restore(&app, &location)? {
                    return Err(CHANGED.into());
                }
            }
            return Ok(target);
        }
        let installed = self.published.ok_or(CHANGED)?;
        if separate_from != Some(target.binding) {
            return Err(CHANGED.into());
        }
        situate_core::workspaces::preflight(parent, name)?;
        let (saved, latest, key) = verified_download_key(
            records,
            Arc::new(KEY_VAULT),
            data,
            target,
            Some(*installed.pin()),
        )
        .await
        .map_err(recovery_failure)?;
        let data = data.to_owned();
        let first = RecoveryTarget {
            binding: recipient_keys::receive_binding(target.scope, target.device),
            ..target
        };
        records
            .prepare_selected(move || {
                let next = RecoveryTarget {
                    binding: Uuid::new_v4(),
                    ..target
                };
                let checkpoint = Pin {
                    scope: next.pin_scope(),
                    key_ref: None,
                    ..latest
                };
                let secured = key_handoff::secure(&KEY_VAULT, latest.entry_hash, checkpoint, &key)
                    .map_err(|_| FAILED)?;
                installed
                    .with_authenticated_admission(&saved, |admission| {
                        if !registered(&app, &data, admission)? {
                            return Err(CHANGED.into());
                        }
                        let pins = PinStore::open(&data, next.pin_scope()).map_err(|_| FAILED)?;
                        secured.initialize(&pins).map_err(|_| FAILED)?;
                        admission
                            .select_download(first.pin_scope(), next.pin_scope())
                            .map_err(|_| FAILED)?;
                        Ok(next)
                    })
                    .map_err(|_| CHANGED)?
            })
            .await
            .map_err(record_failure)?
    }
}

fn registered(
    app: &tauri::AppHandle,
    data: &Path,
    admission: &InstalledAdmission<'_>,
) -> Result<bool, String> {
    if !crate::workspaces::known_sync_restore(app, &admission.location()?)? {
        return Ok(false);
    }
    if !matches_restored(admission).map_err(|_| CHANGED)?
        || read_integrated(data, admission.pin().scope)
            .map_err(|_| FAILED)?
            .is_none()
    {
        return Err(CHANGED.into());
    }
    Ok(true)
}
