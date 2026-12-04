use bitflags::bitflags;
use delegate::delegate;
use diesel::deserialize::{self, FromSql, FromSqlRow};
use diesel::helper_types::{AsSelect, InnerJoin, Select};
use diesel::pg::{Pg, PgValue};
use diesel::prelude::*;
use diesel::serialize::{self, Output, ToSql};
use diesel::{AsExpression, sql_types};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use via::error::Propagate;
use via::ws;
use via_diesel::AsyncQueryDsl;

use super::Channel;
use crate::app::Connection;
use crate::models::UserPreview;
use crate::schema::{channels, subscriptions};
use crate::util::Id;

type JoinChannels = InnerJoin<subscriptions::table, channels::table>;

/// The flags that are set for every subscription.
const PARTICIPATE_BITS: i32 = AuthClaims::READ.bits() | AuthClaims::WRITE.bits();

#[derive(Clone, Serialize)]
pub struct AuthorizedSubscription(ChannelSubscription);

#[derive(Clone, Debug, Queryable, Selectable, Serialize)]
#[diesel(check_for_backend(Pg))]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    id: Id,
    claims: AuthClaims,

    #[serde(skip)]
    channel_id: Id,

    #[serde(skip)]
    user_id: Id,

    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,

    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

#[derive(Deserialize, Insertable)]
#[diesel(table_name = subscriptions)]
pub struct NewSubscription {
    #[serde(rename = "userId")]
    user_id: Id,

    #[serde(default = "AuthClaims::participate")]
    claims: AuthClaims,
}

#[derive(AsChangeset, Deserialize)]
#[diesel(table_name = subscriptions)]
pub struct ChangeSet {
    claims: AuthClaims,
}

#[derive(Clone, Queryable, Selectable, Serialize)]
#[diesel(table_name = subscriptions)]
pub struct ChannelSubscription {
    #[diesel(embed)]
    #[serde(flatten)]
    pub(super) channel: Channel,

    #[diesel(embed)]
    pub(super) subscription: Subscription,
}

#[derive(Queryable, Selectable, Serialize)]
#[diesel(table_name = subscriptions)]
pub struct UserSubscription {
    #[diesel(embed)]
    #[serde(flatten)]
    user: UserPreview,

    #[diesel(embed)]
    subscription: Subscription,
}

#[derive(Clone)]
pub struct SubscriptionKeys {
    channel_id: Id,
    user_id: Id,
}

bitflags! {
    /// Flags that represent the permissions that a user has in a channel.
    ///
    /// The base set of permissions, colloquially known as participation are
    /// `AuthClaims::READ | AuthClaims::WRITE`. Every user with access to a
    /// channel has these permissions.
    ///
    /// Although every user with a subscription to a channel has permissions to
    /// read, write, and react it's threads--the flags are separate for the
    /// sake of backwards compatibility.
    ///
    /// This way, if an application developer decides to implement readonly
    /// access to a channel (i.e previewing a "public" channel)--they can
    /// easily do so.
    #[derive(AsExpression, Clone, Debug, Deserialize, FromSqlRow, Serialize)]
    #[diesel(sql_type = sql_types::Integer)]
    pub struct AuthClaims: i32 {
        // Can read threads in the channel.
        const READ         = 1 << 1;

        // Can write and react to threads in the channel.
        const WRITE        = 1 << 2;

        /// Can add or remove users from the channel.
        const MODERATE     = 1 << 3;

        /// Can perform all the actions of `AuthClaims::MODERATE` as well as
        /// delete or rename the channel.
        const ADMINISTRATE = 1 << 4;
    }
}

via_diesel::filters! {
    pub fn by_id(id == Id) on subscriptions;
    pub fn by_user(user_id == Id) on subscriptions;
    pub fn by_channel(channel_id == &Id) on subscriptions;
}

via_diesel::sorts! {
    pub fn recent(#[desc] created_at, id) on subscriptions;
}

diesel::define_sql_function! {
    /// SQL: (lhs & rhs) = rhs
    fn has_flags(lhs: sql_types::Integer, rhs: sql_types::Integer) -> sql_types::Bool;
}

pub fn can_participate() -> has_flags<subscriptions::claims, i32> {
    let participate = AuthClaims::READ | AuthClaims::WRITE;
    has_flags(subscriptions::claims, participate.bits())
}

pub async fn fetch(
    connection: &mut Connection<'_>,
    channel_id: &Id,
    user_id: &Id,
) -> via::Result<AuthorizedSubscription> {
    // The user in `keys` must have the minimum auth claims required to
    // participate in the channel.
    let by_parciptiation = subscriptions::channel_id
        .eq(channel_id)
        .and(subscriptions::user_id.eq(user_id))
        .and(can_participate());

    let subscription = subscriptions::table
        .inner_join(channels::table)
        .select(ChannelSubscription::as_select())
        .filter(by_parciptiation)
        .fetch_first_async(connection)
        .await?;

    Ok(AuthorizedSubscription(subscription))
}

impl AuthClaims {
    pub fn participate() -> Self {
        Self::READ | Self::WRITE
    }

    fn admin() -> Self {
        Self::moderate() | Self::ADMINISTRATE
    }

    fn moderate() -> Self {
        Self::participate() | Self::MODERATE
    }
}

impl FromSql<sql_types::Integer, Pg> for AuthClaims {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        i32::from_sql(bytes).map(Self::from_bits_truncate)
    }
}

