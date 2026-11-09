//! Text search across the project, one folder, or the open files.
//!
//! The engine is deliberately separate from the panel that draws it: a query is
//! compiled into a matcher, a matcher is run over a list of sources, and the result
//! is data. That is what makes the interesting decisions — what a whole word means,
//! which files a glob covers, what a preview shows when a 4 000-character line
//! matches at its far end — testable without a window.
//!
//! The pattern language is `regex`'s. A hand-rolled matcher is the one part of a
//! search box that cannot be trusted: backtracking goes quadratic or worse on a
//! pattern someone typed by accident, and case folding stops being correct outside
//! ASCII. The `regex` crate is linear time, unicode aware, and says what is wrong
//! with a pattern in a sentence a person can act on.
//!
//! Offsets come in two kinds and both are on purpose. `Hit.col` counts *characters*
//! because that is what a person reading a row means; the range handed to the editor
//! is in *bytes* because that is what the editor's selection, folding and caret code
//! already use everywhere else.

use crate::files;
use regex::{Regex, RegexBuilder};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Files one search will look at. The cap exists so a stray search cannot turn into
/// a filesystem tour of a vendor tree; going past it is reported, not hidden.
pub const MAX_FILES: usize = 3_000;
/// A single file bigger than this is skipped: source files are kilobytes, and the
/// 1 MiB ones are generated — which is worth telling the person rather than silently
/// spending a second reading.
pub const MAX_FILE_BYTES: u64 = 1 << 20;
/// Total matches collected. A query that reaches this is either a mistake (`a`) or
/// the start of a refactor; in both cases the count matters more than match 2 001.
pub const MAX_HITS: usize = 2_000;
/// Matches collected from one file before moving on to the next file.
pub const MAX_PER_FILE: usize = 200;
/// Directory depth the walk descends to — deeper than the declaration index, because
/// "search everything" legitimately means the `ip/` tree three levels down.
pub const MAX_DEPTH: usize = 24;
/// How much of a matching line a result row shows, in characters.
pub const PREVIEW_CHARS: usize = 150;
/// NUL bytes are looked for in this many leading bytes to decide a file is binary.
const SNIFF: usize = 8 * 1024;

/// The caps, as data rather than constants, so a test can ask for a small search and
/// still exercise the "we stopped early" path without building 3 000 files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub max_files: usize,
    pub max_bytes: u64,
    pub max_hits: usize,
    pub max_per_file: usize,
    pub depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_files: MAX_FILES,
            max_bytes: MAX_FILE_BYTES,
            max_hits: MAX_HITS,
            max_per_file: MAX_PER_FILE,
            depth: MAX_DEPTH,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// The query is text: regex metacharacters mean themselves.
    Plain,
    /// The query is a pattern: groups, alternation, classes, repetitions.
    Regex,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub text: String,
    pub mode: Mode,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// Comma/space separated globs; empty means everything the scope covers.
    pub include: String,
    pub exclude: String,
}

impl Default for Query {
    fn default() -> Self {
        Query {
            text: String::new(),
            mode: Mode::Plain,
            case_sensitive: false,
            whole_word: false,
            include: String::new(),
            exclude: String::new(),
        }
    }
}

impl Query {
    pub fn blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

fn is_word_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// The pattern actually compiled, given what was asked for. Public so a test — and
/// the panel's hover text — can see the decision instead of inferring it from a
/// result count.
///
/// Whole word adds `\b` only at an end where the query has a word character there:
/// `\b` beside a `+` or a `(` can never match, so applying it blindly would make a
/// symbolic query silently return nothing. This is what `grep -w` does.
pub fn pattern(text: &str, mode: Mode, whole_word: bool) -> String {
    let body = if mode == Mode::Regex {
        // the group keeps an alternation like `a|b` inside the boundaries
        format!("(?:{text})")
    } else {
        regex::escape(text)
    };
    if !whole_word {
        return body;
    }
    let head = text.chars().next().is_some_and(is_word_char);
    let tail = text.chars().next_back().is_some_and(is_word_char);
    let mut out = String::new();
    if head {
        out.push_str(r"\b");
    }
    out.push_str(&body);
    if tail {
        out.push_str(r"\b");
    }
    out
}

/// A compiled query. Building it is the only step that can fail, and the message is
/// the regex crate's, which names the position that is wrong.
#[derive(Debug)]
pub struct Matcher {
    re: Regex,
}

impl Matcher {
    pub fn build(q: &Query) -> Result<Matcher, String> {
        let pat = pattern(&q.text, q.mode, q.whole_word);
        RegexBuilder::new(&pat)
            .case_insensitive(!q.case_sensitive)
            .build()
            .map(|re| Matcher { re })
            .map_err(|e| e.to_string().replace('\n', " "))
    }

    /// Byte ranges of every match, in order.
    pub fn find(&self, text: &str) -> Vec<(usize, usize)> {
        self.re
            .find_iter(text)
            .map(|m| (m.start(), m.end()))
            .collect()
    }

    /// What was compiled, for hover text: "whole word" and "regex" should be
    /// checkable without deducing them from how many results came back.
    pub fn source(&self) -> &str {
        self.re.as_str()
    }
}

// ------------------------------------------------------------------- globs

/// Split an include/exclude field into patterns. Comma, space and newline all work,
/// because people type short lists and paste long ones.
pub fn globs(spec: &str) -> Vec<String> {
    // not a plain split: a `,` inside `{sv,v}` is part of the pattern, and splitting
    // there would turn one choice into two broken ones
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    for c in spec.chars() {
        match c {
            '{' => {
                depth += 1;
                cur.push(c);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                cur.push(c);
            }
            ',' | ' ' | '\n' | '\t' if depth == 0 => {
                push_glob(&mut out, &cur);
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    push_glob(&mut out, &cur);
    out
}

fn push_glob(out: &mut Vec<String>, s: &str) {
    let s = s.trim();
    if !s.is_empty() {
        out.push(s.strip_prefix("./").unwrap_or(s).to_string());
    }
}

/// Translate one glob into regex source: `*` and `?` stay inside one path element,
/// `**` crosses them, `{a,b}` is a choice, a trailing `/` means "inside here", and
/// everything else is itself. Anchored at both ends, so `*.sv` means the Verilog
/// files rather than anything with `.sv` somewhere in it.
fn glob_source(pat: &str) -> String {
    let chars: Vec<char> = pat.chars().collect();
    let mut out = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                let double = i + 1 < chars.len() && chars[i + 1] == '*';
                if double {
                    // `**/x` also matches a file at the root, so the segment is optional
                    if i + 2 < chars.len() && chars[i + 2] == '/' {
                        out.push_str("(?:.*/)?");
                        i += 3;
                        continue;
                    }
                    out.push_str(".*");
                    i += 2;
                    continue;
                }
                out.push_str("[^/]*");
                i += 1;
            }
            '?' => {
                out.push_str("[^/]");
                i += 1;
            }
            '{' => {
                let end = chars[i..]
                    .iter()
                    .position(|c| *c == '}')
                    .map(|p| p + i)
                    .unwrap_or(chars.len() - 1);
                let inner: String = chars[i + 1..end].iter().collect();
                let parts: Vec<String> = inner
                    .split(',')
                    .map(|p| {
                        glob_source(p)
                            .trim_start_matches('^')
                            .trim_end_matches('$')
                            .to_string()
                    })
                    .collect();
                out.push_str(&format!("(?:{})", parts.join("|")));
                i = end + 1;
            }
            '/' if i + 1 == chars.len() => {
                out.push_str("/.*");
                i += 1;
            }
            c => {
                if "\\.$+()[]{}|^*?".contains(c) {
                    out.push('\\');
                }
                out.push(c);
                i += 1;
            }
        }
    }
    out.push('$');
    out
}

#[derive(Default, Clone, Debug)]
pub struct Globs {
    pats: Vec<(String, Regex)>,
}

impl Globs {
    pub fn parse(spec: &str, case_sensitive: bool) -> Globs {
        let mut pats = Vec::new();
        for g in globs(spec) {
            if let Ok(re) = RegexBuilder::new(&glob_source(&g))
                .case_insensitive(!case_sensitive)
                .build()
            {
                pats.push((g, re));
            }
            // a pattern that cannot compile is dropped, and `dropped` counts it:
            // searching a narrower set than was asked for has to be sayable
        }
        Globs { pats }
    }

    pub fn empty(&self) -> bool {
        self.pats.is_empty()
    }

    /// Patterns written that are being ignored, so the panel can say so rather than
    /// quietly searching less.
    pub fn dropped(&self, spec: &str) -> usize {
        globs(spec).len().saturating_sub(self.pats.len())
    }

    /// `rel` is the path relative to the search root, `/` separated. A pattern with
    /// no `/` is also tried against the file name, which is how `*.sv` and `counter*`
    /// read the way they look.
    pub fn matches(&self, rel: &str) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        self.pats
            .iter()
            .any(|(_, re)| re.is_match(rel) || re.is_match(name))
    }
}

