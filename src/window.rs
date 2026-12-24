//! Causal links and CRDT-backed revolving context windows.
//!
//! Membership uses an observed-remove set (OR-Set) so parallel views or
//! activities can add, pin, dismiss and merge context items deterministically.
//! Durable state merges without data loss; [`ContextWindow::active`] projects a
//! bounded working set for callers and `bd-context`.
use crate::{Activity, Cursor, Error};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Whether a causal relationship was attested directly or inferred later.
/// Proximity in time alone never upgrades an inferred link to explicit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Provenance {
    /// Directly attested by the host, user, or a verified tool.
    Explicit,
    /// Suggested by a heuristic or model; informational only.
    Inferred,
}

/// Stable reference to a workspace artifact, journal event, or anchored span.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EntityRef {
    /// A journal entry identified by its scoped cursor.
    Event(Cursor),
    /// A document at a specific host-known revision.
    Document {
        /// Stable document identifier or normalized path label.
        id: String,
        /// Revision number owned by the editor.
        revision: u64,
    },
    /// An anchored passage owned by the host and editor.
    Anchor {
        /// Stable document identifier.
        document: String,
        /// Opaque host-allocated anchor target ID.
        target: u64,
    },
    /// An external or tool-produced artifact identifier.
    External(String),
}

/// Unique causal dot `(replica_id, sequence)` used by the OR-Set and link log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Dot {
    /// Logical writer/replica identifier.
    pub replica: u64,
    /// Monotonic counter local to `replica`.
    pub sequence: u64,
}

/// A directed relationship between two workspace entities.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CausalLink {
    /// Unique identifier for deduplication during CRDT merge.
    pub id: Dot,
    /// Source or cause entity.
    pub from: EntityRef,
    /// Target or effect entity.
    pub to: EntityRef,
    /// Short relationship verb (e.g. `"discusses"`, `"proposes"`, `"verifies"`).
    pub relation: String,
    /// Whether this link is explicit evidence or an inferred suggestion.
    pub provenance: Provenance,
    /// Optional source observation timestamp in Unix milliseconds.
    pub observed_ms: Option<u64>,
}

/// One candidate item inside a revolving context window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextItem {
    /// Stable deduplication key within the window.
    pub key: String,
    /// Referenced artifact or event.
    pub entity: EntityRef,
    /// Human-readable short label for UI presentation.
    pub label: String,
    /// Pinned items are retained ahead of revolving unpinned items.
    pub pinned: bool,
    /// Higher weight ranks earlier within the revolving budget.
    pub weight: u16,
    /// Causal dot of the latest update to this item.
    pub updated: Dot,
    /// Source observation time in Unix milliseconds (`0` when unknown).
    #[serde(default)]
    pub observed_ms: u64,
    /// Most recent time human or AI attention touched this item in Unix milliseconds.
    #[serde(default)]
    pub touched_ms: u64,
}

/// Current attention signal used to rank a revolving context window at a point in time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionFocus {
    /// Entity currently held in primary focus (e.g., active document or anchor).
    pub primary: Option<EntityRef>,
    /// Temporal half-life in milliseconds for decaying untouched item weights.
    /// Defaults to 15 minutes (`900_000` ms). `0` disables temporal decay.
    pub half_life_ms: u64,
}

impl Default for AttentionFocus {
    fn default() -> Self {
        Self {
            primary: None,
            half_life_ms: 900_000,
        }
    }
}

/// A CRDT-backed revolving context window for an activity.
///
/// Parallel replicas can independently add, remove, pin, and link items, then
/// merge commutatively, associatively, and idempotently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextWindow {
    activity: Activity,
    replica: u64,
    clock: u64,
    title: String,
    title_dot: Dot,
    capacity: usize,
    /// Active OR-Set entries: key -> (item, active add dots).
    entries: BTreeMap<String, (ContextItem, BTreeSet<Dot>)>,
    /// Observed tombstones for OR-Set removals.
    tombstones: BTreeSet<Dot>,
    /// Grow-only set of causal links kept sorted and deduplicated by `id`.
    links: Vec<CausalLink>,
}

impl ContextWindow {
    /// Create a new revolving context window for `activity` with a bounded
    /// active projection `capacity` (clamped to at least 1).
    pub fn new(
        activity: Activity,
        replica: u64,
        title: impl Into<String>,
        capacity: usize,
    ) -> Self {
        Self {
            activity,
            replica,
            clock: 0,
            title: title.into(),
            title_dot: Dot {
                replica,
                sequence: 0,
            },
            capacity: capacity.max(1),
            entries: BTreeMap::new(),
            tombstones: BTreeSet::new(),
            links: Vec::new(),
        }
    }

    /// Activity scope that owns this context window.
    pub fn activity(&self) -> Activity {
        self.activity
    }

