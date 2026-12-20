use std::{io, path::Path};

use ring::hmac;
use sha2::{Digest as _, Sha256};
use situate_core::sync_pin::{Pin, PinScope, PinStore};
use situate_sync_protocol::{Id, LocalRecoveryRecipient, Scope, Transition, UuidV4};
use uuid::{Builder, Uuid};

use super::super::binding::OpenLinkedBinding;
use super::{
    ExactHead, ExchangeError, Integrated, OpenSession,
    cursor::{Offer, Store},
    fingerprint,
};
use crate::sync_account::{
    client::Vault,
    portable::MAX_STAGED_BYTES,
    recipient_keys::{self, RecipientKeys},
    records::Records,
    recovery::key_handoff::{KEY_VAULT, load_pinned},
    restart::{self, CutoverAttempt, PreparedRestart, RestartError},
    upload::{PrepareError, PreparedRevision, SealContext, capture_open_workspace},
};

pub(crate) mod product;

#[derive(Debug)]
pub(crate) enum RebindError {
    Closed,
    Source(ExchangeError),
    Storage(io::Error),
    Capture(PrepareError),
    Cutover(RestartError),
}

impl From<io::Error> for RebindError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

pub(crate) struct RestartSource<'a> {
    session: OpenSession<'a>,
    binding: OpenLinkedBinding,
    source: Pin,
}

impl<'a> RestartSource<'a> {
    pub(crate) fn select(
        session: OpenSession<'a>,
        data: &Path,
        service: Id,
    ) -> Result<Self, RebindError> {
        let binding = session
            .resolve(data, service)
            .map_err(RebindError::Source)?;
        let source = PinStore::open(binding.data(), binding.pin_scope())?.load()?;
        let selected = Self {
            session,
            binding,
            source,
        };
        selected.with_live(|| Ok(()))?;
        Ok(selected)
    }

    pub(crate) fn source_pin(&self) -> Pin {
        self.source
    }

    /// The successor setup owner stages its verified genesis and keys in this
    /// scope. A received copy or another local folder cannot claim this slot.
    pub(crate) fn successor_pin_scope(
        &self,
        cutover: Id,
        successor: UuidV4,
    ) -> io::Result<PinScope> {
        successor_pin_scope(self.source.scope, cutover, successor)
    }

    /// Keep the exchange leases until the exact sealed capture is journaled.
    fn capture_into(
        &self,
        cutover: Id,
        successor: UuidV4,
        revision: Id,
        can_capture: impl FnOnce() -> io::Result<bool>,
        save: impl FnOnce(PreparedRevision) -> io::Result<()>,
    ) -> Result<(), RebindError> {
        let data = self.binding.data();
        let scope = self.successor_pin_scope(cutover, successor)?;
        let _source_lease = Store::acquire(data, self.source.scope)?;
        if PinStore::open(data, self.source.scope)?.load()? != self.source {
            return Err(invalid().into());
        }
        let store = Store::acquire(data, scope)?;
        let pins = PinStore::open(data, scope)?;
        let pin = pins.load()?;
        if pin.counter != 0 || store.load()?.integrated.is_some() || !can_capture()? {
            return Err(invalid().into());
        }
        let key = load_pinned(&KEY_VAULT, &pin)?;
        let capture = capture_open_workspace(
            self.session.workspaces,
            self.session.window,
            self.session.authorization,
            self.session.quit_pending,
            data,
        )
        .map_err(RebindError::Capture)?;
        let domains = fingerprint::capture(&capture.snapshot);
        let prepared = capture
            .snapshot
            .seal_workspace(
                SealContext {
                    scope: Scope {
                        copy: successor,
                        ..self.binding.scope()
                    },
                    epoch: pin.epoch,
                    content_key: &key,
                    revision,
                    parent: None,
                },
                data,
                MAX_STAGED_BYTES,
                None,
            )
            .map_err(RebindError::Capture)?;
        self.with_live(|| {
            PinStore::open(data, self.source.scope)?.with_stable_pin(|saved| {
                if saved != self.source {
                    return Err(invalid());
                }
                pins.with_stable_pin(|saved| {
                    if saved != pin {
                        return Err(invalid());
                    }
                    let mut cursor = store.load()?;
                    cursor.offered = Some(Offer {
                        operation: capture_tag(cutover, &key),
                        captured: Integrated {
                            head: ExactHead::new(pin.epoch.get(), &prepared.head),
                            domains,
                        },
                    });
                    store.save(cursor)
                })
            })
        })?;
        save(prepared)?;
        Ok(())
    }

    pub(crate) async fn cutover(
        &self,
        records: Records<'_>,
        prepared: &PreparedRestart,
        attempt: CutoverAttempt,
    ) -> Result<(), RebindError> {
        self.with_live(|| Ok(()))?;
        let install = Install::prepare(
            &self.binding,
            self.source,
            prepared,
            &KEY_VAULT,
            &recipient_keys::VAULT,
        )?;
        let check = || self.with_live(|| Ok(())).is_ok();
        let records = records
            .with_dispatch_check(&check)
            .map_err(|err| RebindError::Cutover(err.into()))?;
        let proof = restart::cutover(records, self.binding.data(), prepared, attempt)
            .await
            .map_err(RebindError::Cutover)?;
        self.with_live(|| install.commit(proof))
    }

    fn with_live<T>(&self, action: impl FnOnce() -> io::Result<T>) -> Result<T, RebindError> {
        self.session
            .workspaces
            .with_authorization_session(
                self.session.window,
                self.session.authorization,
                self.session.quit_pending,
                |_| {
                    self.session.authorization.check_sync_capture_open()?;
                    Ok(self.binding.recheck().and_then(|()| action()))
                },
            )
            .map_err(|_| RebindError::Closed)?
            .map_err(Into::into)
    }
}

