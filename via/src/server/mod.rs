//! Serve your app over HTTP or HTTPS.
//!

mod accept;
mod cancel;
mod config;
mod io;
mod js;
mod service;
mod tcp;
mod tls;

#[cfg(feature = "test-util")]
pub(crate) use config::DEFAULT_MAX_REQUEST_SIZE;

pub(crate) use service::ServiceAdapter;
pub use service::{Supervisor, Upgraded, upgrade};

use delegate::delegate;
use hyper::service::Service;
use std::sync::Arc;
use std::time::Duration;
use std::{convert::Infallible, process::ExitCode};
use tokio::net::{TcpListener, ToSocketAddrs};

#[cfg(feature = "test-util")]
use hyper::body::Incoming;

use crate::app::Via;
use crate::error::Error;
use crate::response::ResponseBody;
use crate::router::Router;
use accept::accept;
use config::ServerConfig;
use service::{FutureResponse, ServiceRequest};
use tcp::TcpAcceptor;

#[cfg(feature = "test-util")]
use crate::test::TestBody;

#[cfg(feature = "native-tls")]
use tls::NativeTlsAcceptor;

#[cfg(feature = "rustls-23")]
use tls::RustlsAcceptor;

#[cfg(all(feature = "native-tls", not(feature = "rustls-23")))]
type IoStream = io::IoWithPermit<tls::NativeTlsStream>;

#[cfg(all(feature = "rustls-23", not(feature = "native-tls")))]
type IoStream = io::IoWithPermit<tls::RustlsStream>;

#[cfg(not(any(feature = "native-tls", feature = "rustls-23")))]
type IoStream = io::IoWithPermit<tcp::TcpStream>;

const RUNTIME_FD_BUDGET: usize = 10;

/// Serve an app over HTTP.
///
pub struct Server<App> {
    app: Via<App>,
    config: ServerConfig,
}

pub(super) struct ServeConnection<Acceptor, App> {
    inner: Arc<ServeConnectionImpl<Acceptor, App>>,
}

struct ServeConnectionImpl<Acceptor, App> {
    acceptor: Acceptor,
    service: ServiceAdapter<App>,
    config: ServerConfig,
}

impl<Acceptor, App> ServeConnection<Acceptor, App> {
    fn new(acceptor: Acceptor, config: ServerConfig, app: Via<App>) -> Result<Self, Error> {
        let service = ServiceAdapter::new(config.max_request_size(), app)?;

        Ok(Self {
            inner: Arc::new(ServeConnectionImpl {
                acceptor,
                service,
                config,
            }),
        })
    }

    delegate! {
        to self.inner() {
            fn acceptor(&self) -> &Acceptor;
            fn config(&self) -> &ServerConfig;
            fn service(&self) -> &ServiceAdapter<App>;
        }
    }

    fn inner(&self) -> &ServeConnectionImpl<Acceptor, App> {
        &self.inner
    }
}

impl<Acceptor, App> Clone for ServeConnection<Acceptor, App> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

#[cfg(feature = "test-util")]
impl<Acceptor, App> Service<http::Request<Incoming>> for ServeConnection<Acceptor, App> {
    type Error = Infallible;
    type Future = FutureResponse;
    type Response = http::Response<ResponseBody>;

    fn call(&self, request: http::Request<Incoming>) -> Self::Future {
        self.service().call(request.map(TestBody::new))
    }
}

impl<Acceptor, App> Service<ServiceRequest> for ServeConnection<Acceptor, App> {
    type Error = Infallible;
    type Future = FutureResponse;
    type Response = http::Response<ResponseBody>;

    #[inline(never)]
    fn call(&self, request: ServiceRequest) -> Self::Future {
        self.service().call(request)
    }
}

impl<Acceptor, App> ServeConnectionImpl<Acceptor, App> {
    fn acceptor(&self) -> &Acceptor {
        &self.acceptor
    }

    fn config(&self) -> &ServerConfig {
        &self.config
    }

    fn service(&self) -> &ServiceAdapter<App> {
        &self.service
    }
}

