//! Wire records for the proposed Situate sync v1 ciphertext unit protocol.
//! The default build is keyless. Enable the `client` feature to seal and open units.

#![forbid(unsafe_code)]

mod cbor;
#[cfg(feature = "client")]
mod client;
mod reservation_wire;
mod scope;
mod unit;

#[cfg(test)]
mod tests;

#[cfg(feature = "client")]
pub use client::{SealedUnit, open, seal};
pub use reservation_wire::{
    AccountScope, ReservationReceipt, ReservationRejection, ReservationRequest,
    ReservationResponse, SessionIdentity,
};
pub use scope::{Scope, UuidV4};
pub use unit::{Digest, Id, MAX_UNIT_BYTES, ParsedUnit, UnitHeader, UnitPosition, UnitRef};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidCbor,
    InvalidUuid,
    InvalidHeader,
    InvalidLength,
    UnitIdMismatch,
    EpochMismatch,
    HeaderMismatch,
    DigestMismatch,
    Randomness,
    Encryption,
    Authentication,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidCbor => "invalid or noncanonical CBOR",
            Self::InvalidUuid => "invalid UUIDv4",
            Self::InvalidHeader => "invalid unit header",
            Self::InvalidLength => "invalid unit length",
            Self::UnitIdMismatch => "unexpected unit ID",
            Self::EpochMismatch => "unexpected unit epoch",
            Self::HeaderMismatch => "unexpected unit header",
            Self::DigestMismatch => "unit digest mismatch",
            Self::Randomness => "failed to generate a unit ID",
            Self::Encryption => "unit encryption failed",
            Self::Authentication => "unit authentication failed",
        })
    }
}

impl std::error::Error for Error {}
