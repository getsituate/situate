//! Portable conversation records, independent of workspace reconstruction and admission.

use crate::{ai_storage::Storage, conversation_history::portable::Records, durable_storage};
use cap_std::{ambient_authority, fs::Dir};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

const MAX_WIRE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    version: u8,
    records: Records,
}

/// Captures metadata v3 and history v1 for plain transcripts, retained inputs,
/// attachments, archive state and supported run records. Opaque tool payloads,
/// provider/model attribution, unknown fields and incomplete records block export
/// of the entire conversation store. Capture does not redact or rewrite records.
///
/// Keep the source closed and quiescent. Repeated reads detect visible drift but
/// do not provide a filesystem snapshot. Capture does not acquire a lock or read
/// device-local AI settings.
pub fn capture(source: &Storage) -> io::Result<Vec<u8>> {
    let records = Records::capture(source)?;
    if records != Records::capture(source)? {
        return Err(io::Error::other(
            "Conversation records changed during capture",
        ));
    }
    let bytes = serde_json::to_vec(&Bundle {
        version: 1,
        records,
    })
    .map_err(io::Error::other)?;
    check_size(&bytes)?;
    Ok(bytes)
}

/// Owns the stage until dropped. A process crash can leave private files behind.
#[derive(Debug)]
pub struct StagedConversations(tempfile::TempDir);

impl StagedConversations {
    pub fn path(&self) -> &Path {
        self.0.path()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn defer_cleanup(&mut self) {
        self.0.disable_cleanup(true);
    }
}

/// Reconstructs local bundle bytes in a fresh private directory without opening or
/// activating a workspace. The staging parent must be stable, application-owned,
/// private and outside every workspace. Callers must authenticate network input
/// separately; this checks record shape and consistency, not provenance.
pub fn reconstruct(bytes: &[u8], private_staging: &Path) -> io::Result<StagedConversations> {
    check_size(bytes)?;
    let bundle: Bundle = serde_json::from_slice(bytes).map_err(|_| invalid_bundle())?;
    if bundle.version != 1 {
        return Err(invalid_bundle());
    }
    let parent = private_staging.canonicalize()?;
    for ancestor in parent.ancestors() {
        match ancestor.join(".situate").symlink_metadata() {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Conversation staging must be outside workspaces",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".portable-conversations-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(parent)?;
    let staged = StagedConversations(stage);
    let storage = open_records(&staged, "portable-validation")?;
    bundle.records.write_to_fresh_stage(&storage)?;
    if Records::capture(&storage)? != bundle.records {
        return Err(io::Error::other("Conversation staging verification failed"));
    }
    durable_storage::sync_directory(&storage.dir)?;
    Ok(staged)
}

fn open_records(stage: &StagedConversations, scope: &str) -> io::Result<Storage> {
    let dir = Dir::open_ambient_dir(stage.path(), ambient_authority())?;
    Ok(Storage::from_directory(dir, stage.path(), scope))
}

fn invalid_bundle() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid portable conversation bundle",
    )
}

fn check_size(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_WIRE_BYTES {
        return Err(invalid_bundle());
    }
    Ok(())
}

#[cfg(test)]
#[path = "sync_portable_conversations/tests.rs"]
mod tests;
