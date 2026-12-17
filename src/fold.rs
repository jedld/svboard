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

use crate::editor::Lang;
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
    /// Empty means an identity projection (shown == real; no clone was made).
    real_lines: Vec<String>,
}

impl Projection {
    /// True when nothing is folded: the editor edits the live buffer in place
    /// and offset mapping is the identity.
    pub fn is_identity(&self) -> bool {
        self.real_lines.is_empty()
    }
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
    // Nothing collapsed: the shown buffer is the real one. Skip splitting every
    // line into owned strings and rebuilding the text — the editor edits the
    // original in place when `folded` is empty.
    if folded.is_empty() {
        // Identity: the editor edits the live buffer in place. Do not clone the
        // text into `shown` or split it into `real_lines` — mapping helpers
        // treat an empty `real_lines` as "shown == real".
        let n = char_starts(text).len();
        let shown_line_to_real: Vec<usize> = (1..=n).collect();
        let segs: Vec<Seg> = shown_line_to_real
            .iter()
            .map(|&l| Seg {
                real_line: l,
                fold_end: 0,
            })
            .collect();
        return Projection {
            segs,
            shown: String::new(),
            shown_line_to_real,
            fold_markers: Vec::new(),
            real_lines: Vec::new(),
        };
    }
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
    // Identity projection: shown and real share the same offsets.
    if p.real_lines.is_empty() {
        return shown_idx;
    }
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
///
/// Identity projections (`real_lines` empty) have no stored line table — the
/// caller must use `editor::line_start_index` on the live buffer instead.
pub fn real_line_start(p: &Projection, real_line: usize) -> usize {
    if p.real_lines.is_empty() {
        return 0;
    }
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
    // Identity projection: shown and real share the same offsets.
    if p.real_lines.is_empty() {
        return Some(real_offset);
    }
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
    // Identity projection: the shown buffer *is* the real text.
    if p.real_lines.is_empty() {
        return new_shown.to_string();
    }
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

// -------------------------------------------------------- matching pairs
//
// The editor highlights a pair of related tokens — the `(` the caret is next to and
// the `)` that closes it, or a `begin` and the `end` that belongs to it — so a
// person can see where a block goes without scrolling to find its other half.

/// A pair of related tokens, as half-open char ranges of each half plus the text of
/// each, which is what the hover text and tests read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub open: (usize, usize),
    pub close: (usize, usize),
    pub open_text: String,
    pub close_text: String,
}

/// Words that open a block, with the words that can close them. Deliberately a short
/// list: these are the pairs worth drawing a line between while typing HDL. A closer
/// may serve several openers (`endcase` closes `case`, `casex` and `casez`), and one
/// opener may accept several closers (`fork` ends at `join`, `join_any` or
/// `join_none`).
const PAIRS: &[(&str, &[&str])] = &[
    ("begin", &["end"]),
    ("case", &["endcase"]),
    ("casex", &["endcase"]),
    ("casez", &["endcase"]),
    ("module", &["endmodule"]),
    ("macromodule", &["endmodule"]),
    ("function", &["endfunction"]),
    ("task", &["endtask"]),
    ("generate", &["endgenerate"]),
    ("primitive", &["endprimitive"]),
    ("table", &["endtable"]),
    ("class", &["endclass"]),
    ("interface", &["endinterface"]),
    ("package", &["endpackage"]),
    ("program", &["endprogram"]),
    ("property", &["endproperty"]),
    ("sequence", &["endsequence"]),
    ("fork", &["join", "join_any", "join_none"]),
    ("ifdef", &["endif"]),
    ("ifndef", &["endif"]),
];

/// The closers that belong to an opening word, if it opens anything.
fn closers_of(word: &str) -> Option<&'static [&'static str]> {
    PAIRS.iter().find(|(o, _)| *o == word).map(|(_, c)| *c)
}

/// The openers a closing word could belong to, if it closes anything.
fn openers_of(word: &str) -> Option<Vec<&'static str>> {
    let out: Vec<&'static str> = PAIRS
        .iter()
        .filter(|(_, cs)| cs.iter().any(|c| *c == word))
        .map(|(o, _)| *o)
        .collect();
    (!out.is_empty()).then_some(out)
}

