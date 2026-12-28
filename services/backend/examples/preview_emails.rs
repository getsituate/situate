//! Send synthetic messages to local Mailpit or export their MIME source.
use std::{env, time::Duration};

use lettre::{SmtpTransport, Transport};
use situate_backend::account::CodeEmail;

fn main() {
    let target = env::args()
        .nth(1)
        .expect("expected a local SMTP port or --json");
    let mailpit = (target != "--json").then(|| {
        SmtpTransport::builder_dangerous("127.0.0.1")
            .port(target.parse().expect("invalid local SMTP port"))
            .timeout(Some(Duration::from_secs(3)))
            .build()
    });
    for (name, purpose, code) in [
        ("admin", CodeEmail::Admin, "037241"),
        ("delete-account", CodeEmail::DeleteAccount, "619204"),
        ("delete-copy", CodeEmail::DeleteCopy, "758139"),
        ("restart", CodeEmail::Restart, "372581"),
        ("sign-in", CodeEmail::SignIn, "012345"),
    ] {
        let Ok(message) = purpose.message(
            "sync@example.test".parse().unwrap(),
            "reader@example.test".parse().unwrap(),
            code,
        ) else {
            panic!("invalid preview message");
        };
        if let Some(transport) = &mailpit {
            transport
                .send(&message)
                .expect("local SMTP delivery failed");
        } else {
            let source = String::from_utf8(message.formatted()).expect("UTF-8 email");
            println!(
                "{}",
                serde_json::json!({ "name": name, "code": code, "source": source })
            );
        }
    }
}
