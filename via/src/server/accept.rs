use hyper::server::conn::*;
use hyper_util::rt::{TokioExecutor, TokioTimer};
use std::process::ExitCode;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use super::ServeConnection;
use super::cancel::{catch_unwind, wait_for_ctrl_c};
use super::io::IoWithPermit;
use super::js::JoinSet;
use super::tls::{Acceptor, Alpn, NegotiateAlpn};

pub(super) async fn accept<Accept, App>(
    listener: TcpListener,
    server: ServeConnection<Accept, App>,
) -> ExitCode
where
    App: Send + Sync + 'static,
    Accept: Acceptor + Send + Sync + 'static,
    Accept::Stream: AsyncRead + AsyncWrite + NegotiateAlpn + Send + Unpin + 'static,
{
    // Provides a "soft" upper-bound on concurrency.
    //
    // When there no more permits available, the connection is reset. For this
    // reason, we suggest having at least one other node in your Via cluster.
    //
    // Various HTTP-aware load balancers support retrying non-idempotent requests
    // on RST. If configured properly, the resulting infrastructure intersects
    // assurance with availability that resembles telcom.
    let semaphore = {
        let max_connections = server.config().max_connections();

        if max_connections <= 1 {
            log!(error(accept = 0), "max_connections must be > 10");
            return ExitCode::FAILURE;
        }

        // Keep one connection slot available for `accept()` itself.
        // When all permitted connection slots are occupied, RST.
        Arc::new(Semaphore::new(max_connections - 1))
    };

    // Notify waiters when the process receives a ctrl_c signal.
    wait_for_ctrl_c(server.service().cancellation().clone());

    // Connection bookkeeping occurs in `JoinSet`. Connections that survive
    // more than a single cohort generation "detach" (i.e websockets).
    //
    // The `JoinSet` layout is recycled when possible. However, an entire cohort
    // can detach if the server is experiencing an abnormally high-volume of
    // concurrent connections.
    //
    // This allows the `JoinSet` to quarantine retired cohorts when necessary and
    // temporally decouples an allocation from load.
    //
    // Users of Via that wish to retain the same pair of join set cohorts for the
    // entire runtime of their program can determine the amount of time required
    // to join enough connections to accommodate their users without detaching an
    // entire cohort and use the metric to configure rate-limiting in the network
    // tier (API gateway, reverse-proxy, load balancer, etc.).
    let (recycler, mut connections) = JoinSet::new(server.config().max_num_cohorts());

    // Start accepting incoming connections.
    loop {
        let waiter = server.service().cancellation().clone();

        // Either accept the next connection from the TCP listener or receive a
        // shutdown signal.
        tokio::select! {
            // TCP stream accepted.
            result = listener.accept() => match result {
                Ok((stream, _)) => {
                    // Acquire a permit and proceed with serving the connection.
                    //
                    // The maximum number of permits is 1 away from EMFILE on
                    // linux so we acquire the permit afterwards to determine
                    // if we should shed the load to mitigate the risk of an
                    // EMFILE entirely.
                    //
                    // We could instead, await the semaphore permit at the start
                    // of the loop but that would result in more connections
                    // being queued by the OS.
                    if let Ok(permit) = semaphore.clone().try_acquire_owned() {
                        connections.spawn(catch_unwind(
                            handle_conn(server.clone(), stream, permit),
                            waiter,
                        ));

                        if connections.size() > server.config().cohort_size() {
                            let recycler = recycler.clone();
                            connections.rotate(recycler);
                        }
                    } else if let Err(error) = stream.set_zero_linger() {
                        log!(error(accept = 0), "{}", error);
                    }
                }
                Err(error) => {
                    // Print the error message to stderr in debug builds.
                    log!(error(accept = 0), "{}", error);

                    return cfg_select! {
                        unix => match error.raw_os_error() {
                            // ENOMEM or ENFILE
                            //
                            // Immutably replacing the node is preferred when
                            // the process exits with any of these codes.
                            Some(code @ (12 | 23)) => ExitCode::from(code as u8),

                            // EMFILE
                            //
                            // This should never happen.
                            Some(24) => ExitCode::from(24),

                            // All other codes are an opaque error.
                            //
                            // Follow the instructions provided for non-POSIX
                            // systems.
                            _ => ExitCode::FAILURE,
                        },

                        // Use an opaque exit code for non-POSIX platforms.
                        //
                        // Either restart the process or immutably replace
                        // the node.
                        //
                        // When possible, prefer containerized immutable
                        // deployments.
                        _ => ExitCode::FAILURE,
                    };
                }
            },

            // Shutdown request received.
            did_panic = waiter.wait() => {
                if did_panic {
                    return ExitCode::FAILURE;
                } else {
                    let future = timeout(
                        server.config().shutdown_timeout(),
                        connections.join_all(),
                    );

                    if future.await.is_ok() {
                        return ExitCode::SUCCESS;
                    } else {
                        return ExitCode::FAILURE;
                    }
                }
            }
        };
    }
}

