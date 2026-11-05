//! Pure folding model for the editor.
//!
//! True folding hides whole source regions (a `begin…end` block, an indented
//! Python `def`). egui's `TextEdit::multiline` cannot hide lines, so the editor
//! renders a *projection* of the buffer in which the body of every collapsed
//! region is omitted, and turns egui's edits back into the real buffer through
//! the line-segment model below.
//!
//! A projection is a flat list of **segments**, one per visible line, each tied
//! to a real line; a fold-header segment additionally records the real line its
//! (hidden) body ends on, so the body can be re-inserted verbatim on write-back.
//! Everything is plain data so the correctness-critical parts — projection,
//! caret mapping and write-back — are unit tested without the GUI. When the
//! folded set is empty the projection equals the buffer and write-back is the
//! identity, so unfolded editing is byte-for-byte unchanged.

pub use crate::index::{Region, fold_regions};
use std::collections::{BTreeSet, HashMap};

/// A visible line in a projection, tied to a real (1-based) line. `fold_end` is
/// the real line the hidden body ends on when this line is a collapsed header
/// (0 when the line is not a collapsed fold).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seg {
    pub real_line: usize,
    pub fold_end: usize,
}

/// A built projection: what the TextEdit shows plus the maps back to real text.
#[derive(Clone, Debug)]
pub struct Projection {
    pub segs: Vec<Seg>,
    /// The string shown in the TextEdit.
    pub shown: String,
    /// Per shown line: its real 1-based line.
    pub shown_line_to_real: Vec<usize>,
    /// `(shown_line_1based, real_header_line_1based, hidden_line_count)` for
    /// each collapsed header, used to draw a gutter chevron.
    pub fold_markers: Vec<(usize, usize, usize)>,
    /// Real text's line contents, 1-based (index 0 unused), for body re-insert.
    real_lines: Vec<String>,
}

/// 1-based char starts of each logical line of `text`.
pub fn char_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0usize];
    for (ci, c) in text.chars().enumerate() {
        if c == '\n' {
            v.push(ci + 1);
        }
    }
    v
}

/// The lines of `text` as strings, 1-based (index 0 is a placeholder).
pub fn real_lines(text: &str) -> Vec<String> {
    let cs = char_starts(text);
    let chars: Vec<char> = text.chars().collect();
    let total = cs.len();
    let mut out = vec![String::new()];
    for l in 1..=total {
        let start = cs[l - 1];
        let end = if l < total { cs[l] - 1 } else { chars.len() };
        out.push(chars[start..end].iter().collect());
    }
    out
}

/// Build the projection for `text`, given foldable `regions` and the set of
/// real **header lines** the user collapsed.
pub fn project(text: &str, regions: &[Region], folded: &BTreeSet<usize>) -> Projection {
    let end_for_start: HashMap<usize, usize> = regions.iter().map(|r| (r.start, r.end)).collect();
    let rl = real_lines(text);
    let total = rl.len() - 1;

    let mut segs: Vec<Seg> = Vec::new();
    let mut l = 1usize;
    while l <= total {
        let fold_end = end_for_start
            .get(&l)
            .copied()
            .filter(|&e| e > l && folded.contains(&l))
            .unwrap_or(0);
        segs.push(Seg {
            real_line: l,
            fold_end,
        });
        if fold_end > l {
            l = fold_end + 1;
        } else {
            l += 1;
        }
    }

    let shown_line_to_real: Vec<usize> = segs.iter().map(|s| s.real_line).collect();
    let fold_markers: Vec<(usize, usize, usize)> = segs
        .iter()
        .enumerate()
        .filter(|(_, s)| s.fold_end > s.real_line)
        .map(|(i, s)| (i + 1, s.real_line, s.fold_end - s.real_line))
        .collect();

    let shown = shown_from_segs(text, &rl, &segs);
    Projection {
        segs,
        shown,
        shown_line_to_real,
        fold_markers,
        real_lines: rl,
    }
}

/// Concatenate the visible line contents for `segs` (real text `rl`, 1-based).
fn shown_from_segs(_text: &str, rl: &[String], segs: &[Seg]) -> String {
    let mut s = String::new();
    for (i, seg) in segs.iter().enumerate() {
        s.push_str(&rl[seg.real_line]);
        if i + 1 < segs.len() {
            s.push('\n');
        }
    }
    s
}

/// The projection's shown string for a given (possibly edited) list of shown
/// line strings — used when egui hands back a changed buffer.
pub fn shown_text(lines: &[String]) -> String {
    let mut s = String::new();
    for (i, l) in lines.iter().enumerate() {
        s.push_str(l);
        if i + 1 < lines.len() {
            s.push('\n');
        }
    }
    s
}

