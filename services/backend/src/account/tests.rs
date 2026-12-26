use std::{cell::Cell, sync::Barrier, thread};

use sha2::Sha256;

use crate::postgres_fixture::{TestDatabase, connect};

use super::*;

const ALICE: &str = "alice@example.test";
const BOB: &str = "bob@example.test";
const START: i64 = 10_000;
const DEVICE_A: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const DEVICE_B: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const SECOND_DEVICE: &str = "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3";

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

    fn deliver_account_deletion(
        &mut self,
        email: &str,
        code: &Secret,
    ) -> std::result::Result<(), DeliveryFailed> {
        self.deliver(email, code)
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
    device: &str,
) -> Result<VerifiedCode> {
    auth.verify_code(store, email, &attempt.0, &attempt.1, device, None)
}

fn ticket(
    auth: &AccountAuth,
    store: &mut Store,
    email: &str,
    attempt: &(String, String),
    device: &str,
) -> Secret {
    match verify(auth, store, email, attempt, device).unwrap() {
        VerifiedCode::CreationRequired(ticket) => ticket,
        VerifiedCode::SignedIn(_) => panic!("unknown address signed in without confirmation"),
    }
}

fn register(auth: &AccountAuth, store: &mut Store, email: &str, device: &str) -> Secret {
    let attempt = send(auth, store, email);
    let ticket = ticket(auth, store, email, &attempt, device);
    auth.confirm_creation(store, ticket.expose(), device, None)
        .unwrap()
}

fn sign_in(auth: &AccountAuth, store: &mut Store, email: &str, device: &str) -> Secret {
    let attempt = send(auth, store, email);
    match verify(auth, store, email, &attempt, device).unwrap() {
        VerifiedCode::SignedIn(issued) => issued,
        VerifiedCode::CreationRequired(_) => panic!("existing address asked to create an account"),
    }
}

#[test]
fn account_deletion_proof_expires_and_cannot_cross_session_renewal() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let bearer = register(&at(START), &mut store, ALICE, DEVICE_A);
    let session = store.authenticate(bearer.expose()).unwrap();
    let mut inbox = Inbox::default();
    let issue = |store: &mut Store, inbox: &mut Inbox, now| {
        let CodeRequest::Sent(id) = at(now)
            .request_account_deletion_code(store, inbox, &session, &session.account)
            .unwrap()
        else {
            panic!("expected a deletion code")
        };
        let (_, code) = inbox.0.pop().unwrap();
        (id, code)
    };
    let (id, code) = issue(&mut store, &mut inbox, START + 60);
    let wrong = if code == "000000" { "000001" } else { "000000" };
    for _ in 0..5 {
        assert!(matches!(
            at(START + 60).verify_account_deletion_code(
                &mut store,
                &session,
                &session.account,
                &id,
                wrong
            ),
            Err(Error::Denied)
        ));
    }
    assert!(matches!(
        at(START + 60).verify_account_deletion_code(
            &mut store,
            &session,
            &session.account,
            &id,
            &code
        ),
        Err(Error::Denied)
    ));

    let (id, code) = issue(&mut store, &mut inbox, START + 120);
    at(START + 719)
        .verify_account_deletion_code(&mut store, &session, &session.account, &id, &code)
        .unwrap();
    assert!(matches!(
        at(START + 720).confirm_account_deletion(&mut store, &session, &session.account, &id),
        Err(Error::Denied)
    ));

    let (id, code) = issue(&mut store, &mut inbox, START + 721);
    at(START + 721)
        .verify_account_deletion_code(&mut store, &session, &session.account, &id, &code)
        .unwrap();
    let fresh_bearer = sign_in(&at(START + 781), &mut store, ALICE, DEVICE_A);
    let fresh = store.authenticate(fresh_bearer.expose()).unwrap();
    assert_eq!(session.device, fresh.device);
    assert!(matches!(
        at(START + 781).confirm_account_deletion(&mut store, &fresh, &fresh.account, &id),
        Err(Error::Denied)
    ));
    assert!(matches!(
        at(START + 781).confirm_account_deletion(&mut store, &session, &session.account, &id),
        Err(Error::Denied)
    ));
    store.v1_session_identity(&fresh).unwrap();
}