struct Install<'a> {
    binding: &'a OpenLinkedBinding,
    source: Pin,
    cutover: Id,
    scope: Scope,
    genesis: Pin,
    next: Pin,
    captured: Integrated,
    source_pins: PinStore,
    successor_pins: PinStore,
    _source_lease: Store,
    cursor: Store,
}

impl<'a> Install<'a> {
    fn prepare(
        binding: &'a OpenLinkedBinding,
        source: Pin,
        prepared: &PreparedRestart,
        content_vault: &dyn Vault,
        device_vault: &dyn Vault,
    ) -> io::Result<Self> {
        let (expected, successor) = prepared.rebind_preview();
        let target = prepared.target();
        let data = binding.data();
        if source != expected
            || source.scope != binding.pin_scope()
            || target.old_scope != binding.scope()
        {
            return Err(invalid());
        }
        let source_lease = Store::acquire(data, source.scope)?;
        let source_pins = PinStore::open(data, source.scope)?;
        if source_pins.load()? != source {
            return Err(invalid());
        }
        let scope = Scope {
            copy: target.successor,
            ..target.old_scope
        };
        let pin_scope = successor_pin_scope(source.scope, target.cutover, scope.copy)?;
        let cursor = Store::acquire(data, pin_scope)?;
        let successor_pins = PinStore::open(data, pin_scope)?;
        let saved = successor_pins.load()?;
        let genesis = Pin {
            scope: pin_scope,
            genesis_key: successor.genesis_key,
            counter: 0,
            entry_hash: successor.genesis.hash(&scope),
            epoch: successor.descriptor.epoch,
            recovery_generation: successor.descriptor.generation,
            head_revision: None,
            key_ref: saved.key_ref,
        };
        let Transition::Publication { head, .. } = &successor.first.body().transition else {
            return Err(invalid());
        };
        let next = Pin {
            counter: 1,
            entry_hash: target.first_entry_hash,
            head_revision: Some(head.revision()),
            ..genesis
        };
        if saved != genesis && saved != next {
            return Err(invalid());
        }
        let actor = binding.actor();
        let keys = RecipientKeys::load(device_vault, scope, actor, false)?;
        let actual = LocalRecoveryRecipient::from_local_keys(actor, &keys.signing, &keys.hpke)
            .map_err(|_| invalid())?
            .record();
        if !matches!(successor.genesis.body().transition, Transition::Genesis { creator, .. } if creator == actual)
        {
            return Err(invalid());
        }
        let key = load_pinned(content_vault, &saved)?;
        let state = cursor.load()?;
        let offer = state
            .offered
            .filter(|offer| {
                offer.operation == capture_tag(target.cutover, &key)
                    && offer.captured.head == ExactHead::new(next.epoch.get(), head)
            })
            .ok_or_else(invalid)?;
        if state
            .integrated
            .is_some_and(|integrated| integrated != offer.captured)
        {
            return Err(invalid());
        }
        Ok(Self {
            binding,
            source,
            cutover: target.cutover,
            scope,
            genesis,
            next,
            captured: offer.captured,
            source_pins,
            successor_pins,
            _source_lease: source_lease,
            cursor,
        })
    }

    fn commit(self, proof: restart::VerifiedRebind) -> io::Result<()> {
        let (source, cutover, log, checkpoint) = proof.into_parts();
        if source != self.source
            || cutover != self.cutover
            || log.scope() != &self.scope
            || (checkpoint.counter, checkpoint.hash) != (self.next.counter, self.next.entry_hash)
        {
            return Err(invalid());
        }
        self.install_local()
    }

    fn install_local(self) -> io::Result<()> {
        self.source_pins.with_stable_pin(|saved| {
            if saved != self.source {
                return Err(invalid());
            }
            self.binding.recheck()?;
            let saved = self.successor_pins.load()?;
            if saved == self.genesis {
                self.successor_pins
                    .compare_and_replace(&self.genesis, &self.next)?;
            }
            self.successor_pins.with_stable_pin(|saved| {
                if saved != self.next {
                    return Err(invalid());
                }
                // The old record remains authoritative until the cursor and pin are durable.
                let mut state = self.cursor.load()?;
                state.integrated = Some(self.captured);
                self.cursor.save(state)?;
                self.binding.replace_after_restart(self.next)
            })
        })
    }
}

fn successor_pin_scope(source: PinScope, cutover: Id, successor: UuidV4) -> io::Result<PinScope> {
    let copy = Uuid::from_bytes(*successor.as_bytes());
    if copy == source.copy || cutover == [0; 32] {
        return Err(invalid());
    }
    let id = Sha256::new()
        .chain_update(b"situate-restart-local-binding-v1")
        .chain_update(source.binding.as_bytes())
        .chain_update(source.service)
        .chain_update(source.account.as_bytes())
        .chain_update(source.copy.as_bytes())
        .chain_update(source.device.as_bytes())
        .chain_update(cutover)
        .chain_update(copy.as_bytes())
        .finalize();
    let binding =
        Builder::from_random_bytes(id[..16].try_into().expect("SHA-256 prefix")).into_uuid();
    Ok(PinScope {
        binding,
        copy,
        ..source
    })
}

fn capture_tag(cutover: Id, key: &[u8; 32]) -> Id {
    let mut tag = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    tag.update(b"situate-restart-capture-v1");
    tag.update(&cutover);
    tag.sign().as_ref().try_into().expect("HMAC-SHA256 length")
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

#[cfg(test)]
mod tests;
