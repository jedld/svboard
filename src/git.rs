//! VS Code–style "changed lines" gutters driven by git.
//!
//! For an open file that is tracked by a git repository we read the pristine
//! version from the index (falling back to `HEAD`) and diff it line-by-line
//! against the current buffer. Each *current* line is classified as Added /
//! Modified, and runs of pure removed lines are anchored to a current line so
//! a thin red marker can be drawn at the deletion point — what VS Code shows
//! in the line-number gutter and in the scroll-bar overview.
//!
//! Files outside a git repo, or untracked with no history, yield [`None`] so
//! the editor shows no gutter (matching VS Code).

use similar::{ChangeTag, TextDiff};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How a current line differs from the git baseline.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    /// Line exists now but not in the baseline (green).
    Added,
    /// Line changed relative to the baseline (yellow).
    Modified,
}

/// Per-line change markers plus positions of pure deletions.
#[derive(Clone, Debug, Default)]
pub struct Gutter {
    /// 1-based current line → what happened to it.
    pub marks: HashMap<usize, Mark>,
    /// (current line the deletion follows, how many consecutive lines removed).
    /// Anchor 0 means "before the first line". Rendered as a red bar.
    pub deletions: Vec<(usize, usize)>,
}

/// Resolve the git repo root for `file` and its path relative to that root.
///
/// The file path svboard holds may be relative (a tab path is whatever the
/// open used) or contain `.`/symlink components, so we canonicalise it and the
/// repo root before stripping the prefix — otherwise `strip_prefix` silently
/// fails on a relative path against an absolute root and the whole gutter
/// disappears (the symptom of "no markers in a git project").
fn repo_of(file: &Path) -> Option<(PathBuf, String)> {
    let dir = file.parent().unwrap_or(file);
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let root_raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // Canonicalise both sides so a relative tab path and the absolute repo root
    // become comparable absolute paths with symlinks resolved.
    let root = std::fs::canonicalize(&root_raw).unwrap_or_else(|_| PathBuf::from(&root_raw));
    let abs = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let rel = abs
        .strip_prefix(&root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some((root, rel))
}

/// Fetch the pristine content for `file` (index, then HEAD); `None` if it has
/// no git-tracked baseline (untracked / not in a repo / git missing).
pub fn baseline(file: &Path) -> Option<String> {
    let (root, rel) = repo_of(file)?;
    for spec in [format!(":{rel}"), format!("HEAD:{rel}")] {
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["show", &spec])
            .output()
            .ok()?;
        if out.status.success() {
            return Some(String::from_utf8_lossy(&out.stdout).into_owned());
        }
    }
    None
}

/// Diff `base` (git) vs `text` (buffer) and classify each current line.
pub fn gutter(base: &str, text: &str) -> Gutter {
    let td = TextDiff::from_lines(base, text);
    let mut g = Gutter::default();
    let mut cur_new: usize = 0; // 1-based new line reached (0 = before first)
    let mut del_run = 0usize; // consecutive deletes since last boundary
    for ch in td.iter_all_changes() {
        match ch.tag() {
            ChangeTag::Equal => {
                if del_run > 0 {
                    g.deletions.push((cur_new, del_run));
                    del_run = 0;
                }
                cur_new = ch.new_index().unwrap_or(0) + 1;
            }
            ChangeTag::Delete => del_run += 1,
            ChangeTag::Insert => {
                let nl = ch.new_index().unwrap_or(0) + 1;
                // A delete immediately preceding an insert reads as Modified
                // (the line was changed, not purely removed+added).
                g.marks.insert(
                    nl,
                    if del_run > 0 {
                        Mark::Modified
                    } else {
                        Mark::Added
                    },
                );
                if del_run > 0 {
                    del_run = 0; // consumed as a modification
                }
                cur_new = nl;
            }
        }
    }
    if del_run > 0 {
        g.deletions.push((cur_new, del_run));
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_has_no_marks() {
        let g = gutter("a\nb\nc\n", "a\nb\nc\n");
        assert!(g.marks.is_empty());
        assert!(g.deletions.is_empty());
    }

    #[test]
    fn added_line_marked_added() {
        let g = gutter("a\nc\n", "a\nb\nc\n");
        assert_eq!(g.marks.get(&2), Some(&Mark::Added));
        assert!(!g.marks.contains_key(&1));
        assert!(!g.marks.contains_key(&3));
        assert!(g.deletions.is_empty());
    }

    #[test]
    fn changed_line_marked_modified() {
        let g = gutter("a\nb\nc\n", "a\nX\nc\n");
        assert_eq!(g.marks.get(&2), Some(&Mark::Modified));
    }

    #[test]
    fn pure_deletion_records_red_bar() {
        let g = gutter("a\nb\nc\n", "a\nc\n");
        assert!(g.marks.is_empty());
        assert_eq!(g.deletions, vec![(1, 1)]); // line removed after line 1
    }

    #[test]
    fn empty_baseline_all_added() {
        let g = gutter("", "a\nb\nc\n");
        assert_eq!(g.marks.len(), 3);
        assert!(g.marks.values().all(|v| *v == Mark::Added));
    }

    #[test]
    fn added_at_end_of_file() {
        let g = gutter("a\nb\n", "a\nb\nc\nd\n");
        assert_eq!(g.marks.get(&3), Some(&Mark::Added));
        assert_eq!(g.marks.get(&4), Some(&Mark::Added));
    }

    #[test]
    fn modified_then_added_mix() {
        // line2 changed, line4 added
        let g = gutter("a\nb\nc\n", "a\nX\nc\nnew\n");
        assert_eq!(g.marks.get(&2), Some(&Mark::Modified));
        assert_eq!(g.marks.get(&4), Some(&Mark::Added));
    }
}
