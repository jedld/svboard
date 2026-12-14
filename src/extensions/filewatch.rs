//! Built-in extension: watch open files for changes made outside the editor.
//!
//! Registered as a `services` contribution (no selector): every UI frame the
//! host polls [`FileWatch`], which stats each open file and, when the
//! on-disk mtime is newer than what the editor cache was loaded/saved with,
//! reloads it — but only when the buffer is not dirty (VS Code reverts a
//! file only when there are no unsaved edits).

use super::{FrameCtx, Service};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// How often to stat files, independent of frame rate.
const TICK: Duration = Duration::from_millis(700);

pub fn factory() -> Box<dyn Service> {
    Box::new(FileWatch {
        stamps: HashMap::new(),
        last: None,
    })
}

struct FileWatch {
    /// path → mtime we believe the buffer matches
    stamps: HashMap<String, SystemTime>,
    last: Option<f64>,
}

fn mtime(path: &str) -> Option<SystemTime> {
    std::fs::metadata(Path::new(path))
        .ok()
        .and_then(|m| m.modified().ok())
}

impl Service for FileWatch {
    fn poll(&mut self, cx: &mut FrameCtx) {
        // throttle: don't hit the disk every frame
        if let Some(t) = self.last
            && cx.now - t < TICK.as_secs_f64()
        {
            return;
        }
        self.last = Some(cx.now);

        // Forget files that are no longer open.
        self.stamps
            .retain(|p, _| cx.open_files.iter().any(|f| f == p));

        for f in cx.open_files {
            let Some(m) = mtime(f) else { continue };
            match self.stamps.get(f) {
                // First sighting: record what the cache should already match.
                None => {
                    self.stamps.insert(f.clone(), m);
                }
                Some(&known) if known == m => {}
                Some(_) => {
                    // Disk changed externally. Revert clean buffers only;
                    // dirty buffers are left alone (the user's edit wins —
                    // VS Code shows a conflict prompt instead).
                    if !cx.dirty.contains(f)
                        && let Ok(txt) = std::fs::read_to_string(f)
                    {
                        cx.src_cache.insert(f.clone(), txt);
                        *cx.status = format!(
                            "reloaded {} (changed on disk)",
                            f.rsplit('/').next().unwrap_or(f)
                        );
                        cx.egui.request_repaint();
                    }
                    self.stamps.insert(f.clone(), m);
                }
            }
        }
    }

    /// Our own saves must re-stamp the file so `poll` doesn't treat them as
    /// external edits and needlessly reload the buffer we just wrote.
    fn note_saved(&mut self, path: &str) {
        if let Some(m) = mtime(path) {
            self.stamps.insert(path.to_string(), m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;
    use std::collections::HashSet;
    use std::time::Duration;

    #[test]
    fn note_saved_restamps_file() {
        let mut w = factory();
        let d = std::env::temp_dir().join(format!("svboard-watch-{}", std::process::id()));
        std::fs::write(&d, "x").unwrap();
        w.note_saved(d.to_str().unwrap());
        std::fs::remove_file(&d).ok();
    }

    /// Force a distinct mtime so coarse filesystem timestamps can't hide an edit.
    fn bump_mtime(p: &str, secs: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(secs))
            .unwrap();
    }

    #[test]
    fn detects_external_edit() {
        let ctx = egui::Context::default();
        let d = std::env::temp_dir().join(format!("svboard-watch2-{}", std::process::id()));
        let p = d.to_string_lossy().to_string();
        std::fs::write(&p, "one").unwrap();

        let mut w = FileWatch {
            stamps: HashMap::new(),
            last: None,
        };
        let mut cache: HashMap<String, String> = HashMap::new();
        let mut status = String::new();
        let mut dirty: HashSet<String> = HashSet::new();
        let open = [p.clone()];

        w.poll(&mut FrameCtx {
            now: 100.0,
            egui: &ctx,
            open_files: &open,
            dirty: &dirty,
            src_cache: &mut cache,
            status: &mut status,
        }); // first sighting records the stamp
        std::fs::write(&p, "two").unwrap();
        bump_mtime(&p, 5);

        // clean buffer: disk wins
        w.last = Some(0.0); // bypass the throttle window
        w.poll(&mut FrameCtx {
            now: 101.0,
            egui: &ctx,
            open_files: &open,
            dirty: &dirty,
            src_cache: &mut cache,
            status: &mut status,
        });
        assert_eq!(cache.get(&p).map(String::as_str), Some("two"));

        // dirty buffer is NOT reverted (the user's edit wins)
        std::fs::write(&p, "three").unwrap();
        bump_mtime(&p, 10);
        dirty.insert(p.clone());
        w.last = Some(0.0);
        w.poll(&mut FrameCtx {
            now: 102.0,
            egui: &ctx,
            open_files: &open,
            dirty: &dirty,
            src_cache: &mut cache,
            status: &mut status,
        });
        assert_eq!(cache.get(&p).map(String::as_str), Some("two"));

        // after a save event the new stamp matches, so no spurious reload
        w.note_saved(&p);
        std::fs::write(&p, "four").unwrap();
        w.note_saved(&p); // our own save: restamp
        w.last = Some(0.0);
        dirty.clear();
        w.poll(&mut FrameCtx {
            now: 103.0,
            egui: &ctx,
            open_files: &open,
            dirty: &dirty,
            src_cache: &mut cache,
            status: &mut status,
        });
        assert_eq!(cache.get(&p).map(String::as_str), Some("two")); // not reloaded
        std::fs::remove_file(&d).ok();
    }
}
