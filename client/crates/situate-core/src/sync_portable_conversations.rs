//! Portable conversation records, independent of workspace reconstruction and admission.

use crate::{
    ai_storage::Storage,
    conversation_history::portable::{Records, stream},
    durable_storage,
};
use cap_std::{ambient_authority, fs::Dir};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    path::Path,
};

const MAX_WIRE_BYTES: usize = 64 * 1024 * 1024;

mod addition;
#[cfg(any(target_vendor = "apple", windows))]
mod continuation;
#[cfg(any(target_vendor = "apple", windows))]
mod git_change;
#[cfg(any(target_vendor = "apple", windows))]
pub use git_change::{ChatBatch, ChatChange, ChatStep};
#[cfg(any(target_vendor = "apple", windows))]
mod fork;
pub use addition::{ConversationAddition, confirm_conversation_addition};
#[cfg(any(target_vendor = "apple", windows))]
pub use fork::ConversationFork;
#[cfg(any(target_vendor = "apple", windows))]
pub use stream::git_tree::incremental::{ChatSnapshot, ChatTrees, RetainedChat};
pub use stream::git_tree::{read_git_tree, write_git_tree};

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
    encode(records)
}

fn encode(records: Records) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(&Bundle {
        version: 1,
        records,
    })
    .map_err(io::Error::other)?;
    if bytes.len() > MAX_WIRE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Portable conversation bundle exceeds its limit",
        ));
    }
    Ok(bytes)
}

/// Owns the stage until dropped. A process crash can leave private files behind.
#[derive(Debug)]
pub struct StagedConversations(tempfile::TempDir);

impl StagedConversations {
    pub fn path(&self) -> &Path {
        self.0.path()
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn defer_cleanup(&mut self) {
        self.0.disable_cleanup(true);
    }
}

/// Reconstructs local bundle bytes in a fresh private directory without opening or
/// activating a workspace. The staging parent must be stable, application-owned,
/// private and outside every workspace. Callers must authenticate network input
/// separately; this checks record shape and consistency, not provenance.
pub fn reconstruct(bytes: &[u8], private_staging: &Path) -> io::Result<StagedConversations> {
    let bundle = decode(bytes)?;
    let staged = fresh_stage(private_staging)?;
    let storage = open_records(&staged, "portable-validation")?;
    bundle.records.write_to_fresh_stage(&storage)?;
    if Records::capture(&storage)? != bundle.records {
        return Err(io::Error::other("Conversation staging verification failed"));
    }
    durable_storage::sync_directory(&storage.dir)?;
    Ok(staged)
}

/// Writes the version-2 stream without materializing the conversation store in memory.
/// Keep the source quiescent and discard partial output if capture fails.
pub fn capture_stream(source: &Storage, out: impl Write, byte_limit: u64) -> io::Result<()> {
    stream::capture(source, out, byte_limit)
}

/// Distinguishes a stream limit from a file-size error returned by the filesystem.
pub fn is_stream_limit_error(error: &io::Error) -> bool {
    stream::is_limit_error(error)
}

/// Validates a version-2 stream in an unregistered private stage. The caller must
/// authenticate the stream independently before using the stage.
pub fn reconstruct_stream(
    source: impl Read,
    private_staging: &Path,
    byte_limit: u64,
) -> io::Result<StagedConversations> {
    let staged = fresh_stage(private_staging)?;
    let storage = open_records(&staged, "portable-validation")?;
    stream::restore(source, &storage, byte_limit)?;
    durable_storage::sync_directory(&storage.dir)?;
    Ok(staged)
}

fn fresh_stage(private_staging: &Path) -> io::Result<StagedConversations> {
    let parent = private_staging.canonicalize()?;
    for ancestor in crate::durable_storage::storage_ancestors(&parent)? {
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
    Ok(StagedConversations(builder.tempdir_in(parent)?))
}

fn open_records(stage: &StagedConversations, scope: &str) -> io::Result<Storage> {
    let dir = Dir::open_ambient_dir(stage.path(), ambient_authority())?;
    Ok(Storage::from_dir(dir, stage.path(), scope))
}

fn invalid_bundle() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid portable conversation bundle",
    )
}

fn decode(bytes: &[u8]) -> io::Result<Bundle> {
    check_size(bytes)?;
    let bundle: Bundle = serde_json::from_slice(bytes).map_err(|_| invalid_bundle())?;
    if bundle.version != 1 {
        return Err(invalid_bundle());
    }
    Ok(bundle)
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