fn is_open_bracket(c: char) -> bool {
    matches!(c, '(' | '[' | '{')
}

fn is_close_bracket(c: char) -> bool {
    matches!(c, ')' | ']' | '}')
}

fn brackets_match(o: char, c: char) -> bool {
    matches!((o, c), ('(', ')') | ('[', ']') | ('{', '}'))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Which positions are real code — not inside a comment or a string literal. The
/// bracket and keyword walks use this so a `(` inside `"(...)"` or a `begin` in a
/// comment does not look like the start of a block.
fn code_mask(chars: &[char], lang: Lang) -> Vec<bool> {
    let n = chars.len();
    let mut m = vec![true; n];
    let mut i = 0usize;
    while i < n {
        let c = chars[i];
        let next = if i + 1 < n { chars[i + 1] } else { '\0' };
        if c == '/' && next == '/' {
            while i < n && chars[i] != '\n' {
                m[i] = false;
                i += 1;
            }
        } else if c == '/' && next == '*' {
            while i < n && !(chars[i] == '*' && i + 1 < n && chars[i + 1] == '/') {
                m[i] = false;
                i += 1;
            }
            // consume the closing `*/` too
            for _ in 0..2 {
                if i < n {
                    m[i] = false;
                    i += 1;
                }
            }
        } else if c == '"' {
            // a string literal: it ends at the closing quote, and Verilog strings do
            // not span lines, so a newline stops the scan as well
            m[i] = false;
            i += 1;
            while i < n && chars[i] != '"' && chars[i] != '\n' {
                if chars[i] == '\\' {
                    m[i] = false;
                    i += 1;
                }
                if i < n {
                    m[i] = false;
                    i += 1;
                }
            }
            if i < n && chars[i] == '"' {
                m[i] = false;
                i += 1;
            }
        } else if c == '#' && lang == Lang::Python {
            while i < n && chars[i] != '\n' {
                m[i] = false;
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    m
}

/// The whole word the position is inside, as a half-open char range.
fn word_range(chars: &[char], code: &[bool], at: usize) -> Option<(usize, usize)> {
    if at >= chars.len() || !code[at] || !is_word_char(chars[at]) {
        return None;
    }
    let mut s = at;
    while s > 0 && code[s - 1] && is_word_char(chars[s - 1]) {
        s -= 1;
    }
    let mut e = at;
    while e + 1 < chars.len() && code[e + 1] && is_word_char(chars[e + 1]) {
        e += 1;
    }
    Some((s, e + 1))
}

fn word_of(chars: &[char], r: (usize, usize)) -> String {
    chars[r.0..r.1].iter().collect()
}

/// The bracket pair a bracket at `at` belongs to. Other kinds of bracket may be
/// nested inside; a closer that does not match what is open is a syntax error, and
/// the honest answer to that is no highlight at all rather than a wrong one.
fn bracket_pair(chars: &[char], code: &[bool], at: usize) -> Option<Pair> {
    let c = chars[at];
    if is_open_bracket(c) {
        let mut open: Vec<char> = vec![c];
        let mut i = at + 1;
        while i < chars.len() {
            if code[i] {
                let x = chars[i];
                if is_open_bracket(x) {
                    open.push(x);
                } else if is_close_bracket(x) {
                    if open.last().is_some_and(|&o| brackets_match(o, x)) {
                        open.pop();
                        if open.is_empty() {
                            return Some(Pair {
                                open: (at, at + 1),
                                close: (i, i + 1),
                                open_text: c.to_string(),
                                close_text: x.to_string(),
                            });
                        }
                    } else {
                        return None;
                    }
                }
            }
            i += 1;
        }
        None
    } else if is_close_bracket(c) {
        let mut close: Vec<char> = vec![c];
        let mut i = at;
        while i > 0 {
            i -= 1;
            if code[i] {
                let x = chars[i];
                if is_close_bracket(x) {
                    close.push(x);
                } else if is_open_bracket(x) {
                    if close.last().is_some_and(|&cc| brackets_match(x, cc)) {
                        close.pop();
                        if close.is_empty() {
                            return Some(Pair {
                                open: (i, i + 1),
                                close: (at, at + 1),
                                open_text: x.to_string(),
                                close_text: c.to_string(),
                            });
                        }
                    } else {
                        return None;
                    }
                }
            }
        }
        None
    } else {
        None
    }
}

/// The keyword pair a word at `at` belongs to: `begin`…`end`, `case`…`endcase`,
/// `module`…`endmodule`, and so on. Nesting of the same keyword is counted, so the
/// `end` of an inner `begin` is not matched to an outer one.
fn keyword_pair(chars: &[char], code: &[bool], at: usize) -> Option<Pair> {
    let (s, e) = word_range(chars, code, at)?;
    let word = word_of(chars, (s, e));
    if let Some(closers) = closers_of(&word) {
        let mut depth = 1usize;
        let mut i = e;
        while i < chars.len() {
            if let Some(w) = word_range(chars, code, i) {
                let wword = word_of(chars, w);
                if wword == word {
                    depth += 1;
                } else if closers.contains(&wword.as_str()) {
                    depth -= 1;
                    if depth == 0 {
                        return Some(Pair {
                            open: (s, e),
                            close: w,
                            open_text: word,
                            close_text: wword,
                        });
                    }
                }
                i = w.1;
            }
            i += 1;
        }
    } else if let Some(openers) = openers_of(&word) {
        let mut depth = 1usize;
        let mut i = s;
        while i > 0 {
            i -= 1;
            if let Some(w) = word_range(chars, code, i) {
                let wword = word_of(chars, w);
                if openers.iter().any(|o| *o == wword) {
                    depth -= 1;
                    if depth == 0 {
                        return Some(Pair {
                            open: w,
                            close: (s, e),
                            open_text: wword,
                            close_text: word.clone(),
                        });
                    }
                } else if wword == word {
                    depth += 1;
                }
                i = w.0;
            }
        }
    }
    None
}

/// What pair the caret is sitting on, if any: the bracket (or block keyword) under
/// the caret, or the one just to its left — which is how a caret drawn *between*
/// `(` and its neighbour still finds the `(`. Returns both halves so the editor can
/// mark them the same way. Nothing is returned for a caret on an ordinary name, and
/// nothing is invented when the other half is missing.
pub fn match_pair(text: &str, lang: Lang, caret: usize) -> Option<Pair> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || chars.len() > 400_000 {
        return None;
    }
    let caret = caret.min(chars.len() - 1);
    let code = code_mask(&chars, lang);
    // a caret is drawn between two characters: try the one to the right, then the one
    // to the left, so `begin|` and `|begin` both answer
    let mut spots = vec![caret];
    if caret > 0 {
        spots.push(caret - 1);
    }
    for at in &spots {
        if code[*at] && (is_open_bracket(chars[*at]) || is_close_bracket(chars[*at])) {
            if let Some(p) = bracket_pair(&chars, &code, *at) {
                return Some(p);
            }
        }
    }
    if lang == Lang::Verilog {
        for at in &spots {
            if let Some(p) = keyword_pair(&chars, &code, *at) {
                return Some(p);
            }
        }
    }
    None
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
        assert!(
            p.shown.is_empty(),
            "identity path must not clone the buffer"
        );
        assert!(p.real_lines.is_empty());
        assert_eq!(p.shown_line_to_real, vec![1, 2, 3]);
        assert_eq!(caret_to_real(&p, 7), 7);
        assert_eq!(caret_real_to_shown(&p, 7), Some(7));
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

    #[test]
    fn a_bracket_under_the_caret_finds_its_own_pair_not_a_nested_one() {
        let src = "assign y = (a & (b | c));";
        // the caret is just inside the inner pair
        let inner = src.find("(b | c)").unwrap();
        let p = match_pair(src, Lang::Verilog, inner + 1).expect("inner pair");
        assert_eq!(p.open, (inner, inner + 1));
        assert_eq!(p.close_text, ")");
        assert_eq!(&src[p.close.0..p.close.1], ")");
        // and on the outer `(` it matches the outer `)`, past the nested pair
        let outer = src.find("(a &").unwrap();
        let p = match_pair(src, Lang::Verilog, outer).expect("outer pair");
        assert_eq!(p.open, (outer, outer + 1));
        assert_eq!(p.close.0, src.len() - 2, "the last `)` of the expression");

        // a different kind nested inside does not steal the match
        let src = "x = foo(a[0]);";
        let o = src.find("(a").unwrap();
        let p = match_pair(src, Lang::Verilog, o + 1).expect("the call parens");
        assert_eq!(&src[p.open.0..p.open.1], "(");
        assert_eq!(&src[p.close.0..p.close.1], ")");
    }

    #[test]
    fn a_bracket_in_a_string_or_comment_is_not_a_pair_to_match() {
        let src = "initial $display(\"(\");\n// (";
        let in_string = src.find("(\")").unwrap();
        assert!(
            match_pair(src, Lang::Verilog, in_string).is_none(),
            "the `(` inside the string literal is text, not a bracket"
        );
        let in_comment = src.rfind('(').unwrap();
        assert!(
            match_pair(src, Lang::Verilog, in_comment).is_none(),
            "the `(` in the comment is not code either"
        );
    }

    #[test]
    fn begin_and_end_match_each_other_and_nesting_stays_straight() {
        let src = "always begin\n a;\n begin\n b;\n end\nend";
        let outer_begin = src.find("begin").unwrap();
        let inner_begin = src.rfind("begin").unwrap();
        let inner_end = src
            .rfind("end\nend")
            .expect("the inner end sits just above the outer one");
        let outer_end = src.rfind("end").unwrap();

        // the last `end` belongs to the first `begin`
        let p = match_pair(src, Lang::Verilog, outer_end + 1).expect("the outer end's begin");
        assert_eq!(p.open, (outer_begin, outer_begin + 5), "the pair it closes");
        assert_eq!(p.open_text, "begin");
        assert_eq!(p.close_text, "end");

        // and the inner `begin` does not reach past the `end` that closes it
        let p = match_pair(src, Lang::Verilog, inner_begin + 2).expect("the inner begin's end");
        assert_eq!(p.open, (inner_begin, inner_begin + 5));
        assert_eq!(
            p.close.0, inner_end,
            "the first `end` it sees, not the outer one"
        );
    }

    #[test]
    fn block_keywords_match_their_own_closing_word() {
        let src = "module m;\n case (s)\n 1: a;\n endcase\nendmodule";
        let case_at = src.find("case (").unwrap();
        let p = match_pair(src, Lang::Verilog, case_at + 2).expect("case/endcase");
        assert_eq!(p.open_text, "case");
        assert_eq!(p.close_text, "endcase");
        assert_eq!(&src[p.close.0..p.close.1], "endcase");

        let mod_at = src.find("module m").unwrap();
        let p = match_pair(src, Lang::Verilog, mod_at + 3).expect("module/endmodule");
        assert_eq!(p.open_text, "module");
        assert_eq!(
            p.close_text, "endmodule",
            "the word `endmodule` is not `end`"
        );
    }

    #[test]
    fn an_unmatched_or_ordinary_word_gives_nothing() {
        let src = "assign y = a;";
        assert!(match_pair(src, Lang::Verilog, src.find('y').unwrap()).is_none());
        let src = "always begin\n a;";
        let b = src.find("begin").unwrap();
        assert!(
            match_pair(src, Lang::Verilog, b + 1).is_none(),
            "a `begin` with no `end` is not matched to anything"
        );
        // the same word means nothing in another language
        assert!(
            match_pair("begin = 1\nend = 2\n", Lang::Python, 1).is_none(),
            "python has no begin/end blocks to connect"
        );
    }

    #[test]
    fn a_caret_between_a_word_and_its_neighbour_still_finds_the_word() {
        let src = "begin a; end";
        // caret just after `begin`
        let p = match_pair(src, Lang::Verilog, 5).expect("caret after the word");
        assert_eq!(p.open, (0, 5));
        // caret just inside `end`, whose range is (9, 12)
        let p = match_pair(src, Lang::Verilog, 11).expect("caret inside the closing word");
        assert_eq!(p.close, (9, 12));
        assert_eq!(p.open_text, "begin");
    }
}