/// Extensions that are almost certainly not text, skipped before reading: a 40 MB
/// bitstream is not what "search for `rst`" means. Anything else is sniffed for a
/// NUL byte instead, which catches the rest.
const BINARY_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "tga", "pnm", "tif", "tiff", "rgba", "rgb",
    "pdf", "zip", "gz", "bz2", "xz", "tar", "7z", "o", "a", "so", "d", "bit", "bin", "elf", "exe",
    "dll", "dylib", "woff", "woff2", "ttf", "otf", "mp3", "mp4", "wav", "ogg", "pyc",
];

pub fn looks_binary_name(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    match name.rsplit_once('.') {
        Some((_, ext)) => BINARY_EXTS.contains(&ext.to_lowercase().as_str()),
        None => false,
    }
}

pub fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The files a scope covers, honouring include/exclude. The flag says the walk hit
/// the file cap, which is a different "not everything" from a filter doing it.
pub fn candidates(root: &Path, q: &Query, lim: &Limits) -> (Vec<PathBuf>, bool) {
    let inc = Globs::parse(&q.include, q.case_sensitive);
    let exc = Globs::parse(&q.exclude, q.case_sensitive);
    let root = root.to_path_buf();
    let mut found = files::walk_under(&root, lim.max_files + 1, lim.depth, &mut |p| {
        let rel = rel_of(&root, p);
        if looks_binary_name(&rel) {
            return false;
        }
        if exc.matches(&rel) {
            return false;
        }
        inc.empty() || inc.matches(&rel)
    });
    let more = found.len() > lim.max_files;
    if more {
        found.truncate(lim.max_files);
    }
    (found, more)
}

/// A place to search: where it is, what to call it, and whether the editor's unsaved
/// text is what should be searched rather than the bytes on disk. Searching what is
/// on screen matters here because the app edits the design and runs it in the same
/// window — a search that ignored unsaved text would hide the very thing being
/// debugged.
#[derive(Clone, Debug)]
pub struct Source {
    pub path: PathBuf,
    pub rel: String,
    pub buffer: Option<String>,
}

/// Every file under `root` that the query's filters allow, with any unsaved buffer
/// attached to it. `buffers` is keyed by path, the same key the editor uses.
pub fn sources_in(
    root: &Path,
    q: &Query,
    lim: &Limits,
    buffers: &BTreeMap<String, String>,
) -> (Vec<Source>, bool) {
    let (paths, more) = candidates(root, q, lim);
    let mut out: Vec<Source> = Vec::with_capacity(paths.len());
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for p in paths {
        seen.insert(p.clone());
        let key = p.to_string_lossy().to_string();
        out.push(Source {
            rel: rel_of(root, &p),
            buffer: buffers.get(&key).cloned(),
            path: p,
        });
    }
    // an unsaved *new* file is not on disk yet, so the walk cannot find it — but its
    // text is real and it is open, which is exactly when search must cover it
    for (key, text) in buffers {
        let p = PathBuf::from(key);
        if !seen.contains(&p) && p.starts_with(root) {
            let rel = rel_of(root, &p);
            if (q.include.is_empty() || Globs::parse(&q.include, q.case_sensitive).matches(&rel))
                && (q.exclude.is_empty()
                    || !Globs::parse(&q.exclude, q.case_sensitive).matches(&rel))
            {
                out.push(Source {
                    path: p,
                    rel,
                    buffer: Some(text.clone()),
                });
            }
        }
    }
    (out, more)
}

/// A scope made of specific paths instead of a folder walk — the open tabs, the
/// design's own sources. `root` is only used to shorten the labels.
pub fn sources_for(
    root: Option<&Path>,
    paths: &[String],
    buffers: &BTreeMap<String, String>,
) -> Vec<Source> {
    paths
        .iter()
        .map(|p| {
            let path = PathBuf::from(p);
            let rel = match root {
                Some(r) => rel_of(r, &path),
                None => path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.clone()),
            };
            Source {
                buffer: buffers.get(p).cloned(),
                path,
                rel,
            }
        })
        .collect()
}

/// One match. `line` and `col` are 1-based and `col` counts characters; `chars` and
/// `bytes` are the width of the match in each, because previews need the first and
/// the editor needs the second. `preview` is the window of the line the row shows,
/// and `hl` the highlighted range inside that window, in characters.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub line: usize,
    pub col: usize,
    pub chars: usize,
    pub bytes: usize,
    pub preview: String,
    pub hl: (usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileHits {
    pub path: String,
    /// Path relative to the search root, shown dim after the file name.
    pub rel: String,
    /// True when this row came from the editor's unsaved text, not from disk.
    pub unsaved: bool,
    pub hits: Vec<Hit>,
    /// More matches existed in this file than were collected.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Report {
    pub files: Vec<FileHits>,
    pub total: usize,
    /// Files whose text was searched.
    pub searched: usize,
    /// Files skipped: binary, over the size cap, or unreadable.
    pub skipped: usize,
    /// The walk stopped at the file cap.
    pub more_files: bool,
    /// The match cap was reached.
    pub more_hits: bool,
    /// A pattern that would not compile — shown instead of results.
    pub error: Option<String>,
    pub ms: u128,
}

impl Report {
    /// One line for the panel header: what was found, and what was not looked at.
    pub fn summary(&self) -> String {
        if let Some(e) = &self.error {
            return format!("bad pattern: {e}");
        }
        if self.files.is_empty() {
            return if self.searched == 0 {
                "nothing to search".to_string()
            } else {
                format!(
                    "no matches in {} {}",
                    self.searched,
                    if self.searched == 1 { "file" } else { "files" }
                )
            };
        }
        let mut s = format!(
            "{} {} in {} {}",
            self.total,
            if self.total == 1 { "match" } else { "matches" },
            self.files.len(),
            if self.files.len() == 1 {
                "file"
            } else {
                "files"
            }
        );
        if self.more_hits {
            s += &format!(" (the first {})", MAX_HITS);
        }
        if self.more_files {
            s += &format!(" — the first {} files only", MAX_FILES);
        }
        if self.skipped > 0 {
            s += &format!(" ({} skipped)", self.skipped);
        }
        s
    }

    /// Fold another pass into this one. A search runs in chunks on a worker thread so
    /// it can be cancelled between them, and the chunks have to come back together
    /// without the counts drifting from the list.
    pub fn merge(&mut self, mut other: Report) {
        self.files.append(&mut other.files);
        self.total += other.total;
        self.searched += other.searched;
        self.skipped += other.skipped;
        self.more_files |= other.more_files;
        self.more_hits |= other.more_hits;
        if self.error.is_none() {
            self.error = other.error;
        }
        self.ms += other.ms;
    }

    /// Flat `(file index, hit index)` pairs, in display order: what Enter cycles
    /// through, and what the board's match counter shares.
    pub fn order(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::with_capacity(self.total);
        for (fi, f) in self.files.iter().enumerate() {
            for hi in 0..f.hits.len() {
                out.push((fi, hi));
            }
        }
        out
    }
}

/// The visible window of a matching line: the line trimmed of indentation (unless
/// the match *is* in that indentation), cut to `PREVIEW_CHARS` around the match, and
/// the highlight inside the result. Ellipses are part of the returned text, and the
/// highlight is past them.
fn preview(line: &str, m: (usize, usize)) -> (String, (usize, usize), usize) {
    let body = line.strip_suffix('\r').unwrap_or(line);
    let lead = body.len() - body.trim_start_matches([' ', '\t']).len();
    let tail_ws = body.len() - body.trim_end_matches([' ', '\t']).len();
    // trimming the indentation is what makes a deep `always_ff` block readable in a
    // narrow panel; a match inside that indentation has to keep it instead
    let (base, off) = if m.0 >= lead && m.1 <= body.len().saturating_sub(tail_ws) {
        (&body[lead..body.len() - tail_ws], lead)
    } else {
        (body, 0)
    };
    let (m0, m1) = (m.0 - off, m.1 - off);
    let c0 = base[..m0].chars().count();
    let cw = base[m0..m1].chars().count();
    let chars: Vec<char> = base.chars().collect();
    let total = chars.len();
    if total <= PREVIEW_CHARS {
        return (base.to_string(), (c0, c0 + cw), cw);
    }
    // keep the match in view: it starts a third of the way in when it can, so there
    // is context before it, and never further right than the window allows
    let match_end = (c0 + cw).min(total);
    let end = (match_end + PREVIEW_CHARS / 3).min(total).max(match_end);
    let start = end.saturating_sub(PREVIEW_CHARS).min(c0);
    let mut out = String::new();
    let pre = usize::from(start > 0);
    if start > 0 {
        out.push('…');
    }
    out.extend(chars[start..end].iter());
    if end < total {
        out.push('…');
    }
    (out, (pre + c0 - start, pre + c0 - start + cw), cw)
}

/// Search each source. This decides nothing about scope — it is given the list and
/// reads it.
pub fn search(m: &Matcher, sources: &[Source], lim: &Limits) -> Report {
    let start = std::time::Instant::now();
    let mut rep = Report::default();
    for s in sources {
        if rep.total >= lim.max_hits {
            rep.more_hits = true;
            break;
        }
        let text = match &s.buffer {
            Some(t) => t.clone(),
            None => {
                let Ok(meta) = s.path.metadata() else {
                    rep.skipped += 1;
                    continue;
                };
                if meta.len() > lim.max_bytes {
                    rep.skipped += 1;
                    continue;
                }
                let Ok(bytes) = std::fs::read(&s.path) else {
                    rep.skipped += 1;
                    continue;
                };
                if bytes[..bytes.len().min(SNIFF)].contains(&0) {
                    rep.skipped += 1;
                    continue;
                }
                match String::from_utf8(bytes) {
                    Ok(t) => t,
                    // not UTF-8: a preview would be mojibake and the columns
                    // meaningless, so it is reported as skipped, not searched
                    Err(_) => {
                        rep.skipped += 1;
                        continue;
                    }
                }
            }
        };
        rep.searched += 1;
        let found = m.find(&text);
        if found.is_empty() {
            continue;
        }
        let mut file = FileHits {
            path: s.path.to_string_lossy().to_string(),
            rel: s.rel.clone(),
            unsaved: s.buffer.is_some(),
            hits: Vec::new(),
            truncated: false,
        };
        // walk the lines once, taking the matches in order as the line index moves
        let mut next = 0usize;
        let mut line_start = 0usize;
        let mut global_cap = false;
        for (i, line) in text.split('\n').enumerate() {
            let line_end = line_start + line.len();
            while next < found.len() && found[next].0 < line_start {
                next += 1;
            }
            while next < found.len() && found[next].0 < line_end {
                let (a, b) = found[next];
                // a pattern crossing a line break (`a\nb` with `(?s)`) starts here but
                // does not end here; show the part on this line, once
                let b = b.min(line_end);
                let (text, hl, cw) = preview(line, (a - line_start, b - line_start));
                file.hits.push(Hit {
                    line: i + 1,
                    col: line[..a - line_start].chars().count() + 1,
                    chars: cw,
                    bytes: b - a,
                    preview: text,
                    hl,
                });
                next += 1;
                if file.hits.len() >= lim.max_per_file {
                    file.truncated = true;
                    break;
                }
                if rep.total + file.hits.len() >= lim.max_hits {
                    file.truncated = true;
                    global_cap = true;
                    break;
                }
            }
            if file.truncated {
                break;
            }
            line_start = line_end + 1;
        }
        // one file, one addition: counting per line made the header number disagree
        // with the list below it
        rep.total += file.hits.len();
        if global_cap {
            rep.more_hits = true;
        }
        if !file.hits.is_empty() {
            rep.files.push(file);
        }
    }
    rep.ms = start.elapsed().as_millis();
    rep
}

/// The byte offset of a 1-based (line, column) pair in a buffer — what the editor's
/// selection and scroll-to-caret take, and what a result row has to become to put
/// the caret on the match rather than at the start of its line.
pub fn offset_of(text: &str, line: usize, col: usize) -> usize {
    let mut off = 0usize;
    for (i, l) in text.split('\n').enumerate() {
        if i + 1 == line {
            return off
                + l.chars()
                    .take(col.saturating_sub(1))
                    .map(|c| c.len_utf8())
                    .sum::<usize>();
        }
        off += l.len() + 1;
    }
    text.len()
}

/// The byte range a hit occupies in a buffer, for selecting it after jumping.
pub fn hit_range(text: &str, h: &Hit) -> (usize, usize) {
    let start = offset_of(text, h.line, h.col).min(text.len());
    (start, (start + h.bytes).min(text.len()))
}

// ---------------------------------------------- the board's own names

/// How many board matches one search will collect. The list in the panel is the full
/// answer up to here; the callouts on the board itself are fewer still, because they
/// have to fit on the picture.
pub const MAX_BOARD_HITS: usize = 400;
/// How many callout boxes one board search will hang on the schematic. More than a
/// couple of dozen is not a picture of the results any more, it is a wall of boxes;
/// the panel still lists every match, and the board says how many it left off.
pub const MAX_BOARD_CALLOUTS: usize = 24;

/// What a board search matches. The board is not a text buffer, so this is the set of
/// names the board actually draws: a chip's instance name and its module type, a port
/// pin's name, the net label written along a wire, and the labelled blocks of a leaf's
/// gate schematic — gates, registers, muxes, and the summary boxes that stand in for
/// folded logic.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoardKind {
    Chip,
    Port,
    Net,
    Gate,
}

