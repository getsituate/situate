use std::{
    future::Future,
    io::{self, IoSlice},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use axum::serve::Listener;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    time::{Sleep, sleep},
};

pub(super) struct WriteDeadline<L> {
    listener: L,
    stall_timeout: Duration,
}

impl<L> WriteDeadline<L> {
    pub(super) fn new(listener: L, stall_timeout: Duration) -> Self {
        Self {
            listener,
            stall_timeout,
        }
    }
}

impl<L: Listener> Listener for WriteDeadline<L> {
    type Io = DeadlineStream<L::Io>;
    type Addr = L::Addr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (stream, address) = self.listener.accept().await;
        (DeadlineStream::new(stream, self.stall_timeout), address)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

pub(crate) struct DeadlineStream<Io> {
    inner: Io,
    stall_timeout: Duration,
    write: Option<Pin<Box<Sleep>>>,
    flush: Option<Pin<Box<Sleep>>>,
    shutdown: Option<Pin<Box<Sleep>>>,
}

impl<Io> DeadlineStream<Io> {
    pub(crate) fn new(inner: Io, stall_timeout: Duration) -> Self {
        Self {
            inner,
            stall_timeout,
            write: None,
            flush: None,
            shutdown: None,
        }
    }

    fn check_progress<T>(
        timeout: Duration,
        deadline: &mut Option<Pin<Box<Sleep>>>,
        cx: &mut Context<'_>,
        progress: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        match progress {
            Poll::Ready(value) => {
                *deadline = None;
                Poll::Ready(value)
            }
            Poll::Pending => {
                let deadline = deadline.get_or_insert_with(|| Box::pin(sleep(timeout)));
                match deadline.as_mut().poll(cx) {
                    Poll::Ready(()) => {
                        tracing::debug!(event = "response_write_stalled");
                        Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "synchronization response write stalled",
                        )))
                    }
                    Poll::Pending => Poll::Pending,
                }
            }
        }
    }
}

impl<Io: AsyncRead + Unpin> AsyncRead for DeadlineStream<Io> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buffer)
    }
}

impl<Io: AsyncWrite + Unpin> AsyncWrite for DeadlineStream<Io> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let progress = Pin::new(&mut self.inner).poll_write(cx, bytes);
        if bytes.is_empty() || matches!(progress, Poll::Ready(Ok(0))) {
            return progress;
        }
        Self::check_progress(self.stall_timeout, &mut self.write, cx, progress)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffers: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let progress = Pin::new(&mut self.inner).poll_write_vectored(cx, buffers);
        if buffers.iter().all(|buf| buf.is_empty()) || matches!(progress, Poll::Ready(Ok(0))) {
            return progress;
        }
        Self::check_progress(self.stall_timeout, &mut self.write, cx, progress)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let progress = Pin::new(&mut self.inner).poll_flush(cx);
        Self::check_progress(self.stall_timeout, &mut self.flush, cx, progress)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let progress = Pin::new(&mut self.inner).poll_shutdown(cx);
        Self::check_progress(self.stall_timeout, &mut self.shutdown, cx, progress)
    }
}

#[cfg(test)]
mod tests;
