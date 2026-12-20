//! Send synthetic verification emails to a local Mailpit SMTP port.
use std::{env, time::Duration};

use lettre::{SmtpTransport, Transport};
use situate_backend::account::CodeEmail;

fn main() {
    let port = env::args()
        .nth(1)
        .and_then(|port| port.parse().ok())
        .expect("usage: cargo run --example preview_emails -- <local SMTP port>");
    let mailpit = SmtpTransport::builder_dangerous("127.0.0.1")
        .port(port)
        .timeout(Some(Duration::from_secs(3)))
        .build();
    for (purpose, code) in [
        (CodeEmail::DeleteAccount, "619204"),
        (CodeEmail::DeleteCopy, "758139"),
        (CodeEmail::Restart, "372581"),
        (CodeEmail::SignIn, "012345"),
    ] {
        let Ok(message) = purpose.message(
            "sync@example.test".parse().unwrap(),
            "reader@example.test".parse().unwrap(),
            code,
        ) else {
            panic!("invalid preview message");
        };
        mailpit.send(&message).expect("local SMTP delivery failed");
    }
}
