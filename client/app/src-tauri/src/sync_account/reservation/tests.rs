use std::{cell::RefCell, collections::VecDeque};

use situate_sync_protocol::{ReservationRejection, UuidV4};

use super::*;

const BINDING: Uuid = Uuid::from_u128(42);
const OPERATION: Id = [0x22; 32];
const ACCOUNT: Uuid = uuid::uuid!("00112233-4455-4677-8899-aabbccddee01");
const DEVICE: Uuid = uuid::uuid!("00112233-4455-4677-8899-aabbccddee02");
const COPY: Uuid = uuid::uuid!("00112233-4455-4677-8899-aabbccddee03");

fn owner() -> ReservationOwner {
    ReservationOwner {
        service: [0x11; 32],
        identity: SessionIdentity {
            account: UuidV4::from_bytes(*ACCOUNT.as_bytes()).unwrap(),
            device: UuidV4::from_bytes(*DEVICE.as_bytes()).unwrap(),
        },
    }
}

fn wire_request(lookup: bool) -> Vec<u8> {
    let mut bytes = vec![0x84, 0x01, 0x83, 0x58, 0x20];
    bytes.extend([0x11; 32]);
    bytes.push(0x50);
    bytes.extend_from_slice(ACCOUNT.as_bytes());
    bytes.push(0xf6);
    if lookup {
        bytes.extend([0x18, 0x33, 0x82, 0x18, 0x20, 0x58, 0x20]);
        bytes.extend(OPERATION);
    } else {
        bytes.extend([0x18, 0x20, 0x82, 0x58, 0x20]);
        bytes.extend(OPERATION);
        bytes.push(0x80);
    }
    bytes
}

struct Relay<'a> {
    data: &'a Path,
    replies: RefCell<VecDeque<(bool, Result<ReservationReceipt, ReservationError>)>>,
}

impl ReservationTransport for Relay<'_> {
    async fn start(
        &self,
        caller: ReservationOwner,
        operation: Id,
        prepare: impl FnOnce() -> Preparation + Send + 'static,
    ) -> Result<ControlFlow<ReservationState, ReservationReceipt>, ReservationError> {
        assert_eq!(caller.identity, owner().identity);
        assert_eq!(caller.service, owner().service);
        assert!(
            MutationJournal::open(self.data, BINDING)
                .unwrap()
                .pending()
                .unwrap()
                .is_none()
        );
        match prepare() {
            ControlFlow::Continue(()) => self
                .exchange(caller, &caller.request(operation).encode())
                .await
                .map(ControlFlow::Continue),
            ControlFlow::Break(outcome) => outcome.map(ControlFlow::Break),
        }
    }

    async fn exchange(
        &self,
        caller: ReservationOwner,
        request: &[u8],
    ) -> Result<ReservationReceipt, ReservationError> {
        let pending = MutationJournal::open(self.data, BINDING)
            .unwrap()
            .pending()
            .unwrap()
            .unwrap();
        assert_eq!(pending.body(), wire_request(false));
        assert_eq!(pending.key().operation, OPERATION);
        assert_eq!(pending.key().account, ACCOUNT);
        assert_eq!(pending.key().device, DEVICE);
        assert_eq!(pending.key().service, [0x11; 32]);
        assert_eq!(caller.identity, owner().identity);
        assert_eq!(caller.service, owner().service);
        let (lookup, reply) = self
            .replies
            .borrow_mut()
            .pop_front()
            .expect("unexpected dispatch");
        assert_eq!(request, wire_request(lookup));
        reply
    }
}

