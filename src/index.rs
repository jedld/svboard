//! Lightweight source index for editor navigation and inline hints.
//!
//! For each opened file we build a [`FileIndex`]: a single pass over the
//! [`crate::editor`] token stream that records every identifier occurrence
//! (sorted by position, for O(log n) lookup under the caret) and every
//! *definition* we can recognise — SystemVerilog `module`/`function`/`task`/
//! port/net/parameter declarations, and Python `def`/`class`/assignment targets.
//!
//! The index is intentionally heuristic and language-scoped (comments, string
//! literals and numbers are skipped because they carry non-identifier token
//! kinds), so it is cheap to rebuild on every keystroke and robust against
//! partially-typed code. It is used by go-to-definition (Ctrl+Click) and the
//! simulation value inlays, both of which map a caret/char offset to a name and
//! then resolve that name to its definition(s).
use crate::editor::Lang;
use std::collections::HashMap;

/// What kind of entity a definition names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Module,
    Function,
    Task,
    Class,
    /// A port (input/output/inout).
    Port,
    /// A net/variable (wire/logic/reg/…).
    Signal,
    /// A parameter/localparam.
    Param,
    /// A Python/assignment variable target.
    Variable,
    Unknown,
}

/// A named definition site. `start`/`end` are char indices of the *name* token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Def {
    pub name: String,
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    /// 1-based line the definition starts on (for jump + status text).
    pub line: usize,
}

/// One identifier occurrence (a reference or a definition's name token).
#[derive(Clone, Debug)]
struct Ident {
    start: usize,
    end: usize,
    name: String,
    /// 1-based line the occurrence sits on, for nearest-definition ordering.
    pub(crate) line: usize,
}

/// Per-file index: identifier occurrences (sorted by `start`) and definitions
/// grouped by name.
#[derive(Clone, Debug, Default)]
pub struct FileIndex {
    /// Identifier tokens sorted by start offset (binary-searchable).
    idents: Vec<Ident>,
    defs: Vec<Def>,
    by_name: HashMap<String, Vec<usize>>,
    /// Ports and parameters declared inside each named definition (module,
    /// function, …), in source order — what an instance of that module must
    /// (or may) connect. Built in the same scan; completion reads it.
    blocks: HashMap<String, Vec<(String, Kind)>>,
}

