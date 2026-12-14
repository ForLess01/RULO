//! Which pane sizes the GUI still has to tell the daemon about.

use std::collections::HashMap;

/// The pane sizes this GUI last sent, so only changed grids are sent again. After a
/// transparent re-attach the daemon knows nothing about this client's sizes, so every
/// visible pane is sent again on the new connection.
#[derive(Debug, Default)]
pub(crate) struct PaneSizeSync {
    sent: HashMap<String, (usize, usize)>,
    /// Daemon connection the sizes in `sent` were sent on.
    generation: u64,
}

impl PaneSizeSync {
    /// Returns the `(pane_id, cols, rows)` to send for the visible `sizes`, given the
    /// client's current connection `generation`; `alive` tells which panes still exist.
    pub(crate) fn changes(
        &mut self,
        generation: u64,
        sizes: Vec<(String, usize, usize)>,
        alive: impl Fn(&str) -> bool,
    ) -> Vec<(String, usize, usize)> {
        if generation != self.generation {
            self.generation = generation;
            self.sent.clear();
        }
        self.sent.retain(|pane_id, _| alive(pane_id));
        sizes
            .into_iter()
            .filter(|(pane_id, cols, rows)| {
                self.sent.insert(pane_id.clone(), (*cols, *rows)) != Some((*cols, *rows))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(pane: &str, cols: usize, rows: usize) -> (String, usize, usize) {
        (pane.to_string(), cols, rows)
    }

    #[test]
    fn sends_each_size_once_until_it_changes() {
        let mut sync = PaneSizeSync::default();
        let sizes = vec![size("a", 120, 40), size("b", 60, 40)];
        assert_eq!(sync.changes(0, sizes.clone(), |_| true), sizes);
        assert_eq!(sync.changes(0, sizes, |_| true), vec![]);
        assert_eq!(
            sync.changes(0, vec![size("a", 100, 40), size("b", 60, 40)], |_| true),
            vec![size("a", 100, 40)]
        );
    }

    #[test]
    fn resends_every_size_after_a_re_attach() {
        let mut sync = PaneSizeSync::default();
        let sizes = vec![size("a", 120, 40), size("b", 60, 40)];
        sync.changes(0, sizes.clone(), |_| true);
        // The daemon dropped the connection and the client re-attached (generation 1).
        assert_eq!(sync.changes(1, sizes.clone(), |_| true), sizes);
        assert_eq!(sync.changes(1, sizes, |_| true), vec![]);
    }

    #[test]
    fn a_pane_that_comes_back_under_the_same_id_is_sent_again() {
        let mut sync = PaneSizeSync::default();
        sync.changes(0, vec![size("a", 120, 40)], |_| true);
        sync.changes(0, vec![], |_| false);
        assert_eq!(
            sync.changes(0, vec![size("a", 120, 40)], |_| true),
            vec![size("a", 120, 40)]
        );
    }
}
