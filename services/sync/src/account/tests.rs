use std::{cell::Cell, fs, path::Path, sync::Barrier, thread};

use tempfile::tempdir;

use super::*;

const ALICE: &str = "alice@example.test";
const BOB: &str = "bob@example.test";
const START: i64 = 10_000;

fn at(now: i64) -> AccountAuth {
    AccountAuth {
        time: Some(Cell::new(now)),
        ..AccountAuth::new([42; 32])
    }
}

#[derive(Default)]
struct Inbox(Vec<(String, String)>);

impl MailDelivery for Inbox {
    fn deliver(&mut self, email: &str, code: &Secret) -> std::result::Result<(), DeliveryFailed> {
        self.0.push((email.to_owned(), code.expose().to_owned()));
        Ok(())
    }
}

fn send(auth: &AccountAuth, store: &mut Store, email: &str) -> (String, String) {
    let mut inbox = Inbox::default();
    let CodeRequest::Sent(challenge) = auth.request_code(store, &mut inbox, email).unwrap() else {
        panic!("expected a delivered code");
    };
    assert_eq!(inbox.0.len(), 1);
    (challenge, inbox.0.pop().unwrap().1)
}

fn verify(
    auth: &AccountAuth,
    store: &mut Store,
    email: &str,
    attempt: &(String, String),
    device: Option<&str>,
) -> Result<VerifiedCode> {
    auth.verify_code(store, email, &attempt.0, &attempt.1, device)
}

fn ticket(
    auth: &AccountAuth,
    store: &mut Store,
    email: &str,
    attempt: &(String, String),
) -> Secret {
    match verify(auth, store, email, attempt, None).unwrap() {
        VerifiedCode::CreationRequired(ticket) => ticket,
        VerifiedCode::SignedIn(_) => panic!("unknown address signed in without confirmation"),
    }
}

fn register(auth: &AccountAuth, store: &mut Store, email: &str) -> IssuedSession {
    let attempt = send(auth, store, email);
    let ticket = ticket(auth, store, email, &attempt);
    auth.confirm_creation(store, ticket.expose()).unwrap()
}

fn sign_in(
    auth: &AccountAuth,
    store: &mut Store,
    email: &str,
    device: Option<&str>,
) -> IssuedSession {
    let attempt = send(auth, store, email);
    match verify(auth, store, email, &attempt, device).unwrap() {
        VerifiedCode::SignedIn(issued) => issued,
        VerifiedCode::CreationRequired(_) => panic!("existing address asked to create an account"),
    }
}

#[test]
fn verification_and_confirmation_are_separate_one_time_steps_across_restarts() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let attempt = send(&at(START), &mut store, " alice@EXAMPLE.TEST ");
    drop(store);
    let mut store = Store::open(dir.path(), false).unwrap();
    let pending = ticket(&at(START + 1), &mut store, ALICE, &attempt);
    assert!(matches!(
        verify(&at(START + 1), &mut store, ALICE, &attempt, None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.authenticate(pending.expose()),
        Err(Error::Denied)
    ));
    drop(store);
    let mut store = Store::open(dir.path(), false).unwrap();
    let issued = at(START + 2)
        .confirm_creation(&mut store, pending.expose())
        .unwrap();
    assert!(matches!(
        at(START + 2).confirm_creation(&mut store, pending.expose()),
        Err(Error::Denied)
    ));
    let session = store.authenticate(issued.bearer.expose()).unwrap();
    assert!(store.published_copies(&session).unwrap().is_empty());

    let credential = issued.new_device_credential.as_ref().unwrap();
    assert!(matches!(
        store.authenticate(credential.expose()),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.authenticate(session.device_id()),
        Err(Error::Denied)
    ));
    let db_bytes = fs::read(dir.path().join("sync.sqlite3")).unwrap();
    for secret in [
        pending.expose(),
        issued.bearer.expose(),
        credential.expose(),
    ] {
        assert!(
            !db_bytes
                .windows(secret.len())
                .any(|bytes| bytes == secret.as_bytes())
        );
    }
    drop(store);
    let mut store = Store::open(dir.path(), false).unwrap();
    assert!(store.authenticate(issued.bearer.expose()).is_ok());
    let later = at(START + 90 * 24 * 3600);
    let resumed = sign_in(&later, &mut store, ALICE, Some(credential.expose()));
    assert!(resumed.new_device_credential.is_none());
    assert_eq!(
        store
            .authenticate(resumed.bearer.expose())
            .unwrap()
            .device_id(),
        session.device_id()
    );
    assert!(matches!(
        store.published_copies(&session),
        Err(Error::Denied)
    ));
}