impl FileIndex {
    /// Build an index from `text` with a single raw scan that extracts every
    /// identifier word (skipping comments and string literals) and classifies
    /// declaration sites. Kept independent of the editor's token stream because
    /// that tokeniser coalesces adjacent punctuation+identifier runs, which
    /// would hide individual declaration names.
    pub fn build(text: &str, lang: Lang) -> FileIndex {
        let b: Vec<char> = text.chars().collect();
        let py = lang == Lang::Python;
        let n = b.len();

        // char index -> 1-based line, computed lazily as we advance.
        let mut line = 1usize;
        let mut line_at: Vec<usize> = vec![1usize; n + 1];
        for i in 0..n {
            if b[i] == '\n' {
                line += 1;
            }
            line_at[i] = line;
        }

        let sv_decl_kw = |w: &str| -> Option<Kind> {
            match w {
                "input" | "output" | "inout" => Some(Kind::Port),
                "parameter" | "localparam" => Some(Kind::Param),
                "wire" | "logic" | "reg" | "bit" | "byte" | "int" | "integer" | "shortint"
                | "longint" | "real" | "realtime" | "time" | "string" | "var" => Some(Kind::Signal),
                _ => None,
            }
        };
        let skip_kw = |w: &str| -> bool {
            matches!(
                w,
                "module"
                    | "function"
                    | "task"
                    | "class"
                    | "begin"
                    | "end"
                    | "if"
                    | "else"
                    | "for"
                    | "while"
                    | "always"
                    | "always_ff"
                    | "always_comb"
                    | "posedge"
                    | "negedge"
                    | "def"
                    | "return"
                    | "assign"
            )
        };

        let mut idents: Vec<Ident> = Vec::new();
        let mut defs: Vec<Def> = Vec::new();
        let mut decl: Option<Kind> = None; // active net/port/param declaration
        let mut def_kw: Option<Kind> = None; // pending module/function/task/class name
        // the named block whose ports/params we are inside, for `blocks`
        let mut cur_block: Option<String> = None;
        let mut blocks: HashMap<String, Vec<(String, Kind)>> = HashMap::new();

        let mut i = 0usize;
        while i < n {
            let c = b[i];
            // ---- comments / strings: skip wholesale, no identifiers inside ----
            if !py && c == '/' && b.get(i + 1) == Some(&'/') {
                while i < n && b[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if !py && c == '/' && b.get(i + 1) == Some(&'*') {
                i += 2;
                while i < n && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i = (i + 2).min(n);
                continue;
            }
            if py && c == '#' {
                while i < n && b[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if c == '"' || c == '\'' {
                i = skip_string(&b, i);
                continue;
            }
            if c == ';' {
                decl = None;
                def_kw = None;
                i += 1;
                continue;
            }
            // ---- identifier word ----
            if c.is_alphabetic() || c == '_' {
                let start = i;
                while i < n && (b[i].is_alphanumeric() || b[i] == '_') {
                    i += 1;
                }
                let word: String = b[start..i].iter().collect();
                let ln = line_at[start];

                if let Some(k) = sv_decl_kw(&word) {
                    // `output reg [3:0] b` — a direction word wins over the type
                    // word that follows it: b is a port, not just a reg.
                    decl = match (decl, k) {
                        (Some(p), Kind::Signal) if matches!(p, Kind::Port | Kind::Param) => Some(p),
                        _ => Some(k),
                    };
                    continue;
                }
                if matches!(
                    word.as_str(),
                    "endmodule" | "endfunction" | "endclass" | "endtask"
                ) {
                    cur_block = None;
                }
                if word == "module" {
                    def_kw = Some(Kind::Module);
                    continue;
                }
                if word == "function" {
                    def_kw = Some(Kind::Function);
                    continue;
                }
                if word == "task" {
                    def_kw = Some(Kind::Task);
                    continue;
                }
                if word == "class" {
                    def_kw = Some(Kind::Class);
                    continue;
                }
                if py && word == "def" {
                    def_kw = Some(Kind::Function);
                    continue;
                }
                if skip_kw(&word) {
                    continue;
                }

                idents.push(Ident {
                    start,
                    end: i,
                    name: word.clone(),
                    line: line_at[start],
                });

                let mut is_def = false;
                let mut kind = Kind::Unknown;
                if let Some(k) = def_kw {
                    kind = k;
                    is_def = true;
                    def_kw = None;
                } else if let Some(k) = decl {
                    kind = k;
                    is_def = true;
                }
                // Python assignment targets (`x = …`) are promoted where the '='
                // is seen, via the '='-lookahead branch below.
                if is_def {
                    if matches!(kind, Kind::Module | Kind::Function | Kind::Class) {
                        cur_block = Some(word.clone());
                    }
                    if let Some(cb) = cur_block.as_ref() {
                        if matches!(kind, Kind::Port | Kind::Param) {
                            blocks
                                .entry(cb.clone())
                                .or_default()
                                .push((word.clone(), kind));
                        }
                    }
                    defs.push(Def {
                        name: word,
                        kind,
                        start,
                        end: i,
                        line: ln,
                    });
                }
                continue;
            }
            if !c.is_whitespace() {
                // In Python, `name =` records `name` as a Variable; peek handled
                // by noting the current significant char for the next iteration.
                if c == '=' {
                    // attach: find the preceding ident we just pushed and tag it.
                    if py
                        && let Some(last) = idents.last()
                        && (b.get(i + 1) != Some(&'='))
                        && (b.get(i.wrapping_sub(1)) != Some(&'=') || true)
                    {
                        // If this '=' is a plain assignment (not ==), the last
                        // identifier was the target → promote to Variable def.
                        if b.get(i + 1) != Some(&'=') {
                            let id = last.clone();
                            defs.push(Def {
                                name: id.name,
                                kind: Kind::Variable,
                                start: id.start,
                                end: id.end,
                                line: line_at[id.start],
                            });
                        }
                    }
                }
            }
            i += 1;
        }

        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, d) in defs.iter().enumerate() {
            by_name.entry(d.name.clone()).or_default().push(idx);
        }

        FileIndex {
            idents,
            defs,
            by_name,
            blocks,
        }
    }

    /// Binary-search the identifier occurrence covering `idx` (inclusive), or
    /// the nearest identifier if `idx` falls in whitespace between two idents.
    pub fn ident_at(&self, idx: usize, text: &str) -> Option<(usize, usize, String)> {
        // Find the last ident whose start <= idx.
        let pos = self
            .idents
            .binary_search_by(|it| it.start.cmp(&idx))
            .unwrap_or_else(|p| p.saturating_sub(1));
        if pos >= self.idents.len() {
            return None;
        }
        let it = &self.idents[pos];
        if idx <= it.end {
            let s: String = text[it.start..it.end].chars().collect();
            return Some((it.start, it.end, s));
        }
        None
    }

    /// Owned view of the definitions of `name` in this file, in source order.
    pub fn defs_named(&self, name: &str) -> Vec<Def> {
        match self.by_name.get(name) {
            Some(idxs) => idxs.iter().map(|&i| self.defs[i].clone()).collect(),
            None => Vec::new(),
        }
    }

    /// Every definition, in source order.
    pub fn defs(&self) -> &[Def] {
        &self.defs
    }

    /// The ports and parameters declared inside the named block (module,
    /// function, …), in source order. Empty when no block of that name in this
    /// file declares any.
    pub fn block_decls(&self, name: &str) -> Vec<(String, Kind)> {
        self.blocks.get(name).cloned().unwrap_or_default()
    }

    /// True when `start..end` *is* a declaration name of this file — the word
    /// written after `module` / `function` / a net or port declaration. Following
    /// it would only move the caret to where it already stands, so it is not
    /// offered as a follow.
    pub fn is_def_site(&self, start: usize, end: usize) -> bool {
        self.defs.iter().any(|d| d.start == start && d.end == end)
    }
}

/// A name in the file being edited that Ctrl+Click would follow, and where it
/// would land. The editor underlines exactly these while Ctrl is held, so an
/// underlined name is one that really jumps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follow {
    /// char range of the name in the file being edited
    pub start: usize,
    pub end: usize,
    pub name: String,
    pub kind: Kind,
    /// the file the declaration lives in — the same file when it is local
    pub path: String,
    pub line: usize,
}

/// End (exclusive) of the string literal starting at char index `i`, honouring
/// escapes and (for Python) triple quotes. Shared by the raw scanner.
fn skip_string(b: &[char], mut i: usize) -> usize {
    let q = b[i];
    if b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q) {
        i += 3;
        while i < b.len() && !(b[i] == q && b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q)) {
            if b[i] == '\\' {
                i += 1;
            }
            i += 1;
        }
        return (i + 3).min(b.len());
    }
    i += 1;
    while i < b.len() && b[i] != q && b[i] != '\n' {
        if b[i] == '\\' {
            i += 1;
        }
        i += 1;
    }
    if i < b.len() && b[i] == q {
        i + 1
    } else {
        i.min(b.len())
    }
}