/// Map a shown caret char offset to a real char offset.
pub fn caret_to_real(p: &Projection, shown_idx: usize) -> usize {
    // shown_idx counts chars in `p.shown`; find the shown line and column,
    // translate the line, sum lengths of preceding real visible lines + col.
    let shown_chars: Vec<char> = p.shown.chars().collect();
    // number of the shown line containing shown_idx
    let mut line = 0usize;
    let mut col = 0usize;
    let mut acc = 0usize;
    let shown_lines: Vec<String> = p.shown.split('\n').map(|s| s.to_string()).collect();
    for (i, sl) in shown_lines.iter().enumerate() {
        let len = sl.chars().count();
        if shown_idx <= acc + len {
            line = i;
            col = shown_idx - acc;
            break;
        }
        acc += len + 1;
    }
    let _ = shown_chars;
    let real_line = p.shown_line_to_real.get(line).copied().unwrap_or(1);
    // sum char lengths of ALL real lines before real_line (+1 newline each),
    // including hidden body lines, so the offset lands in real coordinates.
    let mut base = 0usize;
    for l in 1..real_line {
        base += p.real_lines[l].chars().count() + 1;
    }
    base + col
}

/// Real char offset of the start of a real line (1-based), summing all real
/// lines before it. Out-of-range lines clamp to the buffer end.
pub fn real_line_start(p: &Projection, real_line: usize) -> usize {
    let total = p.real_lines.len() - 1;
    let l = real_line.clamp(1, total);
    let mut base = 0usize;
    for i in 1..l {
        base += p.real_lines[i].chars().count() + 1;
    }
    base
}

/// The 1-based shown line corresponding to a real line, or None when that real
/// line is inside a collapsed body (hidden).
pub fn shown_line_for_real(p: &Projection, real_line: usize) -> Option<usize> {
    p.segs
        .iter()
        .position(|s| s.real_line == real_line)
        .map(|i| i + 1)
}

/// Char offset (into `p.shown`) of the start of a 1-based shown line.
pub fn shown_offset_for_line(p: &Projection, shown_line_1based: usize) -> usize {
    let mut off = 0usize;
    for (i, sl) in p.shown.split('\n').enumerate().take(shown_line_1based - 1) {
        off += sl.chars().count() + 1;
        let _ = i;
    }
    off
}

/// Real char offset for a caret that sits at a (real line, 0-based column) —
/// used when translating find matches / scroll targets that are computed in
/// real coordinates into TextEdit (shown) coordinates. Returns None if the real
/// line is hidden.
pub fn caret_real_to_shown(p: &Projection, real_offset: usize) -> Option<usize> {
    // which real line holds real_offset?
    let mut rl = 1usize;
    let mut base = 0usize;
    for (l, line) in p.real_lines.iter().enumerate().skip(1) {
        let len = line.chars().count() + 1; // incl newline
        if real_offset < base + len {
            rl = l;
            break;
        }
        base += len;
        rl = l;
    }
    let col = real_offset.saturating_sub(base);
    let shown_line = shown_line_for_real(p, rl)?;
    Some(shown_offset_for_line(p, shown_line) + col)
}

/// Turn an egui edit of the shown buffer (`old_shown` → `new_shown`) back into
/// the real text, preserving the bodies of collapsed regions. Aligns old shown
/// segments to the new shown lines with an LCS over their text, then emits the
/// new lines, re-inserting each matched header's hidden body verbatim.
pub fn write_back(p: &Projection, new_shown: &str) -> String {
    let rl = &p.real_lines;
    let old_lines: Vec<String> = p.shown.split('\n').map(|s| s.to_string()).collect();
    let new_lines: Vec<String> = new_shown.split('\n').map(|s| s.to_string()).collect();
    let m = p.segs.len();
    let n = new_lines.len();

    // LCS table over (old segment display text) vs (new line text).
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if old_lines[i] == new_lines[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut out: Vec<String> = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if old_lines[i] == new_lines[j] {
            // keep (possibly edited) header/line, then re-insert its hidden body
            out.push(new_lines[j].clone());
            if p.segs[i].fold_end > p.segs[i].real_line {
                for hl in p.segs[i].real_line + 1..=p.segs[i].fold_end {
                    out.push(rl[hl].clone());
                }
            }
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            // old visible line deleted (its body, if any, deleted with it)
            i += 1;
        } else {
            // new line inserted
            out.push(new_lines[j].clone());
            j += 1;
        }
    }
    while j < n {
        out.push(new_lines[j].clone());
        j += 1;
    }
    // A trailing empty line is already part of `out` (it is a real/visible line
    // in the model), so shown_text reproduces the buffer's trailing newline.
    shown_text(&out)
}

