mod params;

use delegate::delegate;
pub use params::{ThreadCollectionContext, ThreadMemberContext, ThreadParams};

use diesel::associations::HasTable;
use diesel::helper_types::{AsSelect, InnerJoin, Select};
use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::sql_types::{self, Nullable};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use via::ResultExt;
use via_diesel::paginate::PER_PAGE;
use via_diesel::{AsyncQueryDsl, ExpressionExt};

use super::user::{User, UserPreview};
use super::{Channel, Reaction, ReactionPreview};
use crate::app::Connection;
use crate::schema::{threads, users};
use crate::util::Id;

pub type JoinUsers = InnerJoin<threads::table, users::table>;

#[derive(
    Associations,
    Clone,
    Debug,
    Deserialize,
    Identifiable,
    Queryable,
    QueryableByName,
    Selectable,
    Serialize,
)]
#[diesel(
    belongs_to(Channel),
    belongs_to(Thread),
    belongs_to(User),
    check_for_backend(Pg)
)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    id: Id,
    body: String,

    channel_id: Id,

    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<Id>,

    user_id: Id,

    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,

    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,

    total_reactions: i64,
    total_replies: i64,
}

#[derive(Debug, Deserialize)]
pub struct PutThread {
    body: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDelta {
    id: Id,
    body: String,
    user: UserPreview,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

#[derive(Deserialize, Serialize)]
pub struct ThreadDetails {
    #[serde(flatten)]
    thread: Thread,

    user: UserPreview,

    reactions: Vec<ReactionPreview>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    replies: Vec<ThreadDetails>,
}

#[derive(Debug, Deserialize, Queryable, QueryableByName, Selectable, Serialize)]
#[diesel(table_name = threads)]
pub struct ThreadWithUser {
    #[diesel(embed)]
    #[serde(flatten)]
    thread: Thread,

    #[diesel(embed)]
    user: UserPreview,
}

#[derive(Debug, QueryableByName, Serialize)]
pub struct UpdatedThread {
    #[diesel(sql_type = sql_types::Bool)]
    #[serde(skip)]
    did_change: bool,

    #[diesel(embed)]
    #[serde(flatten)]
    thread: ThreadWithUser,
}

via_diesel::sorts! {
    pub fn recent(#[desc] created_at, #[desc] id) on threads;
}

impl Thread {
    pub fn create<'a>(
        connection: &'a mut Connection<'_>,
        context: &'a ThreadCollectionContext,
        new_thread: &'a PutThread,
    ) -> impl Future<Output = via::Result<ThreadWithUser>> + 'a {
        diesel::sql_query("SELECT * FROM reply_to($1, $2, $3, $4)")
            .bind::<sql_types::Uuid, _>(context.channel_id())
            .bind::<Nullable<sql_types::Uuid>, _>(context.thread_id())
            .bind::<sql_types::Uuid, _>(context.user_id())
            .bind::<sql_types::Text, &str>(&new_thread.body)
            .get_result_async(connection)
    }

    pub fn update<'a>(
        connection: &'a mut Connection<'_>,
        context: &'a ThreadMemberContext,
        change_set: &'a PutThread,
    ) -> impl Future<Output = via::Result<UpdatedThread>> + 'a {
        // A borrow of the parsed :thread-id path parameter.
        let thread_id = context.thread_id();

        diesel::sql_query("SELECT * FROM update_thread($1, $2, $3, $4, $5)")
            // If we are in the context of the replies resource, use a borrow
            // of the parsed :reply-id path parameter. Otherwise, use
            // `thread_id`.
            .bind::<sql_types::Uuid, _>(context.reply_id().unwrap_or(thread_id))
            // The resource *must* belong to the current user.
            .bind::<sql_types::Uuid, _>(context.user_id())
            // If we are in the context of the replies resource, use
            // `thread_id`. Otherwise SET thread_id = NULL.
            .bind::<Nullable<sql_types::Uuid>, _>(context.reply_id().and(Some(thread_id)))
            // The thread *must* belong to the channel with the
            // id = :channel-id.
            .bind::<sql_types::Uuid, _>(context.channel_id())
            // Include the updated thread body from the change_set as a &str.
            .bind::<sql_types::Text, &str>(&change_set.body)
            .get_result_async(connection)
    }

    pub fn destroy<'a>(
        connection: &'a mut Connection<'_>,
        context: &'a ThreadMemberContext,
    ) -> impl Future<Output = via::Result<(Id, Id)>> + 'a {
        // A borrow of the parsed :thread-id path parameter.
        let thread_id = context.thread_id();

        diesel::delete(threads::table)
            .filter(
                threads::id
                    // If we are in the context of the replies resource, use a
                    // borrow of the parsed :reply-id path parameter.
                    // Otherwise, use `thread_id`.
                    .eq(context.reply_id().unwrap_or(thread_id))
                    // The resource *must* belong to the current user.
                    .and(threads::user_id.eq(context.user_id()))
                    // If we are in the context of the replies resource, use
                    // `thread_id`. Otherwise, require that thread_id IS NULL.
                    .and(threads::thread_id.eq_opt(context.reply_id().and(Some(thread_id))))
                    // The resource *must* belong to the channel with the
                    // id = :channel-id.
                    .and(threads::channel_id.eq(context.channel_id())),
            )
            .returning((threads::channel_id, threads::id))
            .get_result_async(connection)
    }
}

