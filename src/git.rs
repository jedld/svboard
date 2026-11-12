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

/// What the repository says about one file — what the Explorer row carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileState {
    /// Never had any git history at all (VS Code's "U").
    Untracked,
    /// New and staged: `git add`ed, not yet committed ("A").
    Added,
    /// Tracked, its content changed in the index or the work tree ("M").
    Modified,
    /// Tracked and deleted ("D"). Such a file is not in the tree — it is not
    /// on disk — but git says it, and callers may still want to know.
    Deleted,
    /// Renamed (or copied) in the index ("R"/"C"); the path is the new name.
    Renamed,
    /// A merge conflict ("U") — more than modified, and said so as itself.
    Unmerged,
}

impl FileState {
    /// The single letter the Explorer paints after the name.
    pub fn letter(self) -> char {
        match self {
            FileState::Untracked => 'U',
            FileState::Added => 'A',
            FileState::Modified => 'M',
            FileState::Deleted => 'D',
            FileState::Renamed => 'R',
            FileState::Unmerged => '!',
        }
    }
    /// The state in words, for the row's hover text.
    pub fn word(self) -> &'static str {
        match self {
            FileState::Untracked => "untracked",
            FileState::Added => "new, staged",
            FileState::Modified => "modified",
            FileState::Deleted => "deleted",
            FileState::Renamed => "renamed",
            FileState::Unmerged => "in conflict",
        }
    }
}