impl<App> Server<App>
where
    App: Send + Sync + 'static,
{
    /// Create a new server for `router` and `app`.
    pub fn new(router: Router<App>, app: App) -> Self {
        Self {
            app: Via::new(router, app),
            config: Default::default(),
        }
    }

    /// Enables or disables HTTP/1.1 persistent connections.
    ///
    /// When enabled, the server will allow clients to reuse a TCP connection
    /// for multiple requests. Disabling keep-alive forces the connection to be
    /// closed after each response is sent.
    ///
    /// Disabling keep-alive may reduce resource retention from idle clients but
    /// can increase connection overhead due to additional TCP and TLS handshakes.
    ///
    /// **Default:** `true`
    pub fn keep_alive(mut self, keep_alive: bool) -> Self {
        self.config.set_keep_alive(keep_alive);
        self
    }

    /// Sets the maximum size of connections per join set cohort. Connections
    /// are joined in groups of this size.
    ///
    /// Connections reclaim the stack space that they use as soon as the
    /// connection `Future` is ready.
    ///
    /// Long-running tasks like websockets run as detached green threads.
    /// Concurrency is limited via the lifetime of the I/O resource originally
    /// acquired by a connection.
    ///
    /// **Default:** `512`
    pub fn cohort_size(mut self, cohort_size: usize) -> Self {
        self.config.set_cohort_size(cohort_size);
        self
    }

    /// Sets the maximum size of the HTTP/1.1 connection read buffer.
    ///
    /// This buffer is used when reading and parsing the HTTP request line and
    /// headers from the client. It does **not** limit the size of the request
    /// body. Use [`Server::max_request_size`] to limit the maximum allowed
    /// request body size.
    ///
    /// **Default:** `16 KB`
    pub fn max_buf_size(mut self, max_buf_size: usize) -> Self {
        self.config.set_max_buf_size(max_buf_size);
        self
    }

    /// Sets the maximum size number of cohorts to keep in rotation.
    ///
    /// Connection cohorts are recycled in order to decorrelate allocating for
    /// a chort from load.
    ///
    /// We encourage our users to allow for at least 1 dynamic allocation to
    /// occur during saturation. Cohorts need not fully drain during rotation.
    ///
    /// This way&ndash;the connection lifetime becomes a source of entropy and
    /// the extra dynamic allocation is rare, unpredictable way to stabilize a
    /// tight loop.
    ///
    /// **Default:** `15`
    pub fn max_num_cohorts(mut self, max_num_cohorts: usize) -> Self {
        self.config.set_max_num_cohorts(max_num_cohorts);
        self
    }

    /// Sets the maximum number of concurrent connections that the server can
    /// accept.
    ///
    /// An idle Via application uses 10 file descriptors on POSIX platforms.
    ///
    /// Rather than making you do math for no reason, we subtract 10 from the
    /// provided connection budget.
    ///
    /// **Default:** `1024`
    pub fn max_connections(mut self, max_connections: usize) -> Self {
        assert!(
            max_connections > RUNTIME_FD_BUDGET,
            "max_connections must be > {}",
            RUNTIME_FD_BUDGET,
        );

        self.config
            .set_max_connections(max_connections - RUNTIME_FD_BUDGET);

        self
    }

    /// Reserve the exact number of file descriptors used in your application.
    ///
    /// Determinism is the backbone of high assurance.
    ///
    /// If you know the exact number of resources your application uses, set
    /// this value to ensure the exact amount of backpressure is applied in
    /// accept.
    ///
    /// # Panics
    ///
    /// Panics if `len` is >= to the maximum number of connections.
    pub fn reserve_file_descriptors(mut self, len: usize) -> Self {
        let max_connections = self.config.max_connections();

        assert!(
            len < max_connections,
            "reserved fd len must be < max_connections ({})",
            max_connections,
        );

        self.config.set_max_connections(max_connections - len);
        self
    }

    /// Set the maximum request body size in bytes.
    ///
    /// **Default:** `100 MB`
    pub fn max_request_size(mut self, max_request_size: usize) -> Self {
        self.config.set_max_request_size(max_request_size);
        self
    }

    /// Sets the amount of time that the server will wait for inflight
    /// connections to complete before shutting down.
    ///
    /// **Default:** `10s`
    /// **Max:** `30s`
    pub fn shutdown_timeout(mut self, duration: Duration) -> Self {
        self.config.set_shutdown_timeout(duration);
        self
    }

    /// If a client does not transmit the entire request head within this time,
    /// the connection is closed.
    ///
    /// **Default:** `10s`
    /// **Max:** `30s`
    pub fn http1_header_read_timeout(mut self, duration: Duration) -> Self {
        self.config.set_http1_header_read_timeout(duration);
        self
    }

    /// Listens for incoming connections at the provided address.
    ///
    /// Returns a future that resolves with a result containing an [`ExitCode`]
    /// when shutdown is requested.
    ///
    /// # Errors
    ///
    /// - If the server fails to bind to the provided address.
    ///
    /// # Exit Codes
    ///
    /// An [`ExitCode::SUCCESS`] can be viewed as a confirmation that every
    /// request was served before exiting the accept loop.
    ///
    /// An [`ExitCode::FAILURE`] is an indicator that an unrecoverable error
    /// occured which requires that the server be restarted in order to function
    /// as intended.
    ///
    /// If you are running your Via application as a daemon with a process
    /// supervisor such as upstart or systemd, you can use the exit code to
    /// determine whether or not the process should restart.
    ///
    /// If you are running your Via application in a cluster behind a load
    /// balancer you can use the exit code to properly configure node replacement
    /// and / or decommissioning logic.
    ///
    /// When high availability is mission-critical, and you are scaling your Via
    /// application both horizontally and vertically using a combination of the
    /// aforementioned deployment strategies, we recommend configuring a temporal
    /// threshold for the number of restarts caused by an [`ExitCode::FAILURE`].
    /// If the threshold is exceeded the cluster should immutably replace the
    /// node and the process supervisor should not make further attempts to
    /// restart the process.
    ///
    /// This approach significantly reduces the impact of environmental entropy
    /// on your application's availability while preventing conflicts between the
    /// process supervisor of an individual node and the replacement and
    /// decommissioning logic of the cluster.
    pub async fn listen(self, addr: impl ToSocketAddrs) -> Result<ExitCode, Error> {
        let acceptor = TcpAcceptor::new(self.config.tls_handshake_timeout());
        let server = ServeConnection::new(acceptor, self.config, self.app)?;
        let listener = TcpListener::bind(addr).await?;

        Ok(accept(listener, server).await)
    }

    /// Listens for incoming HTTPS connections using `native-tls` for TLS
    /// termination.
    ///
    /// This variant enables TLS using a platform-native TLS implementation via
    /// the `native-tls` crate.
    ///
    /// It accepts a server identity (certificate + private key) and wraps
    /// incoming TCP connections in a TLS stream before handing them to the
    /// HTTP service layer.
    ///
    /// # Errors
    ///
    /// - If the server fails to bind to the provided address.
    /// - If the [`native_tls::Identity`] struct is invalid.
    ///
    /// # Exit Codes
    ///
    /// See [`Server::listen`] for details on exit code semantics.
    #[cfg(feature = "native-tls")]
    pub async fn listen_native_tls(
        self,
        addr: impl ToSocketAddrs,
        identity: native_tls::Identity,
        alpn_protocols: &[impl AsRef<str>],
    ) -> Result<ExitCode, Error> {
        let acceptor = NativeTlsAcceptor::new(
            identity,
            self.config.tls_handshake_timeout(),
            alpn_protocols,
        );

        let server = ServeConnection::new(acceptor, self.config, self.app)?;
        let listener = TcpListener::bind(addr).await?;

        Ok(accept(listener, server).await)
    }

    /// Listens for incoming HTTPS connections using `rustls` for TLS
    /// termination.
    ///
    /// This variant enables TLS using `rustls v0.23`, a pure-Rust TLS
    /// implementation.
    ///
    /// It is typically preferred in environments where deterministic behavior,
    /// portability, or avoidance of system TLS dependencies is desired.
    ///
    /// It accepts a server identity (certificate + private key) and wraps
    /// incoming TCP connections in a TLS stream before handing them to the
    /// HTTP service layer.
    ///
    /// # Errors
    ///
    /// - If the server fails to bind to the provided address.
    /// - If the [`rustls::ServerConfig`] struct is invalid.
    ///
    /// # Exit Codes
    ///
    /// See [`Server::listen`] for details on exit code semantics.
    #[cfg(feature = "rustls-23")]
    pub async fn listen_rustls_23(
        self,
        addr: impl ToSocketAddrs,
        config: rustls::ServerConfig,
    ) -> Result<ExitCode, Error> {
        let acceptor = RustlsAcceptor::new(self.config.tls_handshake_timeout(), config);
        let server = ServeConnection::new(acceptor, self.config, self.app)?;
        let listener = TcpListener::bind(addr).await?;

        Ok(accept(listener, server).await)
    }
}

