use bytes::{Buf, Bytes};
use http_body::{Body, Frame, SizeHint};
use http_body_util::combinators::UnsyncBoxBody;
use std::fmt::{self, Debug, Formatter};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::task;

use super::channel::{ChannelBody, PipeTask, Sender};
use crate::error::BoxError;

pub struct ResponseBody {
    body: UnsyncBoxBody<Bytes, BoxError>,
}

/// An `impl Body` that removes provenance of `src` and `dest` upon exhaustion.
struct BufBody {
    src: Bytes,
}

fn detach(src: &mut Bytes, len: usize) -> Bytes {
    let mut dest = Vec::with_capacity(len);

    // Copy the bytes in `src` to `dest`.
    dest.extend_from_slice(src.as_ref());

    // Advance the cursor to EOF.
    //
    // The allocation for `dest` can panic.
    // This is zero-cost defensive poisoning.
    src.advance(len);

    // Detach from userland.
    *src = Bytes::new();

    Bytes::from(dest)
}

impl BufBody {
    #[inline]
    fn new(src: Bytes) -> Self {
        Self { src }
    }
}

impl Body for BufBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();

        if let len @ 1.. = this.src.len() {
            let buf = detach(&mut this.src, len);
            Poll::Ready(Some(Ok(Frame::data(buf))))
        } else {
            Poll::Ready(None)
        }
    }

    fn is_end_stream(&self) -> bool {
        self.src.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.src.len() as u64)
    }
}

impl ResponseBody {
    /// Create a new [`ResponseBody`] from the provided `buf`.
    #[inline]
    pub fn new(buf: Bytes) -> Self {
        Self::boxed(BufBody::new(buf))
    }

    /// Send an immediately available `buf` to a separately scheduled task before
    /// the canonical response body is returned to the connection.
    ///
    /// This deliberately reduces spatial and temporal locality between the code
    /// producing the body and the authority (I/O boundary). Increasing the
    /// difficulty of opportunistic memory inspection that relies on predictable
    /// execution timing or determinstic locality, for compact, high-value
    /// response payloads such as authentication tokens.
    ///
    /// This is not a memory-isolation or confidentiality boundary. Prefer
    /// [`ResponseBody::new`] as a general purpose body constructor as `once`
    /// can introduce scheduler overhead when used excessively.
    ///
    /// # Example
    ///
    /// ```
    /// # use bytes::Bytes;
    /// # use via::response::ResponseBody;
    /// #
    /// # #[tokio::main]
    /// # async fn main() {
    /// let jwt = Bytes::copy_from_slice(b"base64.jwt.");
    /// let body = ResponseBody::once(jwt);
    /// # }
    /// ```
    pub fn once(buf: Bytes) -> Self {
        Self::spawn(BufBody::new(buf))
    }

    /// Create a new [`ResponseBody`] by wrapping `T` in an [`UnsyncBoxBody`].
    ///
    /// This is the constructor from which every permutation of [`ResponseBody`]
    /// is created.
    ///
    /// [`UnsyncBoxBody`] provides the minimal amount polymorphism required to
    /// support both immediately ready and streaming responses while also
    /// guaranteeing memory safety for well-behaved implementations of [`Body`]
    /// with a stable heap address.
    #[inline]
    pub fn boxed<T>(body: T) -> Self
    where
        T: Body<Data = Bytes, Error = BoxError> + Send + 'static,
    {
        Self {
            body: UnsyncBoxBody::new(body),
        }
    }

    /// Send the provided `body` to a separately scheduled task before the
    /// canonical response body is returned to the connection.
    ///
    /// The `spawn` constructor is preferred when you want to deliberately
    /// reduce the spatial and temporal locality between the code producing the
    /// body and the authority (I/O boundary). For example, you are creating
    /// infrastructure for cloud functions where the bytes of the response body
    /// are sourced from some FFI.
    ///
    /// This is not a memory-isolation or confidentiality boundary. Prefer
    /// [`ResponseBody::boxed`] as a general purpose body constructor for
    /// custom implementations of [`Body`] to avoid the cost of scheduler
    /// overhead when task isolation is not important.
    pub fn spawn<T>(body: T) -> Self
    where
        T: Body<Data = Bytes, Error = BoxError> + Send + 'static,
    {
        Self::channel(|tx| {
            task::spawn(PipeTask::new(body, tx));
        })
    }

