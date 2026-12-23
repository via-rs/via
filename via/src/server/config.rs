use std::num::NonZeroUsize;
use std::time::Duration;

pub(crate) const DEFAULT_MAX_REQUEST_SIZE: usize = 104_857_600; // 100 MB

const DEFAULT_MAX_BUF_SIZE: usize = 16384; // 16 KB

const DEFAULT_MAX_CONNECTIONS: usize = 1024;
const DEFAULT_COHORT_SIZE: CohortSize = CohortSize::new(512);
const DEFAULT_NUM_COHORTS: usize = DEFAULT_MAX_CONNECTIONS.div_ceil(DEFAULT_COHORT_SIZE.get());

const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HTTP2_MAX_SEND_BUF_SIZE: usize = 65536; // 64 KB

const MAX_NUM_COHORTS: usize = 128;
const MAX_CONNECTIONS: usize = u16::MAX as usize;

const RUNTIME_FD_BUDGET: usize = 10;

pub(super) const MAX_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
pub(super) struct ServerConfig {
    keep_alive: bool,
    cohort_size: CohortSize,
    max_buf_size: usize,
    max_num_cohorts: usize,
    max_connections: usize,
    max_request_size: usize,
    shutdown_timeout: Duration,
    http1_header_read_timeout: Duration,
    http2_max_concurrent_streams: Option<u32>,
    http2_max_send_buf_size: usize,
    tls_handshake_timeout: Duration,
}

#[derive(Clone, Copy, Debug)]
struct CohortSize {
    value: NonZeroUsize,
}

impl CohortSize {
    const fn new(value: usize) -> Self {
        assert!(value > 0, "cohort_size must be > 0");

        // Safety: The assertion above proves `value > 0`.
        let value = unsafe { NonZeroUsize::new_unchecked(value) };

        Self { value }
    }

    #[inline]
    const fn get(&self) -> usize {
        self.value.get()
    }
}

impl ServerConfig {
    pub(super) fn keep_alive(&self) -> bool {
        self.keep_alive
    }

    pub(super) fn set_keep_alive(&mut self, keep_alive: bool) {
        self.keep_alive = keep_alive;
    }

    pub(super) fn max_buf_size(&self) -> usize {
        self.max_buf_size
    }

    pub(super) fn set_max_buf_size(&mut self, max_buf_size: usize) {
        self.max_buf_size = max_buf_size;
    }

    #[inline]
    pub(super) fn cohort_size(&self) -> usize {
        self.cohort_size.get()
    }

    pub(super) fn set_cohort_size(&mut self, cohort_size: usize) {
        self.cohort_size = CohortSize::new(cohort_size);
    }

    pub(super) fn max_num_cohorts(&self) -> usize {
        self.max_num_cohorts.min(MAX_NUM_COHORTS)
    }

    pub(super) fn set_max_num_cohorts(&mut self, max_num_cohorts: usize) {
        self.max_num_cohorts = max_num_cohorts;
    }

    pub(super) fn max_connections(&self) -> usize {
        self.max_connections.min(MAX_CONNECTIONS)
    }

    pub(super) fn set_max_connections(&mut self, max_connections: usize) {
        assert!(
            max_connections > RUNTIME_FD_BUDGET,
            "max_connections must be > {}",
            RUNTIME_FD_BUDGET,
        );

        self.max_connections = max_connections - RUNTIME_FD_BUDGET;
    }

    pub(super) fn max_request_size(&self) -> usize {
        self.max_request_size
    }

    pub(super) fn set_max_request_size(&mut self, max_request_size: usize) {
        self.max_request_size = max_request_size;
    }

    pub(super) fn shutdown_timeout(&self) -> Duration {
        self.shutdown_timeout.min(MAX_SHUTDOWN_TIMEOUT)
    }

    pub(super) fn set_shutdown_timeout(&mut self, shutdown_timeout: Duration) {
        self.shutdown_timeout = (shutdown_timeout <= Duration::from_secs(30))
            .then_some(shutdown_timeout)
            .expect("\"shutdown_timeout\" exceeds maximum value of 30 seconds.");
    }

    pub(super) fn http1_header_read_timeout(&self) -> Duration {
        self.http1_header_read_timeout.min(MAX_SHUTDOWN_TIMEOUT)
    }

    pub(super) fn set_http1_header_read_timeout(&mut self, header_read_timeout: Duration) {
        self.http1_header_read_timeout = (header_read_timeout <= Duration::from_secs(30))
            .then_some(header_read_timeout)
            .expect("\"http1_header_read_timeout\" exceeds maximum value of 30 seconds.");
    }

    pub(super) fn tls_handshake_timeout(&self) -> Duration {
        self.tls_handshake_timeout
    }

    pub(super) fn http2_max_concurrent_streams(&self) -> Option<u32> {
        self.http2_max_concurrent_streams
    }

    pub(super) fn http2_max_send_buf_size(&self) -> usize {
        self.http2_max_send_buf_size
    }
}

#[cfg(any(feature = "native-tls", feature = "rustls-23"))]
impl ServerConfig {
    pub(super) fn set_http2_max_concurrent_streams(&mut self, max_concurrent_streams: Option<u32>) {
        self.http2_max_concurrent_streams = max_concurrent_streams;
    }

    pub(super) fn set_http2_max_send_buf_size(&mut self, max_send_buf_size: usize) {
        self.http2_max_send_buf_size = max_send_buf_size;
    }

    pub(super) fn set_tls_handshake_timeout(&mut self, tls_handshake_timeout: Duration) {
        assert!(
            !tls_handshake_timeout.is_zero(),
            "tls_handshake_timeout must be > 0"
        );

        self.tls_handshake_timeout = tls_handshake_timeout;
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            keep_alive: true,
            max_buf_size: DEFAULT_MAX_BUF_SIZE,
            cohort_size: DEFAULT_COHORT_SIZE,
            max_num_cohorts: DEFAULT_NUM_COHORTS,
            max_connections: DEFAULT_MAX_CONNECTIONS - RUNTIME_FD_BUDGET,
            max_request_size: DEFAULT_MAX_REQUEST_SIZE,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
            http1_header_read_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
            tls_handshake_timeout: Duration::from_secs(5),
            http2_max_concurrent_streams: Some(64),
            http2_max_send_buf_size: DEFAULT_HTTP2_MAX_SEND_BUF_SIZE,
        }
    }
}