impl BoardKind {
    pub fn name(&self) -> &'static str {
        match self {
            BoardKind::Chip => "chip",
            BoardKind::Port => "port",
            BoardKind::Net => "net",
            BoardKind::Gate => "logic",
        }
    }
}

/// One board match: what it is, where it is, and what to select when the person
/// clicks the box that points at it. Coordinates are world coordinates of the layout,
/// so they stay valid while the camera moves and die only when the design is
/// re-elaborated.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardHit {
    pub kind: BoardKind,
    /// The name that matched, written the way the board writes it.
    pub name: String,
    /// What it is: `input clk in u_alu`, `counter, instance u_ctr`, `AND gate`.
    pub detail: String,
    pub scope: usize,
    /// The component's own box.
    pub rect: [f32; 4],
    /// The point the leader line aims at — the chip's title, the pin, the middle of a
    /// wire, the centre of a gate symbol.
    pub anchor: [f32; 2],
    /// Which entry of the layout this came from (`ports`, `wires`, or the scope's gate
    /// nodes), so the app can select the thing itself rather than only its position.
    pub index: Option<usize>,
}

/// The pieces of a net gathered into one result.
struct NetAcc {
    /// The first `Layout::wires` index seen for this net, for selecting it.
    first: usize,
    rect: [f32; 4],
    anchor: [f32; 2],
    /// Length of the longest segment so far, which is where the anchor sits.
    best: f32,
}

/// The innermost chip a point falls inside — how a wire result says "the net `y` in
/// `u_mux`" without the layout having to store which scope drew each segment.
fn deepest_box_at(lay: &crate::layout::Layout, p: [f32; 2]) -> usize {
    let mut best: Option<(usize, usize)> = None;
    for b in &lay.boxes {
        if b.rect[0] <= p[0]
            && p[0] <= b.rect[2]
            && b.rect[1] <= p[1]
            && p[1] <= b.rect[3]
            && best.map(|(_, d)| b.depth > d).unwrap_or(true)
        {
            best = Some((b.scope, b.depth));
        }
    }
    best.map(|(s, _)| s).unwrap_or(usize::MAX)
}

fn union_rect(cur: &mut [f32; 4], p: [f32; 2]) {
    cur[0] = cur[0].min(p[0]);
    cur[1] = cur[1].min(p[1]);
    cur[2] = cur[2].max(p[0]);
    cur[3] = cur[3].max(p[1]);
}

