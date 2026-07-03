//! Desktop tabs — a 1:1 port of `src/lib/tabsStore.svelte.ts`.
//!
//! [`TabsState`] is a **pure** struct (no gpui): the active tab's `note_id`
//! is the source of truth for what the shell renders. It boots with a single
//! Home tab and stays pristine until the user navigates or [`TabsState::hydrate`]
//! restores a persisted snapshot.
//!
//! `note_id` mirrors the TS `noteId: string | null`:
//!   - `None`             → a **Home** tab (renders the For-You feed),
//!   - `Some("new")`      → a **new-note** tab (unsaved; one at a time),
//!   - `Some(real id)`    → an open note.
//!
//! The [`Tabs`] gpui entity at the bottom is a thin state holder; the
//! [`Workspace`](crate::ui::workspace) orchestrates per-tab view-state
//! snapshot/restore and debounced session persistence around it.

use serde::{Deserialize, Serialize};

/// The sentinel note id for an unsaved new-note tab (TS `'new'`).
pub const NEW: &str = "new";

const MAX_RECENTLY_CLOSED: usize = 10;

/// How a note-open request should place/activate its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// Replace the active tab's note in place.
    Current,
    /// Append a tab after the active one but leave focus where it is.
    Background,
    /// Append a tab after the active one and focus it.
    Foreground,
}

/// Per-tab editor view state, persisted so it survives a restart (tabs.md).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabViewState {
    pub scroll: f32,
    pub sel_from: usize,
    pub sel_to: usize,
}

/// A live tab.
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub id: String,
    /// `None` = Home, `Some("new")` = new-note, `Some(id)` = an open note.
    pub note_id: Option<String>,
    pub pending_folder: Option<String>,
    pub state: Option<TabViewState>,
}

impl Tab {
    fn is_new(&self) -> bool {
        self.note_id.as_deref() == Some(NEW)
    }
}

/// On-disk shape of one tab (matches the TS `PersistedTab`, camelCase).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedTab {
    pub id: String,
    /// Always present; `null` for a Home tab.
    pub note_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_folder: Option<String>,
    /// Malformed state is tolerated (dropped to `None`) on load, mirroring the
    /// TS `isValidTabState` guard.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_lenient_state"
    )]
    pub state: Option<TabViewState>,
}

/// On-disk snapshot of the strip (TS `PersistedTabs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedTabs {
    pub tabs: Vec<PersistedTab>,
    pub active_tab_id: Option<String>,
}

fn de_lenient_state<'de, D>(d: D) -> Result<Option<TabViewState>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value.and_then(|v| serde_json::from_value::<TabViewState>(v).ok()))
}

type Persister = Box<dyn FnMut(PersistedTabs)>;

pub struct TabsState {
    tabs: Vec<Tab>,
    active_tab_id: String,
    /// Note ids of recently-closed tabs (most-recent first, capped at 10).
    /// Only ever holds real note ids — Home/`new` tabs are not queued.
    recently_closed: Vec<String>,
    hydrated: bool,
    next_id: u64,
    persister: Option<Persister>,
}

impl Default for TabsState {
    fn default() -> Self {
        Self::new()
    }
}

impl TabsState {
    pub fn new() -> Self {
        let mut this = TabsState {
            tabs: Vec::new(),
            active_tab_id: String::new(),
            recently_closed: Vec::new(),
            hydrated: false,
            next_id: 0,
            persister: None,
        };
        let home = this.make_home_tab();
        this.active_tab_id = home.id.clone();
        this.tabs.push(home);
        this
    }

    fn new_id(&mut self) -> String {
        let n = self.next_id;
        self.next_id += 1;
        format!("tab-{n}")
    }

    fn make_home_tab(&mut self) -> Tab {
        Tab {
            id: self.new_id(),
            note_id: None,
            pending_folder: None,
            state: None,
        }
    }

    // ── Getters ──

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_tab_id(&self) -> &str {
        &self.active_tab_id
    }

    pub fn active_tab(&self) -> &Tab {
        self.find_tab(&self.active_tab_id)
            .unwrap_or_else(|| &self.tabs[0])
    }

    pub fn active_note_id(&self) -> Option<&str> {
        self.active_tab().note_id.as_deref()
    }

    pub fn recently_closed(&self) -> &[String] {
        &self.recently_closed
    }

    pub fn hydrated(&self) -> bool {
        self.hydrated
    }

    pub fn is_pristine_single_home(&self) -> bool {
        self.tabs.len() == 1 && self.tabs[0].note_id.is_none() && self.recently_closed.is_empty()
    }