    /// Current human-readable title for this context window.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Maximum number of items returned by [`Self::active`].
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Update the window title using last-write-wins causal ordering.
    pub fn set_title(&mut self, title: impl Into<String>) {
        let dot = self.next_dot();
        self.title = title.into();
        self.title_dot = dot;
    }

    /// Adjust the active revolving projection capacity (clamped to at least 1).
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
    }

    fn next_dot(&mut self) -> Dot {
        self.clock = self.clock.saturating_add(1);
        Dot {
            replica: self.replica,
            sequence: self.clock,
        }
    }

    /// Add or update an item in the revolving context window without a timestamp.
    pub fn include(
        &mut self,
        key: impl Into<String>,
        entity: EntityRef,
        label: impl Into<String>,
        pinned: bool,
        weight: u16,
    ) -> Dot {
        self.include_at(key, entity, label, pinned, weight, 0)
    }

    /// Add or update an item with explicit observation and attention time `now_ms`.
    pub fn include_at(
        &mut self,
        key: impl Into<String>,
        entity: EntityRef,
        label: impl Into<String>,
        pinned: bool,
        weight: u16,
        now_ms: u64,
    ) -> Dot {
        let key = key.into();
        let dot = self.next_dot();
        let item = ContextItem {
            key: key.clone(),
            entity,
            label: label.into(),
            pinned,
            weight,
            updated: dot,
            observed_ms: now_ms,
            touched_ms: now_ms,
        };
        let entry = self
            .entries
            .entry(key)
            .or_insert_with(|| (item.clone(), BTreeSet::new()));
        entry.0 = item;
        entry.1.insert(dot);
        dot
    }

    /// Refresh an item's attention timestamp (`touched_ms`) when human or AI
    /// focus returns to it, keeping it fresh in the revolving projection.
    pub fn touch(&mut self, key: &str, now_ms: u64) -> bool {
        let dot = self.next_dot();
        let Some((item, dots)) = self.entries.get_mut(key) else {
            return false;
        };
        item.touched_ms = item.touched_ms.max(now_ms);
        item.updated = dot;
        dots.insert(dot);
        true
    }

    /// Remove an item by tombstoning all currently observed dots for `key`.
    /// A concurrent add on another replica survives merge (add-wins OR-Set).
    pub fn exclude(&mut self, key: &str) -> bool {
        let Some((_, dots)) = self.entries.remove(key) else {
            return false;
        };
        self.tombstones.extend(dots);
        true
    }

    /// Toggle whether an existing item is pinned in the active projection.
    pub fn set_pinned(&mut self, key: &str, pinned: bool) -> bool {
        let dot = self.next_dot();
        let Some((item, dots)) = self.entries.get_mut(key) else {
            return false;
        };
        item.pinned = pinned;
        item.updated = dot;
        dots.insert(dot);
        true
    }

    /// Record a directed causal or inferred link between two entities.
    pub fn link(
        &mut self,
        from: EntityRef,
        to: EntityRef,
        relation: impl Into<String>,
        provenance: Provenance,
        observed_ms: Option<u64>,
    ) -> Dot {
        let id = self.next_dot();
        let link = CausalLink {
            id,
            from,
            to,
            relation: relation.into(),
            provenance,
            observed_ms,
        };
        if let Err(pos) = self.links.binary_search_by_key(&id, |l| l.id) {
            self.links.insert(pos, link);
        }
        id
    }

    /// Project the bounded active working set: pinned items first, then
    /// highest-weight and most recently updated items up to [`Self::capacity`].
    pub fn active(&self) -> Vec<&ContextItem> {
        let mut items: Vec<&ContextItem> = self
            .entries
            .values()
            .filter(|(_, dots)| !dots.is_empty())
            .map(|(item, _)| item)
            .collect();
        items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.weight.cmp(&a.weight))
                .then_with(|| b.updated.cmp(&a.updated))
                .then_with(|| a.key.cmp(&b.key))
        });
        items.truncate(self.capacity);
        items
    }

    /// Project the bounded active working set using temporal freshness,
    /// attention affinity, causal proximity, and pins at time `now_ms`.
    pub fn active_at(&self, now_ms: u64, focus: &AttentionFocus) -> Vec<&ContextItem> {
        let mut scored: Vec<(u64, &ContextItem)> = self
            .entries
            .values()
            .filter(|(_, dots)| !dots.is_empty())
            .map(|(item, _)| (self.score_item(item, now_ms, focus), item))
            .collect();
        scored.sort_by(|(sa, a), (sb, b)| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| sb.cmp(sa))
                .then_with(|| b.updated.cmp(&a.updated))
                .then_with(|| a.key.cmp(&b.key))
        });
        scored.truncate(self.capacity);
        scored.into_iter().map(|(_, item)| item).collect()
    }

    fn score_item(&self, item: &ContextItem, now_ms: u64, focus: &AttentionFocus) -> u64 {
        let base = u64::from(item.weight);
        let decayed =
            if focus.half_life_ms == 0 || item.touched_ms == 0 || now_ms <= item.touched_ms {
                base
            } else {
                let age = now_ms - item.touched_ms;
                let halves = (age / focus.half_life_ms).min(16) as u32;
                base >> halves
            };
        let affinity = match &focus.primary {
            Some(primary) if &item.entity == primary => 400,
            Some(primary) => {
                let mut best = 0u64;
                for link in &self.links {
                    let adjacent = (&link.from == primary && link.to == item.entity)
                        || (&link.to == primary && link.from == item.entity);
                    if adjacent {
                        let bonus = match link.provenance {
                            Provenance::Explicit => 200,
                            Provenance::Inferred => 80,
                        };
                        best = best.max(bonus);
                    }
                }
                best
            }
            None => 0,
        };
        decayed.saturating_add(affinity)
    }

    /// Return all causal or inferred links originating at `entity`.
    pub fn links_from(&self, entity: &EntityRef) -> Vec<&CausalLink> {
        self.links
            .iter()
            .filter(|link| &link.from == entity)
            .collect()
    }

    /// Return all causal or inferred links pointing to `entity`.
    pub fn links_to(&self, entity: &EntityRef) -> Vec<&CausalLink> {
        self.links
            .iter()
            .filter(|link| &link.to == entity)
            .collect()
    }

    /// Traverse outgoing [`Provenance::Explicit`] causal links from `start` up to
    /// `max_depth` hops, safely handling cycles.
    pub fn causal_chain(&self, start: &EntityRef, max_depth: usize) -> Vec<&CausalLink> {
        let mut visited: BTreeSet<&EntityRef> = BTreeSet::new();
        let mut frontier: Vec<(&EntityRef, usize)> = vec![(start, 0)];
        let mut chain = Vec::new();
        visited.insert(start);

        let mut head = 0;
        while head < frontier.len() {
            let (node, depth) = frontier[head];
            head += 1;
            if depth >= max_depth {
                continue;
            }
            for link in &self.links {
                if link.provenance == Provenance::Explicit && &link.from == node {
                    chain.push(link);
                    if visited.insert(&link.to) {
                        frontier.push((&link.to, depth + 1));
                    }
                }
            }
        }
        chain
    }

    /// All live items currently retained in the CRDT before capacity projection.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the window has no live items.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterate over all recorded causal and inferred links in dot order.
    pub fn links(&self) -> impl Iterator<Item = &CausalLink> {
        self.links.iter()
    }

    /// Iterate only over explicitly attested causal links.
    pub fn explicit_links(&self) -> impl Iterator<Item = &CausalLink> {
        self.links
            .iter()
            .filter(|link| link.provenance == Provenance::Explicit)
    }

    /// Merge another replica of the **same** activity's context window.
    /// Rejects foreign activities with [`Error::Scope`].
    pub fn merge(&mut self, other: &Self) -> Result<(), Error> {
        if other.activity != self.activity {
            return Err(Error::Scope);
        }
        self.merge_unchecked(other);
        Ok(())
    }

    /// Explicitly merge another activity's context window into this one
    /// (for example when combining two revolving contexts).
    pub fn merge_cross_activity(&mut self, other: &Self) {
        self.merge_unchecked(other);
    }

    fn merge_unchecked(&mut self, other: &Self) {
        self.clock = self.clock.max(other.clock);
        if (other.title_dot.sequence, other.title_dot.replica)
            > (self.title_dot.sequence, self.title_dot.replica)
        {
            self.title = other.title.clone();
            self.title_dot = other.title_dot;
        }
        self.tombstones.extend(other.tombstones.iter().copied());

        // Prune local entries whose dots were tombstoned by `other`.
        self.entries.retain(|_, (_, dots)| {
            dots.retain(|d| !self.tombstones.contains(d));
            !dots.is_empty()
        });

        // Merge incoming entries, keeping any dots not in the combined tombstones.
        for (key, (other_item, other_dots)) in &other.entries {
            let live_other: BTreeSet<Dot> = other_dots
                .iter()
                .copied()
                .filter(|d| !self.tombstones.contains(d))
                .collect();
            if live_other.is_empty() {
                continue;
            }
            match self.entries.get_mut(key) {
                Some((local_item, local_dots)) => {
                    local_dots.extend(live_other);
                    if (other_item.updated.sequence, other_item.updated.replica)
                        > (local_item.updated.sequence, local_item.updated.replica)
                    {
                        *local_item = other_item.clone();
                    }
                }
                None => {
                    self.entries
                        .insert(key.clone(), (other_item.clone(), live_other));
                }
            }
        }

        // Grow-only union of causal links.
        for link in &other.links {
            if let Err(pos) = self.links.binary_search_by_key(&link.id, |l| l.id) {
                self.links.insert(pos, link.clone());
            }
        }
    }
}
