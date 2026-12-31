use situate_core::sync_pin::PinScope;
use situate_sync_protocol::Id;
use tokio::sync::{Semaphore, SemaphorePermit};

use super::cursor::Cursor;
use crate::sync_account::recovery::PinnedMemberLog;

// Share the budget across open workspaces. A cache miss requires verified
// replay, but never changes whether the history is admissible.
static RETAINED_KIB: Semaphore = Semaphore::const_new(256 * 1024);

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Owner {
    pub binding: PinScope,
    pub authorization: usize,
    pub account_locator: Id,
    pub cursor: Cursor,
}

pub(super) struct Cache {
    owner: Owner,
    member: PinnedMemberLog,
    _slot: SemaphorePermit<'static>,
}

impl Cache {
    pub(super) fn retain(owner: Owner, member: PinnedMemberLog) -> Option<Self> {
        let kib = u32::try_from(member.log.cache_weight().div_ceil(1024)).ok()?;
        Some(Self {
            owner,
            member,
            _slot: RETAINED_KIB.try_acquire_many(kib).ok()?,
        })
    }

    pub(super) fn take(self, expected: &Owner) -> Option<PinnedMemberLog> {
        (self.owner == *expected).then_some(self.member)
    }

    pub(super) fn matches_cursor(&self, cursor: &Cursor) -> bool {
        &self.owner.cursor == cursor
    }
}
