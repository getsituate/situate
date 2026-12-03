//! Account safety primitives. The service does not expose a hosted account mode.

mod ingress;

pub use ingress::{AdmissionDenied, IngressAdmission};
