//! Ingress admission and authenticated mail for hosted accounts.

mod ingress;
mod smtp;

pub use ingress::{AdmissionDenied, IngressAdmission};
pub use smtp::{HostedSmtp, HostedSmtpConfig, SmtpConfigError};