#[test]
fn verification_and_confirmation_are_separate_one_time_steps_across_restarts() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let attempt = send(&at(START), &mut store, " alice@EXAMPLE.TEST ");
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let pending = ticket(&at(START + 1), &mut store, ALICE, &attempt, DEVICE_A);
    let digest: Vec<u8> = connect(db.url())
        .query_one("SELECT digest FROM creation_tickets", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        digest,
        Sha256::digest(hex::decode(pending.expose()).unwrap()).as_slice()
    );
    assert!(matches!(
        verify(&at(START + 1), &mut store, ALICE, &attempt, DEVICE_A),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.authenticate(pending.expose()),
        Err(Error::Denied)
    ));
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let issued = at(START + 2)
        .confirm_creation(&mut store, pending.expose(), DEVICE_A, None)
        .unwrap();
    assert!(matches!(
        at(START + 2).confirm_creation(&mut store, pending.expose(), DEVICE_A, None),
        Err(Error::Denied)
    ));
    let session = store.authenticate(issued.expose()).unwrap();
    store.v1_session_identity(&session).unwrap();

    assert!(matches!(store.authenticate(DEVICE_A), Err(Error::Denied)));
    assert!(matches!(
        store.authenticate(session.device_id()),
        Err(Error::Denied)
    ));
    let mut connection = connect(db.url());
    let saved = connection
        .query_one("SELECT digest FROM sessions", &[])
        .unwrap();
    let digest: &[u8] = saved.get(0);
    assert_eq!(
        digest,
        Sha256::digest(hex::decode(issued.expose()).unwrap()).as_slice()
    );
    let saved = connection
        .query_one("SELECT credential_digest FROM devices", &[])
        .unwrap();
    let digest: &[u8] = saved.get(0);
    let secret = hex::decode(DEVICE_A).unwrap();
    assert_eq!(
        digest,
        Sha256::new()
            .chain_update(b"situate-sync/device-continuity/v1\0")
            .chain_update(secret)
            .finalize()
            .as_slice(),
    );
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert!(store.authenticate(issued.expose()).is_ok());
    let later = at(START + 90 * 24 * 3600);
    let resumed = sign_in(&later, &mut store, ALICE, DEVICE_A);
    assert_eq!(
        store.authenticate(resumed.expose()).unwrap().device_id(),
        session.device_id()
    );
    assert!(matches!(
        store.v1_session_identity(&session),
        Err(Error::Denied)
    ));
}

#[test]
fn no_confirmation_creates_nothing_and_a_ticket_cannot_be_used_at_its_deadline() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let attempt = send(&at(START), &mut store, ALICE);
    let abandoned = ticket(&at(START), &mut store, ALICE, &attempt, DEVICE_A);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let now = at(START + 600);
    assert!(matches!(
        now.confirm_creation(&mut store, abandoned.expose(), DEVICE_A, None),
        Err(Error::Denied)
    ));
    assert_eq!(
        connect(db.url())
            .query_one("SELECT count(*) FROM accounts", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    let retry = send(&now, &mut store, ALICE);
    let pending = ticket(&now, &mut store, ALICE, &retry, DEVICE_A);
    assert!(
        now.confirm_creation(&mut store, pending.expose(), DEVICE_A, None)
            .is_ok()
    );
}

#[test]
fn rolled_back_clock_cannot_revive_expired_codes_or_tickets_after_restart() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let code = send(&at(START), &mut store, ALICE);
    let attempt = send(&at(START + 1), &mut store, BOB);
    let pending = ticket(&at(START + 1), &mut store, BOB, &attempt, DEVICE_B);

    assert!(matches!(
        verify(&at(START + 600), &mut store, ALICE, &code, DEVICE_A),
        Err(Error::Denied)
    ));
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert!(matches!(
        verify(&at(START + 599), &mut store, ALICE, &code, DEVICE_A),
        Err(Error::InvalidClock)
    ));

    assert!(matches!(
        at(START + 601).confirm_creation(&mut store, pending.expose(), DEVICE_B, None),
        Err(Error::Denied)
    ));
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert!(matches!(
        at(START + 600).confirm_creation(&mut store, pending.expose(), DEVICE_B, None),
        Err(Error::InvalidClock)
    ));
}

