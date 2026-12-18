use super::{INVALID, private_directory};
use situate_core::{ai_storage::Storage, conversation_history::HistoryEntry};
use std::{
    fs, io,
    path::Path,
    sync::{Mutex, OnceLock},
    time::Instant,
};

static PROFILE: OnceLock<Profile> = OnceLock::new();

#[derive(serde::Serialize)]
pub(super) struct Profile {
    name: String,
    sample: String,
    chats: usize,
}

pub(super) fn profile() -> Option<&'static Profile> {
    PROFILE.get()
}

pub(super) fn configure(step: &str) -> Result<(), &'static str> {
    let Some(value) = std::env::var_os("SITUATE_SMOKE_AGING").filter(|v| !v.is_empty()) else {
        return Ok(());
    };
    let (name, sample) = value
        .to_str()
        .and_then(|v| v.split_once(':'))
        .ok_or(INVALID)?;
    if !matches!(step, "publisher" | "receiver")
        || !matches!(
            name,
            "small" | "chat" | "five-years" | "calibration" | "extreme"
        )
        || sample.len() != 40
        || !sample.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(INVALID);
    }
    PROFILE
        .set(Profile {
            name: name.into(),
            sample: sample.into(),
            chats: match name {
                "calibration" => 40,
                "extreme" => 50_000,
                _ => 0,
            },
        })
        .map_err(|_| INVALID)
}

// Only the freshly created publisher in the owned smoke profile receives a
// prebuilt pack. Never replace history initialized by a workspace migration.
pub(super) fn install(root: &Path, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let source = root.join("aging.git");
    let target = path.join(".situate/history.git");
    if !private_directory(&source)?
        || !matches!(target.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        return Err(INVALID.into());
    }
    fs::write(path.join("Daily.md"), "# Garden\n")?;
    fs::rename(source, target)?;
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "Generates five years of commits with the native VM fixture runner"]
fn packed_history_opens_and_accepts_an_individual_edit() {
    use situate_core::content::{ContentStore, SaveOutcome};
    let private = tempfile::tempdir().unwrap();
    let root = private.path().canonicalize().unwrap();
    let generated = std::process::Command::new("node")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts"))
        .args(["--input-type=module", "--eval", "import {seedHistory} from './native-smoke-sync-aging.mjs'; console.log((await seedHistory(process.argv[1],182500)).sample)"])
        .arg(&root)
        .output().unwrap();
    assert!(generated.status.success());
    let sample = String::from_utf8(generated.stdout).unwrap();
    let location = situate_core::workspaces::create(&root, "Garden").unwrap();
    let path = Path::new(&location.handle);
    let _lease = crate::workspace_preparation::prepare_local(path).unwrap();
    install(&root, path).unwrap();
    let mut store = ContentStore::open(path).unwrap();
    assert_eq!(
        store.read_revision("Daily.md", sample.trim()).unwrap(),
        b"Garden log 91250\n"
    );
    let storage = Storage::open(path, &location.id).unwrap();
    Profile {
        name: "five-years".into(),
        chats: 0,
        sample,
    }
    .populate(path, &storage)
    .unwrap();
    let base = store.read_text("Daily.md").unwrap();
    assert_eq!(base.text, "# Garden\n");
    assert!(matches!(
        store
            .save("Daily.md", &base, "# Garden\nspring days\n")
            .unwrap(),
        SaveOutcome::Saved { .. }
    ));
    drop(store);
    let reopened = ContentStore::open(path).unwrap();
    assert_eq!(
        reopened.read_text("Daily.md").unwrap().text,
        "# Garden\nspring days\n"
    );
}

pub(super) fn scale() -> bool {
    profile().is_some_and(|p| p.chats > 0)
}

enum Capture {
    Idle,
    Armed,
    Running(Instant),
    Done(u128),
}

static CAPTURE: Mutex<Capture> = Mutex::new(Capture::Idle);

pub(super) fn capture(action: &str) -> Result<String, &'static str> {
    let mut state = CAPTURE.lock().map_err(|_| INVALID)?;
    match (action, &*state) {
        ("arm", Capture::Idle) => *state = Capture::Armed,
        ("read", Capture::Done(us)) => {
            let result = us.to_string();
            *state = Capture::Idle;
            return Ok(result);
        }
        _ => return Err(INVALID),
    }
    Ok(String::new())
}

pub(super) fn begin_capture() -> bool {
    let mut state = CAPTURE.lock().expect("capture timer");
    match *state {
        Capture::Armed => *state = Capture::Running(Instant::now()),
        // Include retries until a validated snapshot succeeds.
        Capture::Running(_) => (),
        _ => return false,
    }
    true
}

