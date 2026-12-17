use super::{INVALID, private_directory};
use situate_core::{ai_storage::Storage, conversation_history::HistoryEntry};
use std::{fs, io, path::Path, sync::OnceLock, time::Instant};

static PROFILE: OnceLock<Profile> = OnceLock::new();

#[derive(serde::Serialize)]
pub(super) struct Profile {
    name: String,
    sample: String,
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
        || !matches!(name, "small" | "five-years")
        || sample.len() != 40
        || !sample.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(INVALID);
    }
    PROFILE
        .set(Profile {
            name: name.into(),
            sample: sample.into(),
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

impl Profile {
    pub(super) fn populate(
        &self,
        path: &Path,
        storage: &Storage,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let started = Instant::now();
        let months = if self.name == "five-years" { 60 } else { 0 };
        for month in 0..months {
            let folder = path.join(format!("Archive-{month:03}"));
            fs::create_dir(&folder)?;
            for day in 0..21 {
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
                        "content": format!("Observation {id}/{i}: {}", "Review the garden notes for this week. ".repeat(20)),
                    }}),
                )).collect();
                storage.append_conversation_entries(&id, chat.revision, &entries, Some("m39"))?;
            }
        }
        super::super::progress(
            "",
            "aging-seed",
            serde_json::json!({
                "profile": self.name, "archiveFiles": months * 21, "archiveMessages": months * 80,
                "ms": started.elapsed().as_millis(),
            }),
        );
        Ok(())
    }
}