#[test]
fn a_backward_clock_blocks_delivery_and_use_of_unexpired_credentials() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let code = send(&at(START), &mut store, ALICE);
    let attempt = send(&at(START + 1), &mut store, BOB);
    let pending = ticket(&at(START + 1), &mut store, BOB, &attempt, DEVICE_B);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let rolled_back = at(START - 600);
    let mut inbox = Inbox::default();
    assert!(matches!(
        rolled_back.request_code(&mut store, &mut inbox, ALICE),
        Err(Error::InvalidClock)
    ));
    assert!(inbox.0.is_empty());
    assert!(matches!(
        verify(&rolled_back, &mut store, ALICE, &code, DEVICE_A),
        Err(Error::InvalidClock)
    ));
    assert!(matches!(
        rolled_back.confirm_creation(&mut store, pending.expose(), DEVICE_B, None),
        Err(Error::InvalidClock)
    ));
    assert!(
        at(START + 2)
            .confirm_creation(&mut store, pending.expose(), DEVICE_B, None)
            .is_ok()
    );
}

#[test]
fn creation_ticket_requires_its_device_and_rechecks_ownership_at_confirmation() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let now = at(START);
    let alice_code = send(&now, &mut store, ALICE);
    let alice = ticket(&now, &mut store, ALICE, &alice_code, DEVICE_A);
    let bob_code = send(&now, &mut store, BOB);
    let bob = ticket(&now, &mut store, BOB, &bob_code, DEVICE_A);
    assert!(matches!(
        now.confirm_creation(&mut store, alice.expose(), DEVICE_B, None),
        Err(Error::Denied)
    ));
    let bearer = now
        .confirm_creation(&mut store, alice.expose(), DEVICE_A, None)
        .unwrap();
    assert!(store.authenticate(bearer.expose()).is_ok());
    assert!(matches!(
        now.confirm_creation(&mut store, bob.expose(), DEVICE_A, None),
        Err(Error::Denied)
    ));
    let later = at(START + 60);
    let bob_code = send(&later, &mut store, BOB);
    assert!(matches!(
        verify(&later, &mut store, BOB, &bob_code, DEVICE_A),
        Err(Error::Denied)
    ));
    let later = at(START + 120);
    let retry = send(&later, &mut store, BOB);
    ticket(&later, &mut store, BOB, &retry, DEVICE_B);
}

