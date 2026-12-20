use std::alloc::{Layout, dealloc};
use std::marker::PhantomData;
use std::ptr;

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
    connection: NullOnDrop<Connection<'a>>,
}

/// A wrapper around a `*mut T` that originates from a `Box<T>` that nulls
/// itself on `Drop`.
struct NullOnDrop<T> {
    ptr: *mut T,
    _ty: PhantomData<T>,
}

impl<'a> BoxConnection<'a> {
    /// Box the provided connection.
    pub fn new(connection: Connection<'a>) -> Self {
        Self {
            connection: NullOnDrop::new(connection),
        }
    }

    /// Returns a mutable reference to the checked out database connection.
    pub fn get_mut(&mut self) -> &mut Connection<'a> {
        self.connection.get_mut()
    }
}

// Safety:
//
// `NullOnDrop` can safely implement `Send` when its pointee is `Send + Sized`.
//
// It fully owns its allocation and the aliasing rules of mutable references in
// Rust are upheld by the public accessors. Guaranteeing that no more than one
// mutable borrow of the pointee can exist at once.
unsafe impl<T: Send + Sized> Send for NullOnDrop<T> {}

impl<T> NullOnDrop<T> {
    fn new(pointee: T) -> Self {
        Self {
            ptr: Box::into_raw(Box::new(pointee)),
            _ty: PhantomData,
        }
    }

    fn get_mut(&mut self) -> &mut T {
        // Safety:
        //
        // `self.ptr` is initialized by `Box::into_raw` and is never exposed or
        // modified outside this type.
        //
        // The mutable borrow of self guarantees that the allocation remains
        // live and that no other mutable reference to the pointee can exist.
        unsafe { &mut *self.ptr }
    }
}

impl<T> Drop for NullOnDrop<T> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // Safety:
            //
            // `self.ptr` originates from `Box::into_raw` and ownership has not
            // been transferred or otherwise relinquished.
            //
            // We know that double free is impossible due to the null check
            // that immediately preceeds this safety comment and the null
            // poisoning that occurs immediately after the following unsafe
            // block.
            unsafe {
                ptr::drop_in_place(self.ptr);
                dealloc(self.ptr as *mut u8, Layout::new::<T>());
            }

            self.ptr = ptr::null_mut();
        }
    }
}