#[tokio::test]
async fn lost_reply_leaves_original_until_explicit_retry_returns_a_durable_receipt() {
    let data = tempfile::tempdir().unwrap();
    let receipt = ReservationReceipt::Committed {
        copy: UuidV4::from_bytes(*COPY.as_bytes()).unwrap(),
    };
    let relay = Relay {
        data: data.path(),
        replies: RefCell::new(VecDeque::from([
            (
                false,
                Err(ReservationError::Transport(RecordError::Indeterminate)),
            ),
            (true, Ok(ReservationReceipt::NotRecorded)),
            (
                true,
                Err(ReservationError::Transport(RecordError::SessionExpired)),
            ),
            (false, Ok(receipt)),
        ])),
    };
    let run = |attempt| coordinate(data.path(), BINDING, owner(), attempt, &relay);
    assert!(matches!(
        run(ReservationAttempt::Start(OPERATION)).await,
        Err(ReservationError::Transport(RecordError::Indeterminate))
    ));
    assert_eq!(
        run(ReservationAttempt::Start(OPERATION)).await.unwrap(),
        ReservationState::Pending(OPERATION)
    );
    assert!(matches!(
        run(ReservationAttempt::Start([9; 32])).await,
        Err(ReservationError::Conflict)
    ));
    assert_eq!(
        run(ReservationAttempt::Lookup).await.unwrap(),
        ReservationState::Pending(OPERATION)
    );
    assert!(matches!(
        run(ReservationAttempt::Lookup).await,
        Err(ReservationError::Transport(RecordError::SessionExpired))
    ));
    let resolved = ReservationState::Resolved {
        operation: OPERATION,
        receipt,
    };
    assert_eq!(run(ReservationAttempt::Resend).await.unwrap(), resolved);
    let journal = MutationJournal::open(data.path(), BINDING).unwrap();
    assert!(journal.pending().unwrap().is_none());
    let ReservationJournalState::Resolved { key, body } = journal.reservation_state().unwrap()
    else {
        panic!("receipt missing after reopen");
    };
    assert_eq!(key.operation, OPERATION);
    assert_eq!(key.account, ACCOUNT);
    assert_eq!(key.device, DEVICE);
    let mut expected = wire_request(false);
    expected.truncate(expected.len() - 36);
    expected.extend([0x82, 0x00, 0x50]);
    expected.extend_from_slice(COPY.as_bytes());
    assert_eq!(body, expected);
    assert_eq!(run(ReservationAttempt::Lookup).await.unwrap(), resolved);
    assert!(matches!(
        run(ReservationAttempt::Start([9; 32])).await,
        Err(ReservationError::Conflict)
    ));
    assert!(relay.replies.borrow().is_empty());
}

#[tokio::test]
async fn recovery_rejects_mismatched_scope_and_does_not_dispatch_inconsistent_journal_bytes() {
    let data = tempfile::tempdir().unwrap();
    let journal = MutationJournal::open(data.path(), BINDING).unwrap();
    let original = owner().mutation(BINDING, OPERATION).unwrap();
    journal.prepare(&original).unwrap();
    let rejected = ReservationReceipt::Rejected(ReservationRejection::Capacity);
    let relay = Relay {
        data: data.path(),
        replies: RefCell::new(VecDeque::from([(true, Ok(rejected))])),
    };
    let expected = owner();
    let mismatches = [
        ReservationOwner {
            service: [0xee; 32],
            ..expected
        },
        ReservationOwner {
            identity: SessionIdentity {
                account: expected.identity.device,
                ..expected.identity
            },
            ..expected
        },
        ReservationOwner {
            identity: SessionIdentity {
                device: expected.identity.account,
                ..expected.identity
            },
            ..expected
        },
    ];
    for wrong in mismatches {
        assert!(matches!(
            coordinate(
                data.path(),
                BINDING,
                wrong,
                ReservationAttempt::Resend,
                &relay
            )
            .await,
            Err(ReservationError::ScopeMismatch)
        ));
    }
    assert!(
        journal
            .pending()
            .unwrap()
            .is_some_and(|pending| pending == original)
    );
    let outcome = coordinate(
        data.path(),
        BINDING,
        expected,
        ReservationAttempt::Lookup,
        &relay,
    )
    .await
    .unwrap();
    assert_eq!(
        outcome,
        ReservationState::Resolved {
            operation: OPERATION,
            receipt: rejected
        }
    );
    assert!(journal.pending().unwrap().is_none());
    for wrong in mismatches {
        assert!(matches!(
            coordinate(
                data.path(),
                BINDING,
                wrong,
                ReservationAttempt::Lookup,
                &relay
            )
            .await,
            Err(ReservationError::ScopeMismatch)
        ));
    }

    let corrupt = tempfile::tempdir().unwrap();
    let journal = MutationJournal::open(corrupt.path(), BINDING).unwrap();
    let bad =
        PendingMutation::new(BINDING, original.key(), expected.request([9; 32]).encode()).unwrap();
    journal.prepare(&bad).unwrap();
    assert!(matches!(
        coordinate(
            corrupt.path(),
            BINDING,
            expected,
            ReservationAttempt::Resend,
            &relay
        )
        .await,
        Err(ReservationError::InvalidRecord)
    ));
    assert!(
        journal
            .pending()
            .unwrap()
            .is_some_and(|pending| pending == bad)
    );
    assert!(relay.replies.borrow().is_empty());
}

