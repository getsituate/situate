use super::{RecoveryPdf, RecoveryPdfError, Zeroizing};

const SAMPLE_KEY: &str =
    "situate-r1-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TITLE: &str = "Workspace recovery key";
const STORAGE: &str = "Keep this key separate from the workspace. Don’t share it.";

#[test]
fn sheet_contains_the_exact_key_and_literal_workspace_label() {
    let key = Zeroizing::new(SAMPLE_KEY.to_owned());
    let sheet = RecoveryPdf::generate(&key, " Café (Field notes) \\ ", TITLE, STORAGE).unwrap();
    let pdf = std::str::from_utf8(&sheet._bytes).unwrap();
    assert!(pdf.starts_with("%PDF-1.4\n"));
    assert!(pdf.contains("<20436166e920284669656c64206e6f74657329205c20> Tj ET"));
    assert!(pdf.lines().any(|line| {
        line.split_once(" Td (")
            .and_then(|(_, text)| text.strip_suffix(") Tj ET"))
            == Some(SAMPLE_KEY)
    }));
    assert_eq!(pdf.matches(SAMPLE_KEY).count(), 1);
}

#[test]
fn maximum_sheet_has_valid_object_offsets_and_stream_length() {
    let key = Zeroizing::new(SAMPLE_KEY.to_owned());
    let sheet =
        RecoveryPdf::generate(&key, &"W".repeat(200), &"T".repeat(44), &"S".repeat(200)).unwrap();
    let pdf = std::str::from_utf8(&sheet._bytes).unwrap();
    let (_, trailer_offset) = pdf.rsplit_once("startxref\n").unwrap();
    let xref: usize = trailer_offset.lines().next().unwrap().parse().unwrap();
    let entries = pdf[xref..]
        .strip_prefix("xref\n0 7\n0000000000 65535 f \n")
        .unwrap();
    for (number, entry) in (1..=6).zip(entries.lines()) {
        let offset: usize = entry.strip_suffix(" 00000 n ").unwrap().parse().unwrap();
        assert!(pdf[offset..].starts_with(&format!("{number} 0 obj\n")));
    }
    let stream = pdf
        .split_once("\nstream\n")
        .unwrap()
        .1
        .split_once("endstream\n")
        .unwrap()
        .0;
    let declared: usize = pdf
        .split_once("6 0 obj\n")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(stream.len(), declared);
    assert!(pdf.len() < 4096);
}

#[test]
fn rejects_noncanonical_keys_before_generating_a_sheet() {
    for value in [
        SAMPLE_KEY[..SAMPLE_KEY.len() - 1].to_owned(),
        SAMPLE_KEY.replace('a', "A"),
        SAMPLE_KEY.replace('a', ")"),
        SAMPLE_KEY.replace("r1", "r2"),
        format!("{SAMPLE_KEY}\n"),
    ] {
        let key = Zeroizing::new(value);
        assert!(matches!(
            RecoveryPdf::generate(&key, "Field notes", TITLE, STORAGE),
            Err(RecoveryPdfError::InvalidKey)
        ));
    }
}

#[test]
fn rejects_workspace_labels_it_cannot_print_faithfully() {
    let key = Zeroizing::new(SAMPLE_KEY.to_owned());
    for workspace in [" ", "Field\nnotes", "東京", &"W".repeat(201)] {
        assert!(matches!(
            RecoveryPdf::generate(&key, workspace, TITLE, STORAGE),
            Err(RecoveryPdfError::InvalidSheetText)
        ));
    }
}

#[test]
fn system_viewer_handoff_fails_closed() {
    let key = Zeroizing::new(SAMPLE_KEY.to_owned());
    let sheet = RecoveryPdf::generate(&key, "Field notes", TITLE, STORAGE).unwrap();
    assert_eq!(
        sheet.open_in_system_viewer(),
        Err(RecoveryPdfError::ViewerLifetimeUnavailable)
    );
}
