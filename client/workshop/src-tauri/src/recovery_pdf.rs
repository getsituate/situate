use std::{io::Write, path::PathBuf, process::Command, sync::Mutex};

use tempfile::{Builder, TempDir};

#[derive(Default)]
pub(crate) struct RecoveryDocuments(Mutex<Option<TempDir>>);

impl RecoveryDocuments {
    pub(crate) fn clear(&self) {
        if let Ok(mut directory) = self.0.lock() {
            directory.take();
        }
    }

    fn write_pdf(&self, pdf: &[u8]) -> std::io::Result<PathBuf> {
        let mut directory = self
            .0
            .lock()
            .map_err(|_| std::io::Error::other("Recovery document storage is unavailable"))?;
        if directory.is_none() {
            *directory = Some(Builder::new().prefix("situate-workshop-").tempdir()?);
        }
        let mut file = Builder::new()
            .prefix("Situate Recovery Key ")
            .suffix(".pdf")
            .tempfile_in(directory.as_ref().unwrap().path())?;
        file.write_all(pdf)?;
        let (_, path) = file.keep()?;
        Ok(path)
    }
}

fn text(value: &str) -> String {
    use std::fmt::Write;
    let mut hex = String::new();
    for character in value.chars() {
        let byte = match character {
            '’' => 0x92,
            '–' => 0x96,
            '—' => 0x97,
            ' '..='~' | '\u{a0}'..='\u{ff}' => character as u8,
            _ => b'?',
        };
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

pub(crate) fn build_pdf(workspace: &str, version: u32) -> Option<String> {
    use std::fmt::Write;
    let workspace = workspace.trim();
    if workspace.is_empty() || workspace.chars().count() > 200 || version == 0 {
        return None;
    }
    let copy: serde_json::Value = serde_json::from_str(include_str!(
        "../../src/localization/en.synchronization.json"
    ))
    .ok()?;
    let mut stream = String::new();
    let mut line = |value: &str, size: u32, y: u32| {
        writeln!(stream, "BT /F1 {size} Tf 56 {y} Td <{}> Tj ET", text(value)).unwrap();
    };
    line(copy["recoveryKeySheetTitle"].as_str()?, 24, 755);
    let mut y = 723;
    let name: Vec<_> = workspace.chars().collect();
    for chunk in name.chunks(40) {
        line(&chunk.iter().collect::<String>(), 12, y);
        y -= 18;
    }
    line(&format!("SITUATE-DEMO-{version:04}"), 20, y - 25);
    line(copy["recoveryKeySheetStorage"].as_str()?, 11, y - 60);
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
    }
    let xref = pdf.len();
    let size = offsets.len() + 1;
    write!(pdf, "xref\n0 {size}\n0000000000 65535 f \n").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    write!(
        pdf,
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    )
    .unwrap();
    Some(pdf)
}

pub(crate) fn open(
    workspace: &str,
    version: u32,
    documents: &RecoveryDocuments,
) -> Result<(), &'static str> {
    let pdf = build_pdf(workspace, version).ok_or("invalid_recovery_document")?;
    let path = documents
        .write_pdf(pdf.as_bytes())
        .map_err(|_| "pdf_creation_failed")?;
    #[cfg(target_os = "macos")]
    let status = Command::new("/usr/bin/open").arg("--").arg(path).status();
    #[cfg(target_os = "windows")]
    let status = Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(path)
        .status();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let status = Command::new("xdg-open").arg(path).status();
    match status {
        Ok(status) if status.success() => Ok(()),
        _ => Err("pdf_open_failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::{RecoveryDocuments, build_pdf, text};

    #[test]
    fn creates_a_printable_document_from_text_only() {
        let pdf = build_pdf("Café (Field notes)", 17).unwrap();
        assert!(pdf.starts_with("%PDF-1.4\n"));
        assert!(pdf.contains(&format!("<{}> Tj", text("Café (Field notes)"))));
        assert!(pdf.contains(&format!("<{}> Tj", text("SITUATE-DEMO-0017"))));
        let xref = pdf.rsplit_once("startxref\n").unwrap().1;
        let offset: usize = xref.lines().next().unwrap().parse().unwrap();
        assert!(pdf[offset..].starts_with("xref\n"));
        assert!(build_pdf("", 17).is_none());
        assert!(build_pdf("Field notes", 0).is_none());
    }

    #[test]
    fn documents_survive_opening_and_are_removed_at_workshop_exit() {
        let documents = RecoveryDocuments::default();
        let pdf = build_pdf("Field notes", 1).unwrap();
        let a = documents.write_pdf(pdf.as_bytes()).unwrap();
        let b = documents.write_pdf(pdf.as_bytes()).unwrap();
        assert_ne!(a, b);
        assert_eq!(a.extension().unwrap(), "pdf");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), pdf);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(a.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        documents.clear();
        assert!(!a.exists());
        assert!(!b.exists());
    }
}