/// The git state of every file in the repository that `dir` is in (or is):
/// absolute path → state. `None` when `dir` is not under a git repository —
/// which also covers git not being installed.
///
/// Unlike [`baseline`], this asks about a *folder*: one `git status` answers
/// the whole Explorer at once instead of one subprocess per row.
pub fn status_tree(dir: &Path) -> Option<HashMap<String, FileState>> {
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
    let root = std::fs::canonicalize(&root_raw).unwrap_or_else(|_| PathBuf::from(&root_raw));
    let out = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["status", "--porcelain", "-z"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    Some(parse_porcelain(&root, &raw))
}

/// Look one file up in a [`status_tree`] map: the file's own record if git
/// wrote one, otherwise a *folder* record — git reports a folder it has never
/// seen as a single `newdir/` entry instead of every file inside it, and
/// everything under such a folder is untracked exactly as the folder is.
pub fn lookup(map: &HashMap<String, FileState>, path: &Path) -> Option<FileState> {
    if let Some(st) = map.get(path.to_string_lossy().as_ref()) {
        return Some(*st);
    }
    let mut dir = path.parent();
    while let Some(d) = dir {
        if let Some(st) = map.get(&format!("{}/", d.to_string_lossy())) {
            return Some(*st);
        }
        dir = d.parent();
    }
    None
}

/// Read `git status --porcelain -z` output into path → state.
///
/// `-z` keeps every path verbatim between NULs — no shell quoting to guess
/// at. In git's default untracked mode an entirely new folder arrives as one
/// `newdir/` record rather than one per file (cheap on big untracked trees);
/// [`lookup`] answers the files under it. A rename or copy is two records:
/// the new name (which carries the XY code) then the old name bare — the row
/// in the tree shows the new name, so the old is read and dropped.
fn parse_porcelain(root: &Path, raw: &str) -> HashMap<String, FileState> {
    let mut map = HashMap::new();
    let mut after_rename = false;
    for f in raw.split('\0') {
        if f.is_empty() {
            continue;
        }
        if after_rename {
            after_rename = false;
            continue;
        }
        let b = f.as_bytes();
        if b.len() < 4 || b[2] != b' ' {
            continue;
        }
        let (x, y) = (b[0] as char, b[1] as char);
        after_rename = matches!(x, 'R' | 'C');
        let st = match (x, y) {
            ('?', '?') => FileState::Untracked,
            ('U', _) | (_, 'U') => FileState::Unmerged,
            ('A', 'D') => FileState::Deleted,
            ('A', _) | ('C', _) => FileState::Added,
            ('R', _) => FileState::Renamed,
            ('D', _) | (_, 'D') => FileState::Deleted,
            _ => FileState::Modified,
        };
        let p = &f[3..];
        // a folder record keeps its trailing slash: the key marks the whole
        // subtree, and a lookup for a file inside it will hit it via `parent`
        let key = match p.strip_suffix('/') {
            Some(d) => format!("{}/", root.join(d).to_string_lossy()),
            None => root.join(p).to_string_lossy().into_owned(),
        };
        map.insert(key, st);
    }
    map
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

    // ---- what the Explorer asks: what does git think of each file? ----------

    /// The shape of a real git answer, read as written: a work-tree edit,
    /// untracked files, a folder git has never seen (one record for the whole
    /// subtree, which [`lookup`] answers the files under), a staged addition,
    /// a deletion, a name with spaces in it, a conflict, and a rename that
    /// arrives as two records — only the new name may become a row.
    #[test]
    fn parse_reads_the_porcelain_machine_the_way_a_person_reads_it() {
        // assembled from explicit records, because a leading space in a
        // continued string literal is exactly the thing a line wrap hides
        let raw = [
            " M src/top.sv",
            "?? notes.md",
            "?? rtl/new.v",
            "?? brandnew/",
            "A  staged.sv",
            " D gone.v",
            "?? my notes.md",
            "R  renamed.v",
            "old.v",
            "UU merge.sv",
        ]
        .join("\0")
            + "\0";
        let m = parse_porcelain(std::path::Path::new("/repo"), &raw);
        assert_eq!(
            m.get("/repo/src/top.sv").copied(),
            Some(FileState::Modified)
        );
        assert_eq!(m.get("/repo/notes.md").copied(), Some(FileState::Untracked));
        assert_eq!(
            m.get("/repo/rtl/new.v").copied(),
            Some(FileState::Untracked)
        );
        // a folder git has never seen arrives as one record for the subtree;
        // `lookup` answers the files under it, at any depth
        assert_eq!(
            lookup(&m, std::path::Path::new("/repo/brandnew/deep/thing.sv")),
            Some(FileState::Untracked),
            "the new folder's record covers everything inside it"
        );
        assert_eq!(
            lookup(&m, std::path::Path::new("/repo/src/untouched.sv")),
            None,
            "but it is no verdict for a file git saw and said nothing about"
        );
        assert_eq!(m.get("/repo/staged.sv").copied(), Some(FileState::Added));
        assert_eq!(m.get("/repo/gone.v").copied(), Some(FileState::Deleted));
        assert_eq!(
            m.get("/repo/my notes.md").copied(),
            Some(FileState::Untracked)
        );
        assert_eq!(m.get("/repo/renamed.v").copied(), Some(FileState::Renamed));
        assert!(
            !m.contains_key("/repo/old.v"),
            "the pre-rename name has no row to mark"
        );
        assert_eq!(m.get("/repo/merge.sv").copied(), Some(FileState::Unmerged));
    }

    /// A throwaway repo in a temp folder, driven with the real git. The tests
    /// above pin the reading; this one pins that git itself answers in the
    /// shape being read.
    fn temp_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("svgitstat_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .arg("-c")
            .arg("user.name=svboard tests")
            .arg("-c")
            .arg("user.email=tests@svboard.invalid")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn status_tree_answers_for_a_real_repository() {
        let dir = temp_repo("status");
        git(&dir, &["init", "-q"]);
        std::fs::write(dir.join("keep.sv"), "module keep; endmodule\n").unwrap();
        std::fs::write(dir.join("change.sv"), "module change; endmodule\n").unwrap();
        std::fs::write(dir.join("gone.sv"), "module gone; endmodule\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "start"]);
        // every state a row can carry: an edit, a delete, a staged new file,
        // and a new file inside a folder git has never seen
        std::fs::write(
            dir.join("change.sv"),
            "module change; // edited\nendmodule\n",
        )
        .unwrap();
        std::fs::remove_file(dir.join("gone.sv")).unwrap();
        std::fs::create_dir_all(dir.join("newdir")).unwrap();
        std::fs::write(dir.join("newdir/fresh.sv"), "module fresh; endmodule\n").unwrap();
        std::fs::write(dir.join("staged.sv"), "module staged; endmodule\n").unwrap();
        git(&dir, &["add", "staged.sv"]);

        let m = status_tree(&dir).expect("git answers for a repository");
        // the deleted file is not on disk to canonicalise, so compare on
        // strings: the canonical folder plus the name git was seen under,
        // read through `lookup` so a whole-folder record covers its files
        let canon = std::fs::canonicalize(&dir)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let state = |name: &str| lookup(&m, std::path::Path::new(&format!("{canon}/{name}")));
        assert!(state("keep.sv").is_none(), "an untouched file gets no mark");
        assert_eq!(state("change.sv"), Some(FileState::Modified));
        assert_eq!(state("gone.sv"), Some(FileState::Deleted));
        assert_eq!(state("staged.sv"), Some(FileState::Added));
        assert_eq!(
            state("newdir/fresh.sv"),
            Some(FileState::Untracked),
            "a file inside a brand-new folder takes that folder's record"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_rename_reports_the_new_name_to_the_tree() {
        let dir = temp_repo("rename");
        git(&dir, &["init", "-q"]);
        std::fs::write(dir.join("a.sv"), "module a; endmodule\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "start"]);
        git(&dir, &["mv", "a.sv", "b.sv"]);
        let m = status_tree(&dir).expect("git answers");
        assert_eq!(
            m.get(
                &std::fs::canonicalize(dir.join("b.sv"))
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            )
            .copied(),
            Some(FileState::Renamed)
        );
        assert_eq!(m.len(), 1, "the old name of the rename answers no row");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn status_tree_is_none_outside_a_repository() {
        let dir = temp_repo("norepo");
        std::fs::write(dir.join("free.sv"), "module free; endmodule\n").unwrap();
        assert_eq!(status_tree(&dir), None, "no repo — nothing to report");
        std::fs::remove_dir_all(&dir).ok();
    }
}