async fn handle_conn<Accept, App>(
    server: ServeConnection<Accept, App>,
    stream: TcpStream,
    permit: OwnedSemaphorePermit,
) where
    App: Send + Sync + 'static,
    Accept: Acceptor + Send + Sync + 'static,
    Accept::Stream: AsyncRead + AsyncWrite + NegotiateAlpn + Send + Unpin + 'static,
{
    match server.acceptor().accept(stream, permit).await {
        Ok(stream) => {
            let waiter = server.service().cancellation().clone();

            if stream.preferred_alpn() == Alpn::HTTP_2 {
                waiter.observe(http_2_conn(stream, server)).await;
            } else {
                waiter.observe(http_11_conn(stream, server)).await;
            }
        }
        Err(error) => {
            log!(error(tls = 0), "{}", error);
        }
    }
}

fn http_11_conn<Accept, App, Io>(
    stream: IoWithPermit<Io>,
    server: ServeConnection<Accept, App>,
) -> http1::UpgradeableConnection<IoWithPermit<Io>, ServeConnection<Accept, App>>
where
    Accept: Acceptor<Stream = Io> + Send + Sync + 'static,
    App: Send + Sync + 'static,
    Io: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    http1::Builder::new()
        .allow_multiple_spaces_in_request_line_delimiters(false)
        .auto_date_header(true)
        .half_close(false)
        .ignore_invalid_headers(false)
        .keep_alive(server.config().keep_alive())
        .max_buf_size(server.config().max_buf_size())
        .pipeline_flush(false)
        .preserve_header_case(false)
        .header_read_timeout(Some(server.config().http1_header_read_timeout()))
        .timer(TokioTimer::new())
        .title_case_headers(false)
        .serve_connection(stream, server)
        .with_upgrades()
}

fn http_2_conn<Accept, App, Io>(
    stream: IoWithPermit<Io>,
    server: ServeConnection<Accept, App>,
) -> http2::Connection<IoWithPermit<Io>, ServeConnection<Accept, App>, TokioExecutor>
where
    Accept: Acceptor<Stream = Io> + Send + Sync + 'static,
    App: Send + Sync + 'static,
    Io: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    http2::Builder::new(TokioExecutor::new())
        .adaptive_window(false)
        .auto_date_header(true)
        .max_header_list_size(16384) // 16 KB
        .initial_connection_window_size(Some(1048576)) // 1 MB
        .initial_stream_window_size(Some(65536)) // 64 MB
        .max_frame_size(Some(16384)) // 16 KB
        .max_concurrent_streams(server.config().http2_max_concurrent_streams())
        .max_send_buf_size(server.config().http2_max_send_buf_size())
        .timer(TokioTimer::new())
        .serve_connection(stream, server)
}
