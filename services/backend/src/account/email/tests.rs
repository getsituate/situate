use super::*;

#[test]
fn both_alternatives_explain_the_action_and_preserve_the_code() {
    for (purpose, action, context) in [
        (CodeEmail::Admin, "admin sign-in", "bug reports"),
        (CodeEmail::SignIn, "sign-in", "recovery key"),
        (
            CodeEmail::Restart,
            "restart sync",
            "replace the online copy",
        ),
        (
            CodeEmail::DeleteCopy,
            "delete an online copy",
            "stop syncing",
        ),
        (
            CodeEmail::DeleteAccount,
            "delete your Situate account",
            "all its online workspaces",
        ),
    ] {
        let (subject, plain, html) = purpose.render("012345");
        assert!(subject.contains(action));
        assert!(!subject.contains("012345"));
        assert!(!html.contains("https:"));
        assert!(html.contains("src=\"cid:header@situate\""));
        for body in [plain, html] {
            assert_eq!(body.matches("012345").count(), 1);
            let (before, after) = body.split_once("012345").unwrap();
            assert!(after.contains("10 minutes"));
            assert!(after.contains(SAFETY));
            if matches!(purpose, CodeEmail::Admin) {
                assert!(before.contains("admin.getsituate.com"));
                assert!(after.contains(context));
            } else if matches!(purpose, CodeEmail::SignIn) {
                assert!(after.contains(context));
            } else {
                assert!(before.contains(context));
                assert!(after.contains("confirm"));
            }
            assert_eq!(
                after.contains("up to"),
                matches!(purpose, CodeEmail::Restart)
            );
        }
    }
}

#[test]
fn only_six_ascii_digits_can_enter_the_template() {
    for code in ["12345", "1234567", "<b>123", "12\r\n34", "\u{ff11}\u{ff12}"] {
        assert!(
            CodeEmail::SignIn
                .message(
                    "sync@example.test".parse().unwrap(),
                    "reader@example.test".parse().unwrap(),
                    code,
                )
                .is_err()
        );
    }
}
