use std::{io::Write as _, marker::PhantomData};

use zeroize::Zeroizing;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RecoveryPdfError {
    InvalidKey,
    InvalidSheetText,
    ViewerLifetimeUnavailable,
}

pub(crate) struct RecoveryPdf<'key> {
    _bytes: Zeroizing<Vec<u8>>,
    _key: PhantomData<&'key Zeroizing<String>>,
}

impl<'key> RecoveryPdf<'key> {
    /// Call with the newly generated key's native export and localized sheet text.
    /// The PDF is held only in memory and must not outlive that export.
    pub(crate) fn generate(
        key: &'key Zeroizing<String>,
        workspace: &str,
        title: &str,
        storage_hint: &str,
    ) -> Result<Self, RecoveryPdfError> {
        let hex = key
            .strip_prefix("situate-r1-")
            .ok_or(RecoveryPdfError::InvalidKey)?;
        if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(RecoveryPdfError::InvalidKey);
        }
        let title = sheet_text(title, 44)?;
        let workspace = sheet_text(workspace, 200)?;
        let storage_hint = sheet_text(storage_hint, 200)?;

        // The text limits keep the PDF below this capacity, so the buffer never reallocates.
        let mut pdf = Zeroizing::new(Vec::with_capacity(4096));
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = [0; 6];
        for (index, object) in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>",
        ]
        .into_iter()
        .enumerate()
        {
            offsets[index] = pdf.len();
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
        }

        offsets[4] = pdf.len();
        pdf.extend_from_slice(b"5 0 obj\n<< /Length 6 0 R >>\nstream\n");
        let start = pdf.len();
        text_line(&mut pdf, &title, 18, 760);
        let mut y = 728;
        for line in workspace.chunks(66) {
            text_line(&mut pdf, line, 12, y);
            y -= 18;
        }
        // The validated alphabet is PDF-literal safe. Write the key once, without an intermediate copy.
        writeln!(
            pdf,
            "BT /F1 11 Tf 50 {} Td ({}) Tj ET",
            y - 16,
            key.as_str()
        )
        .unwrap();
        y -= 48;
        for line in storage_hint.chunks(80) {
            text_line(&mut pdf, line, 10, y);
            y -= 16;
        }
        let length = pdf.len() - start;
        pdf.extend_from_slice(b"endstream\nendobj\n");
        offsets[5] = pdf.len();
        writeln!(pdf, "6 0 obj\n{length}\nendobj").unwrap();
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            pdf,
            "trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .unwrap();
        Ok(Self {
            _bytes: pdf,
            _key: PhantomData,
        })
    }

    pub(crate) fn open_in_system_viewer(self) -> Result<(), RecoveryPdfError> {
        // Launch completion does not report when the viewer releases the document or any copies.
        Err(RecoveryPdfError::ViewerLifetimeUnavailable)
    }
}

fn sheet_text(text: &str, max_chars: usize) -> Result<Vec<u8>, RecoveryPdfError> {
    let mut bytes = Vec::new();
    for character in text.trim().chars() {
        if bytes.len() == max_chars {
            return Err(RecoveryPdfError::InvalidSheetText);
        }
        bytes.push(match character {
            ' '..='~' | '\u{a0}'..='\u{ff}' => character as u8,
            '’' => 0x92,
            '–' => 0x96,
            '—' => 0x97,
            _ => return Err(RecoveryPdfError::InvalidSheetText),
        });
    }
    if bytes.is_empty() {
        return Err(RecoveryPdfError::InvalidSheetText);
    }
    Ok(bytes)
}

fn text_line(pdf: &mut Vec<u8>, bytes: &[u8], size: u32, y: u32) {
    write!(pdf, "BT /F1 {size} Tf 50 {y} Td <").unwrap();
    for byte in bytes {
        write!(pdf, "{byte:02x}").unwrap();
    }
    pdf.extend_from_slice(b"> Tj ET\n");
}

#[cfg(test)]
#[path = "recovery_pdf/tests.rs"]
mod tests;
