use rustls::ServerConfig;
use std::io::{self, ErrorKind};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::timeout;
use tokio_rustls::server::{TlsAcceptor, TlsStream};

use super::{Acceptor, Alpn, NegotiateAlpn};
use crate::BoxFuture;
use crate::server::io::IoWithPermit;

pub struct RustlsAcceptor {
    acceptor: TlsAcceptor,
    timeout: Duration,
}

pub struct RustlsStream {
    stream: Pin<Box<TlsStream<TcpStream>>>,
}

impl RustlsAcceptor {
    pub fn new(timeout: Duration, rustls_config: ServerConfig) -> Self {
        Self {
            acceptor: TlsAcceptor::from(Arc::new(rustls_config)),
            timeout,
        }
    }
}

impl Acceptor for RustlsAcceptor {
    type Future = BoxFuture<io::Result<IoWithPermit<Self::Stream>>>;
    type Stream = RustlsStream;

    fn accept(&self, stream: TcpStream, permit: OwnedSemaphorePermit) -> Self::Future {
        let future = self.acceptor.accept(stream);
        let duration = self.timeout;

        Box::pin(async move {
            match timeout(duration, future).await {
                Ok(Ok(stream)) => Ok(IoWithPermit::new(RustlsStream::new(stream), permit)),
                Ok(Err(error)) => Err(io::Error::other(error)),
                Err(_) => Err(ErrorKind::TimedOut.into()),
            }
        })
    }
}

impl RustlsStream {
    fn new(stream: TlsStream<TcpStream>) -> Self {
        Self {
            stream: Box::pin(stream),
        }
    }
}

impl AsyncRead for RustlsStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        buf: &mut ReadBuf,
    ) -> Poll<io::Result<()>> {
        self.stream.as_mut().poll_read(context, buf)
    }
}

impl AsyncWrite for RustlsStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.stream.as_mut().poll_write(context, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        self.stream.as_mut().poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        self.stream.as_mut().poll_shutdown(context)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        bufs: &[io::IoSlice],
    ) -> Poll<io::Result<usize>> {
        self.stream.as_mut().poll_write_vectored(context, bufs)
    }
}

impl NegotiateAlpn for RustlsStream {
    fn preferred_alpn(&self) -> Alpn {
        let (_, connection) = self.stream.get_ref();

        if connection.alpn_protocol().is_some_and(|alpn| alpn == b"h2") {
            Alpn::HTTP_2
        } else {
            Alpn::HTTP_11
        }
    }
}
