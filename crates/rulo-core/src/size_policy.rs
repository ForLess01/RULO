//! Decides which attached client owns the PTY sizes ("latest active client wins").
//!
//! Several clients (the desktop GUI, a phone over SSH running `rulo mirror`) mirror the
//! same panes, but a PTY has exactly one size. The client that attached or interacted most
//! recently owns the sizes; every client's requested sizes are remembered so they can be
//! reapplied the moment that client becomes the owner again (for example when the user
//! types on the Mac after using the phone).

use std::collections::HashMap;

pub type ClientId = u64;
pub type PaneSize = (usize, usize);

#[derive(Debug, Default)]
pub struct PaneSizePolicy {
    owner: Option<ClientId>,
    /// Clients ordered by last activity, most recent last.
    recent: Vec<ClientId>,
    requested: HashMap<ClientId, HashMap<String, PaneSize>>,
}

impl PaneSizePolicy {
    pub fn owner(&self) -> Option<ClientId> {
        self.owner
    }

    /// Records the size `client` wants for `pane_id`. Returns the size to apply now when
    /// `client` owns the sizes (or nobody does yet, in which case it becomes the owner), or
    /// when the owner never asked for a size for that pane (a split only the GUI shows).
    pub fn request(&mut self, client: ClientId, pane_id: &str, size: PaneSize) -> Option<PaneSize> {
        self.requested
            .entry(client)
            .or_default()
            .insert(pane_id.to_string(), size);
        if self.owner.is_none() {
            self.touch(client);
            self.owner = Some(client);
        }
        let owner_sized_pane = self
            .owner
            .and_then(|owner| self.requested.get(&owner))
            .is_some_and(|sizes| sizes.contains_key(pane_id));
        (self.owner == Some(client) || !owner_sized_pane).then_some(size)
    }

    /// Marks `client` as the most recently active one. When that changes the owner, returns
    /// every size the new owner has requested so the caller can apply them.
    pub fn activate(&mut self, client: ClientId) -> Vec<(String, PaneSize)> {
        self.touch(client);
        if self.owner == Some(client) {
            return Vec::new();
        }
        self.owner = Some(client);
        self.sizes_of(client)
    }

    /// Registers a client that re-attached after a dropped connection as the least recently
    /// active one: it owns the sizes only when nobody else does.
    pub fn join(&mut self, client: ClientId) {
        if !self.recent.contains(&client) {
            self.recent.insert(0, client);
        }
        if self.owner.is_none() {
            self.owner = Some(client);
        }
    }

    /// Forgets a disconnected client. When it owned the sizes, ownership passes to the most
    /// recently active remaining client and its requested sizes are returned to be applied.
    pub fn remove(&mut self, client: ClientId) -> Vec<(String, PaneSize)> {
        self.recent.retain(|&c| c != client);
        self.requested.remove(&client);
        if self.owner != Some(client) {
            return Vec::new();
        }
        self.owner = self.recent.last().copied();
        match self.owner {
            Some(next) => self.sizes_of(next),
            None => Vec::new(),
        }
    }

    /// Drops remembered sizes for panes that no longer exist.
    pub fn retain_panes(&mut self, mut keep: impl FnMut(&str) -> bool) {
        for sizes in self.requested.values_mut() {
            sizes.retain(|pane_id, _| keep(pane_id));
        }
    }

    fn touch(&mut self, client: ClientId) {
        self.recent.retain(|&c| c != client);
        self.recent.push(client);
    }

    fn sizes_of(&self, client: ClientId) -> Vec<(String, PaneSize)> {
        self.requested
            .get(&client)
            .map(|sizes| sizes.iter().map(|(id, &size)| (id.clone(), size)).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUI: ClientId = 1;
    const PHONE: ClientId = 2;

    fn sorted(mut v: Vec<(String, PaneSize)>) -> Vec<(String, PaneSize)> {
        v.sort();
        v
    }

    #[test]
    fn first_client_owns_sizes_and_its_requests_apply() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        assert_eq!(p.request(GUI, "a", (200, 50)), Some((200, 50)));
        assert_eq!(p.owner(), Some(GUI));
    }

    #[test]
    fn non_owner_sizes_apply_to_panes_the_owner_never_sized() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        p.request(GUI, "a", (200, 50));
        p.activate(PHONE);
        p.request(PHONE, "a", (60, 30));
        // The phone only ever showed pane "a": the GUI still sizes the panes it alone shows.
        assert_eq!(p.request(GUI, "b", (100, 40)), Some((100, 40)));
        // A pane the owner sized keeps the owner's size.
        assert_eq!(p.request(GUI, "a", (210, 50)), None);
        assert_eq!(p.owner(), Some(PHONE));
    }

