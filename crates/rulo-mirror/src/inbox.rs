//! Hands daemon messages from the client's reader thread to the attach loop.
//!
//! State frames are merged as they arrive instead of queued, so memory stays bounded to
//! one view even while the terminal is not being read (a phone app in the background
//! stalls stdout, and the loop with it). Frames are deltas: a pane missing from a newer
//! frame keeps the snapshot an older one carried.

use rulo_core::ipc::{DaemonMessage, WorkspaceView};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
struct Inbox {
    pending: Option<WorkspaceView>,
    copied: Option<String>,
    shutdown: bool,
    cut_off: bool,
    disconnected: bool,
}

#[derive(Debug)]
pub enum Event {
    /// The newest state, merged with every frame received since the last `take`.
    State(Box<WorkspaceView>),
    /// A program in a pane copied this text.
    Copied(String),
    /// The daemon closed because no session is left.
    Shutdown,
    /// The user disconnected this mirror from the desktop.
    CutOff,
    /// The client gave up reconnecting to the daemon.
    Disconnected,
}

/// Owned by the daemon client's message callback; dropping it means no more messages.
pub struct InboxWriter {
    shared: Arc<Mutex<Inbox>>,
    on_wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub struct InboxReader(Arc<Mutex<Inbox>>);

pub fn inbox() -> (InboxWriter, InboxReader) {
    inbox_with_wake(None)
}

pub fn inbox_with_wake(on_wake: Option<Arc<dyn Fn() + Send + Sync>>) -> (InboxWriter, InboxReader) {
    let shared = Arc::new(Mutex::new(Inbox::default()));
    (
        InboxWriter {
            shared: Arc::clone(&shared),
            on_wake,
        },
        InboxReader(shared),
    )
}

fn lock(inbox: &Mutex<Inbox>) -> MutexGuard<'_, Inbox> {
    inbox
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl InboxWriter {
    pub fn push(&self, msg: DaemonMessage) {
        let should_wake = {
            let mut inbox = lock(&self.shared);
            match msg {
                DaemonMessage::State(mut next) => {
                    if let Some(prev) = inbox.pending.take() {
                        let mut older = prev.visible_panes;
                        next.apply_delta_cache(&mut older);
                    }
                    inbox.pending = Some(next);
                    true
                }
                DaemonMessage::Selection { text } => {
                    inbox.copied = Some(text);
                    true
                }
                DaemonMessage::Disconnected => {
                    inbox.cut_off = true;
                    true
                }
                DaemonMessage::ShutdownEmpty => {
                    inbox.shutdown = true;
                    true
                }
                _ => false,
            }
        };
        if should_wake && let Some(wake) = &self.on_wake {
            wake();
        }
    }
}

impl Drop for InboxWriter {
    fn drop(&mut self) {
        lock(&self.shared).disconnected = true;
        if let Some(wake) = &self.on_wake {
            wake();
        }
    }
}

impl InboxReader {
    /// The next thing the loop must act on, if any: shutdown first, then the newest state,
    /// and a disconnect only once every state before it was taken.
    pub fn take(&self) -> Option<Event> {
        let mut inbox = lock(&self.0);
        if inbox.shutdown {
            return Some(Event::Shutdown);
        }
        if inbox.cut_off {
            return Some(Event::CutOff);
        }
        if let Some(text) = inbox.copied.take() {
            return Some(Event::Copied(text));
        }
        if let Some(view) = inbox.pending.take() {
            return Some(Event::State(Box::new(view)));
        }
        inbox.disconnected.then_some(Event::Disconnected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{snapshot, view_with};

    fn state_with(lines: &[&str]) -> WorkspaceView {
        let mut view = view_with(snapshot(lines, 4));
        view.pane_gens.insert("p1".into(), 1);
        view
    }

    fn first_line(view: &WorkspaceView) -> String {
        let snap = &view.visible_panes["p1"];
        snap.cells[..snap.cols].iter().map(|c| c.0).collect()
    }

    #[test]
    fn a_delta_frame_keeps_the_snapshot_of_an_unchanged_pane() {
        let (writer, reader) = inbox();
        writer.push(DaemonMessage::State(state_with(&["one "])));
        let mut delta = state_with(&["two "]);
        delta.visible_panes.clear(); // p1 did not change: no snapshot in this frame
        delta.active_tab = 1;
        writer.push(DaemonMessage::State(delta));

        match reader.take() {
            Some(Event::State(view)) => {
                assert_eq!(view.active_tab, 1);
                assert_eq!(first_line(&view), "one ");
            }
            other => panic!("expected state, got {other:?}"),
        }
        assert!(reader.take().is_none(), "frames were merged into one");
    }

    #[test]
    fn a_newer_snapshot_replaces_the_older_one() {
        let (writer, reader) = inbox();
        for text in ["aaaa", "bbbb", "cccc"] {
            writer.push(DaemonMessage::State(state_with(&[text])));
        }
        match reader.take() {
            Some(Event::State(view)) => assert_eq!(first_line(&view), "cccc"),
            other => panic!("expected state, got {other:?}"),
        }
    }

    #[test]
    fn shutdown_is_reported() {
        let (writer, reader) = inbox();
        writer.push(DaemonMessage::ShutdownEmpty);
        assert!(matches!(reader.take(), Some(Event::Shutdown)));
    }

    #[test]
    fn disconnect_is_reported_after_the_last_state() {
        let (writer, reader) = inbox();
        writer.push(DaemonMessage::State(state_with(&["last"])));
        drop(writer);
        assert!(matches!(reader.take(), Some(Event::State(_))));
        assert!(matches!(reader.take(), Some(Event::Disconnected)));
    }

    #[test]
    fn other_messages_are_ignored() {
        let (writer, reader) = inbox();
        writer.push(DaemonMessage::Dismiss("p1".into()));
        assert!(reader.take().is_none());
    }
}
