import copy from "../localization/en.synchronization.json";
import { recoveryKey } from "./model";

function pdfText(text: string) {
  return Array.from(text, (character) => {
    const code = character.charCodeAt(0);
    const punctuation: Record<string, number> = {
      "’": 0x92,
      "–": 0x96,
      "—": 0x97,
    };
    const byte =
      punctuation[character] ??
      ((code >= 32 && code <= 126) || (code >= 160 && code <= 255) ? code : 63);
    return byte.toString(16).padStart(2, "0");
  }).join("");
}

export function recoveryKeyPdf(workspace: string, version: number) {
  const line = (text: string, size: number, y: number) =>
    `BT /F1 ${size} Tf 56 ${y} Td <${pdfText(text)}> Tj ET\n`;
  const characters = Array.from(workspace.trim());
  const name: string[] = [];
  for (let start = 0; start < characters.length; start += 40)
    name.push(characters.slice(start, start + 40).join(""));
  const y = 723 - name.length * 18;
  const contents =
    line(copy.recoveryKeySheetTitle, 24, 755) +
    name.map((part, index) => line(part, 12, 723 - index * 18)).join("") +
    line(recoveryKey(version), 20, y - 25) +
    line(copy.recoveryKeySheetStorage, 11, y - 60);
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    `<< /Length ${contents.length} >>\nstream\n${contents}endstream`,
  ];
  let pdf = "%PDF-1.4\n";
  const offsets = objects.map((object, index) => {
    const offset = pdf.length.toString().padStart(10, "0");
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return `${offset} 00000 n \n`;
  });
  const xref = pdf.length;
  const size = offsets.length + 1;
  return `${pdf}xref\n0 ${size}\n0000000000 65535 f \n${offsets.join("")}trailer\n<< /Size ${size} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
}

export function downloadRecoveryKeyPdf(workspace: string, version: number) {
  const url = URL.createObjectURL(
    new Blob([recoveryKeyPdf(workspace, version)], { type: "application/pdf" }),
  );
  const download = document.createElement("a");
  download.href = url;
  download.download = "Situate Recovery Key.pdf";
  document.body.append(download);
  download.click();
  download.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}
