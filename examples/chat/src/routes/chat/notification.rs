use diesel::Identifiable;
use serde::{Deserialize, Serialize};
use via_pubsub::OurEvent;

use crate::models::reaction::{ReactionMemberContext, ReactionWithUser};
use crate::models::thread::{ThreadDelta, ThreadMemberContext, ThreadWithUser};
use crate::util::Id;

pub trait Relay: Sized {
    fn new_reply(interest: Id, thread: ThreadWithUser) -> Self;
    fn edit_reply(interest: Id, delta: ThreadDelta) -> Self;
    fn delete_reply(interest: Id, id: Id) -> Self;

    fn new_reaction(interest: Id, thread: ReactionWithUser) -> Self;
    fn delete_reaction(interest: Id, id: Id) -> Self;
}

/// A change notification.
#[derive(Debug, Deserialize, Serialize)]
#[serde(content = "data", rename_all = "kebab-case", tag = "type")]
pub enum Notification {
    NewReply(ThreadWithUser),
    EditReply(ThreadDelta),
    DeleteReply { id: Id },

    NewReaction(ReactionWithUser),
    DeleteReaction { id: Id },

    JoinChannel { id: Id },
    LeaveChannel { id: Id },
}

impl Relay for OurEvent<Id, Notification> {
    #[inline]
    fn new_reply(interest: Id, thread: ThreadWithUser) -> Self {
        Self::relay(interest, Notification::NewReply(thread))
    }

    #[inline]
    fn edit_reply(interest: Id, delta: ThreadDelta) -> Self {
        Self::relay(interest, Notification::EditReply(delta))
    }

    #[inline]
    fn delete_reply(interest: Id, id: Id) -> Self {
        Self::relay(interest, Notification::DeleteReply { id })
    }

    #[inline]
    fn new_reaction(interest: Id, reaction: ReactionWithUser) -> Self {
        Self::relay(interest, Notification::NewReaction(reaction))
    }

    #[inline]
    fn delete_reaction(interest: Id, id: Id) -> Self {
        Self::relay(interest, Notification::DeleteReaction { id })
    }
}
