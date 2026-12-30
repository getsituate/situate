use crate::{
    MigrationDescriptor, MigrationError, MigrationErrorKind, Result, filesystem, registry,
};
use cap_std::fs::Dir;
use semver::Version;
use serde_json::{Value, json};

pub const FILE: &str = "migrations.json";
pub const LIMIT: u64 = 64 * 1024;

/// Validates the closed v1 bootstrap inventory, not arbitrary migration metadata.
pub fn validate_portable_bootstrap(bytes: &[u8], recipient: Option<&str>) -> Result<()> {
    let value = decode(bytes)?;
    let metadata = parse(&value)?;
    let release_floor = match metadata.position {
        2 => "0.1.6",
        3 => "2026.11.27",
        4 if metadata.is_development_four() => "2026.12.39",
        4 => "2026.12.42",
        5 => "2026.12.72",
        _ => return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata)),
    };
    let expected_fields = 2 + usize::from(metadata.reader_epoch.is_some());
    if value
        .as_object()
        .is_none_or(|fields| fields.len() != expected_fields)
        || metadata.legacy_floor != release_floor
    {
        return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
    }
    require_reader(&value, registry::MIGRATIONS)?;
    if let Some(recipient) = recipient {
        let app = Version::parse(recipient)
            .map_err(|_| MigrationError::new(MigrationErrorKind::InvalidMetadata))?;
        let minimum = Version::parse(release_floor)
            .map_err(|_| MigrationError::new(MigrationErrorKind::InvalidRegistry))?;
        if app.cmp_precedence(&minimum).is_lt() {
            return Err(MigrationError::update(release_floor));
        }
    }
    Ok(())
}

/// Writes unchanged bytes into a caller-owned unpublished marker, never a live workspace.
pub fn restore_portable_bootstrap(managed: &Dir, bytes: &[u8], recipient: &str) -> Result<()> {
    validate_portable_bootstrap(bytes, Some(recipient))?;
    if filesystem::exists(managed, FILE)? || filesystem::exists(managed, filesystem::CONTROL)? {
        return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
    }
    filesystem::replace(managed, FILE, bytes)
}

pub(crate) fn initial() -> Value {
    json!({"minimumAppVersion":"0.0.0","lastAppliedMigration":0})
}
pub(crate) struct Metadata<'a> {
    pub legacy_floor: &'a str,
    pub position: u64,
    pub reader_epoch: Option<u64>,
}

pub(crate) fn parse(value: &Value) -> Result<Metadata<'_>> {
    let invalid = || MigrationError::new(MigrationErrorKind::InvalidMetadata);
    let minimum = value
        .get("minimumAppVersion")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    Version::parse(minimum).map_err(|_| invalid())?;
    let position = value
        .get("lastAppliedMigration")
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    let reader_epoch = value
        .get("minimumReaderEpoch")
        .map(|epoch| {
            epoch
                .as_u64()
                .filter(|epoch| *epoch <= position)
                .ok_or_else(invalid)
        })
        .transpose()?;
    Ok(Metadata {
        legacy_floor: minimum,
        position,
        reader_epoch,
    })
}

impl Metadata<'_> {
    pub(crate) fn is_development_four(&self) -> bool {
        self.position == 4 && self.reader_epoch == Some(4) && self.legacy_floor == "2026.12.39"
    }
}

pub(crate) fn require_reader(value: &Value, migrations: &[MigrationDescriptor]) -> Result<u64> {
    let metadata = parse(value)?;
    let expected = registry::reader_at(migrations, metadata.position);
    if let Some(epoch) = metadata.reader_epoch {
        let supported = registry::reader_at(migrations, u64::MAX);
        if epoch > supported.epoch {
            return Err(MigrationError::new(
                MigrationErrorKind::ReaderUpdateRequired,
            ));
        }
        // The unreleased epoch 4 completed only the first three canonical steps.
        if metadata.is_development_four() && expected.legacy_floor == "2026.12.42" {
            return Ok(3);
        }
        if epoch != expected.epoch || metadata.legacy_floor != expected.legacy_floor {
            return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
        }
    } else if expected.epoch >= 4 {
        return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
    } else if metadata.legacy_floor != expected.legacy_floor
        // Before sealed releases, development builds recorded the package version for migration 3.
        && !(expected.epoch == 3 && metadata.position == 3 && metadata.legacy_floor == "0.1.6")
    {
        return Err(MigrationError::update(metadata.legacy_floor));
    }
    Ok(metadata.position)
}

pub(crate) fn advance(value: &mut Value, position: u64, migrations: &[MigrationDescriptor]) {
    let reader = registry::reader_at(migrations, position);
    value["minimumAppVersion"] = reader.legacy_floor.into();
    value["minimumReaderEpoch"] = reader.epoch.into();
    value["lastAppliedMigration"] = position.into();
}

pub(crate) fn load(dir: &Dir) -> Result<Option<Value>> {
    match dir.symlink_metadata(FILE) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) if !m.is_file() || m.len() > LIMIT => {
            return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
        }
        _ => {}
    }
    let bytes = filesystem::bounded_read(dir, FILE, LIMIT)?;
    Ok(Some(decode(&bytes)?))
}
pub(crate) fn decode(bytes: &[u8]) -> Result<Value> {
    if bytes.len() as u64 > LIMIT {
        return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
    }
    use serde::de::Deserializer;
    struct Object;
    impl<'de> serde::de::Visitor<'de> for Object {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a workspace compatibility object with unique fields")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Value, M::Error> {
            let mut fields = serde_json::Map::new();
            while let Some((key, value)) = map.next_entry::<String, Value>()? {
                if fields.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate compatibility field"));
                }
            }
            Ok(Value::Object(fields))
        }
    }
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = decoder
        .deserialize_map(Object)
        .map_err(|_| MigrationError::new(MigrationErrorKind::InvalidMetadata))?;
    decoder
        .end()
        .map_err(|_| MigrationError::new(MigrationErrorKind::InvalidMetadata))?;
    parse(&value)?;
    Ok(value)
}
pub(crate) fn save(dir: &Dir, value: &Value) -> Result<()> {
    parse(value)?;
    let bytes = serde_json::to_vec(value)
        .map_err(|_| MigrationError::new(MigrationErrorKind::InvalidMetadata))?;
    if bytes.len() as u64 > LIMIT {
        return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
    }
    filesystem::replace(dir, FILE, &bytes)
}
