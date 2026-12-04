via::resource!(app = Unicorn, only = [collection, show, destroy]);

use diesel::{BoolExpressionMethods, ExpressionMethods, Identifiable, QueryDsl};
use http::StatusCode;
use std::ops::ControlFlow;
use tokio::task::coop;
use via::{Payload, Response, ResultExt};
use via_diesel::paginate::PER_PAGE;
use via_diesel::{AsyncQueryDsl, LimitAndPage, Paginate};
use via_pubsub::{Dispatch, OurEvent};

use super::Subscriber;
use crate::models::subscription::{AuthClaims, ChannelSubscription, NewSubscription};
use crate::models::{Channel, Subscription, User};
use crate::schema::{channels, subscriptions, users};
use crate::util::{Id, Session, hurry};
use crate::{Next, Request, Unicorn};

/// List the participants of the channel.
async fn index(request: Request, _: Next) -> via::Result {
    // Copy the id of the channel that we loaded in authorization.
    let channel_id = request
        .subscription()
        .map(|sub| *sub.channel_id())
        .or_forbidden()?;

    // Extract pagination arguments from the URI query params.
    let page = request.query::<LimitAndPage<50>>()?;

    // Load a page of participants for this channel.
    let participants = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Channel::participants(&mut connection, &channel_id, page).await
    })?;

    Response::build().data(&participants)
}

/// Invite a user to the channel.
async fn create(request: Request, _: Next) -> via::Result {
    // A clone of our subscription that was loaded during authorization.
    let ours = request.require(AuthClaims::MODERATE).cloned()?;

    // Deserialize a NewSubscription from the request body.
    let (body, app) = request.into_future();
    let new: NewSubscription = body.timeout_after_secs(2).await?.data()?;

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
    // Copy the id of the channel that we loaded in authorization.
    let channel_id = request
        .subscription()
        .map(|sub| *sub.channel_id())
        .or_forbidden()?;

    // Parse an Id from the :user-id path parameter.
    let user_id = request.param("user-id").parse::<Id>()?;

    // Find the user with id = `:user-id`.
    let user = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Channel::participant(&mut connection, &channel_id, &user_id).await
    })?;

    Response::build().data(&user)
}

/// Remove a user from the channel.
async fn destroy(request: Request, _: Next) -> via::Result {
    // Copy the id of the channel that we loaded in authorization if the
    // current user has AuthClaims::MODERATE.
    let channel_id = request
        .require(AuthClaims::MODERATE)
        .map(|subscription| *subscription.channel_id())?;

    // Parse an Id from the :user-id path parameter.
    let user_id = request.param("user-id").parse::<Id>()?;

    // Checkout a database connection and perform the delete.
    let id: Id = hurry!(async {
        let mut connection = request.app().database().get().await?;
        Subscription::destroy(&mut connection, &channel_id, &user_id).await
    })?;

    // This notification must be dispatched BEFORE the response is generated.
    //
    // The user with the `id = :user-id` will stop receiving state change
    // notifications over their websocket connnection.
    request
        .app()
        .pubsub()
        .dispatch(OurEvent::deregister(Some(user_id), id));

    Response::build().status(StatusCode::NO_CONTENT).finish()
}
