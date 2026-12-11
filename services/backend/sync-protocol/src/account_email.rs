/// Keep the account lookup key stable without deciding which addresses SMTP can deliver to.
pub fn canonical_account_email(raw: &str) -> Option<String> {
    let email = raw.trim();
    // Bound the text admitted to account storage and reject protocol control characters.
    if email.is_empty() || email.len() > 1024 || email.chars().any(char::is_control) {
        return None;
    }
    Some(match email.rsplit_once('@') {
        Some((local, domain)) => format!("{local}@{}", domain.to_ascii_lowercase()),
        None => email.to_owned(),
    })
}