/// The names the board offers, in a stable order — chips, then ports, then nets, then
/// the logic inside leaves. That order is what makes the callout column and the panel
/// list agree between frames, and it is deliberately the order a person reads a board:
/// the part, then its pins, then the wire, then the gates.
///
/// At most `max` hits come back; a list that reaches `max` means there were more, and
/// the caller says so rather than letting the reader wonder.
pub fn board_hits(lay: &crate::layout::Layout, m: &Matcher, max: usize) -> Vec<BoardHit> {
    let mut out: Vec<BoardHit> = Vec::new();
    if max == 0 {
        return out;
    }
    // which chip a scope belongs to, for "…in u_alu" detail text
    let owner: std::collections::HashMap<usize, &crate::layout::BoxNode> =
        lay.boxes.iter().map(|b| (b.scope, b)).collect();
    let inside = |scope: usize| -> String {
        owner
            .get(&scope)
            .map(|b| format!(" in {}", b.label))
            .unwrap_or_default()
    };

    for (i, b) in lay.boxes.iter().enumerate() {
        let label_of = |s: &str| !m.find(s).is_empty();
        let name = if label_of(&b.label) {
            b.label.clone()
        } else if label_of(&b.module) {
            b.module.clone()
        } else {
            continue;
        };
        let mut detail = if b.module.is_empty() {
            "module".to_string()
        } else {
            format!("{} : {}", b.label, b.module)
        };
        if b.is_gen {
            detail = format!("generate {detail}");
        }
        out.push(BoardHit {
            kind: BoardKind::Chip,
            name,
            detail,
            scope: b.scope,
            rect: b.rect,
            // the title band, where the name is actually written
            anchor: [(b.rect[0] + b.rect[2]) * 0.5, b.rect[1] + 10.0],
            index: Some(i),
        });
        if out.len() >= max {
            return out;
        }
    }

    for (i, p) in lay.ports.iter().enumerate() {
        if m.find(&p.name).is_empty() {
            continue;
        }
        let r = [p.pos.x - 7.0, p.pos.y - 4.0, p.pos.x + 7.0, p.pos.y + 4.0];
        out.push(BoardHit {
            kind: BoardKind::Port,
            name: p.name.clone(),
            detail: format!("{} port{}", p.dir, inside(p.scope)),
            scope: p.scope,
            rect: r,
            anchor: [p.pos.x, p.pos.y],
            index: Some(i),
        });
        if out.len() >= max {
            return out;
        }
    }

    // one entry per net, not per drawn segment: a net routed in six pieces wants one
    // box and one line, or the picture turns into its own kind of clutter. The signal
    // index is global in the model, so (sig, label) is a safe key across scopes.
    let mut by_net: std::collections::BTreeMap<(usize, String), NetAcc> =
        std::collections::BTreeMap::new();
    for (i, w) in lay.wires.iter().enumerate() {
        if w.label.is_empty() || m.find(&w.label).is_empty() || w.pts.len() < 2 {
            continue;
        }
        let e = by_net
            .entry((w.net_sig, w.label.clone()))
            .or_insert(NetAcc {
                first: i,
                rect: [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
                anchor: [
                    (w.pts[0].x + w.pts[1].x) * 0.5,
                    (w.pts[0].y + w.pts[1].y) * 0.5,
                ],
                best: -1.0,
            });
        let mut prev = [w.pts[0].x, w.pts[0].y];
        union_rect(&mut e.rect, prev);
        for pt in &w.pts[1..] {
            let p = [pt.x, pt.y];
            union_rect(&mut e.rect, p);
            let len = (p[0] - prev[0]).hypot(p[1] - prev[1]);
            if len > e.best {
                e.best = len;
                // the middle of the longest run is where a label is most readable
                e.anchor = [(p[0] + prev[0]) * 0.5, (p[1] + prev[1]) * 0.5];
            }
            prev = p;
        }
    }
    for ((_, label), acc) in by_net {
        let scope = deepest_box_at(lay, acc.anchor);
        out.push(BoardHit {
            kind: BoardKind::Net,
            name: label.clone(),
            detail: format!("net {label}{}", inside(scope)),
            scope,
            rect: [
                acc.rect[0] - 3.0,
                acc.rect[1] - 3.0,
                acc.rect[2] + 3.0,
                acc.rect[3] + 3.0,
            ],
            anchor: acc.anchor,
            index: Some(acc.first),
        });
        if out.len() >= max {
            return out;
        }
    }

    for (sid, net) in lay.gates.iter() {
        let Some(o) = lay.gate_origin.get(sid) else {
            continue;
        };
        let mut nodes: Vec<(usize, &crate::gates::Node)> = net
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.kind != crate::gates::Kind::Dummy)
            .collect();
        // stable order even though `gates` is keyed by scope id: sort by position
        nodes.sort_by_key(|(_, n)| (n.y as i64, n.x as i64, n.label.clone()));
        for (ni, n) in nodes {
            let label_of = |s: &str| !s.is_empty() && !m.find(s).is_empty();
            let name = if label_of(&n.label) {
                n.label.clone()
            } else if label_of(n.sig.as_deref().unwrap_or("")) {
                n.sig.clone().unwrap_or_default()
            } else {
                continue;
            };
            let (what, _) = n.kind.describe();
            let detail = if n.summary_target.is_some() {
                format!("folded logic driving {name}{}", inside(*sid))
            } else {
                format!("{what}{}", inside(*sid))
            };
            out.push(BoardHit {
                kind: BoardKind::Gate,
                name,
                detail,
                scope: *sid,
                rect: [n.x + o[0], n.y + o[1], n.x + n.w + o[0], n.y + n.h + o[1]],
                anchor: [n.x + n.w * 0.5 + o[0], n.y + n.h * 0.5 + o[1]],
                index: Some(ni),
            });
            if out.len() >= max {
                return out;
            }
        }
    }
    out
}

// ------------------------------------------------------- callout placement

fn overlaps(a: &[f32; 4], b: &[f32; 4], pad: f32) -> bool {
    a[0] < b[2] + pad && b[0] < a[2] + pad && a[1] < b[3] + pad && b[1] < a[3] + pad
}

/// How many callouts fit in a viewport of `view` at `want` each with `gap` between.
/// The panel uses this to say "showing 24 of 141" honestly instead of silently
/// drawing fewer.
pub fn callout_capacity(view: [f32; 4], want: [f32; 2], gap: f32) -> usize {
    let per_col = (((view[3] - view[1] - 16.0).max(0.0) + gap) / (want[1] + gap)).floor() as usize;
    let cols = (((view[2] - view[0]) / (want[0] + gap)).floor()).max(1.0) as usize;
    per_col * cols.min(2)
}

/// Where the floating result boxes go.
///
/// Pure, and deliberately so: it takes the matched components' boxes in *screen*
/// coordinates plus the viewport, and returns a position for as many callouts as fit —
/// each inside the viewport, none overlapping another box, and none sitting on top of
/// the component it is pointing at. The column goes on the side where fewer results
/// are, because a box on the left pointing at something on the left hides the thing
/// being looked for.
///
/// The tail that does not fit is dropped rather than stacked on top of everything: the
/// panel still lists every match, and `callout_capacity` lets the board say "and 117
/// more" instead of leaving the reader to count.
///
/// `avoid` lists boxes that must stay visible regardless of the search — the minimap, a
/// legend — which a column may neither cover nor crowd past.
pub fn place_callouts(
    view: [f32; 4],
    targets: &[[f32; 4]],
    avoid: &[[f32; 4]],
    want: [f32; 2],
    gap: f32,
) -> Vec<[f32; 2]> {
    let margin = 8.0;
    // which side has less going on: fewer target boxes nearer that edge. `avoid` counts
    // too: a side already holding the minimap is not the free side.
    let mut left = 0usize;
    let mut right = 0usize;
    for t in targets.iter().chain(avoid.iter()) {
        let cx = (t[0] + t[2]) * 0.5;
        if cx < (view[0] + view[2]) * 0.5 {
            left += 1;
        } else {
            right += 1;
        }
    }
    let on_right = right <= left;
    let mut placed: Vec<[f32; 4]> = Vec::new();
    let mut out: Vec<[f32; 2]> = Vec::new();
    let mut col = 0usize;
    let mut y = view[1] + margin;
    let column_x = |col: usize| -> f32 {
        if on_right {
            view[2] - margin - want[0] - col as f32 * (want[0] + gap)
        } else {
            view[0] + margin + col as f32 * (want[0] + gap)
        }
    };
    // one pass per target, in the order the results came: `t` itself is only used for
    // the overlap tests, which read the whole slice
    for _t in targets {
        loop {
            if col >= 2 {
                // two columns is the most a board can carry before the results become
                // a second picture on top of the first; `callout_capacity` agrees
                return out;
            }
            let x = column_x(col);
            if x < view[0] + margin || x + want[0] > view[2] - margin {
                return out;
            }
            let cand = [x, y, x + want[0], y + want[1]];
            if cand[3] > view[3] - margin {
                // this column is full: move to the next one and start again at the top
                col += 1;
                y = view[1] + margin;
                continue;
            }
            let clash = placed.iter().any(|p| overlaps(p, &cand, 0.0))
                || targets.iter().any(|tt| overlaps(tt, &cand, 2.0))
                || avoid.iter().any(|tt| overlaps(tt, &cand, 2.0));
            if clash {
                y += want[1] + gap;
                continue;
            }
            placed.push(cand);
            out.push([cand[0], cand[1]]);
            y = cand[3] + gap;
            break;
        }
    }
    out
}