struct Pause {
    before_prepare: bool,
    reached: tokio::sync::Notify,
    proceed: tokio::sync::Notify,
}

impl Pause {
    fn new(before_prepare: bool) -> Self {
        Self {
            before_prepare,
            reached: Default::default(),
            proceed: Default::default(),
        }
    }

    async fn wait(&self) {
        self.reached.notify_one();
        self.proceed.notified().await;
    }

    async fn wait_until_reached(&self) {
        tokio::time::timeout(std::time::Duration::from_secs(10), self.reached.notified())
            .await
            .expect("reservation did not reach the pause");
    }
}

impl ReservationTransport for Pause {
    async fn start(
        &self,
        caller: ReservationOwner,
        _: Id,
        prepare: impl FnOnce() -> Preparation + Send + 'static,
    ) -> Result<ControlFlow<ReservationState, ReservationReceipt>, ReservationError> {
        assert!(self.before_prepare);
        assert_eq!(caller.identity, owner().identity);
        assert_eq!(caller.service, owner().service);
        self.wait().await;
        match prepare() {
            ControlFlow::Break(outcome) => outcome.map(ControlFlow::Break),
            ControlFlow::Continue(()) => panic!("a competing start must not dispatch again"),
        }
    }

    async fn exchange(
        &self,
        caller: ReservationOwner,
        request: &[u8],
    ) -> Result<ReservationReceipt, ReservationError> {
        assert!(
            !self.before_prepare,
            "a competing start must not dispatch again"
        );
        assert_eq!(caller.identity, owner().identity);
        assert_eq!(caller.service, owner().service);
        assert_eq!(request, wire_request(true));
        self.wait().await;
        Ok(ReservationReceipt::NotRecorded)
    }
}

fn committed() -> ReservationReceipt {
    ReservationReceipt::Committed {
        copy: UuidV4::from_bytes(*COPY.as_bytes()).unwrap(),
    }
}

#[tokio::test]
async fn failed_authentication_does_not_create_a_pending_slot() {
    struct Unauthenticated;
    impl ReservationTransport for Unauthenticated {
        async fn start(
            &self,
            _: ReservationOwner,
            _: Id,
            _: impl FnOnce() -> Preparation + Send + 'static,
        ) -> Result<ControlFlow<ReservationState, ReservationReceipt>, ReservationError> {
            Err(ReservationError::ScopeMismatch)
        }

        async fn exchange(
            &self,
            _: ReservationOwner,
            _: &[u8],
        ) -> Result<ReservationReceipt, ReservationError> {
            panic!("unauthenticated reservation dispatch")
        }
    }

    let data = tempfile::tempdir().unwrap();
    let result = coordinate(
        data.path(),
        BINDING,
        owner(),
        ReservationAttempt::Start(OPERATION),
        &Unauthenticated,
    )
    .await;
    assert!(matches!(result, Err(ReservationError::ScopeMismatch)));
    let journal = MutationJournal::open(data.path(), BINDING).unwrap();
    assert!(matches!(
        journal.reservation_state().unwrap(),
        ReservationJournalState::Empty
    ));
}