pub(super) fn finish_capture() {
    let mut state = CAPTURE.lock().expect("capture timer");
    if let Capture::Running(start) = *state {
        *state = Capture::Done(start.elapsed().as_micros());
    }
}

impl Profile {
    fn populate_scale(
        &self,
        path: &Path,
        storage: &Storage,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let started = Instant::now();
        let files = self.chats * 2;
        let mut note: Vec<_> = b"Garden observations after watering. "
            .iter()
            .copied()
            .cycle()
            .take(500_000)
            .collect();
        for n in 0..files {
            let directory = path.join(format!("Beds-{:04}", n / 100));
            if n.is_multiple_of(100) {
                fs::create_dir(&directory)?;
            }
            note[..6].copy_from_slice(format!("{n:06}").as_bytes());
            fs::write(directory.join(format!("bed-{n}.md")), &note)?;
        }
        for n in 0..self.chats {
            let id = format!("archive-{n}");
            let chat = storage.create_conversation(&id, &format!("Garden record {n}"))?;
            let mut entries = Vec::with_capacity(20);
            for i in 0..20 {
                let text = format!("Observation {id}/{i}");
                let content = if n.is_multiple_of(2) && i == 19 {
                    // A one-pixel GIF with a distinct RGB palette entry for each bed.
                    let mut gif = *b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
                    gif[13..15].copy_from_slice(&(n as u16).to_be_bytes());
                    let image =
                        storage.put_attachment("image/gif", &format!("bed-{n}.gif"), &gif)?;
                    serde_json::json!([
                        {"type":"text","text":text},
                        {"type":"image","mimeType":"image/gif","data":format!("attachment:{}",image.id)}
                    ])
                } else {
                    serde_json::Value::String(text)
                };
                entries.push(HistoryEntry::new(
                    format!("m{i}"),
                    (i > 0).then(|| format!("m{}", i - 1)),
                    "message",
                    serde_json::json!({"message":{
                        "role":"user", "content":content,
                        "timestamp":1_609_459_200_000_u64 + (n * 20 + i) as u64 * 157_680_000_000 / (self.chats * 20) as u64
                    }}),
                ));
            }
            storage.append_conversation_entries(&id, chat.revision, &entries, Some("m19"))?;
        }
        super::super::progress(
            "",
            "aging-seed",
            serde_json::json!({
                "profile":self.name, "archiveFiles":files, "archiveFileBytes":files * note.len(),
                "archiveChats":self.chats, "archiveMessages":self.chats * 20,
                "archiveAttachments":self.chats / 2, "ms":started.elapsed().as_millis()
            }),
        );
        Ok(())
    }

    pub(super) fn populate(
        &self,
        path: &Path,
        storage: &Storage,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let started = Instant::now();
        if self.chats > 0 {
            return self.populate_scale(path, storage);
        }
        let months = if self.name == "small" { 0 } else { 60 };
        let notes_per_month = if self.name == "five-years" { 21 } else { 0 };
        let observation = "Review the garden notes for this week. "
            .repeat(if self.name == "chat" { 320 } else { 20 });
        for month in 0..months {
            let folder = path.join(format!("Archive-{month:03}"));
            if notes_per_month > 0 {
                fs::create_dir(&folder)?;
            }
            for day in 0..notes_per_month {
                let note: String = (0..40).map(|i| format!(
                    "Garden log {month:03}/{day:02}: sample {i:03}, temperature {}. Soil moisture measured after watering.\n",
                    (month * 71 + day * 31 + i * 19) % 35,
                )).collect();
                fs::write(folder.join(format!("day-{day:02}.md")), note)?;
            }
            for j in 0..2 {
                let id = format!("journal-{month:03}-{j}");
                let chat = storage.create_conversation(&id, "Archive")?;
                let entries: Vec<_> = (0..40).map(|i| HistoryEntry::new(
                    format!("m{i}"),
                    (i > 0).then(|| format!("m{}", i - 1)),
                    "message",
                    serde_json::json!({"message": {
                        "role": "user",
                        "timestamp": 1_609_459_200_000_i64 + i64::from(month) * 2_592_000_000 + i64::from(i),
                        "content": format!("Observation {id}/{i}: {observation}"),
                    }}),
                )).collect();
                storage.append_conversation_entries(&id, chat.revision, &entries, Some("m39"))?;
            }
        }
        super::super::progress(
            "",
            "aging-seed",
            serde_json::json!({
                "profile": self.name, "archiveFiles": months * notes_per_month, "archiveMessages": months * 80,
                "archiveBodyBytes": observation.len() * months as usize * 80,
                "ms": started.elapsed().as_millis(),
            }),
        );
        Ok(())
    }
}