/// The elbow a leader line takes from a callout to the component it names: out of the
/// box's nearer edge, across to a mid-point, then to the target. Manhattan, because
/// that is the language the wires on the board already speak.
pub fn leader(callout: [f32; 4], target: [f32; 2]) -> Vec<[f32; 2]> {
    let from_right_of_box = target[0] >= callout[2];
    let start = [
        if from_right_of_box {
            callout[2]
        } else {
            callout[0]
        },
        (callout[1] + callout[3]) * 0.5,
    ];
    let mid_x = (start[0] + target[0]) * 0.5;
    vec![start, [mid_x, start[1]], [mid_x, target[1]], target]
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("svboard-search-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(dir: &Path, rel: &str, body: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
    }

    fn query(text: &str) -> Query {
        Query {
            text: text.to_string(),
            ..Query::default()
        }
    }

    /// A search run the way the panel runs it: scope → sources → matcher → report.
    fn run(dir: &Path, q: &Query) -> Report {
        let lim = Limits::default();
        let m = Matcher::build(q).expect("the pattern should compile");
        let (srcs, more) = sources_in(dir, q, &lim, &BTreeMap::new());
        let mut rep = search(&m, &srcs, &lim);
        rep.more_files = more;
        rep
    }

    /// Every match as `(rel, line, col, matched text)` — the list a person would
    /// check by hand, which is what makes these assertions worth reading.
    fn found(rep: &Report, dir: &Path) -> Vec<(String, usize, usize, String)> {
        let mut out = Vec::new();
        for f in &rep.files {
            let text = match &f.unsaved {
                true => String::new(),
                false => std::fs::read_to_string(dir.join(&f.rel)).unwrap(),
            };
            for h in &f.hits {
                let (a, b) = hit_range(&text, h);
                out.push((f.rel.clone(), h.line, h.col, text[a..b].to_string()));
            }
        }
        out
    }

    /// The matched text of a report, for the cases where only the set matters.
    fn texts(rep: &Report, dir: &Path) -> Vec<String> {
        found(rep, dir).into_iter().map(|(_, _, _, t)| t).collect()
    }

    #[test]
    fn chunked_passes_come_back_as_one_report() {
        // the search runs in chunks on a worker thread; merging must not let the
        // header number drift from the rows underneath it
        let d = tmp("merge");
        write(&d, "a.sv", "x\nx\n");
        write(&d, "b.sv", "x\n");
        std::fs::write(d.join("blob.dat"), b"x\0y").unwrap();
        let srcs = sources_in(&d, &query("x"), &Limits::default(), &BTreeMap::new()).0;
        let m = Matcher::build(&query("x")).unwrap();
        let (head, tail) = srcs.split_at(srcs.len().min(1));
        let mut rep = search(&m, head, &Limits::default());
        let before = (rep.total, rep.files.len(), rep.searched, rep.skipped);
        rep.merge(search(&m, tail, &Limits::default()));
        assert_eq!(rep.total, 3, "the totals add up: {rep:?}");
        assert_eq!(rep.files.len(), 2);
        assert_eq!(rep.searched, before.2 + 1);
        assert_eq!(
            rep.skipped,
            before.3 + 1,
            "a skipped file stays skipped once"
        );
        assert_eq!(
            rep.order().len(),
            rep.total,
            "and the flat list matches the count"
        );
    }

    #[test]
    fn a_plain_search_finds_every_occurrence_with_line_and_column() {
        let d = tmp("plain");
        write(
            &d,
            "rtl/top.sv",
            "module top;\n  logic cnt;\n  assign cnt = cnt + 1;\nend\n",
        );
        write(&d, "rtl/other.sv", "// mentions cnt once\n");
        let rep = run(&d, &query("cnt"));
        assert_eq!(
            found(&rep, &d),
            vec![
                ("rtl/other.sv".into(), 1, 13, "cnt".into()),
                ("rtl/top.sv".into(), 2, 9, "cnt".into()),
                ("rtl/top.sv".into(), 3, 10, "cnt".into()),
                ("rtl/top.sv".into(), 3, 16, "cnt".into()),
            ]
        );
        assert_eq!(rep.total, 4, "the count is the list: {rep:?}");
        assert!(
            rep.summary().starts_with("4 matches in 2 files"),
            "{}",
            rep.summary()
        );
    }

    #[test]
    fn a_plain_search_takes_regex_characters_literally() {
        let d = tmp("plainlit");
        write(&d, "a.sv", "assign y = (a|b);\n");
        // `(a|b)` to a regex engine is a group around an alternation; typed as text it
        // has to find the parentheses the source actually contains
        let rep = run(&d, &query("(a|b)"));
        assert_eq!(
            found(&rep, &d),
            vec![("a.sv".into(), 1, 12, "(a|b)".into())]
        );
        // and with the regex button on, the same characters mean what a pattern means:
        // an alternation, so the a and the b are found on their own
        let mut q = query("(a|b)");
        q.mode = Mode::Regex;
        assert_eq!(
            found(&run(&d, &q), &d),
            vec![
                ("a.sv".into(), 1, 1, "a".into()),
                ("a.sv".into(), 1, 13, "a".into()),
                ("a.sv".into(), 1, 15, "b".into()),
            ],
            "as a pattern it is the alternation, so the lone `a` of `assign` counts too"
        );
    }

    #[test]
    fn a_search_ignores_case_until_told_not_to() {
        let d = tmp("case");
        write(&d, "a.sv", "CNT cnt\nCnt\n");
        assert_eq!(
            run(&d, &query("cnt")).total,
            3,
            "case-insensitive by default"
        );
        let mut q = query("cnt");
        q.case_sensitive = true;
        assert_eq!(
            found(&run(&d, &q), &d),
            vec![("a.sv".into(), 1, 5, "cnt".into())],
            "with match-case on, only the lowercase spelling counts"
        );
    }

    #[test]
    fn whole_word_refuses_a_name_that_is_part_of_a_longer_one() {
        let d = tmp("word");
        write(&d, "a.sv", "cnt acntp q q_r;\n");
        let loose = run(&d, &query("cnt"));
        assert_eq!(
            loose.total,
            2,
            "as typed, acntp counts too: {:?}",
            texts(&loose, &d)
        );
        let mut q = query("cnt");
        q.whole_word = true;
        assert_eq!(
            found(&run(&d, &q), &d),
            vec![("a.sv".into(), 1, 1, "cnt".into())],
            "acntp is not a hit for cnt"
        );
        // `_` belongs to a Verilog identifier, so `q` must not match `q_r`
        let mut q2 = query("q");
        q2.whole_word = true;
        assert_eq!(
            found(&run(&d, &q2), &d),
            vec![("a.sv".into(), 1, 11, "q".into())],
            "the q at column 11 only, not the q_r at 13"
        );
        // and the same query without whole word does reach inside q_r
        let r = run(&d, &query("q"));
        assert_eq!(
            found(&r, &d),
            vec![
                ("a.sv".into(), 1, 11, "q".into()),
                ("a.sv".into(), 1, 13, "q".into())
            ],
            "loose, the q of q_r counts too"
        );
    }

    #[test]
    fn whole_word_does_not_break_a_symbolic_query() {
        // `\b` beside a `+` can never match, so adding it blindly would make a
        // symbolic query silently return nothing
        let d = tmp("symbolic");
        write(&d, "a.sv", "assign y = a + b;\n");
        let mut q = query("+");
        q.whole_word = true;
        assert_eq!(
            found(&run(&d, &q), &d),
            vec![("a.sv".into(), 1, 14, "+".into())]
        );
        assert_eq!(pattern("+", Mode::Plain, true), r"\+");
    }

    #[test]
    fn a_regex_search_gets_groups_repetitions_and_classes() {
        let d = tmp("regex");
        write(
            &d,
            "a.sv",
            "logic [7:0] cnt_r;\nlogic [3:0] st_r;\nwire w_d;\n",
        );
        let mut q = query(r"\w+_(r|d)\b");
        q.mode = Mode::Regex;
        assert_eq!(
            found(&run(&d, &q), &d),
            vec![
                ("a.sv".into(), 1, 13, "cnt_r".into()),
                ("a.sv".into(), 2, 13, "st_r".into()),
                ("a.sv".into(), 3, 6, "w_d".into()),
            ]
        );
        // classes and repetitions, which is the reason the `.*` button exists at all
        let mut q2 = query(r"logic \[\d+:\d+\]");
        q2.mode = Mode::Regex;
        assert_eq!(
            texts(&run(&d, &q2), &d),
            vec!["logic [7:0]", "logic [3:0]"],
            "the widths differ but the shape is the same search"
        );
        let mut q3 = query(r"l\w{3}c");
        q3.mode = Mode::Regex;
        assert_eq!(
            texts(&run(&d, &q3), &d).len(),
            2,
            "a counted repeat is honoured"
        );
    }

    #[test]
    fn a_bad_pattern_is_reported_rather_than_searched_for() {
        let q = Query {
            text: "logic (a|".to_string(),
            mode: Mode::Regex,
            ..Query::default()
        };
        let err = Matcher::build(&q).expect_err("an unbalanced group is not a pattern");
        assert!(
            err.contains('('),
            "the message should point at the problem: {err}"
        );
        let rep = Report {
            error: Some(err.clone()),
            ..Report::default()
        };
        assert!(
            rep.summary().starts_with("bad pattern:"),
            "{}",
            rep.summary()
        );
    }

    #[test]
    fn include_and_exclude_globs_narrow_what_is_searched() {
        let d = tmp("globs");
        write(&d, "rtl/top.sv", "x\n");
        write(&d, "rtl/old/legacy.v", "x\n");
        write(&d, "tb/tb.sv", "x\n");
        write(&d, "notes.md", "x\n");
        let listed =
            |rep: &Report| -> Vec<String> { rep.files.iter().map(|f| f.rel.clone()).collect() };
        assert_eq!(
            run(&d, &query("x")).files.len(),
            4,
            "no filter, every text file"
        );

        let mut q = query("x");
        q.include = "*.sv".into();
        assert_eq!(
            listed(&run(&d, &q)),
            vec!["rtl/top.sv", "tb/tb.sv"],
            "a bare `*.sv` matches the name in any folder"
        );

        let mut q = query("x");
        q.include = "rtl/**/*.v".into();
        assert_eq!(
            listed(&run(&d, &q)),
            vec!["rtl/old/legacy.v"],
            "`**` crosses folders, so the nested Verilog is in"
        );

        let mut q = query("x");
        q.exclude = "tb/ notes.md".into();
        let got = listed(&run(&d, &q));
        assert!(
            !got.iter().any(|r| r.starts_with("tb/")) && !got.iter().any(|r| r == "notes.md"),
            "a trailing slash means inside that folder: {got:?}"
        );

        let mut q = query("x");
        q.include = "top.{sv,v}".into();
        assert_eq!(
            listed(&run(&d, &q)),
            vec!["rtl/top.sv"],
            "`{{a,b}}` is a choice, as in the shell and in VS Code"
        );

        let mut q = query("x");
        q.include = "rtl/".into();
        assert_eq!(
            listed(&run(&d, &q)),
            vec!["rtl/top.sv", "rtl/old/legacy.v"],
            "the folder-level search the panel offers by right-click (breadth-first, so the file in the folder itself comes first)"
        );
    }

    #[test]
    fn a_glob_matches_what_its_shape_says_it_does() {
        let hit = |pat: &str, rel: &str| Globs::parse(pat, true).matches(rel);
        assert!(hit("*.sv", "top.sv"));
        assert!(
            hit("*.sv", "rtl/deep/top.sv"),
            "a bare name pattern reaches any folder"
        );
        assert!(
            !hit("rtl/*.v", "rtl/old/x.v"),
            "`*` does not cross a folder edge"
        );
        assert!(hit("rtl/**/*.v", "rtl/old/x.v"), "`**` does");
        assert!(hit("**/x.v", "x.v"), "`**/` may match no folder at all");
        assert!(!hit("q?", "qab"));
        assert!(hit("q?", "qa"));
        assert!(hit("top.{sv,v}", "top.v"), "a choice is a choice");
        assert!(!hit("top.{sv,v}", "top.vhd"));
        assert!(
            hit("rtl/", "rtl/a/sv/x.sv"),
            "a trailing slash means inside"
        );
        assert!(
            !hit(".gitignore", "rtl/a.sv"),
            "anchored, so `*.sv` is not a substring"
        );
        assert!(
            Globs::parse("", true).empty(),
            "an empty field filters nothing"
        );
        assert_eq!(
            Globs::parse("a, b c", true).pats.len(),
            3,
            "lists split on comma and space"
        );
    }

    #[test]
    fn binary_and_oversized_files_are_skipped_and_said_so() {
        let d = tmp("binary");
        write(&d, "a.sv", "needle\n");
        std::fs::write(d.join("blob.dat"), b"needle\x00rest").unwrap();
        write(&d, "pic.png", "needle\n");
        write(
            &d,
            "huge.sv",
            &format!("{}needle", "x".repeat(2 * 1024 * 1024)),
        );
        let rep = run(&d, &query("needle"));
        assert_eq!(rep.total, 1, "only the ordinary source: {rep:?}");
        assert_eq!(
            rep.skipped, 2,
            "the sniffed blob and the oversized file: {rep:?}"
        );
        assert!(rep.summary().contains("2 skipped"), "{}", rep.summary());
    }

    #[test]
    fn the_walk_covers_the_project_but_not_its_build_output() {
        let d = tmp("walk");
        write(&d, "rtl/top.sv", "x\n");
        write(&d, "target/gen.sv", "x\n");
        write(&d, ".git/hook.sv", "x\n");
        write(&d, "node_modules/pkg/x.sv", "x\n");
        assert_eq!(
            run(&d, &query("x"))
                .files
                .iter()
                .map(|f| f.rel.clone())
                .collect::<Vec<_>>(),
            vec!["rtl/top.sv"],
            "a build or vendor tree is not what a person is searching"
        );
    }

    #[test]
    fn an_unsaved_buffer_is_searched_as_the_editor_shows_it() {
        let d = tmp("dirty");
        write(&d, "a.sv", "module old;\n");
        let mut buffers = BTreeMap::new();
        buffers.insert(
            d.join("a.sv").to_string_lossy().to_string(),
            "module new;\n".to_string(),
        );
        let lim = Limits::default();
        let m = Matcher::build(&query("new")).unwrap();
        let (srcs, _) = sources_in(&d, &query("new"), &lim, &buffers);
        let rep = search(&m, &srcs, &lim);
        assert_eq!(rep.total, 1, "what is on screen is what was meant: {rep:?}");
        assert!(rep.files[0].unsaved, "and the row says it is unsaved");
        let m2 = Matcher::build(&query("old")).unwrap();
        let (srcs, _) = sources_in(&d, &query("old"), &lim, &buffers);
        assert_eq!(
            search(&m2, &srcs, &lim).total,
            0,
            "the disk text it replaced is not offered as a hit"
        );
    }

    #[test]
    fn a_brand_new_unsaved_file_is_searched_too() {
        let d = tmp("newfile");
        let key = d.join("scratch.sv").to_string_lossy().to_string();
        let mut buffers = BTreeMap::new();
        buffers.insert(key, "needle here\n".to_string());
        let lim = Limits::default();
        let (srcs, _) = sources_in(&d, &query("needle"), &lim, &buffers);
        let rep = search(&Matcher::build(&query("needle")).unwrap(), &srcs, &lim);
        assert_eq!(
            rep.total, 1,
            "nothing on disk, but the text is real: {rep:?}"
        );
    }

    #[test]
    fn a_search_that_outgrows_its_caps_says_what_it_left_out() {
        let d = tmp("caps");
        write(&d, "big.sv", &"needle\n".repeat(50));
        write(&d, "b.sv", &"needle\n".repeat(50));
        let lim = Limits {
            max_files: 10,
            max_bytes: MAX_FILE_BYTES,
            max_hits: 30,
            max_per_file: 20,
            depth: MAX_DEPTH,
        };
        let m = Matcher::build(&query("needle")).unwrap();
        let (srcs, _) = sources_in(&d, &query("needle"), &lim, &BTreeMap::new());
        let rep = search(&m, &srcs, &lim);
        assert_eq!(
            rep.files[0].hits.len(),
            20,
            "one file is capped at max_per_file"
        );
        assert!(rep.files[0].truncated, "and says so");
        assert!(
            rep.more_hits,
            "and the report says the whole search was capped"
        );
        assert_eq!(
            rep.files.iter().map(|f| f.hits.len()).sum::<usize>(),
            rep.total,
            "the count never disagrees with the list"
        );
    }

    #[test]
    fn the_file_cap_is_reported_as_not_everything() {
        let d = tmp("filecap");
        for i in 0..6 {
            write(&d, &format!("f{i}.sv"), "needle\n");
        }
        let lim = Limits {
            max_files: 4,
            ..Limits::default()
        };
        let (srcs, more) = sources_in(&d, &query("needle"), &lim, &BTreeMap::new());
        assert_eq!(srcs.len(), 4);
        assert!(
            more,
            "the walk stopped early, which is not the same as filtering"
        );
    }

    #[test]
    fn a_preview_keeps_the_match_in_a_window_of_a_long_line() {
        let long = format!("{} needle {}", "z".repeat(400), "t".repeat(400));
        let (p, hl, cw) = preview(&long, (401, 407));
        assert!(
            p.chars().count() <= PREVIEW_CHARS + 2,
            "the row is bounded: {} chars",
            p.chars().count()
        );
        let chars: Vec<char> = p.chars().collect();
        assert_eq!(chars[hl.0..hl.1].iter().collect::<String>(), "needle");
        assert_eq!(cw, 6);
        assert!(
            p.starts_with('…') && p.ends_with('…'),
            "and says it is a window: {p}"
        );
    }

    #[test]
    fn a_preview_trims_indent_but_keeps_a_match_that_sits_in_it() {
        let (p, hl, _) = preview("    logic cnt;", (4, 9));
        assert_eq!(
            p, "logic cnt;",
            "the leading blanks are dropped from the row"
        );
        let chars: Vec<char> = p.chars().collect();
        assert_eq!(chars[hl.0..hl.1].iter().collect::<String>(), "logic");
        let (p, _, _) = preview("    logic cnt;", (0, 4));
        assert_eq!(
            p, "    logic cnt;",
            "a match inside the indentation keeps it"
        );
    }

    #[test]
    fn a_match_on_an_empty_line_is_still_a_row() {
        let (p, hl, cw) = preview("", (0, 0));
        assert_eq!((p.as_str(), hl, cw), ("", (0, 0), 0));
    }

    #[test]
    fn a_pattern_spanning_a_line_break_shows_once_and_does_not_panic() {
        let d = tmp("multiline");
        write(&d, "a.sv", "aa\nbb\n");
        let mut q = query("a[^x]*b");
        q.mode = Mode::Regex;
        let rep = run(&d, &q);
        assert_eq!(
            rep.files[0].hits.len(),
            1,
            "shown once, on the line it starts on"
        );
        let h = &rep.files[0].hits[0];
        assert_eq!((h.line, h.col), (1, 1));
        assert!(h.preview.contains("aa"), "{}", h.preview);
    }

    #[test]
    fn a_zero_width_pattern_is_capped_rather_than_runaway() {
        // `x*` matches at every position, including the empty ones: a search box has
        // to survive that rather than freeze
        let d = tmp("zerowidth");
        write(&d, "a.sv", &"axxx\n".repeat(200));
        let mut q = query("x*");
        q.mode = Mode::Regex;
        let lim = Limits {
            max_per_file: 25,
            ..Limits::default()
        };
        let (srcs, _) = sources_in(&d, &q, &lim, &BTreeMap::new());
        let rep = search(&Matcher::build(&q).unwrap(), &srcs, &lim);
        assert_eq!(
            rep.files[0].hits.len(),
            25,
            "capped: {}",
            rep.files[0].hits.len()
        );
        assert!(rep.files[0].truncated);
    }

    #[test]
    fn columns_count_characters_and_the_editor_gets_bytes() {
        let d = tmp("utf8");
        write(&d, "a.sv", "// → the cnt is here\n");
        let rep = run(&d, &query("cnt"));
        let h = &rep.files[0].hits[0];
        // one arrow, so the character column is 12 where a byte column would say 15
        assert_eq!(h.col, 10, "the arrow is one character, not three");
        let body = std::fs::read_to_string(d.join("a.sv")).unwrap();
        let (a, b) = hit_range(&body, h);
        assert_eq!(
            &body[a..b],
            "cnt",
            "the byte range still selects exactly the name"
        );
        // a multibyte match: the selection has to cover the whole arrow
        let rep2 = run(&d, &query("→"));
        let h2 = &rep2.files[0].hits[0];
        assert_eq!(
            (h2.col, h2.chars, h2.bytes),
            (4, 1, 3),
            "one character, three bytes"
        );
        let (a, b) = hit_range(&body, h2);
        assert_eq!(&body[a..b], "→");
    }

    #[test]
    fn a_position_turns_into_a_buffer_offset_for_the_editor() {
        let text = "module top;\n  logic [7:0] cnt;\n";
        assert_eq!(offset_of(text, 1, 1), 0);
        assert_eq!(
            offset_of(text, 2, 3),
            14,
            "line 1 is 11 bytes plus the newline"
        );
        assert_eq!(offset_of(text, 2, 15), 26, "the caret goes on `cnt`");
        assert_eq!(
            offset_of(text, 99, 1),
            text.len(),
            "a line past the end clamps"
        );
        let h = Hit {
            line: 2,
            col: 15,
            chars: 3,
            bytes: 3,
            preview: String::new(),
            hl: (0, 0),
        };
        let (a, b) = hit_range(text, &h);
        assert_eq!(&text[a..b], "cnt");
    }

    #[test]
    fn searching_for_nothing_is_not_a_search() {
        assert!(query("").blank());
        assert!(query("   ").blank(), "spaces are not a query either");
        assert!(!query("a").blank());
    }

    #[test]
    fn crlf_lines_do_not_shift_the_column_or_show_a_stray_carriage_return() {
        let d = tmp("crlf");
        std::fs::write(d.join("win.sv"), "logic cnt;\r\nwire q;\r\n").unwrap();
        let rep = run(&d, &query("cnt"));
        let h = &rep.files[0].hits[0];
        assert_eq!(h.col, 7);
        assert_eq!(h.preview, "logic cnt;");
    }

    #[test]
    fn the_compiled_pattern_shows_what_the_buttons_added() {
        assert_eq!(pattern("a.b", Mode::Plain, false), r"a\.b");
        assert_eq!(pattern("a.b", Mode::Plain, true), r"\ba\.b\b");
        assert_eq!(pattern("a|b", Mode::Regex, true), r"\b(?:a|b)\b");
        assert_eq!(pattern("+", Mode::Plain, true), r"\+");
        assert_eq!(pattern("q(x|", Mode::Regex, false), r"(?:q(x|)");
    }

    #[test]
    fn nothing_found_says_so_without_inventing_a_count() {
        let d = tmp("none");
        write(&d, "a.sv", "module a;\n");
        let rep = run(&d, &query("zzz"));
        assert_eq!(rep.total, 0);
        assert_eq!(rep.summary(), "no matches in 1 file");
        assert_eq!(Report::default().summary(), "nothing to search");
        let d2 = tmp("none2");
        assert_eq!(run(&d2, &query("x")).summary(), "nothing to search");
    }

    // ---- the board half: which names the schematic offers, and where the boxes go

    use crate::layout::{self, Params};
    use crate::sim::Sim;

    const BOARD_SV: &str = r"
module leaf(input logic en, input logic a, output logic y);
  assign y = en & a;
endmodule
module top(input logic clk, input logic en, output logic q);
  logic sel;
  leaf u_and(.en(en), .a(sel), .y(q));
  assign sel = en ^ clk;
endmodule
";

    fn board(src: &str, top: &str) -> (Sim, layout::Layout) {
        let design = crate::parser::Parser::new(crate::lexer::tokenize(src), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build(top);
        let lay = layout::build_layout(&sim, &Params::default());
        (sim, lay)
    }

    /// Every hit as `(kind, name)`, which is what a person reading the result list sees.
    fn names(hits: &[BoardHit]) -> Vec<(BoardKind, String)> {
        hits.iter().map(|h| (h.kind, h.name.clone())).collect()
    }

    #[test]
    fn a_board_search_names_the_chip_the_pins_and_the_net_it_draws() {
        let (_sim, lay) = board(BOARD_SV, "top");
        let lim = Limits::default();
        let m = Matcher::build(&query("en")).unwrap();
        let hits = board_hits(&lay, &m, lim.max_hits);
        let got = names(&hits);
        assert!(
            got.contains(&(BoardKind::Port, "en".to_string())),
            "the port pin labelled `en` is a result: {got:?}"
        );
        assert!(
            !got.iter()
                .any(|(k, n)| *k == BoardKind::Chip && n == "u_and"),
            "`u_and` is not a hit for `en`; only its pin is: {got:?}"
        );
        // a chip answers to its module type as well as to its instance name
        let m2 = Matcher::build(&query("leaf")).unwrap();
        assert!(
            names(&board_hits(&lay, &m2, lim.max_hits))
                .contains(&(BoardKind::Chip, "leaf".to_string())),
            "searching the module type finds every chip of that type"
        );
        // and the net drawn between them is one result, named as the board writes it
        let m3 = Matcher::build(&query("sel")).unwrap();
        let nets = board_hits(&lay, &m3, lim.max_hits);
        assert!(
            nets.iter()
                .any(|h| h.kind == BoardKind::Net && h.name == "sel"),
            "{:?}",
            names(&nets)
        );
    }

    #[test]
    fn a_board_search_reaches_a_nested_chip_and_says_where_it_lives() {
        let (_sim, lay) = board(BOARD_SV, "top");
        let m = Matcher::build(&query("u_and")).unwrap();
        let hits = board_hits(&lay, &m, Limits::default().max_hits);
        let chip = hits
            .iter()
            .find(|h| h.kind == BoardKind::Chip)
            .expect("the instance is a result");
        assert!(chip.index.is_some(), "and it says which layout entry it is");
        assert!(
            chip.rect[0] < chip.rect[2] && chip.rect[1] < chip.rect[3],
            "a real box: {:?}",
            chip.rect
        );
        assert!(
            chip.anchor[0] >= chip.rect[0]
                && chip.anchor[1] >= chip.rect[1]
                && chip.anchor[1] <= chip.rect[1] + 24.0,
            "the line aims at the title band: {:?} in {:?}",
            chip.anchor,
            chip.rect
        );
        // the child's own pins belong to the child's scope, and the detail names its chip
        let q = Query {
            text: "y".into(),
            mode: Mode::Plain,
            whole_word: true,
            ..Query::default()
        };
        let ports = board_hits(
            &lay,
            &Matcher::build(&q).unwrap(),
            Limits::default().max_hits,
        );
        let child = ports
            .iter()
            .find(|h| h.kind == BoardKind::Port && h.name == "y")
            .expect("the child's output pin is reachable");
        assert!(
            child.detail.contains("u_and"),
            "the result says which chip the pin is on: {:?}",
            child.detail
        );
    }

    #[test]
    fn the_blocks_of_a_leaf_are_searchable_by_the_signal_they_drive() {
        let (_sim, lay) = board(BOARD_SV, "top");
        // `sel` is driven by an XOR: the block itself has no printed name, but the
        // signal it drives is the name a person would search
        let hits = board_hits(&lay, &Matcher::build(&query("sel")).unwrap(), 100);
        let driven = hits
            .iter()
            .find(|h| h.kind == BoardKind::Gate && h.detail.contains("XOR gate"));
        let driven = driven
            .unwrap_or_else(|| panic!("the XOR driving `sel` is a result: {:?}", names(&hits)));
        assert_eq!(driven.name, "sel");
        assert!(driven.rect[0] < driven.rect[2], "with a box to point at");
        // and the block that merely *reads* a signal answers to that name too — which
        // is what "where is `en` used" means on a schematic
        let reads = board_hits(&lay, &Matcher::build(&query("en")).unwrap(), 100);
        let reader = reads
            .iter()
            .find(|h| h.kind == BoardKind::Gate && h.detail.starts_with("input"));
        assert!(reader.is_some(), "the `en` input stub is findable by name");
    }

    #[test]
    fn one_net_is_one_result_however_many_segments_it_is_routed_in() {
        // `sel` is drawn in more than one piece; the result list must not turn into
        // two identical boxes with two lines pointing at the same wire
        let (_sim, lay) = board(BOARD_SV, "top");
        let wire_pieces = lay
            .wires
            .iter()
            .filter(|w| w.label == "sel" && w.net_sig == 3)
            .count();
        let hits = board_hits(&lay, &Matcher::build(&query("sel")).unwrap(), 100);
        let nets: Vec<&BoardHit> = hits
            .iter()
            .filter(|h| h.kind == BoardKind::Net && h.name == "sel")
            .collect();
        assert!(
            wire_pieces >= 2,
            "the layout really does draw `sel` in {wire_pieces} pieces"
        );
        assert_eq!(nets.len(), 1, "one result: {:?}", names(&hits));
    }

    #[test]
    fn a_board_search_stops_at_the_cap_and_says_there_was_more() {
        let (_sim, lay) = board(BOARD_SV, "top");
        let m = Matcher::build(&query("a")).unwrap();
        let hits = board_hits(&lay, &m, 3);
        assert_eq!(hits.len(), 3, "the cap is honoured");
        let more = board_hits(&lay, &m, 100);
        assert!(
            more.len() > 3,
            "there really were more to find: {}",
            more.len()
        );
    }

    #[test]
    fn a_column_keeps_clear_of_the_minimap() {
        // the minimap is the one thing on the canvas that says where you are, so the
        // boxes stay off it even when it happens to be the roomiest corner
        let view = [0.0, 0.0, 400.0, 400.0];
        let targets: Vec<[f32; 4]> = (0..6)
            .map(|i| [180.0, 40.0 + i as f32 * 30.0, 210.0, 55.0 + i as f32 * 30.0])
            .collect();
        let want = [120.0, 24.0];
        let mm = [270.0, 290.0, 392.0, 392.0];
        let spots = place_callouts(view, &targets, &[mm], want, 6.0);
        assert_eq!(spots.len(), targets.len());
        for s in &spots {
            let b = [s[0], s[1], s[0] + want[0], s[1] + want[1]];
            assert!(
                !overlaps(&b, &mm, 0.0),
                "a box sits on the minimap: {spots:?}"
            );
        }
    }

    #[test]
    fn the_callouts_stay_inside_the_board_and_off_the_parts_they_point_at() {
        let view = [0.0, 0.0, 800.0, 600.0];
        let want = [170.0, 30.0];
        // a spread of components across the middle of the board
        let targets: Vec<[f32; 4]> = (0..6)
            .map(|i| {
                [
                    120.0 + i as f32 * 40.0,
                    80.0 + i as f32 * 70.0,
                    260.0 + i as f32 * 40.0,
                    110.0 + i as f32 * 70.0,
                ]
            })
            .collect();
        let spots = place_callouts(view, &targets, &[], want, 6.0);
        assert_eq!(
            spots.len(),
            targets.len(),
            "they all fit, so they all go up"
        );
        let rects: Vec<[f32; 4]> = spots
            .iter()
            .map(|p| [p[0], p[1], p[0] + want[0], p[1] + want[1]])
            .collect();
        for r in &rects {
            assert!(
                r[0] >= view[0] && r[1] >= view[1] && r[2] <= view[2] && r[3] <= view[3],
                "inside the viewport: {r:?}"
            );
        }
        for (i, a) in rects.iter().enumerate() {
            for (j, b) in rects.iter().enumerate() {
                if i < j {
                    assert!(
                        !overlaps(a, b, -0.5),
                        "two boxes on each other: {a:?} {b:?}"
                    );
                }
            }
            assert!(
                !targets.iter().any(|t| overlaps(t, a, 0.0)),
                "a box sitting on the component it names: {a:?}"
            );
        }
    }

    #[test]
    fn a_full_column_moves_the_rest_into_a_second_one() {
        // a board too short for one column of nine: the overflow goes to a second
        // column, and what still does not fit is left to the panel's list
        let view = [0.0, 0.0, 600.0, 180.0];
        let want = [170.0, 30.0];
        let targets: Vec<[f32; 4]> = (0..9)
            .map(|i| [60.0, 5.0 + i as f32 * 18.0, 110.0, 15.0 + i as f32 * 18.0])
            .collect();
        let spots = place_callouts(view, &targets, &[], want, 6.0);
        assert_eq!(
            spots.len(),
            callout_capacity(view, want, 6.0),
            "as many as fit: {}",
            spots.len()
        );
        let rects: Vec<[f32; 4]> = spots
            .iter()
            .map(|p| [p[0], p[1], p[0] + want[0], p[1] + want[1]])
            .collect();
        for r in &rects {
            assert!(r[1] >= view[1] && r[3] <= view[3], "kept on screen: {r:?}");
        }
        for (i, a) in rects.iter().enumerate() {
            for (j, b) in rects.iter().enumerate() {
                if i < j {
                    assert!(!overlaps(a, b, -0.5), "no stacking: {a:?} {b:?}");
                }
            }
        }
        let cols: std::collections::BTreeSet<i64> = rects.iter().map(|r| r[0] as i64).collect();
        assert!(
            cols.len() >= 2,
            "the overflow went to a second column: {cols:?}"
        );
        assert!(spots.len() <= callout_capacity(view, want, 6.0));
    }

    #[test]
    fn the_side_with_fewer_results_gets_the_column() {
        let view = [0.0, 0.0, 900.0, 400.0];
        let want = [150.0, 28.0];
        // every component on the left half: the boxes belong on the right, where
        // pointing leftwards does not cover the thing being looked for
        let targets: Vec<[f32; 4]> = (0..4)
            .map(|i| [30.0, 30.0 + i as f32 * 80.0, 130.0, 60.0 + i as f32 * 80.0])
            .collect();
        let spots = place_callouts(view, &targets, &[], want, 6.0);
        assert_eq!(spots.len(), 4);
        assert!(
            spots.iter().all(|p| p[0] > view[2] - want[0] - 40.0),
            "a column against the right edge: {spots:?}"
        );
        // and the reverse, with everything on the right
        let right: Vec<[f32; 4]> = targets
            .iter()
            .map(|t| [t[0] + 700.0, t[1], t[2] + 700.0, t[3]])
            .collect();
        let spots2 = place_callouts(view, &right, &[], want, 6.0);
        assert!(
            spots2.iter().all(|p| p[0] < view[0] + want[0] + 40.0),
            "against the left edge when the results are on the right: {spots2:?}"
        );
    }

    #[test]
    fn capacity_counts_the_boxes_that_would_otherwise_be_dropped() {
        let view = [0.0, 0.0, 400.0, 300.0];
        let want = [150.0, 30.0];
        let cap = callout_capacity(view, want, 6.0);
        assert!(cap >= 2, "a small board still shows a couple: {cap}");
        let targets = vec![[50.0, 50.0, 90.0, 70.0]; cap + 8];
        let spots = place_callouts(view, &targets, &[], want, 6.0);
        assert!(
            spots.len() <= cap,
            "placement respects the same arithmetic the panel will quote: {} > {cap}",
            spots.len()
        );
        assert!(!spots.is_empty(), "and it is not nothing");
    }

    #[test]
    fn a_leader_line_leaves_the_box_on_the_side_nearest_its_target() {
        let box_r = [600.0, 100.0, 760.0, 130.0];
        let line = leader(box_r, [300.0, 400.0]);
        assert_eq!(line.len(), 4, "out, across, down, in");
        assert_eq!(
            line[0],
            [600.0, 115.0],
            "it leaves the edge facing the target"
        );
        assert_eq!(
            *line.last().unwrap(),
            [300.0, 400.0],
            "and lands on the component"
        );
        // every leg is horizontal or vertical, like the wires on the board
        for w in line.windows(2) {
            assert!(
                (w[0][0] - w[1][0]).abs() < 0.01 || (w[0][1] - w[1][1]).abs() < 0.01,
                "a diagonal leader line would read as a signal: {line:?}"
            );
        }
        let right = leader(box_r, [900.0, 120.0]);
        assert_eq!(
            right[0],
            [760.0, 115.0],
            "a target on the right leaves the right edge"
        );
    }

    #[test]
    fn the_flat_order_is_what_enter_cycles_through() {
        let d = tmp("order");
        write(&d, "a.sv", "x\nx\n");
        write(&d, "b.sv", "x\n");
        let rep = run(&d, &query("x"));
        assert_eq!(rep.order(), vec![(0, 0), (0, 1), (1, 0)]);
        assert_eq!(rep.total, 3);
    }
}
