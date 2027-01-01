//! The tab strip's model: which sessions are open, which is on screen,
//! and how a background tab gets a turn.

use std::path::Path;

use uuid::Uuid;

use crate::PrintCadApp;
use crate::app::gesture::GestureEnd;
use crate::app::session::{DocumentSession, TabSlot};
use crate::contract::{Screen, TabInfo};

/// Files and their recovery copies retain the same persistent body IDs.
/// Namespace kernel cache keys by tab. Applying this twice restores the ID.
pub(crate) fn worker_key(tab: Uuid, body: Uuid) -> Uuid {
    Uuid::from_u128(tab.as_u128() ^ body.as_u128())
}

#[cfg(test)]
#[test]
fn checkpoint_tabs_route_the_same_body_independently() {
    let original = Uuid::from_u128(71);
    let copy = Uuid::from_u128(23);
    let body = Uuid::from_u128(54);
    let reply = worker_key(copy, body);
    assert_ne!(worker_key(original, reply), body);
    assert_eq!(worker_key(copy, reply), body);
}

/// How many closed tabs Reopen closed tab remembers.
const CLOSED_KEPT: usize = 20;

impl PrintCadApp {
    /// A fresh Untitled session, as a new tab would start.
    pub(crate) fn new_session(&self, screen: Screen) -> DocumentSession {
        DocumentSession::untitled(&self.user_settings.camera, self.landing_workbench(), screen)
    }

    /// Every open tab's session in strip order, the one on screen among
    /// them.
    pub(crate) fn sessions(&self) -> impl Iterator<Item = &DocumentSession> {
        self.tabs
            .iter()
            .map(|slot| slot.parked.as_ref().unwrap_or(&self.session))
    }

    /// The session of the tab `tab`, on screen or parked.
    pub(crate) fn tab_session(&self, tab: Uuid) -> Option<&DocumentSession> {
        self.sessions().find(|s| s.tab == tab)
    }

    /// The session of the tab at `index` in the strip.
    pub(crate) fn session_at(&self, index: usize) -> Option<&DocumentSession> {
        let slot = self.tabs.get(index)?;
        Some(slot.parked.as_ref().unwrap_or(&self.session))
    }

    /// The file of every open tab that has one.
    pub(crate) fn open_files(&self) -> Vec<std::path::PathBuf> {
        self.sessions()
            .filter_map(|session| session.file.path.clone())
            .collect()
    }

    /// The strip, in order, as the UI draws it.
    pub(crate) fn tab_infos(&self) -> Vec<TabInfo> {
        self.sessions()
            .map(|session| TabInfo {
                tab: session.tab,
                name: session.document.name().to_string(),
                dirty: session.document.metadata().dirty(),
                active: session.tab == self.session.tab,
                blank: self.tab_is_blank(session),
                read_only: session.file.safety.read_only,
                has_file: session.file.path.is_some(),
            })
            .collect()
    }

    /// Nothing has happened in the tab, and nothing is on its way to it:
    /// a STEP import in flight is the kernel worker's to track, so the
    /// session alone cannot tell.
    fn tab_is_blank(&self, session: &DocumentSession) -> bool {
        session.is_blank() && !self.imports.owner.values().any(|tab| *tab == session.tab)
    }

    pub(crate) fn tab_index_of(&self, tab: Uuid) -> Option<usize> {
        self.tabs.iter().position(|slot| slot.tab == tab)
    }

    /// Route a reply and restore the document's own body ID before landing it.
    pub(crate) fn tab_index_of_body(&self, body: &mut Uuid) -> Option<usize> {
        self.sessions().position(|session| {
            let id = worker_key(session.tab, *body);
            if session.document.body(core_document::BodyId(id)).is_none() {
                return false;
            }
            *body = id;
            true
        })
    }

    /// The tab that has this file open.
    pub(crate) fn tab_index_of_file(&self, path: &Path) -> Option<usize> {
        self.sessions()
            .position(|session| session.file.path.as_deref() == Some(path))
    }

    /// Whether any tab has work on its way through a worker or the server.
    pub(crate) fn any_tab_busy(&self) -> bool {
        self.sessions().any(DocumentSession::busy)
    }