    /// Create a [`ResponseBody`] that receives frames from the [`Sender`]
    /// passed as an argument to the closure provided.
    ///
    /// The `channel` constructor serves a similar purpose to `spawn` without
    /// making assumptions about the task that produces the frames of the
    /// response. Prefer `channel` when you want to fully own the pipeline that
    /// produces the frames of a [`ResponseBody`]. For example, you want to
    /// perform additional work in that task that produces each frame to offset
    /// the cost of scheduling a separate task or you can tolerate a receiver
    /// `lead > 0` and error responses start to trigger alarms because the
    /// `src` passed to `spawn` becomes "unresponsive".
    #[inline]
    pub fn channel(f: impl FnOnce(Sender)) -> Self {
        let (tx, body) = ChannelBody::new();
        let body = Self::boxed(body);

        f(tx);

        body
    }
}

impl Body for ResponseBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        // Safety:
        //
        // We delegate `poll_frame` to the `UnsyncBoxBody` at `self.body` that
        // could have been initialized with an `impl Body + !Unpin`. The `body`
        // field does not move out of `self`.
        //
        // Additionally, `UnsyncBoxBody` owns the allocation containing the
        // erased body along with the invariants required to project and poll
        // the contained `impl Body` for the next frame.
        let body = unsafe { self.map_unchecked_mut(|this| &mut this.body) };

        body.poll_frame(context)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Debug for ResponseBody {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseBody").finish()
    }
}

impl Default for ResponseBody {
    #[inline]
    fn default() -> Self {
        Self::new(Default::default())
    }
}

impl From<Bytes> for ResponseBody {
    #[inline]
    fn from(buf: Bytes) -> Self {
        Self::new(buf)
    }
}

impl From<String> for ResponseBody {
    #[inline]
    fn from(data: String) -> Self {
        Self::new(Bytes::from(data.into_bytes()))
    }
}

impl From<&'_ str> for ResponseBody {
    #[inline]
    fn from(data: &str) -> Self {
        Self::new(Bytes::copy_from_slice(data.as_bytes()))
    }
}

impl From<Vec<u8>> for ResponseBody {
    #[inline]
    fn from(data: Vec<u8>) -> Self {
        Self::new(Bytes::from(data))
    }
}

