use std::{mem, ptr};

use crate::app::Connection;

/// A boxed connection checkout.
///
/// # Example
///
/// ```
/// use via_diesel::AsyncQueryDsl;
/// use via::Response;
///
/// use crate::{Request, Next};
///
/// async fn respond(request: Request, _: Next) -> via::Result {
///     let (a, b) = {
///         let mut connection = BoxConnection::new({
///             let app = request.app();
///             app.database().get().await?
///         });
///
///         // Reify the connection between queries.
///         let a = diesel::sql_query("SELECT 1")
///             .get_result_async(connection.get_mut())
///             .await?;
///
///         let b = diesel::sql_query("SELECT 2")
///             .get_result_async(connection.get_mut())
///             .await?;
///
///         (a, b)
///     };
///
///     assert_eq!(a + b, 3);
///
///     Response::build().finish()
/// }
/// ```
pub struct BoxConnection<'a> {
    ptr: *mut Connection<'a>,
}

// Safety:
//
// `BoxConnection` can safely implement `Send` when `Connection` is `Send`. It
// fully owns its allocation and the aliasing rules of mutable references in
// Rust are upheld by the public API of `BoxConnection`.
//
// The only way that you can obtain a mutable borrow to the pointee is through
// `BoxConnection::get_mut`.
unsafe impl<'a> Send for BoxConnection<'a> where Connection<'a>: Send {}

impl<'a> BoxConnection<'a> {
    /// Box the provided connection.
    pub fn new(connection: Connection<'a>) -> Self {
        Self {
            ptr: Box::into_raw(Box::new(connection)),
        }
    }

    /// Returns a mutable reference to the checked out database connection.
    pub fn get_mut(&mut self) -> &mut Connection<'a> {
        // Safety:
        //
        // `self.ptr` is initialized by `Box::into_raw` and is never exposed or
        // modified outside this type.
        //
        // The exclusive borrow of `self` guarantees that the allocation
        // remains alive and that no other mutable reference to the connection
        // can exist.
        unsafe { &mut *self.ptr }
    }
}

impl Drop for BoxConnection<'_> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // Defensively poison `self.ptr` by replacing it with null.
            let ptr = mem::replace(&mut self.ptr, ptr::null_mut());

            // Safety:
            //
            // `self.ptr` originates from `Box::into_raw` and ownership has not
            // been transferred or otherwise relinquished. Reconstructing the
            // box therefore restores its original ownership.
            //
            // Simplifying the drop implementation without introducing an
            // `Option`.
            unsafe { drop(Box::from_raw(ptr)) }
        }
    }
}