impl ToSql<sql_types::Integer, Pg> for AuthClaims {
    fn to_sql<'a>(&'a self, output: &mut Output<'a, '_, Pg>) -> serialize::Result {
        <_ as ToSql<sql_types::Integer, _>>::to_sql(&self.bits(), &mut output.reborrow())
    }
}

impl NewSubscription {
    /// Subscribe user_id to channel_id with all auth claims.
    #[inline]
    pub(super) fn admin(user_id: Id) -> Self {
        Self {
            user_id,
            claims: AuthClaims::admin(),
        }
    }

    pub fn can_participate(&self) -> bool {
        self.claims.contains(AuthClaims::participate())
    }

    pub fn requires_admin(&self) -> bool {
        self.claims.bits() > PARTICIPATE_BITS
    }
}

impl ChangeSet {
    pub fn can_participate(&self) -> bool {
        self.claims.contains(AuthClaims::participate())
    }
}

impl ChannelSubscription {
    delegate! {
        to self.subscription {
            pub fn channel_id(&self) -> &Id;
            pub fn user_id(&self) -> &Id;

            fn has(&self, claims: AuthClaims) -> bool;
            fn bits(&self) -> i32;
        }
    }

    #[inline]
    pub fn new(channel: Channel, subscription: Subscription) -> Self {
        Self {
            channel,
            subscription,
        }
    }

    pub async fn participating(connection: &mut Connection<'_>, user: Id) -> ws::Result<Vec<Id>> {
        let query = subscriptions::table
            .inner_join(channels::table)
            .select(channels::id)
            .filter(by_user(user).and(can_participate()))
            .limit(1000);

        query.load_async(connection).await.or_break()
    }

    pub fn query() -> Select<JoinChannels, AsSelect<Self, Pg>> {
        subscriptions::table
            .inner_join(channels::table)
            .select(Self::as_select())
    }
}

impl AuthorizedSubscription {
    delegate! {
        to self.inner() {
            pub fn channel_id(&self) -> &Id;
            pub fn user_id(&self) -> &Id;
            pub fn has(&self, claims: AuthClaims) -> bool;
            pub fn bits(&self) -> i32;
        }
    }

    pub fn to_keys(&self) -> SubscriptionKeys {
        SubscriptionKeys {
            channel_id: *self.channel_id(),
            user_id: *self.user_id(),
        }
    }

    pub fn into_channel(self) -> Channel {
        self.0.channel
    }

    fn inner(&self) -> &ChannelSubscription {
        &self.0
    }
}

impl Subscription {
    delegate! {
        to self.claims {
            fn bits(&self) -> i32;
        }
    }

    pub fn create<'a>(
        connection: &'a mut Connection<'_>,
        channel_id: &'a Id,
        values: &'a NewSubscription,
    ) -> impl Future<Output = via::Result<Self>> + 'a {
        diesel::insert_into(subscriptions::table)
            .values((values, subscriptions::channel_id.eq(channel_id)))
            .returning(Self::as_returning())
            .get_result_async(connection)
    }

    pub fn update<'a>(
        connection: &'a mut Connection<'_>,
        keys: &'a SubscriptionKeys,
        change_set: ChangeSet,
    ) -> impl Future<Output = via::Result<Self>> + 'a {
        let by_channel_and_user = subscriptions::channel_id
            .eq(&keys.channel_id)
            .and(subscriptions::user_id.eq(&keys.user_id));

        diesel::update(subscriptions::table)
            .filter(by_channel_and_user)
            .set(change_set)
            .returning(Self::as_returning())
            .get_result_async(connection)
    }

    pub fn destroy<'a>(
        connection: &'a mut Connection<'_>,
        keys: &'a SubscriptionKeys,
        bits: i32,
    ) -> impl Future<Output = via::Result<Id>> + 'a {
        let by_channel_and_user = subscriptions::channel_id
            .eq(&keys.channel_id)
            .and(subscriptions::user_id.eq(&keys.user_id))
            .and(subscriptions::claims.le(bits));

        diesel::delete(subscriptions::table)
            .filter(by_channel_and_user)
            .returning(subscriptions::user_id)
            .get_result_async(connection)
    }

    #[inline]
    pub fn channel_id(&self) -> &Id {
        &self.channel_id
    }

    #[inline]
    pub fn user_id(&self) -> &Id {
        &self.user_id
    }

    pub fn has(&self, claims: AuthClaims) -> bool {
        self.claims.contains(claims)
    }
}

impl SubscriptionKeys {
    pub fn new(user_id: Id, channel_id: Id) -> Self {
        Self {
            channel_id,
            user_id,
        }
    }

    #[inline]
    pub fn channel_id(&self) -> &Id {
        &self.channel_id
    }

    #[inline]
    pub fn user_id(&self) -> &Id {
        &self.user_id
    }
}
