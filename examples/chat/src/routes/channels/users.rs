via::resource!(app = Unicorn);

use diesel::{BoolExpressionMethods, ExpressionMethods, Identifiable, QueryDsl};
use http::StatusCode;
use std::ops::ControlFlow;
use tokio::task::coop;
use via::{Payload, Response, ResultExt};
use via_diesel::paginate::PER_PAGE;
use via_diesel::{AsyncQueryDsl, LimitAndPage, Paginate};
use via_pubsub::{Dispatch, OurEvent};

use super::Subscriber;
use crate::models::subscription::{
    AuthClaims, ChangeSet, ChannelSubscription, NewSubscription, SubscriptionKeys,
};
use crate::models::{Channel, Subscription, User};
use crate::schema::{channels, subscriptions, users};
use crate::util::{Id, Session, hurry};
use crate::{Next, Request, Unicorn};

/// List the participants of the channel.
async fn index(request: Request, _: Next) -> via::Result {
    // Copy the id of the channel that we loaded in authorization.
    let id = *request.subscription().or_forbidden()?.channel_id();

    // Extract pagination arguments from the URI query params.
    let page = request.query::<LimitAndPage<50>>()?;

    // Load a page of participants for this channel.
    let participants = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Channel::participants(&mut connection, &id, page).await
    })?;

    Response::build().data(&participants)
}

/// Invite a user to the channel.
async fn create(request: Request, _: Next) -> via::Result {
    // A clone of our subscription that was loaded during authorization.
    // Inviting a user requires a channel mod.
    let ours = request.require(AuthClaims::MODERATE).cloned()?;

    // Deserialize a NewSubscription from the request body.
    let (body, app) = request.into_future();
    let new = body
        .timeout_after_secs(2)
        .await?
        .data::<NewSubscription>()?;

    // If there are auth claims included with the new subscription, confirm that
    // the current user has the ability to escalate permissions.
    if new.requires_admin() && !ours.has(AuthClaims::ADMINISTRATE) {
        via::deny!(403, "escalating permissions requires a channel admin");
    }

    // Checkout a database connection and insert the subscription.
    let theirs = hurry!(async {
        let mut connection = app.database().get().await?;
        Subscription::create(&mut connection, ours.channel_id(), &new).await
    })?;

    // This notification must be dispatched BEFORE the response is generated.
    //
    // The user with the `id = new.user_id` will start to receive state change
    // notifications over their websocket connnection.
    //
    // The recipient of the notification is the only other interested party of
    // this transaction. A 201 Created response being returned to the moderator
    // does not impact the experience of the newly subscribed user.
    app.pubsub().dispatch(OurEvent::register(
        Some(*theirs.user_id()),
        *ours.channel_id(),
    ));

    // Group the channel from `ours` and the subscription `theirs`.
    let subscription = ChannelSubscription::new(ours.into_channel(), theirs);

    Response::build()
        .status(StatusCode::CREATED)
        .data(&subscription)
}

/// Find a user by id in this channel.
async fn show(request: Request, _: Next) -> via::Result {
    // Viewing a users profile requires a channel participant.
    let keys = request.their_keys_as(AuthClaims::participate())?;

    // Find the user with id = keys.user_id().
    let user = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Channel::participant(&mut connection, &keys).await
    })?;

    Response::build().data(&user)
}

/// Update a users auth claims to this channel.
async fn update(request: Request, _: Next) -> via::Result {
    // Updating a users auth claims requires a channel admin.
    let keys = request.their_keys_as(AuthClaims::ADMINISTRATE)?;

    // Aggregate the request body and deserialize a subscription change set.
    let (body, app) = request.into_future();
    let change_set = body.timeout_after_secs(2).await?.data::<ChangeSet>()?;

    // Checkout a database connection and update the user subscription.
    let subscription = hurry!(async {
        let mut connection = app.database().get().await?;
        Subscription::update(&mut connection, &keys, change_set).await
    })?;

    Response::build().data(&subscription)
}

/// Remove a user from the channel.
async fn destroy(request: Request, _: Next) -> via::Result {
    // Removing a user from the channel requires a channel mod.
    let keys = request.their_keys_as(AuthClaims::MODERATE)?;

    // Our own auth claims bits. We include these in the delete statement
    // to properly enfore the permissions hierarchy.
    let Some(claims_bits) = request
        .subscription()
        .map(|subscription| subscription.bits())
    else {
        std::hint::cold_path(); // Practically unreachable.
        via::deny!(403, "forbidden");
    };

    // Checkout a database connection and perform the delete.
    let user_id: Id = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Subscription::destroy(&mut connection, &keys, claims_bits).await
    })?;

    // This notification must be dispatched BEFORE the response is generated.
    //
    // The user with the `id = user_id` will stop receiving state change
    // notifications over their websocket connnection.
    request
        .app()
        .pubsub()
        .dispatch(OurEvent::deregister(Some(user_id), *keys.channel_id()));

    Response::build().status(StatusCode::NO_CONTENT).finish()
}
