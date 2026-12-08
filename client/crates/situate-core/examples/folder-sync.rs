#[cfg(not(unix))]
fn main() -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
#[path = "folder_sync/snapshot.rs"]
mod snapshot;

#[cfg(unix)]
fn main() -> snapshot::Result<()> {
    journey::two_rounds()?;
    journey::interrupted_transfer()?;
    journey::conflict()?;
    println!("Two rounds reopened with their file history, conversations, and attachment.");
    println!("The interrupted transfer and conflicting edits left the existing copies unchanged.");
    Ok(())
}

#[cfg(unix)]
mod journey {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use serde_json::json;
    use situate_core::{
        ai_storage::Storage,
        content::{ContentStore, SaveOutcome},
        conversation_history::HistoryEntry,
        workspaces,
    };
    use tempfile::TempDir;

    use super::snapshot::{Result, Snapshot};

    const NOTE: &str = "garden.md";
    const CHAT: &str = "garden";
    const BASE_TEXT: &str = "The beds need watering.\n";
    const FIRST_TEXT: &str = "Water the beds on Tuesday.\n";
    const SECOND_TEXT: &str = "Water the beds on Tuesday and Friday.\n";
    const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\n\x00\xff";

    struct Fixture {
        _directory: TempDir,
        root: PathBuf,
        base: PathBuf,
        left: PathBuf,
        right: PathBuf,
        base_revision: String,
    }

    impl Fixture {
        fn new() -> Result<Self> {
            let directory = tempfile::tempdir()?;
            let root = directory.path().canonicalize()?;
            let base = PathBuf::from(workspaces::create(&root, "common")?.handle);
            let base_revision = {
                let _lease = situate_migrations::prepare(&base)?;
                let mut files = ContentStore::open(&base)?;
                let outcome = files.create_text(NOTE, BASE_TEXT)?;
                storage(&base)?.create_conversation(CHAT, "Garden planner")?;
                saved_revision(outcome)?
            };
            let initial = Snapshot::capture(&base, &root)?;
            let left = initial.all().transfer(&root, "left")?;
            let right = initial.all().transfer(&root, "right")?;
            Ok(Self {
                _directory: directory,
                root,
                base,
                left,
                right,
                base_revision,
            })
        }

        fn merge(&self, base: &Path, left: &Path, right: &Path, name: &str) -> Result<PathBuf> {
            let base = Snapshot::capture(base, &self.root)?;
            let left = Snapshot::capture(left, &self.root)?;
            let right = Snapshot::capture(right, &self.root)?;
            Snapshot::reconcile(&base, &left, &right)?.transfer(&self.root, name)
        }
    }

    fn storage(path: &Path) -> Result<Storage> {
        Ok(Storage::open(path, &workspaces::inspect(path)?.id)?)
    }

    fn saved_revision(outcome: SaveOutcome) -> Result<String> {
        match outcome {
            SaveOutcome::Saved {
                history_revision, ..
            } => Ok(history_revision),
            _ => Err("The note did not produce confirmed history".into()),
        }
    }

    fn edit_note(path: &Path, text: &str) -> Result<String> {
        let _lease = situate_migrations::prepare(path)?;
        let mut files = ContentStore::open(path)?;
        let base = files.read_text(NOTE)?;
        saved_revision(files.save(NOTE, &base, text)?)
    }

    fn first_turn(path: &Path) -> Result<String> {
        let _lease = situate_migrations::prepare(path)?;
        let storage = storage(path)?;
        let id = storage.put_attachment("image/png", "beds.png", IMAGE)?.id;
        let user = HistoryEntry::new(
            "user-1",
            None,
            "message",
            json!({"message": {"role": "user", "timestamp": 1, "content": [
                {"type": "text", "text": "What is next for the beds?"},
                {"type": "image", "data": format!("attachment:{id}"), "mimeType": "image/png"}
            ]}}),
        );
        let reply = reply("assistant-1", "user-1", "Check the soil.", 2);
        storage.append_conversation_entries(CHAT, 0, &[user, reply], Some("assistant-1"))?;
        Ok(id)
    }

    fn second_turn(path: &Path) -> Result<()> {
        let _lease = situate_migrations::prepare(path)?;
        let storage = storage(path)?;
        let chat = storage
            .read_conversation_metadata(CHAT)?
            .ok_or("Missing chat")?;
        let user = HistoryEntry::new(
            "user-2",
            Some("assistant-1".into()),
            "message",
            json!({"message": {"role": "user", "timestamp": 3, "content": "Log the plan."}}),
        );
        let reply = reply("assistant-2", "user-2", "The plan is ready.", 4);
        storage.append_conversation_entries(
            CHAT,
            chat.revision,
            &[user, reply],
            Some("assistant-2"),
        )?;
        Ok(())
    }

    fn reply(id: &str, parent: &str, text: &str, timestamp: u64) -> HistoryEntry {
        HistoryEntry::new(
            id,
            Some(parent.to_owned()),
            "message",
            json!({"message": {"role": "assistant", "timestamp": timestamp,
                "content": [{"type": "text", "text": text}], "usage": null, "stopReason": "stop"}}),
        )
    }

