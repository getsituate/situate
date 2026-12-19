use crate::{Error, Scope};

pub(crate) fn binding(domain: u64, scope: &Scope) -> Vec<u8> {
    let mut out = Vec::new();
    array(&mut out, 5);
    bytes(&mut out, b"SITUATE-SYNC");
    uint(&mut out, 1);
    uint(&mut out, domain);
    scope.write(&mut out);
    out
}

pub(crate) fn record_envelope(scope: Scope, action: u64) -> Vec<u8> {
    let mut out = Vec::new();
    array(&mut out, 4);
    uint(&mut out, 1);
    scope.write(&mut out);
    uint(&mut out, action);
    out
}

pub(crate) fn read_record_envelope(input: &mut Decoder<'_>) -> Result<(Scope, u64), Error> {
    input.array(4)?;
    if input.uint()? != 1 {
        return Err(Error::InvalidCbor);
    }
    Ok((Scope::read(input)?, input.uint()?))
}

pub(crate) fn array(out: &mut Vec<u8>, count: u64) {
    head(out, 4, count);
}

pub(crate) fn uint(out: &mut Vec<u8>, value: u64) {
    head(out, 0, value);
}

pub(crate) fn bytes(out: &mut Vec<u8>, value: &[u8]) {
    bytes_head(out, value.len());
    out.extend_from_slice(value);
}

pub(crate) fn bytes_head(out: &mut Vec<u8>, len: usize) {
    head(out, 2, len as u64);
}

fn head(out: &mut Vec<u8>, major: u8, value: u64) {
    let base = major << 5;
    match value {
        0..=23 => out.push(base | value as u8),
        24..=0xff => out.extend_from_slice(&[base | 24, value as u8]),
        0x100..=0xffff => {
            out.push(base | 25);
            out.extend_from_slice(&(value as u16).to_be_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(base | 26);
            out.extend_from_slice(&(value as u32).to_be_bytes());
        }
        _ => {
            out.push(base | 27);
            out.extend_from_slice(&value.to_be_bytes());
        }
    }
}

pub(crate) fn null(out: &mut Vec<u8>) {
    out.push(0xf6);
}

pub(crate) struct Decoder<'a>(pub(crate) &'a [u8]);

impl<'a> Decoder<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let (prefix, rest) = self.0.split_at_checked(len).ok_or(Error::InvalidCbor)?;
        self.0 = rest;
        Ok(prefix)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| Error::InvalidCbor)
    }

    fn head(&mut self, major: u8) -> Result<u64, Error> {
        let [initial] = self.fixed()?;
        if initial >> 5 != major {
            return Err(Error::InvalidCbor);
        }
        let (value, minimum) = match initial & 31 {
            inline @ 0..=23 => return Ok(u64::from(inline)),
            24 => (u64::from(u8::from_be_bytes(self.fixed()?)), 24),
            25 => (u64::from(u16::from_be_bytes(self.fixed()?)), 0x100),
            26 => (u64::from(u32::from_be_bytes(self.fixed()?)), 0x1_0000),
            27 => (u64::from_be_bytes(self.fixed()?), 0x1_0000_0000),
            _ => return Err(Error::InvalidCbor),
        };
        if value < minimum {
            return Err(Error::InvalidCbor);
        }
        Ok(value)
    }

    pub(crate) fn array(&mut self, count: u64) -> Result<(), Error> {
        if self.array_len()? != count {
            return Err(Error::InvalidCbor);
        }
        Ok(())
    }

    pub(crate) fn array_len(&mut self) -> Result<u64, Error> {
        self.head(4)
    }

    pub(crate) fn consume_null(&mut self) -> bool {
        if let [0xf6, rest @ ..] = self.0 {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    pub(crate) fn uint(&mut self) -> Result<u64, Error> {
        self.head(0)
    }

    pub(crate) fn bytes(&mut self, min: usize, max: usize) -> Result<&'a [u8], Error> {
        let len = usize::try_from(self.head(2)?).map_err(|_| Error::InvalidLength)?;
        if !(min..=max).contains(&len) {
            return Err(Error::InvalidLength);
        }
        self.take(len)
    }

    pub(crate) fn bytes_fixed<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.bytes(N, N)?
            .try_into()
            .map_err(|_| Error::InvalidLength)
    }

    pub(crate) fn finish(self) -> Result<(), Error> {
        if !self.0.is_empty() {
            return Err(Error::InvalidCbor);
        }
        Ok(())
    }
}
