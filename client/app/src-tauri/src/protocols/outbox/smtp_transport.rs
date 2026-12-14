use super::{FAILED, IDLE, Security};
use lettre::transport::smtp::client::{AsyncTokioStream, TlsParameters};
use rustls_platform_verifier::BuilderVerifierExt;
use std::{
    fmt, io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    time::{Instant, Sleep, sleep},
};
use tokio_rustls::rustls::{ClientConfig, crypto::aws_lc_rs};

pub(super) enum Encryption {
    Implicit(Arc<ClientConfig>),
    StartTls(TlsParameters),
}

impl Encryption {
    pub(super) fn new(security: &Security, host: &str) -> Result<Self, String> {
        match security {
            Security::Tls => {
                let config =
                    ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                        .with_safe_default_protocol_versions()
                        .map_err(|_| FAILED)?
                        .with_platform_verifier()
                        .map_err(|_| FAILED)?
                        .with_no_client_auth();
                Ok(Self::Implicit(Arc::new(config)))
            }
            Security::Starttls => Ok(Self::StartTls(
                TlsParameters::new(host.into()).map_err(|_| FAILED)?,
            )),
        }
    }
}

// lettre's message_iter always sends the DATA terminator at EOF. A failed spool
// read must close the write path before the iterator returns None.
pub(super) struct Guarded<T> {
    inner: T,
    peer: SocketAddr,
    failed: Arc<AtomicBool>,
    idle: Option<Pin<Box<Sleep>>>,
}

impl<T> fmt::Debug for Guarded<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Guarded").finish_non_exhaustive()
    }
}

impl<T> Guarded<T> {
    pub(super) fn new(inner: T, peer: SocketAddr, failed: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            peer,
            failed,
            idle: Some(Box::pin(sleep(IDLE))),
        }
    }

    // The TCP stream underneath TLS already measures network progress.
    pub(super) fn over_tls(inner: T, peer: SocketAddr, failed: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            peer,
            failed,
            idle: None,
        }
    }

    fn observe<R>(
        &mut self,
        cx: &mut Context<'_>,
        result: Poll<io::Result<R>>,
    ) -> Poll<io::Result<R>> {
        let Some(idle) = &mut self.idle else {
            return result;
        };
        match result {
            Poll::Ready(Ok(_)) => idle.as_mut().reset(Instant::now() + IDLE),
            Poll::Pending if idle.as_mut().poll(cx).is_ready() => {
                return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
            }
            _ => {}
        }
        result
    }
}

impl<T: AsyncRead + AsyncWrite + Send + Sync + Unpin> AsyncTokioStream for Guarded<T> {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.peer)
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Guarded<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        self.observe(cx, result)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Guarded<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.failed.load(Ordering::Relaxed) {
            return Poll::Ready(Err(io::ErrorKind::InvalidData.into()));
        }
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        self.observe(cx, result)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_flush(cx);
        self.observe(cx, result)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_shutdown(cx);
        self.observe(cx, result)
    }
}
