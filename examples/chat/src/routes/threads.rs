via::resource!(app = Unicorn);

use diesel::{BoolExpressionMethods, ExpressionMethods, QueryDsl};
use http::StatusCode;
use via::{Payload, Response};
use via_diesel::paginate::PER_PAGE;
use via_diesel::paginate::keyset::{BeforeOrAfter, KeysetAndLimit};
use via_diesel::{AsyncQueryDsl, ExpressionExt};
use via_pubsub::{Dispatch, OurEvent};

use super::chat::Relay;
use crate::models::thread::{PutThread, ThreadCollectionContext, ThreadMemberContext, recent};
use crate::models::{Reaction, Thread, ThreadDetails, ThreadWithUser};
use crate::util::{BoxConnection, Id, Iso8601, hurry};
use crate::{Next, Request, Unicorn, schema::threads};

async fn index(request: Request, _: Next) -> via::Result {
    // Extract contextual arguments from the request.
    let context = ThreadCollectionContext::try_from(&request)?;

    // Parse limit and keyset parameters from the URI query.
    //
    // Supporting both before and after params requires an allocation to
    // dynamically-dispatch the filter expression.
    let keyset = request.query::<KeysetAndLimit<BeforeOrAfter<Iso8601, Id>, PER_PAGE>>()?;

    // Load a page of threads.
    let mut feed = {
        // Checkout a database connection.
        //
        // Box the checked out connection to reduce the size of the future
        // returned by this action.
        //
        // This action is special due to the fact that more than one query is
        // performed sequentially with the connection.
        let mut connection = BoxConnection::new(request.app().database().get().await?);

        // The default query without a keyset filter.
        let page = ThreadWithUser::query()
            .limit(keyset.limit())
            .order(recent())
            .filter(
                threads::channel_id
                    .eq(context.channel_id())
                    .and(threads::thread_id.eq_opt(context.thread_id())),
            );

        // Load the page of threads. If a keyset was provided, apply it.
        let threads = {
            // Reborrow the boxed connection between queries.
            let connection = connection.get_mut();

            match keyset.values() {
                None => page.load_async(connection).await?,
                Some(values) => {
                    page.filter(values.bind(threads::created_at, threads::id))
                        .load_async(connection)
                        .await?
                }
            }
        };

        // Side load the reactions to the threads in `threads`.
        Reaction::to_threads(connection.get_mut(), threads).await?
    };

    feed.reverse(); // Presented as append-only.

    Response::build().data(&feed)
}

async fn create(request: Request, _: Next) -> via::Result {
    // Extract contextual arguments from the request.
    let context = ThreadCollectionContext::try_from(&request)?;

    // Deserialize a NewThread from the request body.
    let (body, app) = request.into_future();
    let new_thread = body.timeout_after_secs(2).await?.data::<PutThread>()?;

    // Checkout a database connection and perform the insert.
    let thread = hurry!(async {
        let mut connection = app.database().get().await?;
        Thread::create(&mut connection, &context, &new_thread).await
    })?;

    // Generate the response with a reference to `thread` so we can move the
    // original value into the relay event.
    let response = Response::build()
        .status(StatusCode::CREATED)
        .data(&thread)?;

    // Dispatch the "new-reply" event to the subscribers in the channel.
    app.pubsub()
        .dispatch(OurEvent::new_reply(*thread.channel_id(), thread));

    Ok(response)
}

async fn show(request: Request, _: Next) -> via::Result {
    // Extract contextual arguments from the request.
    let context = ThreadMemberContext::try_from(&request)?;

    // Find the thread or reply with the matching id.
    let thread = {
        // Checkout a database connection.
        let mut connection = BoxConnection::new(request.app().database().get().await?);

        // Get a mutable borrow of the connection.
        let connection = connection.get_mut();

        if let Some(reply_id) = context.reply_id() {
            // Find an individual reply to a thread.
            ThreadDetails::find_reply(connection, &context, reply_id).await?
        } else {
            // Find an individual reply to a thread.
            ThreadDetails::find_thread(connection, &context).await?
        }
    };

    Response::build().data(&thread)
}

/// Update a thread or reply by id.
///
/// The current user must be authorized to access the channel to which the
/// thread belongs and own the thread. Otherwise, `403`.
async fn update(request: Request, _: Next) -> via::Result {
    // Extract contextual arguments from the request.
    let context = ThreadMemberContext::try_from(&request)?;

    // Aggregate the request body and deserialize a thread change set.
    let (body, app) = request.into_future();
    let change_set = body.timeout_after_secs(2).await?.data::<PutThread>()?;

    // Checkout a database connection and update the thread.
    let thread = hurry!(async {
        let mut connection = app.database().get().await?;
        Thread::update(&mut connection, &context, &change_set).await
    })?;

    // Respond with JSON if the thread was modified. Otherwise, return an empty
    // response with 204 No Content.
    if thread.did_change() {
        // Generate the response with a reference to changed thread so we can
        // move the original value into the relay event.
        let response = Response::build().json(&thread)?;

        // Dispatch the "edit-reply" event to the subscribers in the channel.
        app.pubsub().dispatch(OurEvent::edit_reply(
            *thread.channel_id(),
            thread.into_delta(),
        ));

        Ok(response)
    } else {
        Response::build().status(StatusCode::NO_CONTENT).finish()
    }
}

/// Delete a thread or reply by id.
async fn destroy(request: Request, _: Next) -> via::Result {
    // Extract contextual arguments from the request.
    let context = ThreadMemberContext::try_from(&request)?;

    // Checkout a database connection and delete the thread that matches the
    // request context.
    let (interest, id) = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Thread::destroy(&mut connection, &context).await
    })?;

    // Generate the response before dispatching the notification. Usually
    // we do this because the dispatched event must own the data that it
    // serializes because it occurs in a dedicated task.
    //
    // In this case, we are doing it for consistency. The implications of
    // an error occurring before dispatch is that the current user will not
    // know whether or not the DELETE request failed.
    //
    // The resulting user experience is effectively the same for the other
    // subscribers of the channel. Therefore, we're going to favor
    // consistency.
    let response = Response::build().status(StatusCode::NO_CONTENT).finish()?;

    // Dispatch a "delete-reply" event to the subscribers in the channel.
    request
        .app()
        .pubsub()
        .dispatch(OurEvent::delete_reply(interest, id));

    Ok(response)
}
