via::resource!(app = Unicorn, guard = collection);

use diesel::{BoolExpressionMethods, ExpressionMethods, Identifiable, QueryDsl};
use http::StatusCode;
use std::ops::ControlFlow;
use tokio::task::coop;
use via::{Payload, Response, ResultExt};
use via_diesel::paginate::PER_PAGE;
use via_diesel::{AsyncQueryDsl, LimitAndPage, Paginate};
use via_pubsub::{Dispatch, OurEvent};

use crate::models::subscription::{
    self, AuthorizedSubscription, ChannelSubscription, SubscriptionKeys,
};
use crate::models::thread::{self, ThreadDetails, ThreadWithUser};
use crate::models::{Channel, ChannelWithThreads, Reaction};
use crate::schema::{channels, subscriptions, threads};
use crate::util::{Id, Session, hurry};
use crate::{Next, Request, Unicorn};

#[derive(Clone)]
struct Protected(AuthorizedSubscription);

struct AuthorizationArgs {}

pub trait Subscriber {
    /// The authorized subscription to the channel with `id = :channel-id`.
    ///
    /// When `Some`, the current user has the minimum claims required to
    /// participate.
    fn subscription(&self) -> Option<&AuthorizedSubscription>;
}

/// List the channels to which the current user is subscribed.
async fn index(request: Request, _: Next) -> via::Result {
    // Get the id of the active user from the session.
    let me = request.me()?;

    // Source pagination arguments from the URI query.
    let by_page = request.query::<LimitAndPage<50>>()?;

    // Load the active user's subscriptions.
    let channels = {
        // Checkout a database connection.
        let mut connection = request.app().database().get().await?;

        ChannelSubscription::query()
            .filter(subscription::by_user(me))
            .page(by_page)
            .load_async(&mut connection)
            .await?
    };

    Response::build().data(&channels)
}

/// Create a new channel.
async fn create(request: Request, _: Next) -> via::Result {
    // Get the id of the current user from the request session.
    let me = request.me()?;

    // Deserialize a NewChannel from the request body.
    let (body, app) = request.into_future();
    let new_channel = body.timeout_after_secs(2).await?.data()?;

    // Insert the channel and associate it to the current user.
    let channel = hurry!(async {
        let mut connection = app.database().get().await?;
        Channel::create(&mut connection, me, new_channel).await
    })?;

    // Dispatch the "register" event so the current user receives update
    // notifications for changes that occur in `channel`.
    //
    // This notification must be dispatched before the response is generated.
    let event = OurEvent::register(Some(me), *channel.id());
    app.pubsub().dispatch(event);

    Response::build().status(StatusCode::CREATED).data(&channel)
}

pub async fn authorization(mut request: Request, next: Next) -> via::Result {
    // Get the id of the current user from the request session.
    let me = request.me()?;

    // Parse an Id from the :channel-id request URI path parameter.
    let id = request.param("channel-id").parse()?;

    // Fetch the current user's subscription to the channel.
    let subscription = hurry!(async {
        let mut connection = request.app().database().get().await?;
        subscription::fetch(&mut connection, &id, &me).await
    })?;

    // Insert the AuthorizedSubscription into the request extensions.
    request.extensions_mut().insert(Protected(subscription));

    // Delegate to the next middleware.
    next.call(request).await
}

/// Find a channel by id.
async fn show(request: Request, _: Next) -> via::Result {
    // Clone the subscription we loaded during authorization.
    let subscription = request.subscription().cloned().or_forbidden()?;

    // Preemptively free up stack space.
    // This route requires multiple round trips to the database.
    let app = request.into_app();

    // The first page of recent threads in the channel in `subscription`.
    let mut threads = {
        // Acquire a database connection.
        let mut connection = app.database().get().await?;

        // Query the database for the first page of recent threads.
        let threads =
            ThreadWithUser::recent_in_channel(&mut connection, subscription.channel_id()).await?;

        // Side load the top reactions to the threads in `threads`.
        Reaction::to_threads(&mut connection, threads).await?
    };

    // Reverse the order of threads to match their render sequence.
    threads.reverse();

    // Group `threads` within `subscription`.
    let channel = ChannelWithThreads::new(subscription, threads);

    Response::build().data(&channel)
}

/// Update a channel by id. Admin permissions are required.
async fn update(request: Request, _: Next) -> via::Result {
    // Copy the id of the channel that we loaded in authorization if the
    // current user has AuthClaims::ADMINISTRATE.
    let id = request
        .subscription()
        .and_then(|sub| sub.is_admin().then(|| *sub.channel_id()))
        .or_forbidden()?;

    // Aggregate the request body and deserialize a channel change set.
    let (body, app) = request.into_future();
    let change_set = body.timeout_after_secs(2).await?.data()?;

    // Apply the change set to the channel.
    let channel = hurry!(async {
        let mut connection = app.database().get().await?;
        Channel::update(&mut connection, &id, change_set).await
    })?;

    Response::build().data(&channel)
}

/// Delete a channel by id. Admin permissions are required.
async fn destroy(request: Request, _: Next) -> via::Result {
    // Copy the id of the channel that we loaded in authorization if the
    // current user has AuthClaims::ADMINISTRATE.
    let id = request
        .subscription()
        .and_then(|sub| sub.is_admin().then(|| *sub.channel_id()))
        .or_forbidden()?;

    // Checkout a database connection and perform the delete.
    let id: Id = hurry!(async {
        let mut connection = request.app().database().get().await?;

        diesel::delete(channels::table)
            .filter(channels::id.eq(&id))
            .returning(channels::id)
            .get_result_async(&mut connection)
            .await
    })?;

    // Unsubscribe all users from the channel.
    request
        .app()
        .pubsub()
        .dispatch(OurEvent::deregister(None, id));

    Response::build().status(StatusCode::NO_CONTENT).finish()
}

/// List the participants of the channel.
pub async fn users(request: Request, _: Next) -> via::Result {
    // Copy the id of the channel that we loaded in authorization.
    let id = request
        .subscription()
        .map(|sub| *sub.channel_id())
        .or_forbidden()?;

    // Extract pagination arguments from the URI query params.
    let page = request.query::<LimitAndPage<50>>()?;

    // Load a page of participants for this channel.
    let participants = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Channel::members(&mut connection, &id, page).await
    })?;

    Response::build().data(&participants)
}

impl Subscriber for Request {
    fn subscription(&self) -> Option<&AuthorizedSubscription> {
        if let Some(Protected(subscription)) = self.extensions().get() {
            Some(subscription)
        } else {
            None
        }
    }
}
