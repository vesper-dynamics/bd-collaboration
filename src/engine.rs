//! Multi-window attention-driven context manager backed by CRDT merging.
//!
//! [`ContextEngine`] holds multiple live [`ContextWindow`]s so a workspace can
//! switch focus without losing current banter, fork side-investigations, and
//! merge relevant or expected context seamlessly into the active window.
use crate::{Activity, AttentionFocus, ContextItem, ContextWindow, Error};
use std::collections::BTreeMap;

/// Manages multiple revolving CRDT [`ContextWindow`]s around one active focus.
#[derive(Debug, Clone)]
pub struct ContextEngine {
    windows: BTreeMap<Activity, ContextWindow>,
    active: Activity,
    focus: AttentionFocus,
}

impl ContextEngine {
    /// Start an engine with one initial active [`ContextWindow`].
    pub fn new(initial: ContextWindow) -> Self {
        let active = initial.activity();
        let mut windows = BTreeMap::new();
        windows.insert(active, initial);
        Self {
            windows,
            active,
            focus: AttentionFocus::default(),
        }
    }

    /// Activity ID of the currently active context window.
    pub fn active_activity(&self) -> Activity {
        self.active
    }

    /// Current attention focus used for temporal + affinity projection.
    pub fn focus(&self) -> &AttentionFocus {
        &self.focus
    }

    /// Update the live attention focus without discarding any window state.
    pub fn set_focus(&mut self, focus: AttentionFocus) {
        self.focus = focus;
    }

    /// Borrow the currently active context window.
    pub fn current(&self) -> &ContextWindow {
        self.windows
            .get(&self.active)
            .expect("active window always registered")
    }

    /// Mutably borrow the currently active context window.
    pub fn current_mut(&mut self) -> &mut ContextWindow {
        self.windows
            .get_mut(&self.active)
            .expect("active window always registered")
    }

    /// Borrow any registered window by activity ID.
    pub fn window(&self, activity: Activity) -> Option<&ContextWindow> {
        self.windows.get(&activity)
    }

    /// Mutably borrow any registered window by activity ID.
    pub fn window_mut(&mut self, activity: Activity) -> Option<&mut ContextWindow> {
        self.windows.get_mut(&activity)
    }

    /// Register an additional window without changing the active focus.
    pub fn register(&mut self, window: ContextWindow) {
        self.windows.insert(window.activity(), window);
    }

    /// Switch the active window instantaneously while keeping all previous
    /// windows intact in memory.
    pub fn switch(&mut self, activity: Activity) -> Result<&ContextWindow, Error> {
        if !self.windows.contains_key(&activity) {
            return Err(Error::Reference);
        }
        self.active = activity;
        Ok(self.current())
    }

    /// Fork a new side-investigation window with its own activity ID and
    /// replica ID, preserving the current window's capacity.
    pub fn fork(
        &mut self,
        new_activity: Activity,
        replica: u64,
        title: impl Into<String>,
    ) -> &mut ContextWindow {
        let capacity = self.current().capacity();
        let window = ContextWindow::new(new_activity, replica, title, capacity);
        self.windows.insert(new_activity, window);
        self.windows
            .get_mut(&new_activity)
            .expect("just inserted window")
    }

    /// Seamlessly CRDT-merge another window's items, pins, freshness timestamps,
    /// and causal links into the currently active window without losing current banter.
    pub fn merge_into_current(&mut self, source: Activity) -> Result<(), Error> {
        if source == self.active {
            return Ok(());
        }
        let other = self.windows.get(&source).ok_or(Error::Reference)?.clone();
        self.current_mut().merge_cross_activity(&other);
        Ok(())
    }

    /// Project the bounded, attention-ranked, temporally fresh working set for
    /// the currently active window at `now_ms`.
    pub fn project(&self, now_ms: u64) -> Vec<&ContextItem> {
        self.current().active_at(now_ms, &self.focus)
    }

    /// Number of live windows managed by this engine.
    pub fn len(&self) -> usize {
        self.windows.len()
    }

    /// Whether the engine has no windows (always `false` after construction).
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }
}
