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

/// One change region — what VS Code calls a change, and what the gutter's
/// clickable mark, diff card and revert all operate on. It spans one run of
/// changed current lines (possibly zero, for a pure removal) and remembers
/// the baseline text those lines replaced, so putting the change back needs
/// no git round trip and no line-number arithmetic beyond the region itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    /// First line of the region, 1-based in the *current* text. A pure
    /// removal has an empty region: `cur_end == cur_start - 1`.
    pub cur_start: usize,
    /// Last line of the region, 1-based inclusive.
    pub cur_end: usize,
    /// The baseline lines this region replaced, verbatim with their newlines
    /// (empty when the region only added lines).
    pub base_text: String,
    /// The current lines, verbatim (empty when the region only removed lines).
    pub cur_text: String,
}

impl Hunk {
    /// How many baseline lines the region replaces.
    pub fn n_base(&self) -> usize {
        self.base_text.split_inclusive('\n').count()
    }
    /// How many current lines the region covers (0 for a pure removal).
    pub fn n_cur(&self) -> usize {
        if self.cur_end + 1 > self.cur_start {
            self.cur_end - self.cur_start + 1
        } else {
            0
        }
    }
    /// The current line the mark hangs on: the region's first line, or for a
    /// pure removal the line it follows (0 at the very top of the file).
    pub fn anchor(&self) -> usize {
        if self.n_cur() > 0 {
            self.cur_start
        } else {
            self.cur_start.saturating_sub(1)
        }
    }
    /// The change in words, for the hover and the card title.
    pub fn summary(&self) -> String {
        let w = |k: usize| {
            if k == 1 {
                "1 line".to_string()
            } else {
                format!("{k} lines")
            }
        };
        let (n, m) = (self.n_base(), self.n_cur());
        if n == 0 {
            format!("added {}", w(m))
        } else if m == 0 {
            format!("removed {}", w(n))
        } else if n == m {
            format!("changed {}", w(n))
        } else {
            format!("replaced {} with {}", w(n), w(m))
        }
    }
}

/// The buffer with just this change put back the way the baseline has it.
pub fn revert(text: &str, h: &Hunk) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // The region is [cur_start, cur_end] 1-based; a pure removal is empty,
    // so `before == after` and the baseline text is simply inserted back.
    let before = (h.cur_start - 1).min(lines.len());
    let after = h.cur_end.min(lines.len());
    let mut out = String::new();
    for l in &lines[..before] {
        out.push_str(l);
    }
    out.push_str(&h.base_text);
    for l in &lines[after..] {
        out.push_str(l);
    }
    out
}

/// Per-line change markers, positions of pure deletions, and the change
/// regions the marks group into (clickable: see `Hunk`).
#[derive(Clone, Debug, Default)]
pub struct Gutter {
    /// 1-based current line → what happened to it.
    pub marks: HashMap<usize, Mark>,
    /// (current line the deletion follows, how many consecutive lines removed).
    /// Anchor 0 means "before the first line". Rendered as a red bar.
    pub deletions: Vec<(usize, usize)>,
    /// The change regions, in line order.
    pub hunks: Vec<Hunk>,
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
    // The change regions: group the same diff's ops with no context between
    // them, so every mark a reader clicks belongs to exactly one region that
    // knows both sides of itself.
    let bl: Vec<&str> = base.split_inclusive('\n').collect();
    let tl: Vec<&str> = text.split_inclusive('\n').collect();
    for grp in td.grouped_ops(0) {
        let (mut o0, mut o1, mut n0, mut n1) = (usize::MAX, 0usize, usize::MAX, 0usize);
        for op in &grp {
            let or = op.old_range();
            let nr = op.new_range();
            o0 = o0.min(or.start);
            o1 = o1.max(or.end);
            n0 = n0.min(nr.start);
            n1 = n1.max(nr.end);
        }
        if n0 == usize::MAX {
            continue; // an all-context group: nothing changed here
        }
        g.hunks.push(Hunk {
            cur_start: n0 + 1,
            cur_end: n1,
            base_text: bl[o0..o1.min(bl.len())].concat(),
            cur_text: tl[n0..n1.min(tl.len())].concat(),
        });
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

    // ---- change regions (what a click opens and a revert acts on) --------

    #[test]
    fn a_changed_line_is_one_region_knowing_both_sides() {
        let g = gutter("a\nb\nc\n", "a\nX\nc\n");
        assert_eq!(g.hunks.len(), 1);
        let h = &g.hunks[0];
        assert_eq!((h.cur_start, h.cur_end), (2, 2));
        assert_eq!(h.base_text, "b\n");
        assert_eq!(h.cur_text, "X\n");
        assert_eq!(h.summary(), "changed 1 line");
    }

    #[test]
    fn a_removal_is_an_empty_region_hanging_on_the_line_it_follows() {
        let g = gutter("a\nb\nc\n", "a\nc\n");
        assert_eq!(g.hunks.len(), 1);
        let h = &g.hunks[0];
        assert_eq!(h.n_cur(), 0, "nothing here now");
        assert_eq!(
            h.anchor(),
            1,
            "the mark sits beside line 1, where the line used to be"
        );
        assert_eq!(h.base_text, "b\n");
        assert_eq!(h.summary(), "removed 1 line");
    }

    #[test]
    fn regions_separate_where_the_text_agrees_again() {
        // two changes at either end of an unchanged middle: two claims, not one
        let g = gutter("a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");
        assert_eq!(g.hunks.len(), 2);
        assert_eq!((g.hunks[0].cur_start, g.hunks[0].cur_end), (1, 1));
        assert_eq!((g.hunks[1].cur_start, g.hunks[1].cur_end), (5, 5));
    }

    #[test]
    fn adjacent_removes_and_writes_become_one_region() {
        // a delete touching a modify has no equal line between them: one claim
        let g = gutter("a\nb\nc\nd\n", "a\nX\nd\n");
        assert_eq!(g.hunks.len(), 1, "one mark for one continuous change");
        assert_eq!(g.hunks[0].summary(), "replaced 2 lines with 1 line");
    }

    #[test]
    fn reverting_puts_the_baseline_back_and_keeps_the_rest() {
        let base = "a\nb\nc\nd\n";
        let text = "a\nX\nY\nc\nd extra\n";
        // revert each region from the top until the diff is empty: the buffer
        // must land back on the baseline, whole, not merely near it
        let mut t = text.to_string();
        let mut n = 0;
        loop {
            let gs = gutter(base, &t);
            if gs.hunks.is_empty() {
                break;
            }
            t = revert(&t, &gs.hunks[0]);
            n += 1;
            assert!(n < 10, "the loop must drain, not churn");
        }
        assert_eq!(
            t, base,
            "every change put back one at a time gives git's version"
        );
    }

    #[test]
    fn reverting_a_removal_reinserts_where_the_lines_were() {
        let g = gutter("a\nb\nc\n", "a\nc\n");
        assert_eq!(revert("a\nc\n", &g.hunks[0]), "a\nb\nc\n");
    }

    #[test]
    fn reverting_an_added_tail_removes_it() {
        let mut t = "a\nb\nc\nnew\n".to_string();
        let gs = gutter("a\nb\n", &t);
        t = revert(&t, gs.hunks.last().unwrap());
        assert_eq!(t, "a\nb\n");
    }
}