    fn find_tab(&self, id: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn find_tab_mut(&mut self, id: &str) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn find_index(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn find_tab_by_note_id(&self, note_id: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.note_id.as_deref() == Some(note_id))
    }

    // ── Persistence ──

    pub fn set_persister(&mut self, p: impl FnMut(PersistedTabs) + 'static) {
        self.persister = Some(Box::new(p));
    }

    /// The persistable snapshot: `new` tabs are excluded (their body lives only
    /// in the editor). Returns `None` when nothing is persistable (mirrors the
    /// TS early return that skips the persister call).
    pub fn snapshot(&self) -> Option<PersistedTabs> {
        let persistable: Vec<&Tab> = self.tabs.iter().filter(|t| !t.is_new()).collect();
        if persistable.is_empty() {
            return None;
        }
        let active_tab_id = if persistable.iter().any(|t| t.id == self.active_tab_id) {
            Some(self.active_tab_id.clone())
        } else {
            persistable.first().map(|t| t.id.clone())
        };
        Some(PersistedTabs {
            tabs: persistable
                .iter()
                .map(|t| PersistedTab {
                    id: t.id.clone(),
                    note_id: t.note_id.clone(),
                    pending_folder: t.pending_folder.clone(),
                    state: t.state.clone(),
                })
                .collect(),
            active_tab_id,
        })
    }

    fn persist(&mut self) {
        let snap = self.snapshot();
        if let (Some(p), Some(s)) = (self.persister.as_mut(), snap) {
            p(s);
        }
    }

    fn insert_after_active(&mut self, tab: Tab) {
        let insert_at = self
            .find_index(&self.active_tab_id)
            .map(|i| i + 1)
            .unwrap_or(self.tabs.len());
        self.tabs.insert(insert_at, tab);
    }

    // ── Navigation / mutation (ports of the TS methods) ──

    /// Open a note. Returns the id of the affected tab.
    pub fn open_note(&mut self, note_id: Option<String>, mode: OpenMode) -> String {
        // One `new` tab at a time — avoids "Untitled" duplicate-title collisions.
        if note_id.as_deref() == Some(NEW) {
            if let Some(existing_id) = self.tabs.iter().find(|t| t.is_new()).map(|t| t.id.clone()) {
                // foreground/current focus the existing `new` tab; background
                // must not steal focus from the caller's active tab.
                if mode != OpenMode::Background {
                    self.active_tab_id = existing_id.clone();
                }
                self.persist();
                return existing_id;
            }
        }

        if mode == OpenMode::Current {
            // The active tab, or the first tab as a fallback if the active id
            // is somehow stale (mirrors the TS `?? _tabs[0]`).
            let active_id = self.active_tab_id.clone();
            let target = if self.find_index(&active_id).is_some() {
                active_id
            } else {
                self.tabs[0].id.clone()
            };
            if let Some(tab) = self.find_tab_mut(&target) {
                tab.note_id = note_id;
                tab.state = None;
                tab.pending_folder = None;
            }
            self.active_tab_id = target.clone();
            self.persist();
            return target;
        }

        let tab = Tab {
            id: self.new_id(),
            note_id,
            pending_folder: None,
            state: None,
        };
        let id = tab.id.clone();
        self.insert_after_active(tab);
        if mode == OpenMode::Foreground {
            self.active_tab_id = id.clone();
        }
        self.persist();
        id
    }

    /// Open a fresh Home tab (the `+` button / Ctrl+T), activated.
    pub fn new_tab(&mut self) -> String {
        let tab = Tab {
            id: self.new_id(),
            note_id: None,
            pending_folder: None,
            state: None,
        };
        let id = tab.id.clone();
        self.insert_after_active(tab);
        self.active_tab_id = id.clone();
        self.persist();
        id
    }

    pub fn close(&mut self, id: &str) {
        let Some(idx) = self.find_index(id) else {
            return;
        };
        let closed = self.tabs.remove(idx);
        // Home (null) and `new` tabs are not queued: reopening a `new` would
        // mint a duplicate and break the one-`new`-at-a-time invariant.
        if let Some(note_id) = &closed.note_id {
            if note_id != NEW {
                self.recently_closed.insert(0, note_id.clone());
                self.recently_closed.truncate(MAX_RECENTLY_CLOSED);
            }
        }
        if self.tabs.is_empty() {
            let home = self.make_home_tab();
            self.active_tab_id = home.id.clone();
            self.tabs.push(home);
        } else if self.active_tab_id == id {
            let next = self.tabs[idx.min(self.tabs.len() - 1)].id.clone();
            self.active_tab_id = next;
        }
        self.persist();
    }

    pub fn close_active(&mut self) {
        let id = self.active_tab_id.clone();
        self.close(&id);
    }

    pub fn activate(&mut self, id: &str) {
        if self.find_tab(id).is_none() || id == self.active_tab_id {
            return;
        }
        self.active_tab_id = id.to_string();
        self.persist();
    }

    pub fn activate_index(&mut self, i: isize) {
        if self.tabs.is_empty() {
            return;
        }
        let clamped = i.clamp(0, self.tabs.len() as isize - 1) as usize;
        let next = self.tabs[clamped].id.clone();
        if next == self.active_tab_id {
            return;
        }
        self.active_tab_id = next;
        self.persist();
    }

    pub fn activate_last(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let next = self.tabs[self.tabs.len() - 1].id.clone();
        if next == self.active_tab_id {
            return;
        }
        self.active_tab_id = next;
        self.persist();
    }

    pub fn next_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let idx = self.find_index(&self.active_tab_id).unwrap_or(0);
        let len = self.tabs.len();
        self.active_tab_id = self.tabs[(idx + 1) % len].id.clone();
        self.persist();
    }

