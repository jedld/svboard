//! Native file / folder dialogs, run off the UI thread.
//!
//! On Linux `rfd` asks `xdg-desktop-portal` for the dialog and then waits for
//! the reply with `pollster::block_on` **on the calling thread** (see
//! `rfd::backend::xdg_desktop_portal`). When that thread is eframe's UI thread
//! the window stops pumping events for as long as the dialog is open, so the
//! desktop environment's liveness check (`_NET_WM_PING`, or its Wayland
//! equivalent) fails and it pops an "Application Not Responding" alert a few
//! seconds in — the dialog is fine, the app behind it only looks frozen.
//!
//! [`Runner`] therefore does what rfd's own async backend does on Linux: run the
//! blocking dialog call on a worker thread and hand the answer back over a
//! channel. `App::ui()` polls [`Runner::pump`] once per frame, so the event loop
//! stays alive however long the user sits in the folder chooser.
//!
//! AppKit and Win32 dialogs spin their own modal message loops, which keep the
//! window responsive while they are up (and AppKit wants them on the main
//! thread), so on those platforms the call simply stays inline — the result is
//! still delivered through the same one-slot queue.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Which dialog is in flight; decides what `App` does with the answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Pick a design file (`.f` / `.sv` / `.v`).
    Design,
    /// Pick a project folder.
    Folder,
    /// Choose where a brand-new design file should be written (the fresh-window
    /// "New design…" action). A save picker, not an open picker: the file does not
    /// exist yet.
    NewDesign,
    /// Choose where to write the exported SVG / PNG.
    Export,
    /// Pick a waveform file to read (`.vcd`): a dump this program wrote, or one
    /// another tool wrote.
    Wave,
    /// Choose where to write the state of the design (`*.state.json`).
    SaveState,
    /// Pick a saved state file to load back into the design on screen.
    OpenState,
    /// Pick a waveform file whose values are to be driven *into* the design —
    /// a different thing from reading one to look at it, so a different kind.
    StateVcd,
    /// Pick a file whose contents are stored into a memory: a binary blob, an
    /// image, or any text. The memory panel decides the encoding.
    MemFile,
}

/// What a dialog came back with.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    Picked(PathBuf),
    Cancelled,
    Failed(String),
}

/// Adapt rfd's `Option<PathBuf>` to an [`Outcome`].
pub fn picked(o: Option<PathBuf>) -> Outcome {
    match o {
        Some(p) => Outcome::Picked(p),
        None => Outcome::Cancelled,
    }
}

/// At most one native dialog at a time, with its answer waiting to be applied
/// on the UI thread.
#[derive(Default)]
pub struct Runner {
    job: Option<(Kind, Receiver<Outcome>)>,
}

impl Runner {
    /// True while a dialog is open (or its answer has not been applied yet).
    pub fn pending(&self) -> bool {
        self.job.is_some()
    }

    /// Queue a dialog. `open` performs the blocking `rfd` call and builds the
    /// dialog itself, so only plain data (paths, strings) crosses threads.
    ///
    /// Returns false — doing nothing — when a dialog is already in flight;
    /// otherwise a second native picker would open on top of the first.
    pub fn start<F>(&mut self, kind: Kind, open: F) -> bool
    where
        F: FnOnce() -> Outcome + Send + 'static,
    {
        let (tx, rx) = channel();
        if !self.attach(kind, rx) {
            return false;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        std::thread::spawn(move || {
            tx.send(open()).ok();
        });
        // macOS/Windows: modal dialogs pump the window's event loop themselves,
        // so blocking here does not make the app look dead.
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        tx.send(open()).ok();
        true
    }

    /// Non-blocking: returns `Some((kind, outcome))` once that dialog is done.
    /// An abandoned channel counts as a failure rather than a cancel, so a
    /// crashed dialog is not silently swallowed.
    pub fn pump(&mut self) -> Option<(Kind, Outcome)> {
        let out = match self.job.as_ref().map(|(_, rx)| rx.try_recv()) {
            None => return None,
            Some(Ok(out)) => out,
            Some(Err(TryRecvError::Empty)) => return None,
            Some(Err(TryRecvError::Disconnected)) => Outcome::Failed("the file dialog died".into()),
        };
        let (kind, _) = self.job.take()?;
        Some((kind, out))
    }

    /// Register an already-running dialog; dropping its sender reports failure.
    /// Split out from `start` so the queueing is testable without a real one.
    fn attach(&mut self, kind: Kind, rx: Receiver<Outcome>) -> bool {
        if self.job.is_some() {
            return false;
        }
        self.job = Some((kind, rx));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Wait for a queued job to answer (the worker thread is asynchronous on
    /// Linux and immediate elsewhere).
    fn drain(r: &mut Runner) -> (Kind, Outcome) {
        let t0 = Instant::now();
        loop {
            if let Some(res) = r.pump() {
                return res;
            }
            assert!(
                t0.elapsed() < Duration::from_secs(5),
                "dialog never answered"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn picked_path_comes_back_and_frees_the_slot() {
        let mut r = Runner::default();
        assert!(!r.pending());
        assert!(r.start(Kind::Folder, || picked(Some("/tmp/x".into()))));
        assert!(r.pending());
        assert_eq!(
            drain(&mut r),
            (Kind::Folder, Outcome::Picked("/tmp/x".into()))
        );
        assert!(!r.pending());
        assert_eq!(r.pump(), None);
    }

    #[test]
    fn cancel_is_not_a_failure() {
        let mut r = Runner::default();
        assert!(r.start(Kind::Design, || picked(None)));
        assert_eq!(drain(&mut r), (Kind::Design, Outcome::Cancelled));
    }

    #[test]
    fn only_one_dialog_at_a_time() {
        let mut r = Runner::default();
        let (tx, rx) = channel();
        assert!(r.attach(Kind::Folder, rx));
        // a second request is refused: no stacked native dialogs
        assert!(!r.start(Kind::Export, || picked(Some("/nope".into()))));
        drop(tx); // dialog "died"
        assert_eq!(
            r.pump(),
            Some((Kind::Folder, Outcome::Failed("the file dialog died".into())))
        );
        // slot is free again
        assert!(r.start(Kind::Export, || picked(Some("/y".into()))));
        assert_eq!(drain(&mut r).1, Outcome::Picked("/y".into()));
    }
}
