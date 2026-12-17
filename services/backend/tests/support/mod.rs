use situate_backend::{
    Session, Store,
    account::{AccountAuth, CodeRequest, DeliveryFailed, MailDelivery, Secret, VerifiedCode},
};

#[derive(Default)]
pub struct Inbox(Option<String>);

impl MailDelivery for Inbox {
    fn deliver(&mut self, _: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.0 = Some(code.expose().to_owned());
        Ok(())
    }
}

pub fn fresh_device() -> String {
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).unwrap();
    hex::encode(secret)
}

pub fn verify(store: &mut Store, address: &str, credential: &str) -> VerifiedCode {
    let auth = AccountAuth::new([42; 32]);
    let mut inbox = Inbox::default();
    let CodeRequest::Sent(challenge) = auth.request_code(store, &mut inbox, address).unwrap()
    else {
        panic!("expected a delivered code");
    };
    auth.verify_code(
        store,
        address,
        &challenge,
        inbox.0.as_ref().unwrap(),
        credential,
        None,
    )
    .unwrap()
}

pub fn register(store: &mut Store, address: &str) -> Session {
    let credential = fresh_device();
    let VerifiedCode::CreationRequired(ticket) = verify(store, address, &credential) else {
        panic!("expected an account creation ticket");
    };
    let bearer = AccountAuth::new([42; 32])
        .confirm_creation(store, ticket.expose(), &credential, None)
        .unwrap();
    store.authenticate(bearer.expose()).unwrap()
}