    /// Put `session` on screen as a new tab after the active one.
    pub(crate) fn open_tab(&mut self, session: DocumentSession) {
        self.end_peek(None);
        self.end_gestures(GestureEnd::Lost);
        self.session.bench_states = self.registry.suspend_sessions();
        let outgoing = std::mem::replace(&mut self.session, session);
        self.carry_viewport_from(&outgoing);
        let at = self.active_tab + 1;
        self.tabs[self.active_tab].parked = Some(outgoing);
        self.tabs.insert(
            at,
            TabSlot {
                tab: self.session.tab,
                parked: None,
            },
        );
        self.active_tab = at;
        self.registry
            .resume_sessions(std::mem::take(&mut self.session.bench_states));
        self.redraw_needed = true;
    }

    /// Bring tab `index` on screen.
    pub(crate) fn switch_tab(&mut self, index: usize) {
        if index == self.active_tab || index >= self.tabs.len() {
            return;
        }
        let Some(incoming) = self.tabs[index].parked.take() else {
            return;
        };
        self.end_peek(None);
        self.end_gestures(GestureEnd::Lost);
        self.session.bench_states = self.registry.suspend_sessions();
        let outgoing = std::mem::replace(&mut self.session, incoming);
        self.carry_viewport_from(&outgoing);
        self.tabs[self.active_tab].parked = Some(outgoing);
        self.active_tab = index;
        self.registry
            .resume_sessions(std::mem::take(&mut self.session.bench_states));
        self.redraw_needed = true;
    }

    /// Move a tab to index `to` of the strip; the one on screen stays so.
    pub(crate) fn move_tab(&mut self, tab: Uuid, to: usize) {
        let Some(from) = self.tab_index_of(tab) else {
            return;
        };
        let active = self.tabs[self.active_tab].tab;
        let slot = self.tabs.remove(from);
        self.tabs.insert(to.min(self.tabs.len()), slot);
        self.active_tab = self.tab_index_of(active).unwrap_or(0);
        self.redraw_needed = true;
    }

    /// Bring the tab after (or before) the active one on screen, wrapping.
    pub(crate) fn cycle_tab(&mut self, delta: i32) {
        self.switch_tab(cycled(self.active_tab, delta, self.tabs.len()));
    }

    /// The active tab or a blank one: New and Open reuse a tab nothing has
    /// happened in, and open another next to the active one otherwise.
    pub(crate) fn ensure_fresh_tab(&mut self) {
        if !self.tab_is_blank(&self.session) {
            let session = self.new_session(Screen::Workspace);
            self.open_tab(session);
        }
    }

    /// Open again the file of the last tab closed that is not open now and
    /// still there.
    pub(crate) fn reopen_closed_tab(&mut self) {
        while let Some(file) = self.files.closed_files.pop() {
            let open = self.sessions().any(|s| s.file.path.as_ref() == Some(&file));
            if !open && file.exists() {
                self.open_document_at(file);
                return;
            }
        }
        app_log::info("No closed tab to reopen");
    }

    /// Close tab `index` now, whatever edits it has: the user answered
    /// for them (`app/unsaved.rs`). The last tab closing leaves a blank one
    /// behind.
    pub(crate) fn close_tab_now(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let was_active = self.active_tab;
        self.switch_tab(index);
        self.close_active_tab();
        // Closing a background tab keeps the one that was on screen.
        if was_active != index {
            let back = if was_active > index {
                was_active - 1
            } else {
                was_active
            };
            self.switch_tab(back);
        }
    }