impl From<&'_ [u8]> for ResponseBody {
    #[inline]
    fn from(slice: &'_ [u8]) -> Self {
        Self::new(Bytes::copy_from_slice(slice))
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use futures_core::Stream;
    use http_body::{Body, Frame};
    use http_body_util::{BodyExt, StreamBody};
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::task::{Context, Poll};
    use tokio::task;

    use super::{BufBody, PipeTask, ResponseBody};
    use crate::error::BoxError;

    const GREETING: Bytes = Bytes::from_static(b"Hello, world!");

    /// An `impl Body` that is immediately `Poll::Ready` with an error.
    struct ErrorBody;

    /// An `impl Body` that always returns `Poll::Pending`.
    struct NeverBody;

    /// An `impl Stream` that splits `GREETING` into two frames.
    struct SplitGreeting {
        parts: Vec<Bytes>,
    }

    /// An `impl Body` that returns `Poll::Pending` before delegating to a
    /// `ReadyBody`.
    struct YieldThenBody {
        did_yield: bool,
        body: BufBody,
    }

    impl Body for ErrorBody {
        type Data = Bytes;
        type Error = BoxError;

        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            Poll::Ready(Some(Err("an error occurred.".into())))
        }
    }

    impl Body for NeverBody {
        type Data = Bytes;
        type Error = BoxError;

        fn poll_frame(
            self: Pin<&mut Self>,
            context: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            context.waker().wake_by_ref();
            Poll::Pending
        }
    }

    impl SplitGreeting {
        fn new() -> Self {
            let mut head = GREETING;
            let tail = head.split_off(head.iter().position(|byte| b' ' == *byte).unwrap());

            Self {
                parts: vec![tail, head],
            }
        }
    }

    impl Stream for SplitGreeting {
        type Item = Result<Frame<Bytes>, BoxError>;

        fn poll_next(
            mut self: Pin<&mut Self>,
            context: &mut Context<'_>,
        ) -> Poll<Option<Self::Item>> {
            let next = self.parts.pop().map(|next| Ok(Frame::data(next)));
            context.waker().wake_by_ref();
            Poll::Ready(next)
        }
    }

    impl YieldThenBody {
        fn new(body: BufBody) -> Self {
            Self {
                did_yield: false,
                body,
            }
        }
    }

    impl Body for YieldThenBody {
        type Data = Bytes;
        type Error = BoxError;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            context: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            if self.did_yield {
                Pin::new(&mut self.body).poll_frame(context)
            } else {
                context.waker().wake_by_ref();
                self.did_yield = true;
                Poll::Pending
            }
        }
    }

    #[tokio::test]
    async fn empty_yields_zero_frames() {
        let mut body = ResponseBody::default();

        assert!(
            body.is_end_stream(),
            "is_end_stream() is true for empty bodies."
        );

        assert_eq!(
            0,
            body.size_hint().exact().expect("size hint is exact."),
            "size_hint() is zero for empty bodies."
        );

        assert!(
            body.frame().await.is_none(),
            "an empty body produces zero frames.",
        );
    }

    #[tokio::test]
    async fn new_yields_exactly_one_frame() {
        let mut body = ResponseBody::new(GREETING);

        assert!(
            !body.is_end_stream(),
            "is_end_stream() is false when there are frames to yield."
        );

        assert_eq!(
            GREETING.len() as u64,
            body.size_hint().exact().expect("size hint is exact."),
            "size_hint() returns the length of `GREETING` as a u64.",
        );

        assert_eq!(
            GREETING,
            body.frame()
                .await
                .expect("`body` is not empty.")
                .expect("`body` is infallible unless cancelled.")
                .into_data()
                .expect("`body` only produces data frames."),
            "the bytes in the frame are equal to the bytes in `GREETING`.",
        );

        assert!(
            body.is_end_stream(),
            "is_end_frame() is true when exhausted."
        );

        assert_eq!(
            0,
            body.size_hint().exact().expect("size hint is exact."),
            "size_hint() transitions from the original length to zero."
        );

        assert!(
            body.frame().await.is_none(),
            "subsequent attempts to read the next frame are `None`."
        );
    }

    #[tokio::test]
    async fn once_yields_exactly_one_frame() {
        let mut body = ResponseBody::once(GREETING);
        let first = body
            .frame()
            .await
            .expect("`body` is not empty.")
            .expect("`body` is infallible unless cancelled.")
            .into_data()
            .expect("`body` only produces data frames.");

        assert_eq!(
            first, GREETING,
            "the bytes in `echo` are equal to the bytes of `greeting`."
        );

        assert!(
            body.frame().await.is_none(),
            "subsequent attempts to read the next frame are `None`."
        );
    }

    #[tokio::test]
    async fn once_produces_the_same_result_as_new() {
        let new = ResponseBody::new(GREETING)
            .collect()
            .await
            .expect("`new` is infallible unless cancelled.");

        let once = ResponseBody::once(GREETING)
            .collect()
            .await
            .expect("`once` is infallible unless cancelled.");

        assert_eq!(
            new.to_bytes(),
            once.to_bytes(),
            "`new` and `once` produce the same result.",
        );
    }

    #[tokio::test]
    async fn spawn_produces_the_same_result_as_boxed() {
        let boxed = ResponseBody::boxed(StreamBody::new(SplitGreeting::new()))
            .collect()
            .await
            .expect("`SplitGreeting` is infallible.");

        // Eagerly convert `boxed` into a contiguous `Bytes`.
        let expect = boxed.to_bytes();

        let spawn = ResponseBody::spawn(StreamBody::new(SplitGreeting::new()))
            .collect()
            .await
            .expect("`SplitGreeting` is infallible.");

        assert_eq!(
            expect, GREETING,
            "`SplitGreeting` yields `GREETING` in two parts.",
        );

        assert_eq!(
            expect,
            spawn.to_bytes(),
            "when given the same stream, `boxed` and `spawn` produce the same result.",
        );
    }

    #[tokio::test]
    async fn pipe_task_exits_when_dest_is_dropped() {
        let handle = Arc::new(());
        let body = ResponseBody::channel(|dest| {
            let handle = Arc::clone(&handle);
            let pipe = PipeTask::new(NeverBody, dest);

            task::spawn(async move {
                let _handle = handle;
                pipe.await
            });
        });

        assert_eq!(
            2,
            Arc::strong_count(&handle),
            "a clone of `polls` should move into the pipe task.",
        );

        // Simulate a closed connection by dropping `body`.
        drop(body);

        // Yield to the runtime so the pipe task can be polled.
        task::yield_now().await;

        assert_eq!(
            1,
            Arc::strong_count(&handle),
            "the pipe task exits when `dest` is dropped."
        );
    }

    #[tokio::test]
    async fn pipe_task_exits_when_src_errors() {
        let handle = Arc::new(());
        let body = ResponseBody::channel(|dest| {
            let handle = Arc::clone(&handle);
            let pipe = PipeTask::new(ErrorBody, dest);

            task::spawn(async move {
                let _handle = handle;
                pipe.await
            });
        });

        assert_eq!(
            2,
            Arc::strong_count(&handle),
            "a clone of `handle` should move into the pipe task.",
        );

        body.collect().await.expect_err("`src` is an `ErrorBody`.");

        assert_eq!(
            1,
            Arc::strong_count(&handle),
            "the pipe task exits when `src` errors."
        );
    }

    #[tokio::test]
    async fn pipe_task_exits_when_src_is_exhausted() {
        let handle = Arc::new(());
        let body = ResponseBody::channel(|dest| {
            let src = YieldThenBody::new(BufBody::new(GREETING));
            let pipe = PipeTask::new(src, dest);
            let handle = Arc::clone(&handle);

            task::spawn(async move {
                let _handle = handle;
                pipe.await
            });
        });

        assert_eq!(
            2,
            Arc::strong_count(&handle),
            "a clone of `handle` should move into the pipe task.",
        );

        let collected = body
            .collect()
            .await
            .expect("`src` is infallible unless cancelled.");

        assert_eq!(
            GREETING,
            collected.to_bytes(),
            "`pipe` moves the bytes in `src` to `dest`.",
        );

        assert_eq!(
            1,
            Arc::strong_count(&handle),
            "the pipe task exits when `src` is exhausted."
        );
    }

    #[tokio::test]
    async fn pipe_task_exits_when_src_is_unresponsive() {
        let polls = Arc::new(AtomicU32::new(0));
        let body = ResponseBody::channel(|dest| {
            let mut pipe = PipeTask::new(NeverBody, dest);
            let polls = Arc::clone(&polls);

            task::spawn(async move {
                let future = std::future::poll_fn(|context| {
                    // Poll `src` for the next frame.
                    let poll = Pin::new(&mut pipe).poll(context);

                    // Increment the `polls` counter.
                    polls.fetch_add(1, Ordering::SeqCst);

                    poll
                });

                future.await
            });
        });

        assert_eq!(
            2,
            Arc::strong_count(&polls),
            "a clone of `polls` should move into the pipe task.",
        );

        let _ = body
            .collect()
            .await
            .expect_err("an unresponsive `src` propagates an error to `dest`.");

        assert_eq!(
            1,
            Arc::strong_count(&polls),
            "the pipe task exits when `src` becomes unresponsive."
        );

        assert_eq!(
            2,
            polls.load(Ordering::SeqCst),
            "`src` is considered unresponsive after the second `Poll::Pending`."
        );
    }
}
