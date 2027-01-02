use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    num::{NonZeroU32, NonZeroUsize},
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq, Eq)]
pub enum AdmissionDenied {
    UntrustedSource,
    RateLimited,
}

/// One process-local admission budget shared across hosted account routes.
/// The default has no trusted ingress and denies all requests.
#[derive(Clone, Default)]
pub struct IngressAdmission(Option<Budget>);

#[derive(Clone)]
struct Budget {
    trusted_peer: IpAddr,
    window: Duration,
    per_source: NonZeroU32,
    max_sources: NonZeroUsize,
    started: Option<Instant>,
    counts: HashMap<IpAddr, u32>,
}

impl IngressAdmission {
    /// Use only where the configured IP exclusively identifies the immediate ingress peer.
    pub fn for_peer(
        trusted_peer: IpAddr,
        window: Duration,
        per_source: NonZeroU32,
        max_sources: NonZeroUsize,
    ) -> Option<Self> {
        let trusted_peer = usable_ip(trusted_peer)?;
        if window.is_zero() {
            return None;
        }
        Some(Self(Some(Budget {
            trusted_peer,
            window,
            per_source,
            max_sources,
            started: None,
            counts: HashMap::new(),
        })))
    }

    /// Use the accepted connection's peer address and the client address verified by
    /// the ingress adapter for that same request. Neither argument accepts raw headers.
    /// Admission spends an attempt before account work, irrespective of its outcome.
    pub fn admit(
        &mut self,
        connection_peer: Option<SocketAddr>,
        verified_source: Option<IpAddr>,
    ) -> Result<(), AdmissionDenied> {
        self.admit_at(connection_peer, verified_source, Instant::now())
    }

    pub fn admit_shared(
        &self,
        store: &mut crate::Store,
        kind: &str,
        peer: SocketAddr,
        ip: IpAddr,
    ) -> crate::Result<bool> {
        let source = self
            .verify_source(Some(peer), Some(ip))
            .map_err(|_| crate::Error::Denied)?;
        let budget = self.0.as_ref().ok_or(crate::Error::Denied)?;
        store.spend_source(
            kind,
            source,
            budget.window,
            budget.per_source.get(),
            budget.max_sources.get(),
        )
    }

    /// Validate ingress for requests that do not spend the account budget.
    pub fn verify_source(
        &self,
        connection_peer: Option<SocketAddr>,
        verified_source: Option<IpAddr>,
    ) -> Result<IpAddr, AdmissionDenied> {
        let budget = self.0.as_ref().ok_or(AdmissionDenied::UntrustedSource)?;
        if connection_peer.map(|peer| peer.ip().to_canonical()) != Some(budget.trusted_peer) {
            return Err(AdmissionDenied::UntrustedSource);
        }
        verified_source
            .and_then(usable_ip)
            .ok_or(AdmissionDenied::UntrustedSource)
    }

    fn admit_at(
        &mut self,
        connection_peer: Option<SocketAddr>,
        verified_source: Option<IpAddr>,
        now: Instant,
    ) -> Result<(), AdmissionDenied> {
        let source = self.verify_source(connection_peer, verified_source)?;
        let budget = self.0.as_mut().ok_or(AdmissionDenied::UntrustedSource)?;
        let started = *budget.started.get_or_insert(now);
        let age = now
            .checked_duration_since(started)
            .ok_or(AdmissionDenied::RateLimited)?;
        if age >= budget.window {
            budget.counts.clear();
            budget.started = Some(now);
        }

        if let Some(count) = budget.counts.get_mut(&source) {
            if *count >= budget.per_source.get() {
                return Err(AdmissionDenied::RateLimited);
            }
            *count += 1;
        } else {
            if budget.counts.len() >= budget.max_sources.get() {
                return Err(AdmissionDenied::RateLimited);
            }
            budget.counts.insert(source, 1);
        }
        Ok(())
    }
}

fn usable_ip(ip: IpAddr) -> Option<IpAddr> {
    let ip = ip.to_canonical();
    (!ip.is_unspecified()
        && !ip.is_multicast()
        && !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast()))
    .then_some(ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: &str = "127.0.0.1:49152";
    const SOURCE: &str = "192.0.2.1";
    const WINDOW: Duration = Duration::from_secs(60);

    fn budget() -> IngressAdmission {
        IngressAdmission::for_peer(
            "127.0.0.1".parse().unwrap(),
            WINDOW,
            NonZeroU32::new(2).unwrap(),
            NonZeroUsize::new(2).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn requires_both_trusted_peer_and_verified_source() {
        use AdmissionDenied::UntrustedSource;

        let peer = PEER.parse().ok();
        let source = SOURCE.parse().ok();
        assert_eq!(
            IngressAdmission::default().admit(peer, source),
            Err(UntrustedSource)
        );
        let mut gate = budget();
        assert_eq!(gate.admit(None, source), Err(UntrustedSource));
        assert_eq!(
            gate.admit("127.0.0.2:49152".parse().ok(), source),
            Err(UntrustedSource)
        );
        assert_eq!(gate.admit(peer, None), Err(UntrustedSource));
        assert_eq!(
            gate.admit(peer, "::ffff:0.0.0.0".parse().ok()),
            Err(UntrustedSource)
        );
        assert_eq!(gate.admit(peer, source), Ok(()));
        assert_eq!(gate.admit(peer, source), Ok(()));
    }

    #[test]
    fn limits_sources_without_eviction_or_address_aliases_until_window_ends() {
        use AdmissionDenied::RateLimited;

        let mut gate = budget();
        let start = Instant::now();
        let peer = PEER.parse().ok();
        let mut attempt = |source: &str, now| gate.admit_at(peer, source.parse().ok(), now);
        assert_eq!(attempt(SOURCE, start), Ok(()));
        assert_eq!(attempt("::ffff:192.0.2.1", start), Ok(()));
        assert_eq!(attempt("2001:db8::1", start), Ok(()));
        let before_reset = start + WINDOW - Duration::from_millis(1);
        assert_eq!(attempt("192.0.2.2", before_reset), Err(RateLimited));
        assert_eq!(attempt(SOURCE, before_reset), Err(RateLimited));
        assert_eq!(attempt("2001:db8::1", before_reset), Ok(()));
        assert_eq!(attempt("192.0.2.2", start + WINDOW), Ok(()));
        assert_eq!(attempt(SOURCE, start + WINDOW), Ok(()));
    }
}
