use crate::ai_storage::{CONVERSATION_STORAGE_UNAVAILABLE as STORAGE, Storage};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use std::io;

pub(crate) const FILE: &str = "read-replies-v1";
pub(crate) const LIMIT: u64 = 12 * 1024 * 1024;

// Entry IDs survive conversation renaming during a fork. Fixed-width, sorted
// fingerprints let navigation look up a page without decoding the entire set.
type Key = [u8; 22];

fn key(entry: &str) -> Key {
    let mut result = [0; 22];
    URL_SAFE_NO_PAD
        .encode_slice(
            &digest(&SHA256, entry.as_bytes()).as_ref()[..16],
            &mut result,
        )
        .unwrap();
    result
}

pub(crate) fn validate(bytes: &[u8]) -> io::Result<&[Key]> {
    let (keys, tail) = bytes.as_chunks::<22>();
    if bytes.len() as u64 > LIMIT
        || !tail.is_empty()
        || !keys.windows(2).all(|pair| pair[0] < pair[1])
        || !bytes
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || keys.iter().any(|k| !b"AQgw".contains(&k[21]))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(keys)
}

impl Storage {
    fn receipt_bytes(&self) -> Result<Vec<u8>, String> {
        match self.read_named(FILE, LIMIT)? {
            None => Ok(Vec::new()),
            Some(bytes) if bytes.is_empty() => Err(STORAGE.into()),
            Some(bytes) => Ok(bytes),
        }
    }

    pub fn read_replies(&self, entries: Vec<String>) -> Result<Vec<String>, String> {
        let bytes = self.receipt_bytes()?;
        let keys = validate(&bytes).map_err(|_| STORAGE)?;
        Ok(entries
            .into_iter()
            .filter(|id| keys.binary_search(&key(id)).is_ok())
            .collect())
    }

    pub fn mark_reply_read(&self, conversation: &str, entry: &str) -> Result<(), String> {
        let _lock = self.lock_conversation(true)?;
        let metadata = self
            .read_conversation_metadata_unlocked(conversation)?
            .ok_or(STORAGE)?;
        if metadata.reply_entry_id() != Some(entry) {
            return Ok(());
        }
        let mut bytes = self.receipt_bytes()?;
        let keys = validate(&bytes).map_err(|_| STORAGE)?;
        let key = key(entry);
        let Err(position) = keys.binary_search(&key) else {
            return Ok(());
        };
        let offset = position * key.len();
        bytes.splice(offset..offset, key);
        self.save_read_replies(&bytes)
    }

    pub(crate) fn save_read_replies(&self, bytes: &[u8]) -> Result<(), String> {
        validate(bytes).map_err(|_| STORAGE)?;
        if !self.replace(FILE, &format!("{FILE}-{}.tmp", uuid::Uuid::new_v4()), bytes)? {
            return Err("native.ai.conversation.durability".into());
        }
        Ok(())
    }
}
