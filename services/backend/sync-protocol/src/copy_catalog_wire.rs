use crate::cbor::{self, Decoder};
use crate::{AccountScope, Digest, Error, UuidV4};

const LIST_COPIES: u64 = 40;
const MAX_ROWS: usize = 128;
pub const MAX_COPY_CATALOG_DEVICES: usize = 64;
// Envelope and array: 59 bytes. Active row: 55 bytes plus 19 per device.
pub const MAX_COPY_CATALOG_BYTES: usize = 59 + MAX_ROWS * (55 + 19 * MAX_COPY_CATALOG_DEVICES);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyCatalogRequest {
    scope: AccountScope,
    after: Option<UuidV4>,
    limit: u8,
}

impl CopyCatalogRequest {
    pub fn new(scope: AccountScope, after: Option<UuidV4>, limit: u8) -> Result<Self, Error> {
        if limit == 0 || usize::from(limit) > MAX_ROWS {
            return Err(Error::InvalidRecord);
        }
        Ok(Self {
            scope,
            after,
            limit,
        })
    }

    pub fn scope(self) -> AccountScope {
        self.scope
    }

    pub fn after(self) -> Option<UuidV4> {
        self.after
    }

    pub fn limit(self) -> u8 {
        self.limit
    }

    pub fn encode(self) -> Vec<u8> {
        let mut out = self.scope.record_envelope(LIST_COPIES);
        cbor::array(&mut out, 2);
        write_uuid_or_null(&mut out, self.after);
        cbor::uint(&mut out, self.limit.into());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let scope = AccountScope::read_envelope(&mut input, LIST_COPIES)?;
        input.array(2)?;
        let after = read_uuid_or_null(&mut input)?;
        let limit = u8::try_from(input.uint()?).map_err(|_| Error::InvalidRecord)?;
        input.finish()?;
        Self::new(scope, after, limit)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CopyCatalogPage {
    pub rows: Vec<CopyCatalogRow>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CopyCatalogRow {
    pub copy: UuidV4,
    pub state: CopyCatalogState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CopyCatalogState {
    Active {
        tip: Digest,
        devices: Vec<(UuidV4, CopyDeviceStatus)>,
    },
    /// A hint only: the successor is not authorized by this response.
    Superseded { successor: UuidV4 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyDeviceStatus {
    Eligible,
    FencedOrRetired,
}

impl CopyCatalogPage {
    pub fn decode(request: CopyCatalogRequest, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_COPY_CATALOG_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if AccountScope::read_envelope(&mut input, LIST_COPIES)? != request.scope {
            return Err(Error::InvalidCbor);
        }
        let count = input.array_len()?;
        if count > u64::from(request.limit) {
            return Err(Error::InvalidRecord);
        }
        let rows = (0..count)
            .map(|_| CopyCatalogRow::read(&mut input))
            .collect::<Result<Vec<_>, _>>()?;
        input.finish()?;
        let page = Self { rows };
        page.check(request)?;
        Ok(page)
    }

    pub fn encode(&self, request: CopyCatalogRequest) -> Result<Vec<u8>, Error> {
        self.check(request)?;
        let mut out = request.scope.record_envelope(LIST_COPIES);
        cbor::array(&mut out, self.rows.len() as u64);
        for row in &self.rows {
            cbor::array(&mut out, 4);
            cbor::bytes(&mut out, row.copy.as_bytes());
            match &row.state {
                CopyCatalogState::Active { tip, devices } => {
                    cbor::bytes(&mut out, tip);
                    cbor::array(&mut out, devices.len() as u64);
                    for (device, status) in devices {
                        cbor::array(&mut out, 2);
                        cbor::bytes(&mut out, device.as_bytes());
                        cbor::uint(
                            &mut out,
                            match status {
                                CopyDeviceStatus::Eligible => 0,
                                CopyDeviceStatus::FencedOrRetired => 1,
                            },
                        );
                    }
                    cbor::null(&mut out);
                }
                CopyCatalogState::Superseded { successor } => {
                    cbor::null(&mut out);
                    cbor::array(&mut out, 0);
                    cbor::bytes(&mut out, successor.as_bytes());
                }
            }
        }
        Ok(out)
    }

    fn check(&self, request: CopyCatalogRequest) -> Result<(), Error> {
        if self.rows.len() > usize::from(request.limit) {
            return Err(Error::InvalidRecord);
        }
        let mut after = request.after;
        for row in &self.rows {
            if after.is_some_and(|id| id.as_bytes() >= row.copy.as_bytes()) {
                return Err(Error::InvalidRecord);
            }
            after = Some(row.copy);
            match &row.state {
                CopyCatalogState::Active { devices, .. }
                    if devices.is_empty()
                        || devices.len() > MAX_COPY_CATALOG_DEVICES
                        || devices
                            .windows(2)
                            .any(|p| p[0].0.as_bytes() >= p[1].0.as_bytes()) =>
                {
                    return Err(Error::InvalidRecord);
                }
                CopyCatalogState::Superseded { successor } if *successor == row.copy => {
                    return Err(Error::InvalidRecord);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl CopyCatalogRow {
    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(4)?;
        let copy = UuidV4::from_bytes(input.bytes_fixed()?)?;
        let tip = if input.consume_null() {
            None
        } else {
            Some(input.bytes_fixed()?)
        };
        let count = input.array_len()?;
        if count > MAX_COPY_CATALOG_DEVICES as u64 {
            return Err(Error::InvalidRecord);
        }
        let devices = (0..count)
            .map(|_| {
                input.array(2)?;
                let device = UuidV4::from_bytes(input.bytes_fixed()?)?;
                let status = match input.uint()? {
                    0 => CopyDeviceStatus::Eligible,
                    1 => CopyDeviceStatus::FencedOrRetired,
                    _ => return Err(Error::InvalidRecord),
                };
                Ok((device, status))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let state = match (tip, read_uuid_or_null(input)?) {
            (Some(tip), None) => CopyCatalogState::Active { tip, devices },
            (None, Some(successor)) if devices.is_empty() => {
                CopyCatalogState::Superseded { successor }
            }
            _ => return Err(Error::InvalidRecord),
        };
        Ok(Self { copy, state })
    }
}

fn write_uuid_or_null(out: &mut Vec<u8>, uuid: Option<UuidV4>) {
    if let Some(uuid) = uuid {
        cbor::bytes(out, uuid.as_bytes());
    } else {
        cbor::null(out);
    }
}

fn read_uuid_or_null(input: &mut Decoder<'_>) -> Result<Option<UuidV4>, Error> {
    if input.consume_null() {
        Ok(None)
    } else {
        UuidV4::from_bytes(input.bytes_fixed()?).map(Some)
    }
}

#[cfg(test)]
mod tests;
