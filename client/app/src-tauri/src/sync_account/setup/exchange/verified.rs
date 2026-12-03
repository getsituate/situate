use situate_core::sync_pin::PinScope;
use situate_sync_protocol::Id;
use tokio::sync::{Semaphore, SemaphorePermit};

use super::cursor::Cursor;
use crate::sync_account::recovery::PinnedMemberLog;

// A reducer indexes historical references as well as the current head.
static RETAINED_REDUCERS: Semaphore = Semaphore::const_new(1);

#[derive(PartialEq, Eq)]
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
        if !member.cacheable() {
            return None;
        }
        Some(Self {
            owner,
            member,
            _slot: RETAINED_REDUCERS.try_acquire().ok()?,
        })
    }

    pub(super) fn take(self, expected: &Owner) -> Option<PinnedMemberLog> {
        (self.owner == *expected).then_some(self.member)
    }

    pub(super) fn matches_cursor(&self, cursor: Cursor) -> bool {
        self.owner.cursor == cursor
    }
}