/// Toggle folding of the region starting on `real_header_line`. Returns the new
/// folded state. `regions` decide whether the line is foldable at all.
pub fn toggle(folded: &mut BTreeSet<usize>, regions: &[Region], real_header_line: usize) -> bool {
    let foldable = regions
        .iter()
        .any(|r| r.start == real_header_line && r.end > real_header_line);
    if !foldable {
        return folded.contains(&real_header_line);
    }
    if folded.contains(&real_header_line) {
        folded.remove(&real_header_line);
        false
    } else {
        folded.insert(real_header_line);
        true
    }
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Lang;

    fn r(text: &str, lang: Lang) -> Vec<Region> {
        fold_regions(text, lang)
    }

    #[test]
    fn empty_fold_is_identity_projection() {
        let src = "line1\nline2\nline3";
        let p = project(src, &[], &BTreeSet::new());
        assert_eq!(p.shown, src);
        assert_eq!(p.shown_line_to_real, vec![1, 2, 3]);
    }

    #[test]
    fn collapse_verilog_begin_hides_body() {
        let src = "module m;\n  begin\n    a;\n    b;\n  end\nendmodule";
        let reg = r(src, Lang::Verilog);
        let mut folded = BTreeSet::new();
        folded.insert(2); // collapse the begin block (header line 2)
        let p = project(src, &reg, &folded);
        // VS Code semantics: the header (`begin`) stays, its whole body *and*
        // the closing `end` are hidden.
        assert_eq!(p.shown, "module m;\n  begin\nendmodule");
        assert_eq!(p.fold_markers, vec![(2, 2, 3)]); // shown 2, header 2, 3 hidden
        // caret on shown line 3 ("endmodule") → real line 6
        let shown_idx = p.shown.find("endmodule").unwrap();
        let real_idx = caret_to_real(&p, shown_idx);
        assert_eq!(&src[real_idx..real_idx + 9], "endmodule");
    }

    #[test]
    fn write_back_edit_header_keeps_hidden_body() {
        let src = "module m;\n  begin\n    a;\n    b;\n  end\nendmodule";
        let reg = r(src, Lang::Verilog);
        let mut folded = BTreeSet::new();
        folded.insert(2);
        let p = project(src, &reg, &folded);
        let new_shown = p.shown.replace("module m;", "module m(x);");
        let out = write_back(&p, &new_shown);
        assert!(out.contains("module m(x);"), "{out}");
        assert!(out.contains("    a;\n    b;"), "hidden body lost: {out}");
        assert!(out.trim_end().ends_with("endmodule"));
    }

    #[test]
    fn write_back_insert_line_keeps_hidden_body() {
        // Inserting a visible line into a collapsed block must never lose the
        // hidden body. Exact placement is intentionally not asserted.
        let src = "module m;\n  begin\n    a;\n  end\nendmodule";
        let reg = r(src, Lang::Verilog);
        let mut folded = BTreeSet::new();
        folded.insert(2);
        let p = project(src, &reg, &folded);
        let new_shown = p.shown.replace("  begin\n", "  begin\n  // note\n");
        let out = write_back(&p, &new_shown);
        assert!(out.contains("  // note"), "inserted line lost: {out}");
        assert!(out.contains("    a;"), "hidden body lost: {out}");
        assert!(out.contains("  begin"), "header lost: {out}");
    }

    #[test]
    fn write_back_deleting_fold_header_removes_whole_block() {
        let src = "x\n  begin\n    a;\n  end\ny";
        let reg = r(src, Lang::Verilog);
        let mut folded = BTreeSet::new();
        folded.insert(2);
        let p = project(src, &reg, &folded);
        // delete the visible "begin" line in the shown buffer
        let new_shown = p.shown.replace("  begin\n", "");
        let out = write_back(&p, &new_shown);
        // whole folded block (begin..end) is gone
        assert!(!out.contains("begin"), "{out}");
        assert!(!out.contains("    a;"), "{out}");
        assert!(out.contains("x") && out.contains("y"));
    }

    #[test]
    fn write_back_unfolded_identity() {
        let src = "a\nb\nc";
        let p = project(src, &[], &BTreeSet::new());
        let out = write_back(&p, "a\nB\nc");
        assert_eq!(out, "a\nB\nc");
    }

    #[test]
    fn toggle_foldable_only() {
        let src = "module m;\nendmodule";
        let reg = r(src, Lang::Verilog);
        let mut folded = BTreeSet::new();
        assert!(toggle(&mut folded, &reg, 1)); // module folds
        assert!(!toggle(&mut folded, &reg, 1)); // toggled back
        assert!(!toggle(&mut folded, &reg, 2)); // endmodule not foldable
    }
}