impl ThreadDetails {
    pub async fn find_thread(
        connection: &mut Connection<'_>,
        context: &ThreadMemberContext,
    ) -> via::Result<ThreadDetails> {
        let target = diesel::alias!(threads as target);

        let target_id = target.field(threads::id);
        let target_thread_id = target.field(threads::thread_id);

        let belongs_to_target_root = target_thread_id
            .is_null()
            .and(
                threads::id
                    .eq(target_id)
                    .or(threads::thread_id.eq(target_id.nullable())),
            )
            .or(target_thread_id.is_not_null().and(
                threads::id
                    .nullable()
                    .eq(target_thread_id)
                    .or(threads::thread_id.eq(target_thread_id)),
            ));

        // Load the thread by id along with the first page of replies.
        let mut replies = {
            let threads = ThreadWithUser::query()
                .inner_join(
                    target.on(target_id
                        .eq(context.thread_id())
                        .and(belongs_to_target_root)),
                )
                .filter(
                    threads::id
                        .eq(context.thread_id())
                        .and(threads::thread_id.is_null())
                        .and(threads::channel_id.eq(context.channel_id())),
                )
                .or_filter(
                    threads::thread_id
                        .eq(context.thread_id())
                        .and(threads::channel_id.eq(context.channel_id())),
                )
                .order(recent())
                .limit(PER_PAGE + 1)
                .load_async(connection)
                .await?;

            // Side load the reactions to the threads in `threads`.
            // Interweave the reactions in the thread to which they belong.
            Reaction::to_threads(connection, threads).await?
        };

        // Pop the parent thread from `replies`.
        // They are ordered by recent. Therefore, the parent is always last.
        let mut thread = replies.pop().or_not_found()?;

        // Reverse the replies to match their render sequence.
        replies.reverse();

        // Set the replies field of `thread` to `replies`.
        thread.replies = replies;

        Ok(thread)
    }

    pub async fn find_reply(
        connection: &mut Connection<'_>,
        context: &ThreadMemberContext,
        id: &Id,
    ) -> via::Result<ThreadDetails> {
        let by_id_parent_and_channel = threads::id
            .eq(id)
            .and(threads::thread_id.eq(context.thread_id()))
            .and(threads::channel_id.eq(context.channel_id()));

        // Fetch the reply with the id = reply_id AND thread_id = parent_id.
        let reply = ThreadWithUser::query()
            .filter(by_id_parent_and_channel)
            .first_async(connection)
            .await?;

        // Side load the reactions to the reply.
        let reactions = Reaction::to_thread(connection, &reply.thread.id).await?;

        // Group the reactions with the reply.
        Ok(reply.into_details(reactions))
    }

    pub(super) fn grouped_by(
        threads: Vec<ThreadWithUser>,
        reactions: Vec<ReactionPreview>,
    ) -> Vec<ThreadDetails> {
        let iter = reactions.grouped_by(&threads).into_iter();

        iter.zip(threads)
            .map(|(reactions, message)| message.into_details(reactions))
            .collect()
    }
}

impl ThreadWithUser {
    pub fn query() -> Select<JoinUsers, AsSelect<Self, Pg>> {
        threads::table
            .inner_join(users::table)
            .select(Self::as_select())
    }

    pub async fn recent_in_channel(
        connection: &mut Connection<'_>,
        channel_id: &Id,
    ) -> via::Result<Vec<Self>> {
        let by_channel_and_threadness = threads::channel_id
            .eq(channel_id)
            .and(threads::thread_id.is_null());

        Self::query()
            .filter(by_channel_and_threadness)
            .order(recent())
            .limit(PER_PAGE)
            .load_async(connection)
            .await
    }

    pub fn channel_id(&self) -> &Id {
        &self.thread.channel_id
    }

    fn into_delta(self) -> ThreadDelta {
        ThreadDelta {
            id: self.thread.id,
            body: self.thread.body,
            user: self.user,
            updated_at: self.thread.updated_at,
        }
    }

    fn into_details(self, reactions: Vec<ReactionPreview>) -> ThreadDetails {
        ThreadDetails {
            user: self.user,
            thread: self.thread,
            replies: Vec::new(),
            reactions,
        }
    }
}

impl HasTable for ThreadWithUser {
    type Table = threads::table;

    fn table() -> Self::Table {
        threads::table
    }
}

impl<'a> Identifiable for &'a ThreadWithUser {
    type Id = <&'a Thread as Identifiable>::Id;

    fn id(self) -> Self::Id {
        Identifiable::id(&self.thread)
    }
}

impl UpdatedThread {
    delegate! {
        to self.thread {
            pub fn channel_id(&self) -> &Id;
            pub fn into_delta(self) -> ThreadDelta;
        }
    }

    pub fn did_change(&self) -> bool {
        self.did_change
    }
}
