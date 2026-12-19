#[cfg(feature = "verify")]
use sha2::{Digest as _, Sha256};

use crate::{
    Digest, Error, PairingContext,
    cbor::{self, Decoder},
};
#[cfg(feature = "verify")]
use crate::{Id, Scope};

pub(crate) type Signature = [u8; 64];
const CIPHERTEXT_BYTES: usize = 1 + 3 * (2 + 32) + 16;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Route {
    pub(crate) context: PairingContext,
    pub(crate) transcript: Digest,
    pub(crate) confirmation: Signature,
    pub(crate) token_hash: Digest,
}

impl Route {
    fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 4);
        write_transcript_fields(out, &self.context, &self.transcript);
        cbor::bytes(out, &self.confirmation);
        cbor::bytes(out, &self.token_hash);
    }

    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(4)?;
        Ok(Self {
            context: PairingContext::read(input)?,
            transcript: input.bytes_fixed()?,
            confirmation: input.bytes_fixed()?,
            token_hash: input.bytes_fixed()?,
        })
    }

    #[cfg(feature = "client")]
    pub(crate) fn binding(&self, domain: u64, scope: &Scope) -> Vec<u8> {
        let mut out = cbor::binding(domain, scope);
        self.write(&mut out);
        out
    }
}

/// The public signed grant, without the sealed ciphertext.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairingApproval {
    pub(crate) route: Route,
    pub(crate) sealed_hash: Digest,
    pub(crate) signature: Signature,
}

impl PairingApproval {
    pub fn context(&self) -> &PairingContext {
        &self.route.context
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 3);
        self.route.write(out);
        cbor::bytes(out, &self.sealed_hash);
        cbor::bytes(out, &self.signature);
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(3)?;
        Ok(Self {
            route: Route::read(input)?,
            sealed_hash: input.bytes_fixed()?,
            signature: input.bytes_fixed()?,
        })
    }

    #[cfg(feature = "verify")]
    pub(crate) fn verify(&self, scope: &Scope) -> Result<(), Error> {
        use crate::verify::verify_signature;
        verify_signature(
            &self.route.context.recipient.signing_key,
            &confirmation_bytes(scope, &self.route.context, &self.route.transcript),
            &self.route.confirmation,
        )?;
        verify_signature(
            &self.route.context.approver.signing_key,
            &approval_bytes(scope, &self.route, &self.sealed_hash),
            &self.signature,
        )
    }

    #[cfg(feature = "verify")]
    pub(crate) fn proof_bytes(&self, scope: &Scope, operation: &Id, token: &Digest) -> Vec<u8> {
        let mut approval = cbor::binding(12, scope);
        self.write(&mut approval);
        let mut out = cbor::binding(11, scope);
        cbor::array(&mut out, 3);
        cbor::bytes(&mut out, operation);
        cbor::bytes(&mut out, &Sha256::digest(approval));
        cbor::bytes(&mut out, token);
        out
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairingProof {
    pub token: Digest,
    pub signature: Signature,
}

impl PairingProof {
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 2);
        cbor::bytes(out, &self.token);
        cbor::bytes(out, &self.signature);
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(2)?;
        Ok(Self {
            token: input.bytes_fixed()?,
            signature: input.bytes_fixed()?,
        })
    }

    #[cfg(feature = "verify")]
    pub(crate) fn verify(
        &self,
        scope: &Scope,
        approval: &PairingApproval,
        operation: &Id,
    ) -> Result<(), Error> {
        if token_hash(scope, &approval.route, &self.token) != approval.route.token_hash {
            return Err(Error::Authentication);
        }
        crate::verify::verify_signature(
            &approval.context().recipient.signing_key,
            &approval.proof_bytes(scope, operation, &self.token),
            &self.signature,
        )
    }
}

/// The v1 `[approval, sealed]` message. Decoding it does not authenticate it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairingEnvelope {
    pub(crate) approval: PairingApproval,
    pub(crate) encapsulation: Digest,
    pub(crate) ciphertext: [u8; CIPHERTEXT_BYTES],
}

impl PairingEnvelope {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let envelope = Self::read(&mut input)?;
        input.finish()?;
        Ok(envelope)
    }

    pub fn approval(&self) -> &PairingApproval {
        &self.approval
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 2);
        self.approval.write(out);
        write_sealed(out, &self.encapsulation, &self.ciphertext);
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(2)?;
        let approval = PairingApproval::read(input)?;
        input.array(2)?;
        Ok(Self {
            approval,
            encapsulation: input.bytes_fixed()?,
            ciphertext: input.bytes_fixed()?,
        })
    }

    #[cfg(feature = "verify")]
    pub(crate) fn verify(&self, scope: &Scope) -> Result<(), Error> {
        self.approval.verify(scope)?;
        if sealed_hash(scope, &self.encapsulation, &self.ciphertext) != self.approval.sealed_hash {
            return Err(Error::Authentication);
        }
        crate::verify::check_x25519_encoding(self.encapsulation)
    }
}

fn write_transcript_fields(out: &mut Vec<u8>, context: &PairingContext, transcript: &Digest) {
    context.write(out);
    cbor::bytes(out, transcript);
}

#[cfg(feature = "verify")]
pub(crate) fn confirmation_bytes(
    scope: &Scope,
    context: &PairingContext,
    transcript: &Digest,
) -> Vec<u8> {
    let mut out = cbor::binding(25, scope);
    cbor::array(&mut out, 2);
    write_transcript_fields(&mut out, context, transcript);
    out
}

#[cfg(feature = "verify")]
pub(crate) fn token_hash(scope: &Scope, route: &Route, token: &Digest) -> Digest {
    let mut out = cbor::binding(6, scope);
    cbor::array(&mut out, 3);
    write_transcript_fields(&mut out, &route.context, &route.transcript);
    cbor::bytes_head(&mut out, token.len());
    Sha256::new()
        .chain_update(out)
        .chain_update(token)
        .finalize()
        .into()
}

fn write_sealed(out: &mut Vec<u8>, encapsulation: &Digest, ciphertext: &[u8; CIPHERTEXT_BYTES]) {
    cbor::array(out, 2);
    cbor::bytes(out, encapsulation);
    cbor::bytes(out, ciphertext);
}

#[cfg(feature = "verify")]
pub(crate) fn sealed_hash(
    scope: &Scope,
    encapsulation: &Digest,
    ciphertext: &[u8; CIPHERTEXT_BYTES],
) -> Digest {
    let mut out = cbor::binding(9, scope);
    write_sealed(&mut out, encapsulation, ciphertext);
    Sha256::digest(out).into()
}

#[cfg(feature = "verify")]
pub(crate) fn approval_bytes(scope: &Scope, route: &Route, sealed_hash: &Digest) -> Vec<u8> {
    let mut out = cbor::binding(10, scope);
    cbor::array(&mut out, 2);
    route.write(&mut out);
    cbor::bytes(&mut out, sealed_hash);
    out
}