#[test]
fn lost_enrollment_reply_can_be_recovered_at_device_capacity_after_restart() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = register(&at(START), &mut store, ALICE, DEVICE_A);
    let owner = store.authenticate(owner.expose()).unwrap();
    let mut tx = store.write().unwrap();
    for id in 1..=62 {
        tx.execute(
            "INSERT INTO devices VALUES ($1, $2, $3)",
            &[
                &owner.account,
                &format!("fixture-{id}"),
                &[id as u8; 32].as_slice(),
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();

    let lost = sign_in(&at(START + 60), &mut store, ALICE, SECOND_DEVICE);
    let committed_device = store
        .authenticate(lost.expose())
        .unwrap()
        .device_id()
        .to_owned();
    drop(lost);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let now = at(START + 120);
    let attempt = send(&now, &mut store, ALICE);
    assert!(matches!(
        verify(&now, &mut store, ALICE, &attempt, DEVICE_B),
        Err(Error::Capacity("devices"))
    ));
    let now = at(START + 180);
    let attempt = send(&now, &mut store, ALICE);
    assert!(matches!(
        verify(&now, &mut store, ALICE, &attempt, &committed_device),
        Err(Error::Denied)
    ));
    let VerifiedCode::SignedIn(resumed) =
        verify(&now, &mut store, ALICE, &attempt, SECOND_DEVICE).unwrap()
    else {
        panic!("expected sign-in on the enrolled device");
    };
    assert_eq!(
        store.authenticate(resumed.expose()).unwrap().device_id(),
        committed_device
    );
    let devices: i64 = connect(db.url())
        .query_one("SELECT count(*) FROM devices", &[])
        .unwrap()
        .get(0);
    assert_eq!(devices, 64);
}

#[test]
fn codes_are_six_ascii_digits_and_keep_leading_zeroes() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let now = at(START);
    let attempt = send(&now, &mut store, ALICE);
    assert!(attempt.1.len() == 6 && attempt.1.bytes().all(|byte| byte.is_ascii_digit()));
    for invalid in ["12345", "1234567", "12345A", "１２３４５６"] {
        assert!(matches!(
            now.verify_code(&mut store, ALICE, &attempt.0, invalid, DEVICE_A, None),
            Err(Error::Denied)
        ));
    }
    assert!(matches!(
        verify(&now, &mut store, ALICE, &attempt, DEVICE_A),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn attempts_and_code_expiry_are_enforced_after_reopen() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let now = at(START);
    let attempt = send(&now, &mut store, ALICE);
    assert!(matches!(
        verify(&now, &mut store, BOB, &attempt, DEVICE_A),
        Err(Error::Denied)
    ));
    let wrong = if attempt.1 == "000000" {
        "999999"
    } else {
        "000000"
    };
    for _ in 0..4 {
        assert!(matches!(
            now.verify_code(&mut store, ALICE, &attempt.0, wrong, DEVICE_A, None),
            Err(Error::Denied)
        ));
    }
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert!(matches!(
        now.verify_code(&mut store, ALICE, &attempt.0, wrong, DEVICE_A, None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        verify(&now, &mut store, ALICE, &attempt, DEVICE_A),
        Err(Error::Denied)
    ));
    assert_eq!(
        now.request_code(&mut store, &mut Inbox::default(), ALICE)
            .unwrap(),
        CodeRequest::Throttled {
            retry_after_seconds: 60
        }
    );
    let second = send(&at(START + 60), &mut store, ALICE);
    assert!(matches!(
        verify(&at(START + 660), &mut store, ALICE, &second, DEVICE_A),
        Err(Error::Denied)
    ));
    let now = at(START + 661);
    let third = send(&now, &mut store, ALICE);
    assert!(matches!(
        now.verify_code(&mut store, ALICE, &third.0, "bad", DEVICE_A, None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        verify(&now, &mut store, ALICE, &third, DEVICE_A),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn a_refused_resend_reports_the_remaining_delay_without_extending_it() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let first = send(&at(START), &mut store, ALICE);
    let mut inbox = Inbox::default();
    for elapsed in [54, 58, 59] {
        assert_eq!(
            at(START + elapsed)
                .request_code(&mut store, &mut inbox, ALICE)
                .unwrap(),
            CodeRequest::Throttled {
                retry_after_seconds: 60 - elapsed
            }
        );
    }
    assert!(inbox.0.is_empty());
    let now = at(START + 60);
    let replacement = send(&now, &mut store, ALICE);
    assert!(matches!(
        verify(&now, &mut store, ALICE, &first, DEVICE_A),
        Err(Error::Denied)
    ));
    ticket(&now, &mut store, ALICE, &replacement, DEVICE_A);
}

#[test]
fn successful_sign_ins_release_only_the_resend_delay_after_global_sign_out() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let now = at(START);
    let first = register(&now, &mut store, ALICE, DEVICE_A);
    sign_in(&now, &mut store, ALICE, SECOND_DEVICE);
    let session = store.authenticate(first.expose()).unwrap();
    store.sign_out_all(&session).unwrap();
    sign_in(&now, &mut store, ALICE, DEVICE_A);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    sign_in(&now, &mut store, ALICE, SECOND_DEVICE);
    sign_in(&now, &mut store, ALICE, DEVICE_A);
    let mut inbox = Inbox::default();
    assert_eq!(
        at(START + 1)
            .request_code(&mut store, &mut inbox, ALICE)
            .unwrap(),
        CodeRequest::Throttled {
            retry_after_seconds: 3599
        }
    );
    assert!(inbox.0.is_empty());
    send(&at(START + 3600), &mut store, ALICE);
}

#[test]
fn request_limits_apply_to_any_address_and_expired_rows_can_be_pruned() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let known_at = at(START);
    register(&known_at, &mut store, ALICE, DEVICE_A);
    send(&known_at, &mut store, BOB);
    for n in 1..5 {
        let now = at(START + n * 60);
        send(&now, &mut store, ALICE);
        send(&now, &mut store, BOB);
    }
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let now = at(START + 3599);
    let mut inbox = Inbox::default();
    for email in [ALICE, BOB] {
        assert_eq!(
            now.request_code(&mut store, &mut inbox, email).unwrap(),
            CodeRequest::Throttled {
                retry_after_seconds: 1
            }
        );
    }
    assert!(inbox.0.is_empty());
    let now = at(START + 3600);
    send(&now, &mut store, ALICE);
    let attempt = send(&now, &mut store, BOB);
    ticket(&now, &mut store, BOB, &attempt, DEVICE_B);
    for n in 0..502 {
        send(&now, &mut store, &format!("user{n}@example.test"));
    }
    assert_eq!(
        now.request_code(&mut store, &mut inbox, "other@example.test")
            .unwrap(),
        CodeRequest::Throttled {
            retry_after_seconds: 60
        }
    );
    assert!(inbox.0.is_empty());
    at(START + 7200).prune_expired(&mut store).unwrap();
    let row = connect(db.url())
        .query_one(
            "SELECT (SELECT count(*) FROM email_requests), (SELECT count(*) FROM email_challenges),
                (SELECT count(*) FROM creation_tickets)",
            &[],
        )
        .unwrap();
    for column in 0..3 {
        assert_eq!(row.get::<_, i64>(column), 0);
    }
    send(&at(START + 7200), &mut store, "other@example.test");
}

#[test]
fn portal_capacity_is_fixed_across_mailboxes_restarts_and_store_saturation() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let staff = |time| at(time).with_admin_mailbox(Some(ALICE));
    let now = staff(START);
    for email in [ALICE, BOB] {
        send(&now, &mut store, email);
    }
    assert_eq!(
        staff(START + 60)
            .reserve_admin_email(&mut store, ALICE)
            .unwrap(),
        AdminReservation::Reserved
    );
    assert_eq!(
        staff(START + 120)
            .reserve_admin_email(&mut store, ALICE)
            .unwrap(),
        AdminReservation::Reserved
    );
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let mut mail = Inbox::default();
    for offset in [120, 180] {
        for email in [ALICE, BOB] {
            send(&staff(START + offset), &mut store, email);
        }
    }
    let now = staff(START + 240);
    for email in [ALICE, BOB] {
        assert_eq!(
            now.request_code(&mut store, &mut mail, email).unwrap(),
            CodeRequest::Throttled {
                retry_after_seconds: 3360
            }
        );
    }
    assert_eq!(
        now.reserve_admin_email(&mut store, ALICE).unwrap(),
        AdminReservation::Exhausted
    );
    // Six customer sends, then 504 more. Neither staff charge sets the public wait.
    let mut conn = connect(db.url());
    conn.execute(
        "INSERT INTO email_requests SELECT 'user' || n || '@other.test', $1 FROM generate_series(1,504) n",
        &[&(START + 240)],
    ).unwrap();
    assert_eq!(
        now.request_code(&mut store, &mut mail, "extra@other.test")
            .unwrap(),
        CodeRequest::Throttled {
            retry_after_seconds: 3360
        }
    );
    assert_eq!(
        conn.query_one("SELECT count(*) FROM email_requests", &[])
            .unwrap()
            .get::<_, i64>(0),
        512
    );
    // Removing access cannot release capacity still in use.
    assert_eq!(
        at(START + 240)
            .request_code(&mut store, &mut mail, ALICE)
            .unwrap(),
        CodeRequest::Throttled {
            retry_after_seconds: 3360
        }
    );
    send(&at(START + 3840), &mut store, ALICE);
}

#[test]
fn activation_honors_customer_sends_from_before_the_reservation() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    for n in 0..5 {
        send(&at(START + n * 60), &mut store, ALICE);
    }
    let now = at(START + 300).with_admin_mailbox(Some(ALICE));
    assert_eq!(
        now.reserve_admin_email(&mut store, ALICE).unwrap(),
        AdminReservation::Exhausted
    );
    assert_eq!(
        now.request_code(&mut store, &mut Inbox::default(), ALICE)
            .unwrap(),
        CodeRequest::Throttled {
            retry_after_seconds: 3420
        }
    );
    let now = at(START + 3600).with_admin_mailbox(Some(ALICE));
    assert_eq!(
        now.reserve_admin_email(&mut store, ALICE).unwrap(),
        AdminReservation::Reserved
    );
    for n in 0..5 {
        let now = at(START + 3600 + n * 60).with_admin_mailbox(Some(ALICE));
        send(&now, &mut store, "other@customer.test");
    }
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
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let first = send(&at(START), &mut store, ALICE);
    let now = at(START + 60);
    let mut mail = Fails(String::new());
    assert_eq!(
        now.request_code(&mut store, &mut mail, ALICE).unwrap(),
        CodeRequest::Unavailable
    );
    let failed: String = connect(db.url())
        .query_one(
            "SELECT encode(id, 'hex') FROM email_challenges WHERE email = $1",
            &[&ALICE],
        )
        .unwrap()
        .get(0);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert!(matches!(
        verify(&now, &mut store, ALICE, &first, DEVICE_A),
        Err(Error::Denied)
    ));
    assert!(matches!(
        now.verify_code(&mut store, ALICE, &failed, &mail.0, DEVICE_A, None),
        Err(Error::Denied)
    ));
    assert_eq!(
        now.request_code(&mut store, &mut Inbox::default(), ALICE)
            .unwrap(),
        CodeRequest::Throttled {
            retry_after_seconds: 60
        }
    );
    let now = at(START + 120);
    let retry = send(&now, &mut store, ALICE);
    assert!(matches!(
        verify(&now, &mut store, ALICE, &retry, DEVICE_A),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn an_older_delivery_cannot_overwrite_a_newer_challenge() {
    struct Delayed<'a> {
        url: &'a str,
        clock: &'a Cell<i64>,
        replacement: Option<(String, String)>,
    }
    impl MailDelivery for Delayed<'_> {
        fn deliver(&mut self, email: &str, _: &Secret) -> std::result::Result<(), DeliveryFailed> {
            let mut store = Store::open(self.url, false).unwrap();
            self.clock.set(START + 60);
            self.replacement = Some(send(&at(self.clock.get()), &mut store, email));
            Ok(())
        }
    }
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let auth = at(START);
    let mut mail = Delayed {
        url: db.url(),
        clock: auth.time.as_ref().unwrap(),
        replacement: None,
    };
    assert_eq!(
        auth.request_code(&mut store, &mut mail, ALICE).unwrap(),
        CodeRequest::Unavailable
    );
    assert!(matches!(
        verify(
            &at(START + 61),
            &mut store,
            ALICE,
            &mail.replacement.unwrap(),
            DEVICE_A
        ),
        Ok(VerifiedCode::CreationRequired(_))
    ));
}

#[test]
fn concurrent_use_of_one_code_and_one_ticket_has_one_winner_at_each_step() {
    fn race<T: Send>(url: &str, operation: impl Fn(&mut Store) -> Result<T> + Sync) -> T {
        let connections = [(), ()].map(|()| Store::open(url, false).unwrap());
        let barrier = Barrier::new(2);
        let [first, second] = thread::scope(|scope| {
            connections
                .map(|mut store| {
                    let (barrier, operation) = (&barrier, &operation);
                    scope.spawn(move || {
                        barrier.wait();
                        operation(&mut store)
                    })
                })
                .map(|thread| thread.join().unwrap())
        });
        match (first, second) {
            (Ok(winner), Err(Error::Denied)) | (Err(Error::Denied), Ok(winner)) => winner,
            _ => panic!("expected exactly one accepted submission and one denial"),
        }
    }
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let attempt = send(&at(START), &mut store, ALICE);
    let VerifiedCode::CreationRequired(pending) = race(db.url(), |store| {
        verify(&at(START + 1), store, ALICE, &attempt, DEVICE_A)
    }) else {
        panic!("expected a creation ticket");
    };
    let bearer = race(db.url(), |store| {
        at(START + 2).confirm_creation(store, pending.expose(), DEVICE_A, None)
    });
    assert!(store.authenticate(bearer.expose()).is_ok());
}

#[test]
fn sign_out_only_revokes_the_presented_session_and_keeps_device_access() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let first = register(&at(START), &mut store, ALICE, DEVICE_A);
    let owner = store.authenticate(first.expose()).unwrap();
    let scope = crate::V1AccountScope {
        service: store.v1_service_namespace(),
        account: store.v1_session_identity(&owner).unwrap().0,
    };
    let copy = store.reserve_v1_copy(&owner, scope, [1; 32]).unwrap();
    let peer = sign_in(&at(START + 60), &mut store, ALICE, SECOND_DEVICE);
    store.sign_out(&owner).unwrap();
    assert!(matches!(
        store.authenticate(first.expose()),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.check_v1_reservation(&owner, scope, copy),
        Err(Error::Denied)
    ));
    assert!(store.authenticate(peer.expose()).is_ok());

    let renewed = sign_in(&at(START + 120), &mut store, ALICE, DEVICE_A);
    assert!(matches!(store.sign_out(&owner), Err(Error::Denied)));
    let current = store.authenticate(renewed.expose()).unwrap();
    assert_eq!(current.device_id(), owner.device_id());
    assert!(store.check_v1_reservation(&current, scope, copy).is_ok());
    assert!(store.authenticate(peer.expose()).is_ok());
}

#[test]
fn a_concurrent_sign_in_always_keeps_the_replacement_session() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let mut other = Store::open(db.url(), false).unwrap();
    let first = register(&at(START), &mut store, ALICE, DEVICE_A);
    let owner = store.authenticate(first.expose()).unwrap();
    let previous = sign_in(&at(START + 60), &mut store, ALICE, SECOND_DEVICE);
    let selected = store
        .account_sessions(&owner)
        .unwrap()
        .into_iter()
        .find(|r| !r.current)
        .unwrap()
        .session_id;
    let attempt = send(&at(START + 120), &mut store, ALICE);
    let barrier = Barrier::new(2);
    let replacement = thread::scope(|scope| {
        let renewal = scope.spawn(|| {
            barrier.wait();
            verify(&at(START + 120), &mut other, ALICE, &attempt, SECOND_DEVICE).unwrap()
        });
        barrier.wait();
        assert!(matches!(
            store.sign_out_session(&owner, &selected),
            Ok(()) | Err(Error::Conflict)
        ));
        renewal.join().unwrap()
    });
    let VerifiedCode::SignedIn(replacement) = replacement else {
        panic!()
    };
    assert!(matches!(
        store.authenticate(previous.expose()),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.sign_out_session(&owner, &selected),
        Err(Error::Conflict)
    ));
    store.authenticate(replacement.expose()).unwrap();
}

#[test]
fn replacing_the_caller_invalidates_a_pending_remote_sign_out() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let first = register(&at(START), &mut store, ALICE, DEVICE_A);
    let owner = store.authenticate(first.expose()).unwrap();
    let peer = sign_in(&at(START + 60), &mut store, ALICE, SECOND_DEVICE);
    let target = store
        .account_sessions(&owner)
        .unwrap()
        .into_iter()
        .find(|r| !r.current)
        .unwrap()
        .session_id;
    sign_in(&at(START + 120), &mut store, ALICE, DEVICE_A);
    assert!(matches!(store.account_sessions(&owner), Err(Error::Denied)));
    assert!(matches!(
        store.sign_out_session(&owner, &target),
        Err(Error::Denied)
    ));
    store.authenticate(peer.expose()).unwrap();
}

#[test]
fn sign_out_all_revokes_materialized_sessions_but_preserves_reservations_for_the_same_device() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let first = register(&at(START), &mut store, ALICE, DEVICE_A);
    let owner = store.authenticate(first.expose()).unwrap();
    let scope = crate::V1AccountScope {
        service: store.v1_service_namespace(),
        account: store.v1_session_identity(&owner).unwrap().0,
    };
    let copy = store.reserve_v1_copy(&owner, scope, [1; 32]).unwrap();
    let second = sign_in(&at(START + 60), &mut store, ALICE, SECOND_DEVICE);
    let other = store.authenticate(second.expose()).unwrap();
    assert_ne!(other.device_id(), owner.device_id());
    assert!(matches!(
        store.check_v1_reservation(&other, scope, copy),
        Err(Error::Denied)
    ));
    let foreign = register(&at(START + 60), &mut store, BOB, DEVICE_B);
    let auth = at(START + 120);
    let attempt = send(&auth, &mut store, ALICE);
    assert!(matches!(
        verify(&auth, &mut store, ALICE, &attempt, DEVICE_B),
        Err(Error::Denied)
    ));
    assert!(matches!(
        verify(&auth, &mut store, ALICE, &attempt, DEVICE_A),
        Err(Error::Denied)
    ));

    Store::open(db.url(), false)
        .unwrap()
        .sign_out_all(&other)
        .unwrap();
    for (session, issued) in [(&owner, &first), (&other, &second)] {
        assert!(matches!(
            store.authenticate(issued.expose()),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.check_v1_reservation(session, scope, copy),
            Err(Error::Denied)
        ));
        assert!(matches!(store.sign_out_all(session), Err(Error::Denied)));
    }
    assert!(matches!(
        store.check_v1_reservation(&owner, scope, copy),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.reserve_v1_copy(&owner, scope, [2; 32]),
        Err(Error::Denied)
    ));
    assert!(store.authenticate(foreign.expose()).is_ok());

    let resumed = sign_in(&at(START + 180), &mut store, ALICE, DEVICE_A);
    let resumed = store.authenticate(resumed.expose()).unwrap();
    assert_eq!(resumed.device_id(), owner.device_id());
    assert!(matches!(
        store.check_v1_reservation(&owner, scope, copy),
        Err(Error::Denied)
    ));
    store.check_v1_reservation(&resumed, scope, copy).unwrap();
}
