use super::*;
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use ring::digest::{Digest, SHA256, digest};

pub const CATALOG_BYTES: usize = 2 * 1024 * 1024;
const KEY_ID_END: usize = 1 + 32;
const HEADER: usize = KEY_ID_END + 12;
const TAG: usize = 16;

#[derive(Clone, PartialEq)]
pub struct CatalogKey(Zeroizing<[u8; 32]>);

impl CatalogKey {
    pub fn new() -> Result<Self, String> {
        Ok(Self(Zeroizing::new(
            local_secret::random().map_err(|_| ERROR)?,
        )))
    }

    fn id(&self) -> Digest {
        digest(&SHA256, self.0.as_slice())
    }

    fn open(&self, name: &str, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        local_secret::open(
            bytes[0],
            self.0.as_slice(),
            &bytes[KEY_ID_END..HEADER],
            name.as_bytes(),
            &bytes[HEADER..],
        )
        .map_err(|_| INVALID.into())
    }
}

impl Serialize for CatalogKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&Zeroizing::new(STANDARD_NO_PAD.encode(self.0.as_slice())))
    }
}

impl<'de> Deserialize<'de> for CatalogKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = Zeroizing::new(String::deserialize(deserializer)?);
        let mut key = Zeroizing::new([0; 32]);
        if STANDARD_NO_PAD.decode_slice(encoded.as_bytes(), key.as_mut()) != Ok(32) {
            return Err(serde::de::Error::custom(INVALID));
        }
        Ok(Self(key))
    }
}

fn catalog_name(workspace: &str, id: &str) -> Result<String, String> {
    check_id(id)?;
    Ok(format!("catalog-v1-{workspace}-{id}"))
}

impl Storage {
    fn authorized_catalog(&self, id: &str) -> Result<String, String> {
        let manifest = self.connection_manifest()?.ok_or(MISSING)?;
        self.authorize(&manifest)?;
        if !manifest.connections.iter().any(|r| r.id == id) {
            return Err(MISSING.into());
        }
        catalog_name(&manifest.workspace_id, id)
    }

    /// Hold the credential lock and use the published key. Only migration from a
    /// keyless record can write first: this replaces the connection's sole cache.
    pub fn save_connection_catalog(
        &self,
        id: &str,
        key: &CatalogKey,
        data: &[u8],
    ) -> Result<(), String> {
        if data.len() > CATALOG_BYTES {
            return Err(ERROR.into());
        }
        let name = self.authorized_catalog(id)?;
        let nonce = local_secret::random().map_err(|_| ERROR)?;
        let ciphertext = local_secret::seal(key.0.as_slice(), nonce, name.as_bytes(), data)
            .map_err(|_| ERROR)?;
        let mut bytes = Vec::with_capacity(HEADER + ciphertext.len());
        bytes.push(local_secret::VERSION);
        bytes.extend_from_slice(key.id().as_ref());
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(&ciphertext);
        if !Self::replace_verified(&self.device()?.dir, &name, &bytes, |stored| {
            key.open(&name, stored).map(|_| ())
        })? {
            return Err("native.ai.access.durability".into());
        }
        Ok(())
    }

    pub fn load_connection_catalog(
        &self,
        id: &str,
        key: &CatalogKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let name = self.authorized_catalog(id)?;
        let Some(bytes) = Self::read_bounded(
            &self.device()?.dir,
            &name,
            (HEADER + CATALOG_BYTES + TAG) as u64,
            INVALID,
        )?
        else {
            return Ok(None);
        };
        if bytes.len() < HEADER + TAG || bytes[0] != local_secret::VERSION {
            return Err(INVALID.into());
        }
        if &bytes[1..KEY_ID_END] != key.id().as_ref() {
            return Ok(None);
        }
        key.open(&name, &bytes).map(Some)
    }

    pub(super) fn remove_catalog(&self, workspace: &str, id: &str) -> Result<(), String> {
        let device = self.device()?;
        match device.dir.remove_file(catalog_name(workspace, id)?) {
            Ok(()) => crate::durable_storage::sync_directory(&device.dir).map_err(|_| ERROR.into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(ERROR.into()),
        }
    }
}