    fn verify_note(path: &Path, text: &str, history: &[&str]) -> Result<()> {
        let _lease = situate_migrations::prepare(path)?;
        let files = ContentStore::open(path)?;
        assert_eq!(files.read_text(NOTE)?.text, text);
        let found = files.file_history(NOTE)?;
        assert_eq!(
            found
                .iter()
                .map(|record| record.revision.as_str())
                .collect::<Vec<_>>(),
            history
        );
        assert_eq!(
            files.read_file_revision(NOTE, history.last().unwrap())?,
            BASE_TEXT.as_bytes()
        );
        Ok(())
    }

    fn verify_chat(path: &Path, attachment: &str, entries: &[&str]) -> Result<()> {
        let _lease = situate_migrations::prepare(path)?;
        let storage = storage(path)?;
        let page = storage.read_conversation_history(CHAT, None, 10)?;
        assert_eq!(
            page.entries
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            entries
        );
        assert_eq!(
            page.entries[0].data["message"]["content"][1]["data"],
            format!("attachment:{attachment}")
        );
        assert_eq!(storage.read_attachment(attachment)?.1, IMAGE);
        assert_eq!(
            page.metadata.selected_entry_id.as_deref(),
            entries.last().copied()
        );
        Ok(())
    }

    #[cfg_attr(test, test)]
    pub(super) fn two_rounds() -> Result<()> {
        let fixture = Fixture::new()?;
        let first = edit_note(&fixture.left, FIRST_TEXT)?;
        let attachment = first_turn(&fixture.right)?;
        fs::write(fixture.left.join(".situate/layout.json"), b"{}")?;
        let one = fixture.merge(&fixture.base, &fixture.left, &fixture.right, "round-one")?;
        assert!(!one.join(".situate/layout.json").exists());
        verify_note(&one, FIRST_TEXT, &[&first, &fixture.base_revision])?;
        verify_chat(&one, &attachment, &["user-1", "assistant-1"])?;

        let common = Snapshot::capture(&one, &fixture.root)?;
        let left = common.all().transfer(&fixture.root, "left-next")?;
        let right = common.all().transfer(&fixture.root, "right-next")?;
        drop(common);
        second_turn(&left)?;
        let second = edit_note(&right, SECOND_TEXT)?;

        let obsolete = fixture.merge(&fixture.base, &left, &right, "obsolete-base");
        assert!(obsolete.is_err());
        assert!(!fixture.root.join("obsolete-base").exists());
        let two = fixture.merge(&one, &left, &right, "round-two")?;
        verify_note(
            &two,
            SECOND_TEXT,
            &[&second, &first, &fixture.base_revision],
        )?;
        verify_chat(
            &two,
            &attachment,
            &["user-1", "assistant-1", "user-2", "assistant-2"],
        )?;
        assert_eq!(
            Snapshot::capture(&two, &fixture.root)?,
            Snapshot::capture(
                &fixture.merge(&two, &two, &two, "unchanged")?,
                &fixture.root
            )?
        );
        Ok(())
    }

    #[cfg_attr(test, test)]
    pub(super) fn interrupted_transfer() -> Result<()> {
        let fixture = Fixture::new()?;
        let revision = edit_note(&fixture.left, FIRST_TEXT)?;
        let attachment = first_turn(&fixture.right)?;
        let base = Snapshot::capture(&fixture.base, &fixture.root)?;
        let left = Snapshot::capture(&fixture.left, &fixture.root)?;
        let right = Snapshot::capture(&fixture.right, &fixture.root)?;
        let selection = Snapshot::reconcile(&base, &left, &right)?;
        let stage = tempfile::tempdir_in(&fixture.root)?;
        selection.receive_files(stage.path())?;
        assert_eq!(fs::read_to_string(stage.path().join(NOTE))?, FIRST_TEXT);
        let result = selection.publish_received(&fixture.root, stage.path(), "incoming");
        assert_eq!(
            result.unwrap_err().to_string(),
            "Incomplete or changed workspace transfer"
        );
        assert!(!fixture.root.join("incoming").exists());
        verify_note(&fixture.base, BASE_TEXT, &[&fixture.base_revision])?;
        assert!(
            storage(&fixture.base)?
                .read_conversation_history(CHAT, None, 10)?
                .entries
                .is_empty()
        );
        let received = selection.transfer(&fixture.root, "incoming")?;
        verify_note(&received, FIRST_TEXT, &[&revision, &fixture.base_revision])?;
        verify_chat(&received, &attachment, &["user-1", "assistant-1"])?;
        assert!(selection.transfer(&fixture.root, "common").is_err());
        assert_eq!(Snapshot::capture(&fixture.base, &fixture.root)?, base);
        Ok(())
    }

    #[cfg_attr(test, test)]
    pub(super) fn conflict() -> Result<()> {
        let fixture = Fixture::new()?;
        edit_note(&fixture.left, FIRST_TEXT)?;
        edit_note(&fixture.right, SECOND_TEXT)?;
        let left = Snapshot::capture(&fixture.left, &fixture.root)?;
        let right = Snapshot::capture(&fixture.right, &fixture.root)?;
        let failed = fixture.merge(&fixture.base, &fixture.left, &fixture.right, "conflict");
        assert_eq!(
            failed.unwrap_err().to_string(),
            "Both copies changed files or file history"
        );
        assert!(!fixture.root.join("conflict").exists());
        assert_eq!(Snapshot::capture(&fixture.left, &fixture.root)?, left);
        assert_eq!(Snapshot::capture(&fixture.right, &fixture.root)?, right);
        Ok(())
    }
}
