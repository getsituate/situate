use super::{
    CANCELLED, INVALID, Invocation, InvocationOrigin, InvocationState, lock, network, protocols,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};
use uuid::Uuid;

const LIMIT: &str = "native.plugins.networkLimit";
const EXPIRED: &str = "native.plugins.protocolTimeout";
const SETUP: Duration = Duration::from_secs(60);
const MAX_IDLE_MS: u64 = 30 * 60 * 1000;

#[derive(Default, Clone)]
pub(super) struct Connections(Arc<Mutex<HashMap<String, Entry>>>);

#[derive(Default)]
pub(super) struct Transports {
    expired: AtomicBool,
    pub network: network::Network,
    pub protocols: protocols::Protocols,
}

struct Entry {
    account: String,
    origin: InvocationOrigin,
    caller: Option<(String, String)>,
    owner: Option<String>,
    lost: Arc<Mutex<Option<&'static str>>>,
    transports: Arc<Transports>,
    idle: Duration,
    ready: bool,
    pending: usize,
    deadline: Option<Instant>,
    changed: Arc<Notify>,
}

impl Transports {
    pub(super) fn expired(&self) -> bool {
        self.expired.load(Ordering::Acquire)
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.transports.network.stop();
        if let Some(error) = self.transports.protocols.stop() {
            self.lost
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert(error);
        }
        self.changed.notify_one();
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Control {
    Open {
        account: String,
        idle_timeout_ms: u64,
    },
    Ready {
        id: String,
    },
    Resume {
        id: String,
        account: String,
    },
    Release {
        id: String,
        account: String,
    },
}

impl Connections {
    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn expire(&self, id: String, changed: Arc<Notify>) {
        let entries = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            loop {
                let deadline = {
                    let Some(entries) = entries.upgrade() else {
                        return;
                    };
                    let mut entries = entries.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(entry) = entries.get(&id) else {
                        return;
                    };
                    if entry.deadline.is_some_and(|at| at <= Instant::now()) {
                        entry.transports.expired.store(true, Ordering::Release);
                        entries.remove(&id);
                        return;
                    }
                    entry.deadline
                };
                if let Some(at) = deadline {
                    tokio::select! { _ = tokio::time::sleep_until(at) => {}, _ = changed.notified() => {} }
                } else {
                    changed.notified().await;
                }
            }
        });
    }
}

pub(super) fn reusable(result: &Result<Value, String>) -> bool {
    result.is_ok()
        || result.as_ref().err().map(String::as_str) == Some("native.plugins.pop3Rejected")
}

pub(super) fn already_closed(request: &Value, error: &str) -> bool {
    error == EXPIRED
        && request["operation"] == "protocol"
        && matches!(
            (
                request["protocol"].as_str(),
                request["request"]["action"].as_str()
            ),
            (Some("imap" | "outbox"), Some("close")) | (Some("pop3"), Some("disconnect"))
        )
}

impl Invocation {
    pub(super) fn source_reads(&self) -> Vec<[protocols::Reading; 2]> {
        let entries = self.connections.0.lock().unwrap_or_else(|e| e.into_inner());
        std::iter::once(self.protocols.begin_read())
            .chain(
                entries
                    .values()
                    .filter(|entry| entry.owner.as_ref() == Some(&self.id))
                    .map(|entry| entry.transports.protocols.begin_read()),
            )
            .collect()
    }

