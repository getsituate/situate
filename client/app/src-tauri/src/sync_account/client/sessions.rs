use std::collections::HashSet;

use super::*;
use crate::sync_account::AccountSession;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionList {
    sessions: Vec<AccountSession>,
}

impl Client {
    pub(super) async fn manage_sessions(
        &self,
        bearer: &Secret,
        action: Action,
    ) -> Result<Reply, Reason> {
        let request = |path| self.post(path).bearer_auth(encode_secret(bearer));
        let body_bytes =
            bounded_body(request("/v1/account/sessions"), StatusCode::OK, 64 * 1024).await?;
        let SessionList { sessions } = decode(&body_bytes)?;
        let mut ids = HashSet::new();
        if sessions.len() > 64
            || sessions.iter().filter(|row| row.current).count() != 1
            || sessions.iter().any(|row| {
                !ids.insert(row.session_id)
                    || row
                        .hostname
                        .0
                        .as_ref()
                        .is_some_and(|name| !situate_sync_protocol::valid_hostname(name))
            })
        {
            return Err(Reason::InvalidResponse);
        }
        let Action::SignOutSession {
            caller_session_id,
            session_id,
            ..
        } = action
        else {
            return Ok(Reply::Sessions { sessions });
        };
        if session_id == caller_session_id {
            return Err(Reason::InvalidInput);
        }
        // Keep the same bearer for the check and the write. A fresh local sign-in
        // cannot confirm a selection made by the session it replaced.
        if !sessions
            .iter()
            .any(|row| row.current && row.session_id == caller_session_id)
        {
            return Err(Reason::Conflict);
        }
        if !ids.contains(&session_id) {
            return Ok(Reply::SessionChanged);
        }
        let end = request("/v1/account/sign-out-session")
            .json(&serde_json::json!({"sessionId":session_id}));
        match body(end, StatusCode::NO_CONTENT).await {
            Ok(_) => Ok(Reply::SessionEnded),
            Err(Reason::Conflict) => Ok(Reply::SessionChanged),
            Err(error) => Err(error),
        }
    }
}
