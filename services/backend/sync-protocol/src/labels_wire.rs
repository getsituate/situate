use std::collections::BTreeMap;

use crate::{
    AccountScope, Error, UuidV4,
    cbor::{self, Decoder},
};

const READ: u64 = 59;
const UPDATE: u64 = 60;
pub const MAX_LABEL_IDS: usize = 1024;
const MAX_NAME: usize = 1024;
const MAX_HOST: usize = 255;
pub const MAX_LABEL_REPLY_BYTES: usize = (MAX_NAME + MAX_HOST + 64) * MAX_LABEL_IDS;

pub enum LabelRequest {
    Read {
        scope: AccountScope,
        copies: Vec<UuidV4>,
        devices: Vec<UuidV4>,
    },
    Update {
        scope: AccountScope,
        device: UuidV4,
        hostname: Option<String>,
        workspace: Option<(UuidV4, String)>,
    },
}

#[derive(Default)]
pub struct Labels {
    pub copies: BTreeMap<UuidV4, String>,
    pub devices: BTreeMap<UuidV4, String>,
}

impl LabelRequest {
    pub fn scope(&self) -> AccountScope {
        match self {
            Self::Read { scope, .. } | Self::Update { scope, .. } => *scope,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut out = self.scope().record_envelope(match self {
            Self::Read { .. } => READ,
            Self::Update { .. } => UPDATE,
        });
        match self {
            Self::Read {
                copies, devices, ..
            } => {
                cbor::array(&mut out, 2);
                write_ids(&mut out, copies)?;
                write_ids(&mut out, devices)?;
            }
            Self::Update {
                device,
                hostname,
                workspace,
                ..
            } => {
                cbor::array(&mut out, 3);
                cbor::bytes(&mut out, device.as_bytes());
                match hostname {
                    Some(name) => cbor::bytes(&mut out, name_bytes(name, MAX_HOST)?),
                    None => cbor::null(&mut out),
                }
                match workspace {
                    Some((copy, name)) => {
                        cbor::array(&mut out, 2);
                        cbor::bytes(&mut out, copy.as_bytes());
                        cbor::bytes(&mut out, name_bytes(name, MAX_NAME)?);
                    }
                    None => cbor::null(&mut out),
                }
            }
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        if let Ok(scope) = AccountScope::read_envelope(&mut input, READ) {
            input.array(2)?;
            let copies = read_ids(&mut input)?;
            let devices = read_ids(&mut input)?;
            input.finish()?;
            return Ok(Self::Read {
                scope,
                copies,
                devices,
            });
        }
        let mut input = Decoder(bytes);
        let scope = AccountScope::read_envelope(&mut input, UPDATE)?;
        input.array(3)?;
        let device = UuidV4::from_bytes(input.bytes_fixed()?)?;
        let hostname = if input.consume_null() {
            None
        } else {
            Some(read_name(&mut input, MAX_HOST)?)
        };
        let workspace = if input.consume_null() {
            None
        } else {
            input.array(2)?;
            Some((
                UuidV4::from_bytes(input.bytes_fixed()?)?,
                read_name(&mut input, MAX_NAME)?,
            ))
        };
        input.finish()?;
        Ok(Self::Update {
            scope,
            device,
            hostname,
            workspace,
        })
    }
}

impl Labels {
    pub fn encode(&self, request: &LabelRequest) -> Result<Vec<u8>, Error> {
        let LabelRequest::Read { scope, .. } = request else {
            return Err(Error::InvalidRecord);
        };
        let mut out = scope.record_envelope(READ);
        cbor::array(&mut out, 2);
        write_labels(&mut out, &self.copies, MAX_NAME)?;
        write_labels(&mut out, &self.devices, MAX_HOST)?;
        Ok(out)
    }

    pub fn decode(request: &LabelRequest, bytes: &[u8]) -> Result<Self, Error> {
        let LabelRequest::Read {
            scope,
            copies,
            devices,
        } = request
        else {
            return Err(Error::InvalidRecord);
        };
        let mut input = Decoder(bytes);
        if AccountScope::read_envelope(&mut input, READ)? != *scope {
            return Err(Error::InvalidRecord);
        }
        input.array(2)?;
        let copies = read_labels(&mut input, copies, MAX_NAME)?;
        let devices = read_labels(&mut input, devices, MAX_HOST)?;
        input.finish()?;
        Ok(Self { copies, devices })
    }
}

fn write_ids(out: &mut Vec<u8>, ids: &[UuidV4]) -> Result<(), Error> {
    if ids.len() > MAX_LABEL_IDS {
        return Err(Error::InvalidLength);
    }
    cbor::array(out, ids.len() as u64);
    for id in ids {
        cbor::bytes(out, id.as_bytes());
    }
    Ok(())
}

fn read_ids(input: &mut Decoder<'_>) -> Result<Vec<UuidV4>, Error> {
    let len = input.array_len()?;
    if len > MAX_LABEL_IDS as u64 {
        return Err(Error::InvalidLength);
    }
    (0..len)
        .map(|_| UuidV4::from_bytes(input.bytes_fixed()?))
        .collect()
}

pub fn valid_hostname(hostname: &str) -> bool {
    name_bytes(hostname, MAX_HOST).is_ok()
}

fn name_bytes(name: &str, max: usize) -> Result<&[u8], Error> {
    if name.len() > max || name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err(Error::InvalidRecord);
    }
    Ok(name.as_bytes())
}

fn read_name(input: &mut Decoder<'_>, max: usize) -> Result<String, Error> {
    let name = std::str::from_utf8(input.bytes(1, max)?).map_err(|_| Error::InvalidRecord)?;
    name_bytes(name, max)?;
    Ok(name.to_owned())
}

fn write_labels(
    out: &mut Vec<u8>,
    labels: &BTreeMap<UuidV4, String>,
    max: usize,
) -> Result<(), Error> {
    cbor::array(out, labels.len() as u64);
    for (id, name) in labels {
        cbor::array(out, 2);
        cbor::bytes(out, id.as_bytes());
        cbor::bytes(out, name_bytes(name, max)?);
    }
    Ok(())
}

fn read_labels(
    input: &mut Decoder<'_>,
    ids: &[UuidV4],
    max: usize,
) -> Result<BTreeMap<UuidV4, String>, Error> {
    let len = input.array_len()?;
    if len > ids.len() as u64 {
        return Err(Error::InvalidLength);
    }
    let mut labels = BTreeMap::new();
    for _ in 0..len {
        input.array(2)?;
        let id = UuidV4::from_bytes(input.bytes_fixed()?)?;
        if !ids.contains(&id) || labels.insert(id, read_name(input, max)?).is_some() {
            return Err(Error::InvalidRecord);
        }
    }
    Ok(labels)
}