    fn connection_active(&self) -> Result<std::sync::MutexGuard<'_, InvocationState>, String> {
        let state = lock(&self.state)?;
        if state.terminal.is_some() || self.cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        Ok(state)
    }

    pub(super) fn connection_control(&self, request: Value) -> Result<Value, String> {
        let control = serde_json::from_value(request).map_err(|_| INVALID)?;
        let _state = self.connection_active()?;
        let mut entries = lock(&self.connections.0)?;
        match control {
            Control::Open {
                account,
                idle_timeout_ms,
            } => {
                if account.trim().is_empty()
                    || account.len() > 256
                    || !(1..=MAX_IDLE_MS).contains(&idle_timeout_ms)
                {
                    return Err(INVALID.into());
                }
                if entries.len() >= 16 {
                    return Err(LIMIT.into());
                }
                let id = Uuid::new_v4().to_string();
                let changed = Arc::new(Notify::new());
                let idle = Duration::from_millis(idle_timeout_ms);
                entries.insert(
                    id.clone(),
                    Entry {
                        account,
                        origin: self.origin,
                        caller: self.caller.clone(),
                        owner: Some(self.id.clone()),
                        lost: self.connection_lost.clone(),
                        transports: Arc::new(Transports {
                            protocols: protocols::Protocols::managed(idle),
                            ..Default::default()
                        }),
                        idle,
                        ready: false,
                        pending: 0,
                        deadline: Some(Instant::now() + SETUP),
                        changed: changed.clone(),
                    },
                );
                self.connections.expire(id.clone(), changed);
                return Ok(json!(id));
            }
            Control::Ready { id } => {
                let entry = entries.get_mut(&id).ok_or(EXPIRED)?;
                if entry.owner.as_ref() != Some(&self.id) || entry.pending != 0 || entry.ready {
                    return Err(INVALID.into());
                }
                entry.check_deadline()?;
                entry.ready = true;
                entry.reset_idle();
            }
            Control::Resume { id, account } => {
                let entry = entries.get_mut(&id).ok_or(EXPIRED)?;
                entry.validate(self, &account)?;
                if entry.owner.is_some() {
                    return Err(LIMIT.into());
                }
                entry.check_deadline()?;
                entry.owner = Some(self.id.clone());
                entry.lost = self.connection_lost.clone();
                entry.reset_idle();
            }
            Control::Release { id, account } => {
                if let Some(entry) = entries.get(&id) {
                    entry.validate(self, &account)?;
                    if entry.owner.as_ref().is_some_and(|owner| owner != &self.id) {
                        return Err(LIMIT.into());
                    }
                    entries.remove(&id);
                }
            }
        }
        Ok(Value::Null)
    }

    pub(super) fn connection(&self, id: &str) -> Result<Arc<Transports>, String> {
        let _state = self.connection_active()?;
        let mut entries = lock(&self.connections.0)?;
        let entry = entries.get_mut(id).ok_or(EXPIRED)?;
        if entry.owner.as_ref() != Some(&self.id) {
            return Err(INVALID.into());
        }
        entry.check_deadline()?;
        entry.pending += 1;
        if entry.ready {
            entry.deadline = None;
        }
        Ok(entry.transports.clone())
    }

    pub(super) fn connection_done(&self, id: &str, success: bool) {
        let mut entries = self.connections.0.lock().unwrap_or_else(|e| e.into_inner());
        if !success {
            entries.remove(id);
        } else if let Some(entry) = entries.get_mut(id) {
            entry.pending -= 1;
            if entry.ready && entry.pending == 0 {
                entry.reset_idle();
            }
        }
    }

    pub(super) fn interrupt_release(&self, request: &Value) {
        if let Ok(Control::Release { id, account }) = serde_json::from_value(request.clone())
            && let Ok(mut entries) = self.connections.0.lock()
            && let Some(entry) = entries.get(&id)
            && entry.owner.as_ref() == Some(&self.id)
            && entry.account == account
        {
            entries.remove(&id);
        }
    }

    pub(super) fn interrupt_connection(&self, id: &str, request: &Value) {
        if let Ok(entries) = self.connections.0.lock()
            && let Some(entry) = entries.get(id)
            && entry.owner.as_ref() == Some(&self.id)
        {
            if request["operation"] == "socketClose" {
                if let Some(socket) = request["socketId"].as_str() {
                    entry.transports.network.interrupt(socket);
                }
            } else if request["operation"] == "protocol" {
                entry.transports.protocols.interrupt(request);
            }
        }
    }

    pub(super) fn finish_connections(&self, state: &InvocationState) -> Option<&'static str> {
        let park = state.successful_result()
            && !self.cancel.is_cancelled()
            && state.pending == 0
            && self
                .connection_lost
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none();
        self.connections
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, entry| {
                if entry.owner.as_ref() != Some(&self.id) {
                    return true;
                }
                if !park
                    || !entry.ready
                    || entry.pending != 0
                    || entry.transports.protocols.mailbox_write_pending()
                {
                    return false;
                }
                entry.owner = None;
                true
            });
        self.connection_lost
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Entry {
    fn validate(&self, invocation: &Invocation, account: &str) -> Result<(), String> {
        if self.account != account
            || self.origin != invocation.origin
            || self.caller != invocation.caller
        {
            return Err(INVALID.into());
        }
        Ok(())
    }
    fn check_deadline(&self) -> Result<(), String> {
        if self.deadline.is_some_and(|at| at <= Instant::now()) {
            return Err(EXPIRED.into());
        }
        Ok(())
    }
    fn reset_idle(&mut self) {
        self.deadline = Some(Instant::now() + self.idle);
        self.changed.notify_one();
    }
}