    pub fn prev_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let idx = self.find_index(&self.active_tab_id).unwrap_or(0);
        let len = self.tabs.len();
        self.active_tab_id = self.tabs[(idx + len - 1) % len].id.clone();
        self.persist();
    }

    /// Restore the last closed tab (returns the new tab's id, or `None`).
    pub fn reopen_last_closed(&mut self) -> Option<String> {
        if self.recently_closed.is_empty() {
            return None;
        }
        let note_id = self.recently_closed.remove(0);
        let tab = Tab {
            id: self.new_id(),
            note_id: Some(note_id),
            pending_folder: None,
            state: None,
        };
        let id = tab.id.clone();
        self.insert_after_active(tab);
        self.active_tab_id = id.clone();
        self.persist();
        Some(id)
    }

    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() {
            return;
        }
        let to = to.min(self.tabs.len() - 1);
        if to == from {
            return;
        }
        let moved = self.tabs.remove(from);
        self.tabs.insert(to, moved);
        self.persist();
    }

    pub fn replace_tab_note_id(&mut self, tab_id: &str, new_note_id: String) {
        if let Some(tab) = self.find_tab_mut(tab_id) {
            tab.note_id = Some(new_note_id);
            tab.pending_folder = None;
            self.persist();
        }
    }

    pub fn set_tab_state(&mut self, tab_id: &str, state: Option<TabViewState>) {
        if let Some(tab) = self.find_tab_mut(tab_id) {
            tab.state = state;
            self.persist();
        }
    }

    pub fn set_pending_folder(&mut self, tab_id: &str, folder: Option<String>) {
        if let Some(tab) = self.find_tab_mut(tab_id) {
            tab.pending_folder = folder;
            self.persist();
        }
    }

    /// Null out tabs whose note no longer exists, and drop dead reopen entries.
    pub fn prune_missing(&mut self, is_valid: impl Fn(&str) -> bool) {
        let mut changed = false;
        for tab in &mut self.tabs {
            if let Some(id) = &tab.note_id {
                if id != NEW && !is_valid(id) {
                    tab.note_id = None;
                    changed = true;
                }
            }
        }
        let before = self.recently_closed.len();
        self.recently_closed.retain(|id| is_valid(id));
        if self.recently_closed.len() != before {
            changed = true;
        }
        if changed {
            self.persist();
        }
    }

    /// Rewrite every reference to `from` (open tabs + reopen queue) → `to`.
    pub fn apply_rename(&mut self, from: &str, to: &str) {
        let mut changed = false;
        for tab in &mut self.tabs {
            if tab.note_id.as_deref() == Some(from) {
                tab.note_id = Some(to.to_string());
                changed = true;
            }
        }
        for id in &mut self.recently_closed {
            if id == from {
                *id = to.to_string();
                changed = true;
            }
        }
        if changed {
            self.persist();
        }
    }

    pub fn mark_hydrated(&mut self) {
        self.hydrated = true;
    }

    /// Boot: optionally restore a persisted snapshot (only when still pristine
    /// single-Home), then apply an initial deep-link target. Returns `true`
    /// iff the snapshot was restored. Marks the store hydrated either way.
    pub fn hydrate(
        &mut self,
        snap: Option<PersistedTabs>,
        is_valid: impl Fn(&str) -> bool,
        initial_hash_note_id: Option<String>,
    ) -> bool {
        if self.hydrated {
            return false;
        }
        self.hydrated = true;

        let mut replaced = false;
        if let Some(snap) = snap {
            if !snap.tabs.is_empty() && self.is_pristine_single_home() {
                let mut cleaned: Vec<Tab> = Vec::new();
                for t in &snap.tabs {
                    let keep = match &t.note_id {
                        None => true,
                        Some(id) => id != NEW && is_valid(id),
                    };
                    if !keep {
                        continue;
                    }
                    let id = if t.id.is_empty() {
                        self.new_id()
                    } else {
                        t.id.clone()
                    };
                    cleaned.push(Tab {
                        id,
                        note_id: t.note_id.clone(),
                        pending_folder: t.pending_folder.clone(),
                        state: t.state.clone(),
                    });
                }
                if !cleaned.is_empty() {
                    let active = snap
                        .active_tab_id
                        .filter(|a| cleaned.iter().any(|t| &t.id == a))
                        .unwrap_or_else(|| cleaned[0].id.clone());
                    self.tabs = cleaned;
                    self.active_tab_id = active;
                    replaced = true;
                }
            }
        }

        if let Some(hash) = initial_hash_note_id {
            if let Some(existing) = self
                .tabs
                .iter()
                .find(|t| t.note_id.as_deref() == Some(hash.as_str()))
                .map(|t| t.id.clone())
            {
                self.active_tab_id = existing;
            } else if replaced {
                self.open_note(Some(hash), OpenMode::Foreground);
            } else {
                self.open_note(Some(hash), OpenMode::Current);
            }
        }

        replaced
    }

    /// Chrome-style mode resolver. `is_mac` selects which key is the primary
    /// modifier (cmd vs ctrl); `middle` is a middle mouse button.
    pub fn resolve_mode(is_mac: bool, meta: bool, ctrl: bool, shift: bool, middle: bool) -> OpenMode {
        let modk = if is_mac { meta } else { ctrl };
        if modk && shift {
            OpenMode::Foreground
        } else if modk || middle || shift {
            OpenMode::Background
        } else {
            OpenMode::Current
        }
    }
}

