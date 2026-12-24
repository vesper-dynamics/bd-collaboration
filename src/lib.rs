//! Embedded activity journal, temporal attention CRDT context windows, and crash-consistent store.
#![deny(missing_docs)]
mod engine;
mod store;
mod window;
pub use engine::ContextEngine;
use serde::{Deserialize, Serialize};
pub use store::{ActivityRecord, ActivitySummary, SavedPassage, Store};
pub use window::{
    AttentionFocus, CausalLink, ContextItem, ContextWindow, Dot, EntityRef, Provenance,
};

/// Host-assigned, globally distinct activity within one installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Activity(pub u64);

/// Position in one activity. Sequence zero denotes the beginning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Cursor {
    /// Scope of the position.
    pub activity: Activity,
    /// Ingestion order, independent of wall time.
    pub sequence: u64,
}

/// Attribution supplied by the trusted host, never an authorization token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Participant {
    /// Human contributor ID.
    Person(u64),
    /// Software contributor ID.
    Agent(u64),
}

/// A semantic contribution. Document references are allocated by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Contribution {
    /// A local message, optionally attached to a host-owned range.
    Message {
        /// Plain text, never interpreted as instructions by the journal.
        text: String,
        /// Opaque reference to a revision and anchors.
        target: Option<u64>,
    },
    /// A decision about a specific previously recorded message.
    Review {
        /// Message that led to this decision.
        message: Cursor,
        /// Whether the proposal was accepted.
        accepted: bool,
    },
}

/// A fact appended to an activity by its owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// Stable activity and sequence.
    pub id: Cursor,
    /// Author as attested by the host.
    pub author: Participant,
    /// Source observation time in Unix milliseconds. None means unknown.
    pub observed_ms: Option<u64>,
    /// Payload and relationship.
    pub content: Contribution,
}

/// Why a write, read or restore was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Activity does not match the caller's scope.
    Scope,
    /// Requested history has been erased.
    Gap,
    /// A cursor is ahead of the journal or a relationship has no message.
    Reference,
    /// Count, sequence or message limit reached.
    Capacity,
    /// Unrecognized format or invalid record.
    Invalid,
    /// Filesystem read or atomic write failed.
    Io,
}

/// A single authorized activity in memory. Give this handle only to its owner.
/// Retains at most 256 records. The host explicitly decides when to forget them.
#[derive(Debug, Clone, Serialize)]
pub struct Journal {
    floor: Cursor,
    events: Vec<Event>,
}

impl Journal {
    /// Start an empty activity with a fresh host-supplied identity.
    pub fn new(activity: Activity) -> Self {
        Self {
            floor: Cursor {
                activity,
                sequence: 0,
            },
            events: Vec::new(),
        }
    }

    /// Earliest complete starting position in retained history.
    pub fn floor(&self) -> Cursor {
        self.floor
    }

    /// Last published position, including previously forgotten records.
    pub fn head(&self) -> Cursor {
        self.events.last().map_or(self.floor, |event| event.id)
    }

    /// Read the retained suffix strictly after a position in this activity.
    pub fn since(&self, after: Cursor) -> Result<&[Event], Error> {
        if after.activity != self.floor.activity {
            return Err(Error::Scope);
        }
        let skip = after
            .sequence
            .checked_sub(self.floor.sequence)
            .ok_or(Error::Gap)?;
        let index = usize::try_from(skip).map_err(|_| Error::Reference)?;
        self.events.get(index..).ok_or(Error::Reference)
    }

    /// Number of further appends available without forgetting history.
    pub fn remaining(&self) -> usize {
        (256 - self.events.len())
            .min(usize::try_from(u64::MAX - self.head().sequence).unwrap_or(usize::MAX))
    }

    /// Validate before publishing. Messages may contain up to 4096 UTF-8 bytes.
    pub fn append(
        &mut self,
        author: Participant,
        observed_ms: Option<u64>,
        content: Contribution,
    ) -> Result<Cursor, Error> {
        if self.remaining() == 0 {
            return Err(Error::Capacity);
        }
        match &content {
            Contribution::Message { text, .. } if text.len() > 4096 => return Err(Error::Capacity),
            Contribution::Message { text, .. } if text.trim().is_empty() => {
                return Err(Error::Invalid);
            }
            Contribution::Review { message, .. } => {
                self.since(*message)?;
                if !self.events.iter().any(|event| {
                    event.id == *message && matches!(event.content, Contribution::Message { .. })
                }) {
                    return Err(Error::Reference);
                }
            }
            _ => {}
        }
        let sequence = self.head().sequence.checked_add(1).ok_or(Error::Capacity)?;
        let id = Cursor {
            activity: self.floor.activity,
            sequence,
        };
        self.events.push(Event {
            id,
            author,
            observed_ms,
            content,
        });
        Ok(id)
    }

    /// Remove all retained content while preventing reuse of its event IDs.
    /// Hosts must remove any exported copies separately.
    pub fn forget(&mut self) {
        self.floor = self.head();
        self.events.clear();
    }

    /// Encode a versioned snapshot for explicit export to trusted local storage.
    pub fn checkpoint(&self) -> Result<Vec<u8>, Error> {
        serde_json::to_vec(&(1u8, self)).map_err(|_| Error::Invalid)
    }

    /// Replay a trusted snapshot into a new journal, rejecting gaps and foreign scope.
    pub fn restore(activity: Activity, bytes: &[u8]) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Saved {
            floor: Cursor,
            events: Vec<Event>,
        }

        if bytes.len() > 8 * 1024 * 1024 {
            return Err(Error::Capacity);
        }
        let (1, saved): (u8, Saved) = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?
        else {
            return Err(Error::Invalid);
        };
        if saved.floor.activity != activity {
            return Err(Error::Scope);
        }
        let mut result = Self::new(activity);
        result.floor = saved.floor;
        for event in saved.events {
            if result.append(event.author, event.observed_ms, event.content)? != event.id {
                return Err(Error::Invalid);
            }
        }
        Ok(result)
    }
}
