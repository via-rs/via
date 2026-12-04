use diesel::deserialize::{FromSql, FromSqlRow};
use diesel::pg::{Pg, PgValue};
use diesel::prelude::*;
use diesel::{AsExpression, deserialize, sql_types};
use serde::{Deserialize, Serialize, Serializer};
use std::sync::Arc;
use time::OffsetDateTime;
use via_diesel::{AsyncQueryDsl, LimitAndPage, Paginate};

use super::subscription::{self, AuthorizedSubscription, NewSubscription, UserSubscription};
use super::thread::ThreadDetails;
use crate::app::Connection;
use crate::models::subscription::SubscriptionKeys;
use crate::models::{ChannelSubscription, Subscription, user};
use crate::schema::{channels, subscriptions, users};
use crate::util::Id;

#[derive(AsExpression, Clone, Debug, FromSqlRow)]
#[diesel(sql_type = sql_types::Text)]
pub struct Name(Arc<str>);

#[derive(Clone, Identifiable, Queryable, Selectable, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub(super) id: Id,

    name: Option<Name>,

    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,

    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

#[derive(Clone, Deserialize, Insertable)]
#[diesel(table_name = channels)]
pub struct NewChannel {
    name: Option<String>,
}

#[derive(AsChangeset, Deserialize)]
#[diesel(table_name = channels)]
pub struct ChangeSet {
    name: String,
}

#[derive(Serialize)]
pub struct ChannelWithThreads {
    #[serde(flatten)]
    subscription: AuthorizedSubscription,
    threads: Vec<ThreadDetails>,
}

via_diesel::filters! {
    pub fn by_id(id == Id) on channels;
}

impl Channel {
    pub fn create<'a>(
        connection: &'a mut Connection,
        owner_id: Id,
        values: NewChannel,
    ) -> impl Future<Output = via::Result<ChannelSubscription>> + 'a {
        use diesel_async::AsyncConnection;

        connection.transaction(async move |trx| {
            // Insert the channel into the channels table.
            let channel = diesel::insert_into(channels::table)
                .values(values)
                .returning(Channel::as_returning())
                .get_result_async(trx)
                .await?;

            // Subscribe the current user to channel with AuthClaims::ADMIN.
            let subscription = {
                let values = NewSubscription::admin(owner_id);
                Subscription::create(trx, &channel.id, &values).await?
            };

            Ok(ChannelSubscription::new(channel, subscription))
        })
    }

    pub async fn destroy(connection: &mut Connection<'_>, id: &Id) -> via::Result<usize> {
        diesel::delete(channels::table)
            .filter(channels::id.eq(id))
            .execute_async(connection)
            .await
    }

    pub async fn update(
        connection: &mut Connection<'_>,
        id: &Id,
        changes: ChangeSet,
    ) -> via::Result<Self> {
        diesel::update(channels::table)
            .filter(channels::id.eq(id))
            .set(changes)
            .returning(Self::as_returning())
            .get_result_async(connection)
            .await
    }

    /// List the participants in the channel with id = id.
    pub fn participants<'a>(
        connection: &'a mut Connection<'_>,
        id: &'a Id,
        page: LimitAndPage<50>,
    ) -> impl Future<Output = via::Result<Vec<UserSubscription>>> + 'a {
        subscriptions::table
            .inner_join(users::table)
            .select(UserSubscription::as_select())
            .filter(
                subscriptions::channel_id
                    .eq(id)
                    .and(subscription::can_participate()),
            )
            .order(user::by_username_asc())
            .page(page)
            .load_async(connection)
    }

    /// Find a participant in the channel.
    pub fn participant<'a>(
        connection: &'a mut Connection<'_>,
        keys: &'a SubscriptionKeys,
    ) -> impl Future<Output = via::Result<UserSubscription>> + 'a {
        let by_channel_user_and_claims = subscriptions::channel_id
            .eq(keys.channel_id())
            .and(subscriptions::user_id.eq(keys.user_id()))
            .and(subscription::can_participate());

        subscriptions::table
            .inner_join(users::table)
            .select(UserSubscription::as_select())
            .filter(by_channel_user_and_claims)
            .first_async(connection)
    }
}

impl ChannelWithThreads {
    #[inline]
    pub fn new(subscription: AuthorizedSubscription, threads: Vec<ThreadDetails>) -> Self {
        Self {
            subscription,
            threads,
        }
    }
}

impl FromSql<sql_types::Text, Pg> for Name {
    fn from_sql(value: PgValue<'_>) -> deserialize::Result<Self> {
        let bytes = value.as_bytes();
        let value = str::from_utf8(bytes)?;

        Ok(Self(value.to_owned().into()))
    }
}

impl Serialize for Name {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