#[test]
fn no_confirmation_creates_nothing_and_a_ticket_cannot_be_used_at_its_deadline() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let attempt = send(&at(START), &mut store, ALICE);
    let abandoned = ticket(&at(START), &mut store, ALICE, &attempt);
    drop(store);
    let mut store = Store::open(dir.path(), false).unwrap();
    let now = at(START + 600);
    assert!(matches!(
        now.confirm_creation(&mut store, abandoned.expose()),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM accounts", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let retry = send(&now, &mut store, ALICE);
    let pending = ticket(&now, &mut store, ALICE, &retry);
    assert!(now.confirm_creation(&mut store, pending.expose()).is_ok());
}

#[test]
fn codes_are_six_ascii_digits_and_keep_leading_zeroes() {
    let mut draws = [4_294_000_000, u32::MAX, 42].into_iter();
    assert_eq!(
        sample_code(|| Ok(draws.next().unwrap())).unwrap().expose(),
        "000042"
    );
    assert!(draws.next().is_none());

    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let now = at(START);
    let attempt = send(&now, &mut store, ALICE);
    assert!(attempt.1.len() == 6 && attempt.1.bytes().all(|byte| byte.is_ascii_digit()));
    for invalid in ["12345", "1234567", "12345A", "１２３４５６"] {
        assert!(matches!(
            now.verify_code(&mut store, ALICE, &attempt.0, invalid, None),
            Err(Error::Denied)
        ));
    }
    assert!(matches!(
        verify(&now, &mut store, ALICE, &attempt, None),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn attempts_and_code_expiry_are_enforced_after_reopen() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let now = at(START);
    let attempt = send(&now, &mut store, ALICE);
    assert!(matches!(
        verify(&now, &mut store, BOB, &attempt, None),
        Err(Error::Denied)
    ));
    let wrong = if attempt.1 == "000000" {
        "999999"
    } else {
        "000000"
    };
    for _ in 0..4 {
        assert!(matches!(
            now.verify_code(&mut store, ALICE, &attempt.0, wrong, None),
            Err(Error::Denied)
        ));
    }
    drop(store);
    let mut store = Store::open(dir.path(), false).unwrap();
    assert!(matches!(
        now.verify_code(&mut store, ALICE, &attempt.0, wrong, None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        verify(&now, &mut store, ALICE, &attempt, None),
        Err(Error::Denied)
    ));
    assert_eq!(
        now.request_code(&mut store, &mut Inbox::default(), ALICE)
            .unwrap(),
        CodeRequest::Throttled
    );
    let second = send(&at(START + 60), &mut store, ALICE);
    assert!(matches!(
        verify(&at(START + 660), &mut store, ALICE, &second, None),
        Err(Error::Denied)
    ));
    let now = at(START + 661);
    let third = send(&now, &mut store, ALICE);
    assert!(matches!(
        now.verify_code(&mut store, ALICE, &third.0, "bad", None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        verify(&now, &mut store, ALICE, &third, None),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn request_limits_apply_to_any_address_and_expired_rows_can_be_pruned() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let known_at = at(START);
    register(&known_at, &mut store, ALICE);
    send(&known_at, &mut store, BOB);
    for n in 1..5 {
        let now = at(START + n * 60);
        send(&now, &mut store, ALICE);
        send(&now, &mut store, BOB);
    }
    drop(store);
    let mut store = Store::open(dir.path(), false).unwrap();
    let now = at(START + 3599);
    let mut inbox = Inbox::default();
    for email in [ALICE, BOB] {
        assert_eq!(
            now.request_code(&mut store, &mut inbox, email).unwrap(),
            CodeRequest::Throttled
        );
    }
    assert!(inbox.0.is_empty());
    let now = at(START + 3600);
    send(&now, &mut store, ALICE);
    let attempt = send(&now, &mut store, BOB);
    ticket(&now, &mut store, BOB, &attempt);
    for n in 0..502 {
        send(&now, &mut store, &format!("user{n}@example.test"));
    }
    assert_eq!(
        now.request_code(&mut store, &mut inbox, "other@example.test")
            .unwrap(),
        CodeRequest::Throttled
    );
    assert!(inbox.0.is_empty());
    at(START + 7200).prune_expired(&mut store).unwrap();
    for table in ["email_requests", "email_challenges", "creation_tickets"] {
        assert_eq!(
            store
                .db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    send(&at(START + 7200), &mut store, "other@example.test");
}

#[test]
fn a_failed_resend_invalidates_the_previous_code_and_preserves_cooldown() {
    struct Fails(String);
    impl MailDelivery for Fails {
        fn deliver(&mut self, _: &str, code: &Secret) -> std::result::Result<(), DeliveryFailed> {
            self.0 = code.expose().to_owned();
            Err(DeliveryFailed)
        }
    }
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let first = send(&at(START), &mut store, ALICE);
    let now = at(START + 60);
    let mut mail = Fails(String::new());
    assert_eq!(
        now.request_code(&mut store, &mut mail, ALICE).unwrap(),
        CodeRequest::Unavailable
    );
    let failed = store
        .db
        .query_row(
            "SELECT lower(hex(id)) FROM email_challenges WHERE email = ?1",
            [ALICE],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    drop(store);
    let mut store = Store::open(dir.path(), false).unwrap();
    assert!(matches!(
        verify(&now, &mut store, ALICE, &first, None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        now.verify_code(&mut store, ALICE, &failed, &mail.0, None),
        Err(Error::Denied)
    ));
    assert_eq!(
        now.request_code(&mut store, &mut Inbox::default(), ALICE)
            .unwrap(),
        CodeRequest::Throttled
    );
    let now = at(START + 120);
    let retry = send(&now, &mut store, ALICE);
    assert!(matches!(
        verify(&now, &mut store, ALICE, &retry, None),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn an_older_delivery_cannot_overwrite_a_newer_challenge() {
    struct Delayed<'a> {
        path: &'a Path,
        replacement: Option<(String, String)>,
    }
    impl MailDelivery for Delayed<'_> {
        fn deliver(&mut self, email: &str, _: &Secret) -> std::result::Result<(), DeliveryFailed> {
            let mut store = Store::open(self.path, false).unwrap();
            self.replacement = Some(send(&at(START + 60), &mut store, email));
            Ok(())
        }
    }
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let mut mail = Delayed {
        path: dir.path(),
        replacement: None,
    };
    assert_eq!(
        at(START)
            .request_code(&mut store, &mut mail, ALICE)
            .unwrap(),
        CodeRequest::Unavailable
    );
    assert!(matches!(
        verify(
            &at(START + 61),
            &mut store,
            ALICE,
            &mail.replacement.unwrap(),
            None
        ),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn concurrent_confirmation_issues_only_one_session() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let now = at(START);
    let attempt = send(&now, &mut store, ALICE);
    let pending = ticket(&now, &mut store, ALICE, &attempt);
    let barrier = Barrier::new(2);
    let results = thread::scope(|scope| {
        [(), ()]
            .map(|()| {
                scope.spawn(|| {
                    let mut store = Store::open(dir.path(), false).unwrap();
                    barrier.wait();
                    at(START + 1).confirm_creation(&mut store, pending.expose())
                })
            })
            .map(|thread| thread.join().unwrap())
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(Error::Denied)))
            .count(),
        1
    );
    let issued = results.into_iter().find_map(Result::ok).unwrap();
    assert!(store.authenticate(issued.bearer.expose()).is_ok());
}

#[test]
fn sign_out_all_revokes_materialized_sessions_but_preserves_grants_for_the_same_device() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let first = register(&at(START), &mut store, ALICE);
    let owner = store.authenticate(first.bearer.expose()).unwrap();
    let copy = store
        .create_copy(&owner, "setup", b"sealed recovery")
        .unwrap();
    let second = sign_in(&at(START + 60), &mut store, ALICE, None);
    let other = store.authenticate(second.bearer.expose()).unwrap();
    assert_ne!(other.device_id(), owner.device_id());
    assert!(matches!(store.head(&other, &copy), Err(Error::Denied)));
    let foreign = register(&at(START + 60), &mut store, BOB);
    let foreign_credential = foreign.new_device_credential.as_ref().unwrap();
    let auth = at(START + 120);
    let attempt = send(&auth, &mut store, ALICE);
    assert!(matches!(
        verify(
            &auth,
            &mut store,
            ALICE,
            &attempt,
            Some(foreign_credential.expose())
        ),
        Err(Error::Denied)
    ));
    assert!(matches!(
        verify(&auth, &mut store, ALICE, &attempt, None),
        Err(Error::Denied)
    ));

    Store::open(dir.path(), false)
        .unwrap()
        .sign_out_all(&other)
        .unwrap();
    for (session, issued) in [(&owner, &first), (&other, &second)] {
        assert!(matches!(
            store.authenticate(issued.bearer.expose()),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.published_copies(session),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.recovery_record(session, &copy),
            Err(Error::Denied)
        ));
        assert!(matches!(store.sign_out_all(session), Err(Error::Denied)));
    }
    assert!(matches!(store.head(&owner, &copy), Err(Error::Denied)));
    assert!(matches!(
        store.publish(
            &owner,
            &copy,
            crate::Publication {
                id: "op",
                expected_head: None,
                manifest: "manifest",
                payloads: &[]
            }
        ),
        Err(Error::Denied)
    ));
    assert!(store.authenticate(foreign.bearer.expose()).is_ok());

    let resumed = sign_in(
        &at(START + 180),
        &mut store,
        ALICE,
        Some(first.new_device_credential.as_ref().unwrap().expose()),
    );
    let resumed = store.authenticate(resumed.bearer.expose()).unwrap();
    assert_eq!(resumed.device_id(), owner.device_id());
    assert!(matches!(store.head(&owner, &copy), Err(Error::Denied)));
    assert!(store.head(&resumed, &copy).unwrap().is_none());
}
