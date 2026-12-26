use lettre::{
    Address, Message,
    message::{Attachment, Mailbox, MultiPart, SinglePart, header::ContentType},
};

use super::{CODE_LIFETIME, DeliveryFailed};

#[derive(Clone, Copy)]
pub enum CodeEmail {
    SignIn,
    Admin,
    Restart,
    DeleteCopy,
    DeleteAccount,
}

struct Content {
    subject: &'static str,
    title: &'static str,
    introduction: &'static str,
    next_step: &'static str,
}

const SAFETY: &str = "Never share this code. If you didn’t request it, ignore this email.";

impl CodeEmail {
    fn content(self) -> Content {
        match self {
            Self::SignIn => Content {
                subject: "Your Situate sign-in code",
                title: "Sign in to Situate",
                introduction: "Enter this code in the Situate app on the device where you requested it.",
                next_step: "This code verifies your email address. To unlock a workspace on a new device, you’ll also need a connected device or that workspace’s recovery key.",
            },
            Self::Admin => Content {
                subject: "Your Situate admin sign-in code",
                title: "Sign in to Situate Admin",
                introduction: "Enter this code at admin.getsituate.com in the browser where you requested it.",
                next_step: "This code gives you access to bug reports and account information. Don’t enter it in the Situate app.",
            },
            Self::Restart => Content {
                subject: "Code to restart sync in Situate",
                title: "Restart sync?",
                introduction: "If you confirm the restart, your local workspace will replace the online copy. You’ll lose any changes that exist only online.",
                next_step: "Enter this code in Situate to review and confirm the restart.",
            },
            Self::DeleteCopy => Content {
                subject: "Code to delete an online copy in Situate",
                title: "Delete the online copy?",
                introduction: "If you confirm, this workspace will stop syncing on all devices. You’ll keep your local files but lose any changes that exist only online.",
                next_step: "Enter this code in Situate, then confirm that you want to delete the online copy.",
            },
            Self::DeleteAccount => Content {
                subject: "Code to delete your Situate account",
                title: "Delete your account?",
                introduction: "If you confirm, you’ll lose access to your account and all its online workspaces. Files on your devices won’t be deleted. Before you continue, download any workspaces that exist only online.",
                next_step: "Enter this code in Situate, then confirm that you want to delete your account.",
            },
        }
    }

    fn render(self, code: &str) -> (&'static str, String, String) {
        let Content {
            subject,
            title,
            introduction,
            next_step,
        } = self.content();
        let minutes = CODE_LIFETIME / 60;
        let expiry = if matches!(self, Self::Restart) {
            format!("Valid for up to {minutes} minutes")
        } else {
            format!("Valid for {minutes} minutes")
        };
        let plain =
            format!("{title}\n\n{introduction}\n\n{code}\n{expiry}\n\n{next_step}\n\n{SAFETY}");
        let html = format!(
            include_str!("email/message.html.in"),
            title = title,
            introduction = introduction,
            code = code,
            expiry = expiry,
            next_step = next_step,
            safety = SAFETY,
        );
        (subject, plain, html)
    }

    pub fn message(
        self,
        sender: Address,
        recipient: Address,
        code: &str,
    ) -> Result<Message, DeliveryFailed> {
        if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(DeliveryFailed);
        }
        let (subject, plain, html) = self.render(code);
        let header = Attachment::new_inline("header@situate".into()).body(
            include_bytes!("email/header.png").to_vec(),
            ContentType::parse("image/png").expect("valid PNG media type"),
        );
        let alternative = MultiPart::alternative()
            .singlepart(SinglePart::plain(plain))
            .multipart(
                MultiPart::related()
                    .singlepart(SinglePart::html(html))
                    .singlepart(header),
            );
        Message::builder()
            .from(Mailbox::new(Some("Situate".into()), sender))
            .to(Mailbox::new(None, recipient))
            .subject(subject)
            .multipart(alternative)
            .map_err(|_| DeliveryFailed)
    }
}

#[cfg(test)]
mod tests;