    #[test]
    fn rejoining_client_never_takes_the_sizes() {
        const GUI_AGAIN: ClientId = 3;
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        p.activate(PHONE);
        p.request(PHONE, "a", (60, 30));
        // The GUI's connection drops and comes back under a new id while the phone types.
        p.remove(GUI);
        p.join(GUI_AGAIN);
        assert_eq!(p.owner(), Some(PHONE));
        assert_eq!(p.request(GUI_AGAIN, "a", (200, 50)), None);
        // It still inherits the sizes when the phone leaves.
        assert_eq!(p.remove(PHONE), vec![("a".to_string(), (200, 50))]);
        assert_eq!(p.owner(), Some(GUI_AGAIN));
    }

    #[test]
    fn rejoining_client_owns_the_sizes_when_nobody_else_does() {
        let mut p = PaneSizePolicy::default();
        p.join(GUI);
        assert_eq!(p.owner(), Some(GUI));
    }

    #[test]
    fn request_before_any_activity_claims_ownership() {
        let mut p = PaneSizePolicy::default();
        assert_eq!(p.request(GUI, "a", (200, 50)), Some((200, 50)));
        assert_eq!(p.owner(), Some(GUI));
    }

    #[test]
    fn last_client_to_attach_imposes_its_size() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        p.request(GUI, "a", (200, 50));
        // The phone attaches: it becomes the owner and its own sizes apply.
        p.activate(PHONE);
        assert_eq!(p.owner(), Some(PHONE));
        assert_eq!(p.request(PHONE, "a", (45, 30)), Some((45, 30)));
        // The GUI's layout changes while the phone owns the sizes: remembered, not applied.
        assert_eq!(p.request(GUI, "a", (180, 50)), None);
    }

    #[test]
    fn typing_on_the_other_client_reapplies_its_sizes() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        p.request(GUI, "a", (200, 50));
        p.request(GUI, "b", (100, 50));
        p.activate(PHONE);
        p.request(PHONE, "a", (45, 30));
        // Typing on the Mac makes it the owner again: every size it asked for comes back.
        assert_eq!(
            sorted(p.activate(GUI)),
            vec![("a".to_string(), (200, 50)), ("b".to_string(), (100, 50))]
        );
        // And typing on the phone afterwards flips it back.
        assert_eq!(p.activate(PHONE), vec![("a".to_string(), (45, 30))]);
    }

    #[test]
    fn activity_from_the_current_owner_applies_nothing() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        p.request(GUI, "a", (200, 50));
        assert!(p.activate(GUI).is_empty());
    }

    #[test]
    fn owner_disconnect_hands_sizes_to_the_most_recent_remaining_client() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        p.request(GUI, "a", (200, 50));
        p.activate(PHONE);
        p.request(PHONE, "a", (45, 30));
        assert_eq!(p.remove(PHONE), vec![("a".to_string(), (200, 50))]);
        assert_eq!(p.owner(), Some(GUI));
    }

    #[test]
    fn non_owner_disconnect_changes_nothing() {
        let mut p = PaneSizePolicy::default();
        p.activate(PHONE);
        p.activate(GUI);
        p.request(GUI, "a", (200, 50));
        assert!(p.remove(PHONE).is_empty());
        assert_eq!(p.owner(), Some(GUI));
    }

    #[test]
    fn last_client_disconnect_clears_ownership() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        assert!(p.remove(GUI).is_empty());
        assert_eq!(p.owner(), None);
    }

    #[test]
    fn closed_panes_are_forgotten() {
        let mut p = PaneSizePolicy::default();
        p.activate(GUI);
        p.request(GUI, "a", (200, 50));
        p.request(GUI, "gone", (100, 50));
        p.activate(PHONE);
        p.retain_panes(|id| id != "gone");
        assert_eq!(p.activate(GUI), vec![("a".to_string(), (200, 50))]);
    }
}