#[tokio::test]
async fn competing_start_returns_the_existing_request_or_terminal_receipt_without_sending() {
    for completed in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let pause = Pause::new(true);
        let receipt = committed();
        let relay = Relay {
            data: data.path(),
            replies: RefCell::new(VecDeque::from([(
                false,
                if completed {
                    Ok(receipt)
                } else {
                    Err(ReservationError::Transport(RecordError::Indeterminate))
                },
            )])),
        };
        let (delayed, first) = tokio::join!(
            coordinate(
                data.path(),
                BINDING,
                owner(),
                ReservationAttempt::Start(OPERATION),
                &pause
            ),
            async {
                pause.wait_until_reached().await;
                let first = coordinate(
                    data.path(),
                    BINDING,
                    owner(),
                    ReservationAttempt::Start(OPERATION),
                    &relay,
                )
                .await;
                pause.proceed.notify_one();
                first
            },
        );
        let expected = if completed {
            let state = ReservationState::Resolved {
                operation: OPERATION,
                receipt,
            };
            assert_eq!(first.unwrap(), state);
            state
        } else {
            assert!(matches!(
                first,
                Err(ReservationError::Transport(RecordError::Indeterminate))
            ));
            ReservationState::Pending(OPERATION)
        };
        assert_eq!(delayed.unwrap(), expected);
        assert!(relay.replies.borrow().is_empty());
    }
}

#[tokio::test]
async fn delayed_not_recorded_yields_to_the_same_operations_durable_receipt() {
    let data = tempfile::tempdir().unwrap();
    let journal = MutationJournal::open(data.path(), BINDING).unwrap();
    journal
        .prepare(&owner().mutation(BINDING, OPERATION).unwrap())
        .unwrap();
    let pause = Pause::new(false);
    let receipt = committed();
    let relay = Relay {
        data: data.path(),
        replies: RefCell::new(VecDeque::from([(false, Ok(receipt))])),
    };
    let (lookup, resent) = tokio::join!(
        coordinate(
            data.path(),
            BINDING,
            owner(),
            ReservationAttempt::Lookup,
            &pause
        ),
        async {
            pause.wait_until_reached().await;
            let resent = coordinate(
                data.path(),
                BINDING,
                owner(),
                ReservationAttempt::Resend,
                &relay,
            )
            .await;
            pause.proceed.notify_one();
            resent
        },
    );
    let expected = ReservationState::Resolved {
        operation: OPERATION,
        receipt,
    };
    assert_eq!(resent.unwrap(), expected);
    assert_eq!(lookup.unwrap(), expected);
    assert!(journal.pending().unwrap().is_none());
}

#[test]
fn split_exchange_refuses_any_replaced_bearer_without_writing_credentials() {
    struct TestVault(Mutex<Option<[u8; 32]>>);
    impl Vault for TestVault {
        fn read(&self, _: &str) -> Result<Option<[u8; 32]>, Reason> {
            Ok(*self.0.lock().unwrap())
        }
        fn write(&self, _: &str, _: &[u8; 32]) -> Result<(), Reason> {
            panic!("unexpected write")
        }
        fn remove(&self, _: &str) -> Result<(), Reason> {
            panic!("unexpected removal")
        }
    }
    let vault = SameBearer {
        vault: TestVault(Mutex::new(Some([1; 32]))),
        admitted: Mutex::new(None),
    };
    assert!(
        vault
            .read("saved")
            .is_ok_and(|value| value == Some([1; 32]))
    );
    assert!(
        vault
            .read("saved")
            .is_ok_and(|value| value == Some([1; 32]))
    );
    *vault.vault.0.lock().unwrap() = Some([2; 32]);
    assert_eq!(vault.read("saved"), Err(Reason::SessionExpired));
    assert!(*vault.vault.0.lock().unwrap() == Some([2; 32]));
}
