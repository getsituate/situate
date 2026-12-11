use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

/// The private plaintext file of a pack matched to its authenticated manifest
/// descriptor. This handle cannot write to or reopen the file.
pub struct AuthenticatedPack {
    file: File,
    byte_length: u64,
}

impl AuthenticatedPack {
    #[cfg(feature = "client")]
    pub(crate) fn new(file: File, byte_length: u64) -> Self {
        Self { file, byte_length }
    }

    pub fn byte_length(&self) -> u64 {
        self.byte_length
    }
}

impl Read for AuthenticatedPack {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for AuthenticatedPack {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}
