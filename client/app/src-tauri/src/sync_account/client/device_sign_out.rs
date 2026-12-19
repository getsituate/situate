use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use reqwest::StatusCode;
use sha2::{Digest, Sha256};

use super::{
    Client, Reason, Secret, SessionMarkers, VAULT, Vault, body, encode_secret, saved_accounts,
};

fn binding(bearer: &Secret) -> Secret {
    Sha256::new()
        .chain_update(b"situate/device-sign-out/v1\0")
        .chain_update(bearer)
        .finalize()
        .into()
}

impl SessionMarkers {
    fn device_file(&self) -> &str {
        self.device.file_name().unwrap().to_str().unwrap()
    }
}

impl Client {
    // The marker blocks admission before returning to the UI. Only the vault holds the bearer.
    pub(super) fn queue_sign_out(
        &self,
        data: &Path,
        markers: &SessionMarkers,
        bearer: &Secret,
    ) -> Result<(), Reason> {
        let (directory, _) = self
            .saved_accounts_file(data, false)
            .map_err(|_| Reason::Storage)?;
        saved_accounts::write_private(&directory, markers.device_file(), &binding(bearer))
    }

    pub(in crate::sync_account) async fn resume_sign_outs(self: Arc<Self>, data: PathBuf) {
        loop {
            let client = self.clone();
            let root = data.clone();
            let runtime = tauri::async_runtime::handle();
            let pass = tauri::async_runtime::spawn_blocking(move || {
                runtime.block_on(client.retry_sign_outs(&root, &VAULT))
            })
            .await;
            if matches!(pass, Ok(Ok(()))) {
                self.sign_out_wake.notified().await;
            } else {
                tokio::select! {
                    _ = self.sign_out_wake.notified() => (),
                    _ = tokio::time::sleep(Duration::from_secs(30)) => (),
                }
            }
        }
    }

    pub(super) async fn retry_sign_outs(
        &self,
        data: &Path,
        vault: &impl Vault,
    ) -> Result<(), Reason> {
        let mut result = Ok(());
        for email in self.account_emails(data)? {
            let scope = self.account_scope(&email);
            let markers = SessionMarkers::new(data, &scope);
            if markers.device.try_exists().map_err(|_| Reason::Storage)?
                && let Err(error) = self.revoke(data, vault, &email, &scope, &markers).await
            {
                result = Err(error);
            }
        }
        result
    }

    async fn revoke(
        &self,
        data: &Path,
        vault: &impl Vault,
        email: &str,
        scope: &str,
        markers: &SessionMarkers,
    ) -> Result<(), Reason> {
        let key = format!("{scope}:bearer");
        let (directory, _) = self
            .saved_accounts_file(data, false)
            .map_err(|_| Reason::Storage)?;
        let name = markers.device_file();
        let bearer = {
            let _lease = self.lock(data)?;
            let Some(expected) = saved_accounts::read_private(&directory, name)? else {
                return Ok(());
            };
            let bearer = vault.read(&key)?.ok_or(Reason::Storage)?;
            // A crash between saving a new session and clearing the old marker must never
            // turn an earlier sign-out into permission to revoke the new session.
            if expected != binding(&bearer) {
                return Err(Reason::Storage);
            }
            bearer
        };
        let request = self
            .post("/v1/account/sign-out")
            .bearer_auth(encode_secret(&bearer));
        match body(request, StatusCode::NO_CONTENT).await {
            Ok(_) | Err(Reason::SessionExpired) => (),
            Err(error) => return Err(error),
        }
        let _lease = self.lock(data)?;
        if saved_accounts::read_private(&directory, name)?.as_deref() == Some(&binding(&bearer))
            && vault.read(&key)? == Some(bearer)
        {
            vault.remove(&key)?;
            directory.remove_file(name).map_err(|_| Reason::Storage)?;
            self.forget_email(data, email)?;
        }
        Ok(())
    }
}