    /// Drop the tab on screen and bring a neighbour on, or a blank tab
    /// when it was the last.
    fn close_active_tab(&mut self) {
        self.end_peek(None);
        self.end_gestures(GestureEnd::Lost);
        self.settle_waiting_export("its tab closed");
        let index = self.active_tab;
        let replacement = neighbour_of(index, self.tabs.len())
            .and_then(|neighbour| self.tabs[neighbour].parked.take());
        let replacement = replacement.unwrap_or_else(|| self.new_session(Screen::Start));
        let mut closing = std::mem::replace(&mut self.session, replacement);
        // Its chats go with it; they stay kept with its file.
        self.let_go_of_tab_chats(closing.tab, closing.file.path.is_some());
        self.carry_viewport_from(&closing);
        app_log::info(format!("Closed `{}`", closing.document.name()));
        // Closed, with its changes saved or let go: no copy to come back from.
        self.autosave.saved.remove(&closing.tab);
        file_session::recovery::forget(closing.tab);
        crate::app::crash::forget(closing.tab);
        if let Some(file) = &closing.file.path {
            if let Some(view) = closing.view.to_keep() {
                crate::app::session_store::keep_views(vec![(file.clone(), view)]);
            }
            self.files.closed_files.retain(|f| f != file);
            self.files.closed_files.push(file.clone());
            if self.files.closed_files.len() > CLOSED_KEPT {
                self.files.closed_files.remove(0);
            }
        }
        closing.leave_server();
        closing.connection.server.flush();
        drop(closing);
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.tabs.push(TabSlot {
                tab: self.session.tab,
                parked: None,
            });
            self.active_tab = 0;
        } else {
            self.active_tab = index.saturating_sub(1);
        }
        self.registry
            .resume_sessions(std::mem::take(&mut self.session.bench_states));
        self.redraw_needed = true;
    }

    /// Run `f` with tab `index` on screen, then put things back. The
    /// benches are not switched: `f` must not touch their editing state,
    /// beyond a script's bench command (`execute_command`), which swaps in
    /// its own bench's state for the tab for that call.
    pub(crate) fn with_tab<R>(&mut self, index: usize, f: impl FnOnce(&mut Self) -> R) -> R {
        if index == self.active_tab || index >= self.tabs.len() {
            return f(self);
        }
        let Some(other) = self.tabs[index].parked.take() else {
            return f(self);
        };
        let active = self.active_tab;
        let mine = std::mem::replace(&mut self.session, other);
        self.tabs[active].parked = Some(mine);
        self.active_tab = index;
        let visiting = std::mem::replace(&mut self.visiting, true);
        let result = f(self);
        self.visiting = visiting;
        let other = std::mem::replace(
            &mut self.session,
            self.tabs[active]
                .parked
                .take()
                .expect("the active session parks while another has its turn"),
        );
        self.tabs[index].parked = Some(other);
        self.active_tab = active;
        result
    }

    /// `f` once per tab, each on screen for its turn. Same rule as
    /// `with_tab`: no bench state.
    pub(crate) fn for_each_tab(&mut self, mut f: impl FnMut(&mut Self)) {
        for index in 0..self.tabs.len() {
            self.with_tab(index, &mut f);
        }
    }

    /// The viewport is the window's, not the tab's: a session coming on
    /// screen takes the outgoing one's.
    fn carry_viewport_from(&mut self, outgoing: &DocumentSession) {
        let vp = outgoing.view.camera.viewport_info();
        self.session
            .view
            .camera
            .update_viewport((vp.0 as u32, vp.1 as u32), (vp.2, vp.3));
        if !outgoing.drawn.display_placements.is_empty() || self.display_placements_active() {
            self.invalidate_display_picks();
        }
    }
}

/// The tab `delta` steps from `active`, wrapping around the strip.
fn cycled(active: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (active as i32 + delta).rem_euclid(len as i32) as usize
}

/// The tab that comes on screen when `index` closes: the one before it,
/// or the one after when it was first. `None` when it was the only tab.
fn neighbour_of(index: usize, len: usize) -> Option<usize> {
    if len < 2 {
        None
    } else if index > 0 {
        Some(index - 1)
    } else {
        Some(1)
    }
}

/// Every open tab's session, mutable: the one on screen and the parked
/// ones. A free function so a caller can hold the registry beside it.
pub(crate) fn sessions_mut<'a>(
    session: &'a mut DocumentSession,
    tabs: &'a mut [TabSlot],
) -> impl Iterator<Item = &'a mut DocumentSession> {
    std::iter::once(session).chain(tabs.iter_mut().filter_map(|slot| slot.parked.as_mut()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_wraps_both_ways_and_stays_put_alone() {
        assert_eq!(cycled(0, 1, 3), 1);
        assert_eq!(cycled(2, 1, 3), 0);
        assert_eq!(cycled(0, -1, 3), 2);
        assert_eq!(cycled(0, 1, 1), 0);
        assert_eq!(cycled(0, 1, 0), 0);
    }

    #[test]
    fn a_closing_tab_hands_over_to_the_one_before_it_or_the_one_after() {
        assert_eq!(neighbour_of(2, 3), Some(1));
        assert_eq!(neighbour_of(0, 3), Some(1));
        assert_eq!(neighbour_of(0, 1), None);
    }
}