// ── gpui entity wrapper ──

/// Thin gpui entity holding the pure [`TabsState`]. Mutations go through
/// [`gpui::Entity::update`]; the [`Workspace`](crate::ui::workspace) drives
/// per-tab view-state snapshot/restore and debounced session persistence.
pub struct Tabs {
    pub state: TabsState,
}

impl Tabs {
    pub fn new() -> Self {
        Tabs {
            state: TabsState::new(),
        }
    }
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note_ids(s: &TabsState) -> Vec<Option<String>> {
        s.tabs().iter().map(|t| t.note_id.clone()).collect()
    }

    fn some(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    fn open(s: &mut TabsState, id: &str, mode: OpenMode) -> String {
        s.open_note(some(id), mode)
    }

    // ── initial state ──

    #[test]
    fn starts_with_one_home_tab_active() {
        let s = TabsState::new();
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.tabs()[0].note_id, None);
        assert_eq!(s.active_tab_id(), s.tabs()[0].id);
        assert_eq!(s.active_note_id(), None);
        assert!(s.is_pristine_single_home());
    }

    // ── modeFromEvent / resolve_mode ──

    #[test]
    fn resolve_mode_matrix() {
        use OpenMode::*;
        // plain click → current
        assert_eq!(TabsState::resolve_mode(false, false, false, false, false), Current);
        // shift only → background
        assert_eq!(TabsState::resolve_mode(false, false, false, true, false), Background);
        // middle click → background
        assert_eq!(TabsState::resolve_mode(false, false, false, false, true), Background);
        // mod (mac cmd) → background
        assert_eq!(TabsState::resolve_mode(true, true, false, false, false), Background);
        // mod + shift → foreground
        assert_eq!(TabsState::resolve_mode(true, true, false, true, false), Foreground);
        // non-mac: ctrl+click → background, ctrl+shift → foreground
        assert_eq!(TabsState::resolve_mode(false, false, true, false, false), Background);
        assert_eq!(TabsState::resolve_mode(false, false, true, true, false), Foreground);
        // mac ignores ctrl for the mod role
        assert_eq!(TabsState::resolve_mode(true, false, true, false, false), Current);
    }

    // ── per-tab state persistence ──

    #[test]
    fn persists_tab_view_state_in_snapshot() {
        let mut s = TabsState::new();
        let id = open(&mut s, "a", OpenMode::Foreground);
        s.set_tab_state(&id, Some(TabViewState { scroll: 120., sel_from: 3, sel_to: 7 }));
        let snap = s.snapshot().unwrap();
        let persisted = snap.tabs.iter().find(|t| t.id == id).unwrap();
        assert_eq!(persisted.state, Some(TabViewState { scroll: 120., sel_from: 3, sel_to: 7 }));
    }

