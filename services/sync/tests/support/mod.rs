use situate_sync::{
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

pub fn verify(store: &mut Store, address: &str) -> VerifiedCode {
    let auth = AccountAuth::new([42; 32]);
    let mut inbox = Inbox::default();
    let CodeRequest::Sent(challenge) = auth.request_code(store, &mut inbox, address).unwrap()
    else {
        panic!("expected a delivered code");
    };
    auth.verify_code(store, address, &challenge, inbox.0.as_ref().unwrap(), None)
        .unwrap()
}

pub fn register(store: &mut Store, address: &str) -> Session {
    let VerifiedCode::CreationRequired(ticket) = verify(store, address) else {
        panic!("expected an account creation ticket");
    };
    let issued = AccountAuth::new([42; 32])
        .confirm_creation(store, ticket.expose())
        .unwrap();
    store.authenticate(issued.bearer.expose()).unwrap()
}