#[cfg(any(feature = "native-tls", feature = "rustls-23"))]
impl<App> Server<App> {
    /// Sets the maximum number of concurrent HTTP/2 streams allowed per
    /// connection.
    ///
    /// Each stream represents an independent request/response exchange.
    /// Limiting the number of concurrent streams helps bound per-connection
    /// resource usage and reduces the impact of abusive clients.
    ///
    /// A `None` value removes the limit entirely.
    ///
    /// **Default:** `Some(64)`
    ///
    pub fn http2_max_concurrent_streams(mut self, max_concurrent_streams: Option<u32>) -> Self {
        self.config
            .set_http2_max_concurrent_streams(max_concurrent_streams);
        self
    }

    /// Sets the maximum size of the internal HTTP/2 send buffer used for
    /// buffering outbound frames before they are written to the underlying
    /// transport.
    ///
    /// Larger buffers may improve throughput for high-latency networks but
    /// increase per-connection memory usage.
    ///
    /// Smaller buffers reduce memory usage and improve backpressure behavior
    /// but may increase the number of write operations.
    ///
    /// **Default:** `64 KB`
    ///
    pub fn http2_max_send_buf_size(mut self, max_send_buf_size: usize) -> Self {
        self.config.set_http2_max_send_buf_size(max_send_buf_size);
        self
    }

    /// The amount of time in seconds that an individual connection task will
    /// wait for the TLS handshake to complete before closing the connection.
    ///
    /// This configuration is only used when a TLS backend is enabled.
    ///
    /// **Default:** `5s`
    ///
    pub fn tls_handshake_timeout(mut self, tls_handshake_timeout: Duration) -> Self {
        self.config.set_tls_handshake_timeout(tls_handshake_timeout);
        self
    }
}