    #[test]
    fn restores_tab_state_on_hydrate() {
        let mut s = TabsState::new();
        let snap = PersistedTabs {
            tabs: vec![PersistedTab {
                id: "t1".into(),
                note_id: some("a"),
                pending_folder: None,
                state: Some(TabViewState { scroll: 55., sel_from: 1, sel_to: 2 }),
            }],
            active_tab_id: some("t1"),
        };
        s.hydrate(Some(snap), |_| true, None);
        let tab = s.find_tab("t1").unwrap();
        assert_eq!(tab.state, Some(TabViewState { scroll: 55., sel_from: 1, sel_to: 2 }));
    }

    #[test]
    fn ignores_malformed_persisted_state_on_hydrate() {
        // Malformed `state` (scroll is a string) → deserializes to None.
        let json = r#"{"tabs":[{"id":"t1","noteId":"a","state":{"scroll":"nope"}}],"activeTabId":"t1"}"#;
        let snap: PersistedTabs = serde_json::from_str(json).unwrap();
        let mut s = TabsState::new();
        s.hydrate(Some(snap), |_| true, None);
        assert_eq!(s.find_tab("t1").unwrap().state, None);
    }

    // ── openNote ──

    #[test]
    fn open_current_replaces_active_tabs_note() {
        let mut s = TabsState::new();
        let before = s.active_tab_id().to_string();
        open(&mut s, "note-a", OpenMode::Current);
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.active_tab_id(), before);
        assert_eq!(s.active_note_id(), Some("note-a"));
    }

    #[test]
    fn open_background_appends_after_active_keeps_focus() {
        let mut s = TabsState::new();
        open(&mut s, "first", OpenMode::Current);
        let active_before = s.active_tab_id().to_string();
        let added = open(&mut s, "second", OpenMode::Background);
        assert_eq!(s.tabs().len(), 2);
        assert_eq!(s.tabs()[1].id, added);
        assert_eq!(s.active_tab_id(), active_before);
        assert_eq!(s.active_note_id(), Some("first"));
    }

    #[test]
    fn open_foreground_appends_and_activates() {
        let mut s = TabsState::new();
        open(&mut s, "first", OpenMode::Current);
        let added = open(&mut s, "second", OpenMode::Foreground);
        assert_eq!(s.tabs().len(), 2);
        assert_eq!(s.active_tab_id(), added);
        assert_eq!(s.active_note_id(), Some("second"));
    }

    #[test]
    fn background_inserts_immediately_after_active() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "b", OpenMode::Foreground);
        open(&mut s, "c", OpenMode::Foreground);
        s.activate_index(1); // activate b
        open(&mut s, "d", OpenMode::Background);
        assert_eq!(
            note_ids(&s),
            vec![some("a"), some("b"), some("d"), some("c")]
        );
    }

    #[test]
    fn dedupes_new_tab() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        let first = open(&mut s, NEW, OpenMode::Foreground);
        let second = open(&mut s, NEW, OpenMode::Foreground);
        assert_eq!(first, second);
        assert_eq!(s.tabs().iter().filter(|t| t.is_new()).count(), 1);
        assert_eq!(s.active_tab_id(), first);
    }

    #[test]
    fn background_open_of_new_when_one_exists_leaves_active_alone() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        let new_tab = open(&mut s, NEW, OpenMode::Background);
        assert_eq!(s.active_note_id(), Some("a"));
        let second = open(&mut s, NEW, OpenMode::Background);
        assert_eq!(second, new_tab);
        assert_eq!(s.active_note_id(), Some("a"));
    }

    #[test]
    fn current_replace_clears_stale_pending_folder() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        let active = s.active_tab_id().to_string();
        s.set_pending_folder(&active, Some("Projects/2026".into()));
        assert_eq!(s.active_tab().pending_folder.as_deref(), Some("Projects/2026"));
        open(&mut s, "b", OpenMode::Current);
        assert_eq!(s.active_tab().pending_folder, None);
    }

    // ── closeTab ──

    #[test]
    fn close_pushes_onto_recently_closed_when_it_had_a_note() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        let t = open(&mut s, "b", OpenMode::Foreground);
        s.close(&t);
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.tabs()[0].note_id, some("a"));
        assert_eq!(s.recently_closed().first().map(String::as_str), Some("b"));
    }

    #[test]
    fn close_does_not_push_home() {
        let mut s = TabsState::new();
        let home = s.active_tab_id().to_string();
        open(&mut s, "a", OpenMode::Foreground);
        s.close(&home);
        assert!(s.recently_closed().is_empty());
    }

    #[test]
    fn close_does_not_push_new_tab() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        let new_tab = open(&mut s, NEW, OpenMode::Foreground);
        s.close(&new_tab);
        assert!(s.recently_closed().is_empty());
        assert_eq!(s.reopen_last_closed(), None);
    }

    #[test]
    fn close_last_tab_collapses_to_fresh_home() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        s.close_active();
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.tabs()[0].note_id, None);
    }

    #[test]
    fn close_active_picks_same_index() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "b", OpenMode::Foreground);
        let c = open(&mut s, "c", OpenMode::Foreground);
        s.close(&c);
        assert_eq!(s.active_note_id(), Some("b"));
        s.close_active();
        assert_eq!(s.active_note_id(), Some("a"));
    }

    #[test]
    fn recently_closed_caps_at_10() {
        let mut s = TabsState::new();
        for i in 0..15 {
            let t = open(&mut s, &format!("n{i}"), OpenMode::Foreground);
            s.close(&t);
        }
        assert_eq!(s.recently_closed().len(), 10);
        assert_eq!(s.recently_closed()[0], "n14");
    }

    // ── reopenLastClosed ──

    #[test]
    fn reopen_restores_and_activates() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        let b = open(&mut s, "b", OpenMode::Foreground);
        s.close(&b);
        let restored = s.reopen_last_closed().unwrap();
        assert_eq!(s.find_tab(&restored).unwrap().note_id, some("b"));
        assert_eq!(s.active_tab_id(), restored);
        assert!(s.recently_closed().is_empty());
    }

    #[test]
    fn reopen_returns_none_when_empty() {
        let mut s = TabsState::new();
        assert_eq!(s.reopen_last_closed(), None);
    }

    // ── next / prev / activate ──

    fn open_abc_activate_first(s: &mut TabsState) {
        open(s, "a", OpenMode::Current);
        open(s, "b", OpenMode::Foreground);
        open(s, "c", OpenMode::Foreground);
        s.activate_index(0);
    }

    #[test]
    fn next_tab_wraps() {
        let mut s = TabsState::new();
        open_abc_activate_first(&mut s);
        s.next_tab();
        assert_eq!(s.active_note_id(), Some("b"));
        s.next_tab();
        assert_eq!(s.active_note_id(), Some("c"));
        s.next_tab();
        assert_eq!(s.active_note_id(), Some("a"));
    }

    #[test]
    fn prev_tab_wraps_reverse() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "b", OpenMode::Foreground);
        s.activate_index(0);
        s.prev_tab();
        assert_eq!(s.active_note_id(), Some("b"));
    }

    #[test]
    fn activate_index_clamps() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "b", OpenMode::Foreground);
        s.activate_index(99);
        assert_eq!(s.active_note_id(), Some("b"));
        s.activate_index(-5);
        assert_eq!(s.active_note_id(), Some("a"));
    }

    #[test]
    fn activate_last_picks_rightmost() {
        let mut s = TabsState::new();
        open_abc_activate_first(&mut s);
        s.activate_last();
        assert_eq!(s.active_note_id(), Some("c"));
    }

    // ── moveTab ──

    #[test]
    fn move_reorders_within_bounds() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "b", OpenMode::Foreground);
        open(&mut s, "c", OpenMode::Foreground);
        s.move_tab(0, 2);
        assert_eq!(note_ids(&s), vec![some("b"), some("c"), some("a")]);
    }

    #[test]
    fn move_clamps_destination() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "b", OpenMode::Foreground);
        s.move_tab(0, 99);
        assert_eq!(note_ids(&s), vec![some("b"), some("a")]);
    }

    #[test]
    fn move_ignores_from_out_of_range() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "b", OpenMode::Foreground);
        s.move_tab(99, 0);
        assert_eq!(note_ids(&s), vec![some("a"), some("b")]);
    }

    // ── hydrate ──

    fn valid_abc(id: &str) -> bool {
        matches!(id, "a" | "b" | "c")
    }

    #[test]
    fn hydrate_replaces_pristine_with_snapshot() {
        let mut s = TabsState::new();
        let snap = PersistedTabs {
            tabs: vec![
                PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: None, state: None },
                PersistedTab { id: "t2".into(), note_id: some("b"), pending_folder: None, state: None },
            ],
            active_tab_id: some("t2"),
        };
        assert!(s.hydrate(Some(snap), valid_abc, None));
        assert_eq!(note_ids(&s), vec![some("a"), some("b")]);
        assert_eq!(s.active_tab_id(), "t2");
        assert!(s.hydrated());
    }

    #[test]
    fn hydrate_drops_unknown_note_ids() {
        let mut s = TabsState::new();
        let snap = PersistedTabs {
            tabs: vec![
                PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: None, state: None },
                PersistedTab { id: "t2".into(), note_id: some("gone"), pending_folder: None, state: None },
            ],
            active_tab_id: some("t1"),
        };
        assert!(s.hydrate(Some(snap), valid_abc, None));
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.tabs()[0].note_id, some("a"));
    }

    #[test]
    fn hydrate_refuses_after_user_navigated() {
        let mut s = TabsState::new();
        open(&mut s, "user-action", OpenMode::Current);
        let snap = PersistedTabs {
            tabs: vec![PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: None, state: None }],
            active_tab_id: some("t1"),
        };
        assert!(!s.hydrate(Some(snap), valid_abc, None));
        assert_eq!(s.active_note_id(), Some("user-action"));
    }

    #[test]
    fn hydrate_falls_back_to_first_when_active_missing() {
        let mut s = TabsState::new();
        let snap = PersistedTabs {
            tabs: vec![
                PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: None, state: None },
                PersistedTab { id: "gone".into(), note_id: some("gone"), pending_folder: None, state: None },
            ],
            active_tab_id: some("gone"),
        };
        assert!(s.hydrate(Some(snap), valid_abc, None));
        assert_eq!(s.active_tab_id(), "t1");
    }

    #[test]
    fn hydrate_refuses_empty_cleaned_list() {
        let mut s = TabsState::new();
        let snap = PersistedTabs {
            tabs: vec![PersistedTab { id: "t1".into(), note_id: some("gone"), pending_folder: None, state: None }],
            active_tab_id: some("t1"),
        };
        assert!(!s.hydrate(Some(snap), valid_abc, None));
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.tabs()[0].note_id, None);
    }

    #[test]
    fn hydrate_only_once() {
        let mut s = TabsState::new();
        s.mark_hydrated();
        let snap = PersistedTabs {
            tabs: vec![PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: None, state: None }],
            active_tab_id: some("t1"),
        };
        assert!(!s.hydrate(Some(snap), valid_abc, None));
    }

    #[test]
    fn hydrate_hash_matches_restored_tab() {
        let mut s = TabsState::new();
        let snap = PersistedTabs {
            tabs: vec![
                PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: None, state: None },
                PersistedTab { id: "t2".into(), note_id: some("b"), pending_folder: None, state: None },
                PersistedTab { id: "t3".into(), note_id: some("c"), pending_folder: None, state: None },
            ],
            active_tab_id: some("t1"),
        };
        assert!(s.hydrate(Some(snap), valid_abc, some("b")));
        assert_eq!(note_ids(&s), vec![some("a"), some("b"), some("c")]);
        assert_eq!(s.active_note_id(), Some("b"));
    }

    #[test]
    fn hydrate_hash_not_in_snapshot_opens_foreground() {
        let mut s = TabsState::new();
        let is_valid = |id: &str| matches!(id, "a" | "b" | "c" | "fresh");
        let snap = PersistedTabs {
            tabs: vec![
                PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: None, state: None },
                PersistedTab { id: "t2".into(), note_id: some("b"), pending_folder: None, state: None },
            ],
            active_tab_id: some("t1"),
        };
        assert!(s.hydrate(Some(snap), is_valid, some("fresh")));
        assert_eq!(note_ids(&s), vec![some("a"), some("fresh"), some("b")]);
        assert_eq!(s.active_note_id(), Some("fresh"));
    }

    #[test]
    fn hydrate_no_snapshot_hash_reuses_home() {
        let mut s = TabsState::new();
        assert!(!s.hydrate(None, valid_abc, some("a")));
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.active_note_id(), Some("a"));
        assert!(s.hydrated());
    }

    #[test]
    fn hydrate_null_snap_null_hash_marks_hydrated() {
        let mut s = TabsState::new();
        assert!(!s.hydrate(None, valid_abc, None));
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.active_note_id(), None);
        assert!(s.hydrated());
    }

    // ── persister ──

    #[test]
    fn persister_fires_excluding_new_tabs() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let calls: Rc<RefCell<Vec<PersistedTabs>>> = Rc::new(RefCell::new(Vec::new()));
        let mut s = TabsState::new();
        {
            let calls = calls.clone();
            s.set_persister(move |snap| calls.borrow_mut().push(snap));
        }
        open(&mut s, "a", OpenMode::Foreground);
        open(&mut s, NEW, OpenMode::Foreground);
        open(&mut s, "b", OpenMode::Background);
        let calls = calls.borrow();
        assert!(!calls.is_empty());
        let last = calls.last().unwrap();
        assert!(last.tabs.iter().all(|t| t.note_id.as_deref() != Some(NEW)));
        let real: Vec<_> = last.tabs.iter().filter_map(|t| t.note_id.clone()).collect();
        assert!(real.contains(&"a".to_string()));
        assert!(real.contains(&"b".to_string()));
    }

    // ── replaceTabNoteId / applyRename / prune ──

    #[test]
    fn replace_tab_note_id_clears_pending_folder() {
        let mut s = TabsState::new();
        let t = open(&mut s, NEW, OpenMode::Foreground);
        s.set_pending_folder(&t, Some("Projects".into()));
        assert_eq!(s.find_tab(&t).unwrap().pending_folder.as_deref(), Some("Projects"));
        s.replace_tab_note_id(&t, "Projects/real".into());
        let tab = s.find_tab(&t).unwrap();
        assert_eq!(tab.note_id, some("Projects/real"));
        assert_eq!(tab.pending_folder, None);
    }

    #[test]
    fn apply_rename_rewrites_all_tabs() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "a", OpenMode::Background);
        open(&mut s, "b", OpenMode::Background);
        s.apply_rename("a", "a-renamed");
        let ids = note_ids(&s);
        assert_eq!(ids.iter().filter(|id| id.as_deref() == Some("a")).count(), 0);
        assert_eq!(ids.iter().filter(|id| id.as_deref() == Some("a-renamed")).count(), 2);
        assert!(ids.contains(&some("b")));
    }

    #[test]
    fn apply_rename_rewrites_recently_closed() {
        let mut s = TabsState::new();
        let t = open(&mut s, "a", OpenMode::Foreground);
        s.close(&t);
        assert_eq!(s.recently_closed()[0], "a");
        s.apply_rename("a", "a-renamed");
        assert_eq!(s.recently_closed()[0], "a-renamed");
    }

    #[test]
    fn prune_nulls_out_missing_notes() {
        let mut s = TabsState::new();
        open(&mut s, "a", OpenMode::Current);
        open(&mut s, "gone", OpenMode::Background);
        s.prune_missing(|id| id == "a");
        assert_eq!(note_ids(&s), vec![some("a"), None]);
    }

    #[test]
    fn prune_drops_dead_recently_closed() {
        let mut s = TabsState::new();
        let t = open(&mut s, "gone", OpenMode::Foreground);
        s.close(&t);
        assert_eq!(s.recently_closed()[0], "gone");
        s.prune_missing(|id| id != "gone");
        assert!(s.recently_closed().is_empty());
    }

    #[test]
    fn set_tab_state_persists() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let calls: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
        let mut s = TabsState::new();
        {
            let calls = calls.clone();
            s.set_persister(move |_| *calls.borrow_mut() += 1);
        }
        let t = open(&mut s, "a", OpenMode::Foreground);
        let before = *calls.borrow();
        s.set_tab_state(&t, Some(TabViewState { scroll: 120., sel_from: 5, sel_to: 5 }));
        assert_eq!(s.find_tab(&t).unwrap().state, Some(TabViewState { scroll: 120., sel_from: 5, sel_to: 5 }));
        assert_eq!(*calls.borrow(), before + 1);
    }

    // ── PersistedTabs serde round-trip / tolerance ──

    #[test]
    fn persisted_tabs_round_trip() {
        let snap = PersistedTabs {
            tabs: vec![
                PersistedTab { id: "t1".into(), note_id: some("a"), pending_folder: some("Work"), state: Some(TabViewState { scroll: 1., sel_from: 2, sel_to: 3 }) },
                PersistedTab { id: "t2".into(), note_id: None, pending_folder: None, state: None },
            ],
            active_tab_id: some("t1"),
        };
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("\"noteId\""));
        assert!(json.contains("\"activeTabId\""));
        assert!(json.contains("\"selFrom\""));
        let back: PersistedTabs = serde_json::from_str(&json).unwrap();
        assert_eq!(back, snap);
    }

    #[test]
    fn persisted_tabs_tolerates_unknown_fields() {
        let json = r#"{"tabs":[{"id":"t1","noteId":"a","extraTabField":42}],"activeTabId":"t1","futureField":true}"#;
        let snap: PersistedTabs = serde_json::from_str(json).unwrap();
        assert_eq!(snap.tabs.len(), 1);
        assert_eq!(snap.tabs[0].note_id, some("a"));
    }
}