/// A resolved go-to-definition target in a specific file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GotoTarget {
    pub path: String,
    pub def: Def,
}

// --------------------------------------------------------------- folding

/// A collapsible block: `[start_line, end_line]` (1-based, inclusive) where the
/// header line has a matching closing line further down, so the body can be
/// hidden. Produced by [`fold_regions`] and consumed by the editor renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: usize,
    pub end: usize,
}

/// Detect fold regions for `text` in `lang`.
///
/// * SystemVerilog: `begin…end`, `module…endmodule`, `case…endcase`,
///   `function…endfunction`, `task…endtask`, `generate…endgenerate`, `fork…join`.
/// * Python: indentation-delimited blocks introduced by a line ending in `:`.
///
/// Only multi-line regions are returned (a region that fits one line is not
/// foldable). Comments and string literals are ignored so their contents never
/// create or break a block.
pub fn fold_regions(text: &str, lang: Lang) -> Vec<Region> {
    let b: Vec<char> = text.chars().collect();
    let n = b.len();
    let py = lang == Lang::Python;
    // line number for each char position (1-based), computed once.
    let mut line_at = vec![1usize; n + 1];
    let mut ln = 1usize;
    for i in 0..n {
        if b[i] == '\n' {
            ln += 1;
        }
        line_at[i] = ln;
    }

    let mut regions = Vec::new();

    if py {
        // Indentation model: stack of (indent, header_line). A block starts at a
        // code line whose stripped text ends in ':'; its body is every following
        // non-blank line indented deeper.
        let mut stack: Vec<(usize, usize)> = Vec::new();
        // iterate logical lines
        let mut i = 0usize;
        while i <= n {
            let start = i;
            while i < n && b[i] != '\n' {
                i += 1;
            }
            let end = i;
            let raw: String = b[start..end].iter().collect();
            let code = strip_comment_py(&raw);
            let trimmed = code.trim();
            if !trimmed.is_empty() {
                let indent = code.len() - code.trim_start().len();
                // close blocks whose indent has dropped to/below this line
                while let Some(&(top, hdr)) = stack.last() {
                    if indent <= top {
                        // the block ended on the previous line
                        let prev = line_hdr_prev(&line_at, &b, start);
                        if prev > hdr {
                            regions.push(Region {
                                start: hdr,
                                end: prev,
                            });
                        }
                        stack.pop();
                    } else {
                        break;
                    }
                }
                if trimmed.ends_with(':') {
                    stack.push((indent, line_at[start]));
                }
            }
            if i < n {
                i += 1;
            } else {
                break;
            }
        }
        // flush any blocks running to EOF
        let last_line = ln;
        while let Some((_, hdr)) = stack.pop() {
            if last_line > hdr {
                regions.push(Region {
                    start: hdr,
                    end: last_line,
                });
            }
        }
        regions.sort_by_key(|r| (r.start, r.end));
        return regions;
    }

    // SystemVerilog: token stack with paired keywords.
    let open = |w: &str| -> Option<(&'static str, usize)> {
        match w {
            "module" => Some(("module", 0)),
            "begin" => Some(("begin", 1)),
            "case" | "casez" | "casex" => Some(("case", 2)),
            "function" => Some(("function", 3)),
            "task" => Some(("task", 4)),
            "generate" => Some(("generate", 5)),
            "fork" => Some(("fork", 6)),
            _ => None,
        }
    };
    // close token -> the kind it pairs with
    let close = |w: &str| -> Option<&'static str> {
        match w {
            "endmodule" => Some("module"),
            "end" => Some("end"), // matches begin or fork
            "endcase" => Some("case"),
            "endfunction" => Some("function"),
            "endtask" => Some("task"),
            "endgenerate" => Some("generate"),
            "join" | "join_any" | "join_none" => Some("fork"),
            _ => None,
        }
    };
    // stack of (kind, start_line)
    let mut stack: Vec<(&'static str, usize)> = Vec::new();
    let mut i = 0usize;
    while i < n {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < n && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < n && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(n);
            continue;
        }
        if c == '"' || c == '\'' {
            i = skip_string(&b, i);
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let s0 = i;
            while i < n && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            let w: String = b[s0..i].iter().collect();
            if let Some((kind, _)) = open(&w) {
                stack.push((kind, line_at[s0]));
            } else if let Some(kind) = close(&w) {
                // pop the nearest matching kind; record its region.
                if let Some(pos) = stack.iter().rev().position(|&(k, _)| {
                    k == kind || (kind == "end" && (k == "begin" || k == "fork"))
                }) {
                    let idx = stack.len() - 1 - pos;
                    let (_kind, start_line) = stack[idx];
                    let end_line = line_at[i.saturating_sub(1)];
                    // discard any inner openers that weren't properly closed
                    stack.truncate(idx);
                    if end_line > start_line {
                        regions.push(Region {
                            start: start_line,
                            end: end_line,
                        });
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    regions.sort_by_key(|r| (r.start, r.end));
    regions
}

/// Strip a trailing `#` comment from a Python line (ignores `#` in strings —
/// good enough for the fold scanner, which only needs line structure).
fn strip_comment_py(line: &str) -> String {
    let mut out = String::new();
    let mut in_str: Option<char> = None;
    for c in line.chars() {
        if let Some(q) = in_str {
            out.push(c);
            if c == q {
                in_str = None;
            }
            continue;
        }
        if c == '"' || c == '\'' {
            in_str = Some(c);
            out.push(c);
            continue;
        }
        if c == '#' {
            break;
        }
        out.push(c);
    }
    out
}

/// The highest line number at or before char `start` (last line that exists
/// strictly before this one), used to bound a Python block's end.
fn line_hdr_prev(_line_at: &[usize], _b: &[char], start: usize) -> usize {
    // count newlines before `start`, +1 = the line index of `start`; the block
    // body's last line is one line above the current header that closed it.
    if start == 0 {
        return 1;
    }
    let cur = 1 + _b[..start].iter().filter(|&&c| c == '\n').count();
    cur.saturating_sub(1).max(1)
}

/// A stored index plus the content hash of the text it was built from.
struct IndexEntry {
    h: u64,
    ix: FileIndex,
}

/// Cross-file index over every open document. Rebuilt per file only when its
/// text changes (content-hash guard), so a keystroke rebuilds one file at most.
#[derive(Default)]
pub struct ProjectIndex {
    files: HashMap<String, IndexEntry>,
    /// Bumped whenever any file's index changes. A caller caching a derived list
    /// (the underline pass) has to know that indexing a *different* file can change
    /// the answer: `counter` in this buffer stops being unknown the moment
    /// counter.sv is indexed.
    stamp: u64,
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

impl ProjectIndex {
    /// (Re)build the index for one file, skipping the work when `text` is
    /// unchanged since the last call.
    pub fn set(&mut self, path: &str, text: &str, lang: Lang) {
        let h = fnv(text);
        if self.files.get(path).is_some_and(|e| e.h == h) {
            return;
        }
        self.files.insert(
            path.to_string(),
            IndexEntry {
                h,
                ix: FileIndex::build(text, lang),
            },
        );
        self.stamp += 1;
    }

    /// Changes every time a file's index is rebuilt or dropped.
    pub fn generation(&self) -> u64 {
        self.stamp
    }

    pub fn remove(&mut self, path: &str) {
        if self.files.remove(path).is_some() {
            self.stamp += 1;
        }
    }

    /// True when this file's text is indexed.
    pub fn knows(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    pub fn file(&self, path: &str) -> Option<&FileIndex> {
        self.files.get(path).map(|e| &e.ix)
    }

    /// Resolve the identifier under char offset `idx` in `path` to its
    /// definition(s), preferring the current file then other files (nearest
    /// by line distance). Returns [] when nothing is found.
    pub fn goto(&self, path: &str, idx: usize, text: &str) -> Vec<GotoTarget> {
        let Some(fi) = self.file(path) else {
            return Vec::new();
        };
        let Some((_s, _e, name)) = fi.ident_at(idx, text) else {
            return Vec::new();
        };
        self.candidates(path, &name, fi_line(text, idx))
    }

    /// Every definition of `name`, in the order a follow should offer them: the
    /// file being edited first (nearest line to `line`), then every other indexed
    /// file by path and line. `goto` and the underline pass share this, so a name
    /// that is underlined is a name the click can actually land on.
    fn candidates(&self, path: &str, name: &str, line: usize) -> Vec<GotoTarget> {
        let mut out: Vec<GotoTarget> = Vec::new();
        if let Some(fi) = self.file(path) {
            let mut same: Vec<Def> = fi.defs_named(name);
            same.sort_by_key(|d| (d.line as isize - line as isize).abs());
            out.extend(same.into_iter().map(|def| GotoTarget {
                path: path.to_string(),
                def,
            }));
        }
        let mut others: Vec<GotoTarget> = Vec::new();
        for (p, e) in &self.files {
            if p == path {
                continue;
            }
            for d in e.ix.defs_named(name) {
                others.push(GotoTarget {
                    path: p.clone(),
                    def: d,
                });
            }
        }
        others.sort_by(|a, b| a.path.cmp(&b.path).then(a.def.line.cmp(&b.def.line)));
        out.extend(others);
        out
    }

    /// Every name in `path` that Ctrl+Click would follow, with the declaration it
    /// would land on — the underline for "Ctrl makes this clickable".
    ///
    /// Two things are deliberately *not* underlined: a declaration's own name
    /// (clicking `counter` in `module counter` jumps to where the caret already
    /// is), and any name the index does not know a definition for. A name in a
    /// file that has never been opened or indexed is unknown, which is why
    /// `App::index_project_files` keeps the design's and the project's HDL files
    /// indexed: without it the underline would stop at the open tabs.
    pub fn followable(&self, path: &str) -> Vec<Follow> {
        let Some(fi) = self.file(path) else {
            return Vec::new();
        };
        let mut out: Vec<Follow> = Vec::new();
        // Resolve each distinct name once: a file repeats its few names many times.
        let mut seen: HashMap<String, Option<GotoTarget>> = HashMap::new();
        for it in &fi.idents {
            if fi.is_def_site(it.start, it.end) {
                continue;
            }
            let hit = seen
                .entry(it.name.clone())
                .or_insert_with_key(|name| self.candidates(path, name, it.line).into_iter().next());
            if let Some(t) = hit {
                out.push(Follow {
                    start: it.start,
                    end: it.end,
                    name: it.name.clone(),
                    kind: t.def.kind,
                    path: t.path.clone(),
                    line: t.def.line,
                });
            }
        }
        out
    }

    /// Definitions of every kind in a file, in source order (for the value
    /// inlay pass and folding headers).
    pub fn decls(&self, path: &str) -> Vec<Def> {
        self.file(path)
            .map(|f| f.defs().to_vec())
            .unwrap_or_default()
    }

    /// Where a module of this name is declared, anywhere the index knows about it.
    ///
    /// `goto` starts from a name written in the file being edited, which is not what
    /// the circuit board can offer: a chip on the board knows its module *type*, and
    /// that name may not be written anywhere in an open file. `from` is the file the
    /// question came from when there is one — a declaration there wins — and
    /// otherwise the first by path, so the same question always gets the same answer
    /// rather than whichever entry a HashMap happened to yield.
    pub fn find_module(&self, name: &str, from: Option<&str>) -> Option<GotoTarget> {
        let mut paths: Vec<&String> = self.files.keys().collect();
        paths.sort();
        let mut best: Option<GotoTarget> = None;
        for path in paths {
            let Some(def) = self.file(path).and_then(|f| {
                f.defs_named(name)
                    .into_iter()
                    .find(|d| d.kind == Kind::Module)
            }) else {
                continue;
            };
            if from == Some(path.as_str()) {
                return Some(GotoTarget {
                    path: path.clone(),
                    def,
                });
            }
            if best.is_none() {
                best = Some(GotoTarget {
                    path: path.clone(),
                    def,
                });
            }
        }
        best
    }

    /// The ports and parameters of a named module (or function), read from the
    /// file that declares it — `from` wins, then first by path, the same order
    /// `find_module` keeps so an instantiated name and a followed name resolve
    /// to the same declaration. Empty when the index has never seen that block.
    pub fn block_decls(&self, name: &str, from: Option<&str>) -> Vec<(String, Kind)> {
        let mut paths: Vec<&String> = self.files.keys().collect();
        paths.sort();
        let mut best: Option<Vec<(String, Kind)>> = None;
        for path in paths {
            let decls = self
                .file(path)
                .map(|f| f.block_decls(name))
                .unwrap_or_default();
            if decls.is_empty() {
                continue;
            }
            if from == Some(path.as_str()) {
                return decls;
            }
            if best.is_none() {
                best = Some(decls);
            }
        }
        best.unwrap_or_default()
    }

    /// Every module name the index has seen, sorted — so instantiation
    /// completion offers the project's modules in a stable order rather than
    /// whichever entry a HashMap yielded.
    pub fn module_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in self.files.values() {
            for d in e.ix.defs() {
                if d.kind == Kind::Module && !out.contains(&d.name) {
                    out.push(d.name.clone());
                }
            }
        }
        out.sort();
        out
    }
}

fn fi_line(text: &str, idx: usize) -> usize {
    1 + text[..idx.min(text.len())]
        .chars()
        .filter(|&c| c == '\n')
        .count()
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Lang;

    #[test]
    fn verilog_module_def_and_ident() {
        let src = "module counter(input clk, output [3:0] q);\n  reg [3:0] state;\nendmodule";
        let ix = FileIndex::build(src, Lang::Verilog);
        assert!(
            ix.defs_named("counter")
                .iter()
                .any(|d| d.kind == Kind::Module)
        );
        assert!(ix.defs_named("clk").iter().any(|d| d.kind == Kind::Port));
        assert!(ix.defs_named("q").iter().any(|d| d.kind == Kind::Port));
        assert!(
            ix.defs_named("state")
                .iter()
                .any(|d| d.kind == Kind::Signal)
        );
        // ident_at: "state" spans a known range on line 2.
        let off = src.find("state").unwrap();
        let (s, e, name) = ix.ident_at(off + 1, src).unwrap();
        assert_eq!(name, "state");
        assert_eq!(&src[s..e], "state");
    }

    #[test]
    fn ident_at_returns_none_off_identifier() {
        let src = "wire a ;";
        let ix = FileIndex::build(src, Lang::Verilog);
        // the ';' is clearly past every identifier's end → no match.
        let semi = src.find(';').unwrap();
        assert!(ix.ident_at(semi, src).is_none());
    }

    #[test]
    fn python_defs() {
        let src = "def add(a, b):\n    return a + b\nclass Foo:\n    pass";
        let ix = FileIndex::build(src, Lang::Python);
        assert!(
            ix.defs_named("add")
                .iter()
                .any(|d| d.kind == Kind::Function)
        );
        assert!(ix.defs_named("Foo").iter().any(|d| d.kind == Kind::Class));
    }

    #[test]
    fn cross_file_goto_prefers_same_file() {
        let mut ix = ProjectIndex::default();
        ix.set("/a/one.sv", "module shared; endmodule", Lang::Verilog);
        ix.set("/a/two.sv", "shared s();", Lang::Verilog);
        let src = "shared s();";
        let off = src.find("shared").unwrap();
        let got = ix.goto("/a/two.sv", off + 1, src);
        assert!(!got.is_empty());
        // The single shared-module definition lives in one.sv.
        assert_eq!(got[0].def.kind, Kind::Module);
        assert_eq!(got[0].path, "/a/one.sv");
    }

    /// The underline pass: every name Ctrl+Click would follow, with the declaration
    /// it would land on — including a module declared in a file the editor has not
    /// opened.
    #[test]
    fn a_module_instance_name_is_a_follow_to_the_file_that_declares_it() {
        let mut ix = ProjectIndex::default();
        let top =
            "module top;\n  counter #(.WIDTH(8)) u0 (.clk(clk));\n  wire [7:0] q;\nendmodule\n";
        ix.set("/a/top.sv", top, Lang::Verilog);
        ix.set(
            "/a/counter.sv",
            "// the counter\nmodule counter;\n  logic [7:0] q;\nendmodule\n",
            Lang::Verilog,
        );
        let f = ix.followable("/a/top.sv");
        let want = f
            .iter()
            .find(|x| x.name == "counter")
            .unwrap_or_else(|| panic!("counter is followable: {f:?}"));
        assert_eq!(
            &top[want.start..want.end],
            "counter",
            "the range is the whole word"
        );
        assert_eq!(want.path, "/a/counter.sv", "it lands in the other file");
        assert_eq!(want.kind, Kind::Module);
        assert_eq!(want.line, 2, "the line the declaration is really on");
    }

    /// Following a declaration's own name would only move the caret to where it
    /// already stands, so it is not underlined.
    #[test]
    fn a_declaration_name_is_not_offered_because_following_it_goes_nowhere() {
        let mut ix = ProjectIndex::default();
        let src = "module counter;\n  logic [7:0] q;\nendmodule\n";
        ix.set("/a/counter.sv", src, Lang::Verilog);
        let f = ix.followable("/a/counter.sv");
        assert!(
            f.iter().all(|x| x.name != "counter"),
            "the module's own name is not a follow: {f:?}"
        );
        assert!(
            f.iter().all(|x| x.name != "q"),
            "a declaration is not a follow either: {f:?}"
        );
    }

    /// A name nothing declares gets no underline: an underlined name that turns
    /// out to jump nowhere is worse than no underline at all.
    #[test]
    fn a_name_the_index_has_no_declaration_for_is_not_underlined() {
        let mut ix = ProjectIndex::default();
        let top = "module top;\n  counter u0 (.clk(clk));\nendmodule\n";
        ix.set("/a/top.sv", top, Lang::Verilog);
        let f = ix.followable("/a/top.sv");
        assert!(
            f.iter().all(|x| x.name != "counter"),
            "no indexed file declares counter: {f:?}"
        );
        assert!(
            f.iter().all(|x| x.name != "u0" && x.name != "clk"),
            "an instance name and a port name are not declarations of anything: {f:?}"
        );
    }

    /// The file being edited is searched too, and a name whose declaration is in it
    /// underlines to that file — the same file, a different line.
    /// A board chip knows its module type, not where that name happens to be
    /// written, so the board asks by name rather than by occurrence.
    #[test]
    fn a_module_is_found_by_name_when_no_file_had_been_asked_about_it() {
        let mut ix = ProjectIndex::default();
        ix.set(
            "/a/rtl/counter.sv",
            "module counter(input clk);\nendmodule\n",
            Lang::Verilog,
        );
        ix.set(
            "/a/rtl/top.sv",
            "module top(input clk);\ncounter u0(clk);\nendmodule\n",
            Lang::Verilog,
        );
        let t = ix
            .find_module("counter", None)
            .expect("the module is findable by name alone");
        assert_eq!(
            t.path, "/a/rtl/counter.sv",
            "it lands on the declaring file"
        );
        assert_eq!(t.def.kind, Kind::Module);
        assert_eq!(t.def.line, 1, "with a 1-based line for the status bar");
        assert!(
            ix.find_module("nope", None).is_none(),
            "a module nobody declares is not offered"
        );
        ix.set(
            "/a/lib/counter.sv",
            "module counter(input a);\nendmodule\n",
            Lang::Verilog,
        );
        assert_eq!(
            ix.find_module("counter", Some("/a/lib/counter.sv"))
                .expect("still found")
                .path,
            "/a/lib/counter.sv",
            "the file the question came from wins over an equally good match elsewhere"
        );
    }

    #[test]
    fn a_name_declared_later_in_the_same_file_is_still_a_follow() {
        let mut ix = ProjectIndex::default();
        let src = "module top;\n  assign y = q;\n  wire q;\nendmodule\n";
        ix.set("/a/top.sv", src, Lang::Verilog);
        let f = ix.followable("/a/top.sv");
        let q: Vec<&Follow> = f.iter().filter(|x| x.name == "q").collect();
        assert_eq!(
            q.len(),
            1,
            "the use of q is a follow, its declaration is not: {f:?}"
        );
        assert_eq!(q[0].path, "/a/top.sv");
        assert_eq!(q[0].kind, Kind::Signal);
        assert_eq!(q[0].line, 3);
    }

    #[test]
    fn fold_verilog_module_and_begin() {
        let src = "module m(\n  input a\n);\n  begin\n    x = 1;\n  end\nendmodule";
        let r = fold_regions(src, Lang::Verilog);
        // outer module spans lines 1..7; inner begin 4..6
        assert!(r.contains(&Region { start: 1, end: 7 }));
        assert!(r.contains(&Region { start: 4, end: 6 }));
    }

    #[test]
    fn fold_ignores_single_line_regions() {
        // `begin … end` on one line is not foldable.
        let src = "begin x = 1; end\n";
        let r = fold_regions(src, Lang::Verilog);
        assert!(r.is_empty());
    }

    #[test]
    fn fold_python_indent_blocks() {
        let src = "def f(x):\n    if x:\n        return 1\n    return 0\ndef g():\n    pass";
        let r = fold_regions(src, Lang::Python);
        // f's body covers lines 1..4, g's body 5..6
        assert!(r.contains(&Region { start: 1, end: 4 }));
        assert!(r.contains(&Region { start: 5, end: 6 }));
    }

    #[test]
    fn an_ansi_port_list_records_the_ports_of_its_module() {
        let fi = FileIndex::build(
            "module dff (input clk, output q);\nlocalparam W = 8;\nendmodule",
            Lang::Verilog,
        );
        let d = fi.block_decls("dff");
        assert_eq!(
            d,
            vec![
                ("clk".to_string(), Kind::Port),
                ("q".to_string(), Kind::Port),
                ("W".to_string(), Kind::Param),
            ]
        );
    }

    #[test]
    fn a_non_ansi_declaration_list_records_too() {
        let fi = FileIndex::build(
            "module cnt(a, b);\ninput a;\noutput reg [3:0] b;\nparameter N = 4;\nendmodule",
            Lang::Verilog,
        );
        let d = fi.block_decls("cnt");
        assert!(d.contains(&("a".to_string(), Kind::Port)));
        assert!(d.contains(&("b".to_string(), Kind::Port)));
        assert!(d.contains(&("N".to_string(), Kind::Param)));
        // ports after endmodule would be a different story — they are not here
        assert!(fi.block_decls("nope").is_empty());
    }

    #[test]
    fn block_decls_prefers_the_asking_file_then_sorted_path() {
        let mut p = ProjectIndex::default();
        p.set("z.sv", "module dup (input zz);\nendmodule", Lang::Verilog);
        p.set(
            "a.sv",
            "module dup (input aa, output bb);\nendmodule",
            Lang::Verilog,
        );
        let from_a: Vec<String> = p
            .block_decls("dup", Some("a.sv"))
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        let from_none: Vec<String> = p
            .block_decls("dup", None)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(from_a, vec!["aa".to_string(), "bb".to_string()]);
        // no asking file: a.sv sorts before z.sv, always
        assert_eq!(from_none, vec!["aa".to_string(), "bb".to_string()]);
    }

    #[test]
    fn module_names_are_sorted_and_deduped() {
        let mut p = ProjectIndex::default();
        p.set(
            "b.sv",
            "module zeta(); endmodule module alpha(); endmodule",
            Lang::Verilog,
        );
        p.set("a.sv", "module zeta(); endmodule", Lang::Verilog);
        assert_eq!(
            p.module_names(),
            vec!["alpha".to_string(), "zeta".to_string()]
        );
    }
}
