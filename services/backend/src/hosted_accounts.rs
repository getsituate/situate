//! Account safety primitives. The service does not expose a hosted account mode.

mod ingress;
mod smtp;

pub use ingress::{AdmissionDenied, IngressAdmission};
pub use smtp::{HostedSmtp, HostedSmtpConfig, SmtpConfigError};
