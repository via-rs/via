pub mod users;

via::resource!(app = Unicorn, guard = collection);

use diesel::{BoolExpressionMethods, ExpressionMethods, Identifiable, QueryDsl};
use http::StatusCode;
use std::ops::ControlFlow;
use tokio::task::coop;
use via::request::params::PathParam;
use via::{Payload, Response, ResultExt};
use via_diesel::paginate::PER_PAGE;
use via_diesel::{AsyncQueryDsl, LimitAndPage, Paginate};
use via_pubsub::{Dispatch, OurEvent};

use crate::models::subscription::{
    self, AuthClaims, AuthorizedSubscription, ChannelSubscription, SubscriptionKeys,
};
use crate::models::thread::{self, ThreadDetails, ThreadWithUser};
use crate::models::{Channel, ChannelWithThreads, Reaction};
use crate::routes::chat::Notification;
use crate::schema::{channels, subscriptions, threads};
use crate::util::{Id, ParamStore, Session, hurry};
use crate::{Next, Request, Unicorn};

#[derive(Clone)]
struct Protected(AuthorizedSubscription);

pub trait Subscriber {
    /// The authorized subscription to the channel with `id = :channel-id`.
    ///
    /// When `Some`, the current user has the minimum claims required to
    /// participate.
    fn subscription(&self) -> Option<&AuthorizedSubscription>;

    /// Returns the request subscription if the provided `claims` are set.
    ///
    /// If there is no channel subscription associated with the request or
    /// `claims` are not set, 403 Forbidden.
    fn require(&self, claims: AuthClaims) -> via::Result<&AuthorizedSubscription> {
        match self.subscription() {
            Some(subscription) if subscription.has(claims) => Ok(subscription),
            _ => Err(via::err!(403, "forbidden")),
        }
    }

    /// Returns the foreign keys to the users subscription referenced by the URI
    /// path parameters if the current users subscription has the provided auth
    /// claims.
    fn their_keys_as(&self, claims: AuthClaims) -> via::Result<SubscriptionKeys>
    where
        Self: ParamStore,
    {
        self.require(claims).and_then(|subscription| {
            Ok(SubscriptionKeys::new(
                self.get("user-id")?,
                *subscription.channel_id(),
            ))
        })
    }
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

    // Insert the channel and subscribe the current user with AuthClaims::ADMIN.
    let subscription = hurry!(async {
        let mut connection = app.database().get().await?;
        Channel::create(&mut connection, me, new_channel).await
        //                               ^^  ^^^^^^^^^^^
        // Prefer copying and moves. Creating a channel requires 2 round trips
        // to the database.
    })?;

    // Dispatch the "register" event so the current user receives update
    // notifications for changes that occur in `channel`.
    //
    // This notification must be dispatched before the response is generated.
    app.pubsub().dispatch(OurEvent::register(
        Some(*subscription.user_id()),
        *subscription.channel_id(),
    ));

    Response::build()
        .status(StatusCode::CREATED)
        .data(&subscription)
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
    let subscription = request.subscription().or_forbidden().cloned()?;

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
    // Copy the id of the channel that we loaded in authorization.
    let id = *request.require(AuthClaims::ADMINISTRATE)?.channel_id();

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
    let id = *request.require(AuthClaims::ADMINISTRATE)?.channel_id();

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

impl Subscriber for Request {
    fn subscription(&self) -> Option<&AuthorizedSubscription> {
        self.extensions()
            .get::<Protected>()
            .map(|extension| &extension.0)
    }
}
