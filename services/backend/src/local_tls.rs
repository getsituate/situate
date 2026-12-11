use std::{env, io, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use axum::serve::Listener;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, crypto::ring},
    server::TlsStream,
};

use crate::http::write_deadline::DeadlineStream;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HANDSHAKES: usize = 64;
type TlsConnection = TlsStream<DeadlineStream<TcpStream>>;

pub(crate) fn from_env() -> Result<Option<TlsAcceptor>, &'static str> {
    let (cert, key) = match (
        env::var_os("SITUATE_SYNC_LOCAL_TLS_CERT_FILE").map(PathBuf::from),
        env::var_os("SITUATE_SYNC_LOCAL_TLS_KEY_FILE").map(PathBuf::from),
    ) {
        (None, None) => return Ok(None),
        (Some(cert), Some(key)) if cert.is_absolute() && key.is_absolute() => (cert, key),
        _ => {
            return Err(
                "SITUATE_SYNC_LOCAL_TLS_CERT_FILE and SITUATE_SYNC_LOCAL_TLS_KEY_FILE must both be absolute file paths",
            );
        }
    };
    let certs = CertificateDer::pem_file_iter(cert)
        .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
        .map_err(|_| "cannot read local TLS certificate PEM")?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|_| "cannot read local TLS key PEM")?;
    let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| "cannot configure local TLS protocol versions")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|_| "invalid local TLS certificate or key")?;
    Ok(Some(TlsAcceptor::from(Arc::new(config))))
}

pub(crate) struct TlsListener {
    tcp: TcpListener,
    tls: TlsAcceptor,
    write_timeout: Duration,
    pending: JoinSet<Option<(TlsConnection, SocketAddr)>>,
}

impl TlsListener {
    pub(crate) fn new(tcp: TcpListener, tls: TlsAcceptor, write_timeout: Duration) -> Self {
        Self {
            tcp,
            tls,
            write_timeout,
            pending: JoinSet::new(),
        }
    }
}

impl Listener for TlsListener {
    type Io = TlsConnection;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                result = self.pending.join_next(), if !self.pending.is_empty() => {
                    if let Some(Ok(Some(connection))) = result {
                        return connection;
                    }
                }
                (tcp, addr) = Listener::accept(&mut self.tcp), if self.pending.len() < MAX_HANDSHAKES => {
                    let tls = self.tls.clone();
                    // A TLS buffer accepting bytes is not progress on the socket.
                    let tcp = DeadlineStream::new(tcp, self.write_timeout);
                    self.pending.spawn(async move {
                        match timeout(HANDSHAKE_TIMEOUT, tls.accept(tcp)).await {
                            Ok(Ok(stream)) => Some((stream, addr)),
                            Ok(Err(_)) => {
                                tracing::debug!(event = "tls_handshake_failed", reason = "handshake_rejected");
                                None
                            }
                            Err(_) => {
                                tracing::debug!(event = "tls_handshake_failed", reason = "timeout");
                                None
                            }
                        }
                    });
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}
