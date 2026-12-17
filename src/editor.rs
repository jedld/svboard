//! Code editor: syntax highlighting (SystemVerilog / Verilog / Python), editing
//! commands (auto-indent, indent/outdent, comment toggle, auto-pairing, line
//! duplication and moving), find & replace, go-to-line and the egui widget that
//! ties them together.
//!
//! The text transformations are pure functions over `char` indices so they can
//! be unit tested without a GUI.
use crate::fold;
use crate::theme::Theme;
use eframe::egui::{
    self, Color32, FontId, Key, Modifiers, Pos2, Rect, RichText, Shape, Stroke, Vec2,
};
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};

/// Width of one indentation level, in spaces.
pub const INDENT: usize = 4;

/// Where whitespace is drawn as a faint mark. Spaces are dots and tabs are dashes, both
/// at the height of a lower case letter — the mark has to read as "the gap here", not as
/// punctuation.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Whitespace {
    None,
    /// Only the whitespace with ink on one side: the gap that moves a column without
    /// being obvious.
    Boundary,
    /// Every space and tab.
    #[default]
    All,
    /// Only inside the selection.
    Selection,
}

impl Whitespace {
    pub fn parse(s: &str) -> Whitespace {
        match s {
            "none" => Whitespace::None,
            "boundary" => Whitespace::Boundary,
            "selection" => Whitespace::Selection,
            _ => Whitespace::All,
        }
    }
}

/// How the editor indents, and what it draws so that column alignment is visible
/// instead of inferred. A Verilog port list, a pin map and a register table are all
/// aligned by column, so the invisible part of a line is part of the reading.
#[derive(Clone, Debug)]
pub struct Opts {
    /// Columns a tab is worth, and how deep one level of indentation is.
    pub tab_size: usize,
    /// Whether Tab types spaces or a tab character. Spaces keep the alignment for
    /// everyone; a tab aligns only where its stop happens to be set.
    pub insert_spaces: bool,
    pub whitespace: Whitespace,
    /// Columns to draw a faint rule at: the margin a line should not cross.
    pub rulers: Vec<usize>,
    /// The HDL completion popup: keyword + word + symbol + port candidates,
    /// auto-shown while typing and on Ctrl+Space.
    pub intellisense: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            tab_size: INDENT,
            insert_spaces: true,
            whitespace: Whitespace::All,
            rulers: vec![80],
            intellisense: true,
        }
    }
}

impl Opts {
    /// Spaces needed to reach the next tab stop from `col`.
    pub fn spaces_to_stop(&self, col: usize) -> usize {
        let t = self.tab_size.max(1);
        t - col % t
    }

    /// What the Tab key types.
    pub fn typed(&self) -> String {
        if self.insert_spaces {
            " ".repeat(self.tab_size.max(1))
        } else {
            "\t".to_string()
        }
    }
}

/// Language of an edited file, chosen from its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Python,
    Verilog,
    Plain,
}

/// Pick the language from a file name or path.
pub fn lang_of(path: &str) -> Lang {
    let p = path.to_ascii_lowercase();
    if p.ends_with(".py") {
        Lang::Python
    } else if [".sv", ".v", ".svh", ".vh"].iter().any(|e| p.ends_with(e)) {
        Lang::Verilog
    } else {
        Lang::Plain
    }
}

// ------------------------------------------------------------------ tokens

/// Syntactic class of a token, mapped to a colour by the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Keyword,
    Type,
    Number,
    Str,
    Comment,
    Directive,
    SysTask,
    Function,
    Decorator,
    Builtin,
}

/// A run of characters `[start, end)` (char indices) of one [`Kind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

const SV_KEYWORDS: &[&str] = &[
    "module",
    "endmodule",
    "macromodule",
    "input",
    "output",
    "inout",
    "ref",
    "assign",
    "deassign",
    "always",
    "always_ff",
    "always_comb",
    "always_latch",
    "begin",
    "end",
    "if",
    "else",
    "case",
    "casez",
    "casex",
    "endcase",
    "default",
    "for",
    "foreach",
    "while",
    "do",
    "repeat",
    "forever",
    "break",
    "continue",
    "return",
    "generate",
    "endgenerate",
    "parameter",
    "localparam",
    "defparam",
    "posedge",
    "negedge",
    "edge",
    "or",
    "and",
    "nand",
    "nor",
    "xor",
    "xnor",
    "not",
    "buf",
    "function",
    "endfunction",
    "task",
    "endtask",
    "automatic",
    "static",
    "typedef",
    "enum",
    "struct",
    "union",
    "packed",
    "signed",
    "unsigned",
    "initial",
    "final",
    "import",
    "export",
    "package",
    "endpackage",
    "interface",
    "endinterface",
    "modport",
    "class",
    "endclass",
    "extends",
    "new",
    "virtual",
    "fork",
    "join",
    "join_any",
    "join_none",
    "wait",
    "disable",
    "const",
    "var",
    "unique",
    "priority",
    "inside",
    "iff",
    "assert",
    "assume",
    "cover",
    "property",
    "endproperty",
    "sequence",
    "endsequence",
    "program",
    "endprogram",
    "clocking",
    "endclocking",
    "specify",
    "endspecify",
    "primitive",
    "endprimitive",
    "table",
    "endtable",
    "force",
    "release",
    "supply0",
    "supply1",
    "tri",
    "void",
    "null",
    "this",
    "super",
    "local",
    "protected",
    "extern",
    "pure",
    "with",
    "matches",
    "tagged",
    "type",
    "config",
    "endconfig",
    "design",
    "instance",
    "liblist",
    "use",
];

const SV_TYPES: &[&str] = &[
    "logic",
    "wire",
    "reg",
    "bit",
    "byte",
    "shortint",
    "int",
    "longint",
    "integer",
    "time",
    "real",
    "realtime",
    "shortreal",
    "string",
    "chandle",
    "event",
    "genvar",
    "uwire",
    "wand",
    "wor",
    "tri0",
    "tri1",
    "triand",
    "trior",
    "trireg",
];

const PY_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "match", "case", "nonlocal", "not", "or", "pass", "raise", "return",
    "try", "while", "with", "yield",
];

const PY_BUILTINS: &[&str] = &[
    "self",
    "cls",
    "print",
    "len",
    "range",
    "int",
    "str",
    "float",
    "bool",
    "list",
    "dict",
    "set",
    "tuple",
    "abs",
    "min",
    "max",
    "sum",
    "sorted",
    "enumerate",
    "zip",
    "map",
    "filter",
    "any",
    "all",
    "open",
    "isinstance",
    "type",
    "hex",
    "bin",
    "oct",
    "round",
    "reversed",
    "super",
    "repr",
    "format",
    "iter",
    "next",
    "bytes",
    "object",
    "Exception",
    "ValueError",
    "TypeError",
    "KeyError",
    "AssertionError",
    "RuntimeError",
];

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Split `text` into classified tokens that cover it completely and in order.
pub fn tokenize(text: &str, lang: Lang) -> Vec<Token> {
    let b: Vec<char> = text.chars().collect();
    let mut out: Vec<Token> = Vec::new();
    let mut push = |start: usize, end: usize, kind: Kind| {
        if start >= end {
            return;
        }
        match out.last_mut() {
            Some(t) if t.kind == kind && t.end == start && kind == Kind::Plain => t.end = end,
            _ => out.push(Token { start, end, kind }),
        }
    };
    if lang == Lang::Plain {
        push(0, b.len(), Kind::Plain);
        return out;
    }
    let py = lang == Lang::Python;
    let at = |i: usize| b.get(i).copied();
    let mut i = 0;
    // previous significant word, used to colour the name after `def` / `class`
    let mut prev_word = String::new();
    while i < b.len() {
        let c = b[i];
        let start = i;
        if (py && c == '#') || (!py && c == '/' && at(i + 1) == Some('/')) {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            push(start, i, Kind::Comment);
        } else if !py && c == '/' && at(i + 1) == Some('*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && at(i + 1) == Some('/')) {
                i += 1;
            }
            i = (i + 2).min(b.len());
            push(start, i, Kind::Comment);
        } else if c == '"' || (py && c == '\'') {
            i = scan_string(&b, i, py);
            push(start, i, Kind::Str);
        } else if !py && c == '`' && at(i + 1).is_some_and(is_ident_start) {
            i += 1;
            while i < b.len() && is_ident_char(b[i]) {
                i += 1;
            }
            push(start, i, Kind::Directive);
        } else if !py && c == '$' && at(i + 1).is_some_and(is_ident_start) {
            i += 1;
            while i < b.len() && is_ident_char(b[i]) {
                i += 1;
            }
            push(start, i, Kind::SysTask);
        } else if py
            && c == '@'
            && b[..i]
                .iter()
                .rev()
                .take_while(|&&x| x != '\n')
                .all(|x| x.is_whitespace())
        {
            i += 1;
            while i < b.len() && (is_ident_char(b[i]) || b[i] == '.') {
                i += 1;
            }
            push(start, i, Kind::Decorator);
        } else if c.is_ascii_digit()
            || (py && c == '.' && at(i + 1).is_some_and(|d| d.is_ascii_digit()))
            || (!py && c == '\'' && at(i + 1).is_some_and(|d| "sSbBoOdDhH01xXzZ".contains(d)))
        {
            i = scan_number(&b, i, py);
            push(start, i, Kind::Number);
        } else if is_ident_start(c) {
            // string prefixes such as f"..", rb'..'
            if py {
                let mut j = i;
                while j < b.len() && j - i < 2 && "rRbBfFuU".contains(b[j]) {
                    j += 1;
                }
                if j > i && matches!(at(j), Some('"') | Some('\'')) {
                    i = scan_string(&b, j, true);
                    push(start, i, Kind::Str);
                    continue;
                }
            }
            while i < b.len() && is_ident_char(b[i]) {
                i += 1;
            }
            let w: String = b[start..i].iter().collect();
            let next = b[i..]
                .iter()
                .find(|c| !c.is_whitespace() && **c != '\n')
                .copied();
            let kind = if py {
                if PY_KEYWORDS.contains(&w.as_str()) {
                    Kind::Keyword
                } else if prev_word == "def" || prev_word == "class" {
                    Kind::Function
                } else if PY_BUILTINS.contains(&w.as_str()) {
                    Kind::Builtin
                } else if next == Some('(') {
                    Kind::Function
                } else {
                    Kind::Plain
                }
            } else if SV_KEYWORDS.contains(&w.as_str()) {
                Kind::Keyword
            } else if SV_TYPES.contains(&w.as_str()) {
                Kind::Type
            } else if next == Some('(') {
                Kind::Function
            } else {
                Kind::Plain
            };
            prev_word = w;
            push(start, i, kind);
        } else {
            i += 1;
            push(start, i, Kind::Plain);
        }
    }
    out
}

/// End (exclusive) of the string literal starting at `i`.
fn scan_string(b: &[char], mut i: usize, py: bool) -> usize {
    let q = b[i];
    if py && b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q) {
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

/// End (exclusive) of the numeric literal starting at `i` (`8'hFF`, `1_000`, `0x1f`, `1.5e-3`).
fn scan_number(b: &[char], mut i: usize, py: bool) -> usize {
    while i < b.len() {
        let c = b[i];
        let exp_sign = (c == '+' || c == '-')
            && i > 0
            && matches!(b[i - 1], 'e' | 'E')
            && py
            && b[..i]
                .iter()
                .rev()
                .take_while(|x| x.is_alphanumeric() || **x == '.')
                .any(|x| x.is_ascii_digit());
        let frac = c == '.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit());
        if c.is_alphanumeric() || c == '_' || c == '\'' || frac || exp_sign {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Colours used for each token class.
#[derive(Clone, Copy)]
struct Palette {
    plain: Color32,
    keyword: Color32,
    ty: Color32,
    number: Color32,
    string: Color32,
    comment: Color32,
    directive: Color32,
    systask: Color32,
    function: Color32,
    decorator: Color32,
    builtin: Color32,
}

fn palette(light: bool) -> Palette {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    if light {
        Palette {
            plain: c(0x1f, 0x1f, 0x1f),
            keyword: c(0x00, 0x00, 0xff),
            ty: c(0x26, 0x7f, 0x99),
            number: c(0x09, 0x86, 0x58),
            string: c(0xa3, 0x15, 0x15),
            comment: c(0x00, 0x80, 0x00),
            directive: c(0xaf, 0x00, 0xdb),
            systask: c(0x79, 0x5e, 0x26),
            function: c(0x79, 0x5e, 0x26),
            decorator: c(0x79, 0x5e, 0x26),
            builtin: c(0x04, 0x51, 0xa5),
        }
    } else {
        Palette {
            plain: c(0xd4, 0xd4, 0xd4),
            keyword: c(0xc5, 0x86, 0xc0),
            ty: c(0x4e, 0xc9, 0xb0),
            number: c(0xb5, 0xce, 0xa8),
            string: c(0xce, 0x91, 0x78),
            comment: c(0x6a, 0x99, 0x55),
            directive: c(0x9c, 0xdc, 0xfe),
            systask: c(0xdc, 0xdc, 0xaa),
            function: c(0xdc, 0xdc, 0xaa),
            decorator: c(0xdc, 0xdc, 0xaa),
            builtin: c(0x56, 0x9c, 0xd6),
        }
    }
}

impl Palette {
    fn of(&self, k: Kind) -> Color32 {
        match k {
            Kind::Plain => self.plain,
            Kind::Keyword => self.keyword,
            Kind::Type => self.ty,
            Kind::Number => self.number,
            Kind::Str => self.string,
            Kind::Comment => self.comment,
            Kind::Directive => self.directive,
            Kind::SysTask => self.systask,
            Kind::Function => self.function,
            Kind::Decorator => self.decorator,
            Kind::Builtin => self.builtin,
        }
    }
}

/// Build a coloured text layout for `text`.
pub fn highlight(th: &Theme, text: &str, lang: Lang, wrap: f32, size: f32) -> LayoutJob {
    let pal = palette(th.light);
    let font = FontId::monospace(size);
    let chars: Vec<char> = text.chars().collect();
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    for t in tokenize(text, lang) {
        let s: String = chars[t.start..t.end].iter().collect();
        job.append(&s, 0.0, TextFormat::simple(font.clone(), pal.of(t.kind)));
    }
    job
}

// ----------------------------------------------------------- text commands

/// Result of an editing command: the new text and selection (anchor, head).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    pub sel: (usize, usize),
}

fn line_start(b: &[char], i: usize) -> usize {
    b[..i.min(b.len())]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |p| p + 1)
}

fn line_end(b: &[char], i: usize) -> usize {
    let i = i.min(b.len());
    b[i..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(b.len(), |p| i + p)
}

fn leading_ws(s: &str) -> &str {
    &s[..s.len() - s.trim_start_matches([' ', '\t']).len()]
}

fn words(s: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if is_ident_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            v.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        v.push(cur);
    }
    v
}

fn strip_comment(line: &str, lang: Lang) -> &str {
    let pat = if lang == Lang::Python { "#" } else { "//" };
    line.find(pat).map_or(line, |p| &line[..p])
}

/// Whether the next line should be indented one level deeper after `line`.
fn opens_block(line: &str, lang: Lang) -> bool {
    let code = strip_comment(line, lang).trim_end();
    if code.ends_with(['(', '[', '{']) {
        return true;
    }
    match lang {
        Lang::Python => code.ends_with(':'),
        Lang::Verilog => {
            let w = words(code);
            if w.iter().any(|x| x == "begin") && !w.iter().any(|x| x == "end") {
                return true;
            }
            const OPENERS: &[&str] = &[
                "module",
                "interface",
                "package",
                "function",
                "task",
                "class",
                "program",
                "case",
                "casez",
                "casex",
                "generate",
                "fork",
                "clocking",
                "specify",
                "primitive",
                "table",
                "property",
                "sequence",
            ];
            w.first().is_some_and(|f| OPENERS.contains(&f.as_str()))
        }
        Lang::Plain => false,
    }
}

/// Whether `line` (a complete line) closes a block and should be dedented itself.
fn closes_block(line: &str, lang: Lang) -> bool {
    let t = line.trim_start();
    match lang {
        Lang::Verilog => {
            let w = words(strip_comment(t, lang));
            w.first()
                .is_some_and(|f| f.starts_with("end") || f.starts_with("join"))
                || t.starts_with(['}', ')', ']'])
        }
        _ => t.starts_with(['}', ')', ']']),
    }
}

/// Insert a newline at the selection, keeping (and adjusting) the indentation.
pub fn newline(text: &str, sel: (usize, usize), lang: Lang, o: &Opts) -> Edit {
    let mut b: Vec<char> = text.chars().collect();
    let (lo, hi) = (sel.0.min(sel.1).min(b.len()), sel.0.max(sel.1).min(b.len()));
    let ls = line_start(&b, lo);
    let le = line_end(&b, hi);
    let before: String = b[ls..lo].iter().collect();
    let after: String = b[hi..le].iter().collect();
    let mut indent = leading_ws(&before).to_string();
    let mut lo = lo;
    let mut hi = hi;

    // dedent a closing line (`end`, `}`) when Enter is pressed at its end
    let full_line: String = b[ls..lo].iter().collect();
    let unit = if o.insert_spaces {
        " ".repeat(o.tab_size.max(1))
    } else {
        "\t".to_string()
    };
    let uw = unit.chars().count();
    if after.trim().is_empty() && closes_block(&full_line, lang) && indent.len() >= uw {
        b.drain(ls..ls + uw);
        indent.truncate(indent.len() - uw);
        lo -= uw;
        hi -= uw;
    }
    // Python: the line after return/pass/break/... returns to the outer level
    let before_now: String = b[line_start(&b, lo)..lo].iter().collect();
    if lang == Lang::Python {
        let w = words(strip_comment(&before_now, lang));
        if w.first()
            .is_some_and(|f| ["return", "pass", "break", "continue", "raise"].contains(&f.as_str()))
            && !before_now.trim_end().ends_with(':')
            && indent.len() >= uw
        {
            indent.truncate(indent.len() - uw);
        }
    }
    let extra = if opens_block(&before_now, lang) {
        unit.clone()
    } else {
        String::new()
    };
    let tail_closes = !extra.is_empty() && {
        let t = after.trim_start();
        t.starts_with(['}', ')', ']'])
            || (lang == Lang::Verilog && words(t).first().is_some_and(|f| f.starts_with("end")))
    };

    let mut ins: Vec<char> = Vec::new();
    ins.push('\n');
    ins.extend(indent.chars());
    ins.extend(extra.chars());
    let caret = lo + ins.len();
    if tail_closes {
        ins.push('\n');
        ins.extend(indent.chars());
    }
    if tail_closes {
        while b.get(hi).is_some_and(|c| *c == ' ' || *c == '\t') {
            hi += 1;
        }
    }
    b.splice(lo..hi, ins);
    Edit {
        text: b.into_iter().collect(),
        sel: (caret, caret),
    }
}

/// Lines (as `[start, end)` char ranges) touched by the selection; a selection
/// that ends at the very start of a line does not include that line.
fn selected_lines(b: &[char], lo: usize, hi: usize) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let mut s = line_start(b, lo);
    loop {
        let e = line_end(b, s);
        lines.push((s, e));
        if e >= hi.max(lo) || e >= b.len() {
            break;
        }
        s = e + 1;
        if s >= hi && hi > lo {
            break;
        }
    }
    lines
}

/// Replace each selected line using `f`, which returns the new line and the
/// `(column, delta)` where characters were inserted (+) or removed (-); the
/// selection is shifted to match.
fn transform_lines(
    text: &str,
    sel: (usize, usize),
    f: impl Fn(&str) -> (String, usize, isize),
) -> Edit {
    let b: Vec<char> = text.chars().collect();
    let (lo, hi) = (sel.0.min(sel.1).min(b.len()), sel.0.max(sel.1).min(b.len()));
    let lines = selected_lines(&b, lo, hi);
    let mut out: Vec<char> = b[..lines[0].0].to_vec();
    // per line: old start, old end, change column, change delta, accumulated shift before the line
    let mut info: Vec<(usize, usize, usize, isize, isize)> = Vec::new();
    let mut shift: isize = 0;
    for (k, &(s, e)) in lines.iter().enumerate() {
        let old: String = b[s..e].iter().collect();
        let (new, col, delta) = f(&old);
        info.push((s, e, col, delta, shift));
        shift += new.chars().count() as isize - (e - s) as isize;
        out.extend(new.chars());
        if k + 1 < lines.len() {
            out.push('\n');
        }
    }
    out.extend(b[lines.last().map_or(0, |l| l.1)..].iter());
    let map = |p: usize| -> usize {
        let Some(&(s, _, col, delta, before)) = info.iter().find(|x| p >= x.0 && p <= x.1) else {
            return (p as isize + shift).max(0) as usize;
        };
        let c = p - s;
        let local = if c >= col {
            delta.max(-((c - col) as isize))
        } else {
            0
        };
        (p as isize + before + local).max(0) as usize
    };
    Edit {
        text: out.into_iter().collect(),
        sel: (map(sel.0), map(sel.1)),
    }
}

/// Tab key: indent the selected lines, or insert spaces up to the next tab stop.
pub fn indent(text: &str, sel: (usize, usize), o: &Opts) -> Edit {
    let b: Vec<char> = text.chars().collect();
    let (lo, hi) = (sel.0.min(sel.1).min(b.len()), sel.0.max(sel.1).min(b.len()));
    let multi = b[lo..hi].contains(&'\n');
    if !multi {
        let col = lo - line_start(&b, lo);
        let ins = if o.insert_spaces {
            " ".repeat(o.spaces_to_stop(col))
        } else {
            "\t".to_string()
        };
        let n = ins.chars().count();
        let mut nb = b.clone();
        nb.splice(lo..hi, ins.chars());
        return Edit {
            text: nb.into_iter().collect(),
            sel: (lo + n, lo + n),
        };
    }
    let unit = o.typed();
    let width = if o.insert_spaces {
        o.tab_size.max(1)
    } else {
        1
    };
    transform_lines(text, sel, |l| {
        if l.trim().is_empty() {
            (l.to_string(), 0, 0)
        } else {
            (format!("{unit}{l}"), 0, width as isize)
        }
    })
}

/// Shift+Tab: remove one indentation level from the selected lines.
pub fn outdent(text: &str, sel: (usize, usize), o: &Opts) -> Edit {
    let t = o.tab_size.max(1);
    transform_lines(text, sel, |l| {
        let n = if l.starts_with('\t') {
            1
        } else {
            l.chars().take(t).take_while(|c| *c == ' ').count()
        };
        (l.chars().skip(n).collect(), 0, -(n as isize))
    })
}

/// Comment prefix for a language.
pub fn comment_prefix(lang: Lang) -> &'static str {
    if lang == Lang::Python { "#" } else { "//" }
}

/// Toggle line comments on the selected lines.
pub fn toggle_comment(text: &str, sel: (usize, usize), lang: Lang) -> Edit {
    let b: Vec<char> = text.chars().collect();
    let (lo, hi) = (sel.0.min(sel.1).min(b.len()), sel.0.max(sel.1).min(b.len()));
    let lines = selected_lines(&b, lo, hi);
    let pre = comment_prefix(lang);
    let texts: Vec<String> = lines
        .iter()
        .map(|&(s, e)| b[s..e].iter().collect())
        .collect();
    let code: Vec<&String> = texts.iter().filter(|l| !l.trim().is_empty()).collect();
    let all_commented = !code.is_empty() && code.iter().all(|l| l.trim_start().starts_with(pre));
    let min_indent = code.iter().map(|l| leading_ws(l).len()).min().unwrap_or(0);
    transform_lines(text, sel, |l| {
        if l.trim().is_empty() {
            (l.to_string(), 0, 0)
        } else if all_commented {
            let ws = leading_ws(l).len();
            let rest = &l[ws + pre.len()..];
            let space = usize::from(rest.starts_with(' '));
            (
                format!("{}{}", &l[..ws], &rest[space..]),
                ws,
                -((pre.len() + space) as isize),
            )
        } else {
            (
                format!("{}{pre} {}", &l[..min_indent], &l[min_indent..]),
                min_indent,
                pre.len() as isize + 1,
            )
        }
    })
}

/// Duplicate the lines touched by the selection below themselves.
pub fn duplicate_lines(text: &str, sel: (usize, usize)) -> Edit {
    let mut b: Vec<char> = text.chars().collect();
    let (lo, hi) = (sel.0.min(sel.1).min(b.len()), sel.0.max(sel.1).min(b.len()));
    let lines = selected_lines(&b, lo, hi);
    let (s, e) = (lines[0].0, lines.last().unwrap().1);
    let mut block: Vec<char> = vec!['\n'];
    block.extend(b[s..e].iter());
    let n = block.len();
    b.splice(e..e, block);
    Edit {
        text: b.into_iter().collect(),
        sel: (sel.0 + n, sel.1 + n),
    }
}

/// Move the selected lines one line up (`up`) or down; `None` at the edges.
pub fn move_lines(text: &str, sel: (usize, usize), up: bool) -> Option<Edit> {
    let b: Vec<char> = text.chars().collect();
    let (lo, hi) = (sel.0.min(sel.1).min(b.len()), sel.0.max(sel.1).min(b.len()));
    let lines = selected_lines(&b, lo, hi);
    let (s, e) = (lines[0].0, lines.last().unwrap().1);
    let (ns, ne, shift): (usize, usize, isize);
    if up {
        if s == 0 {
            return None;
        }
        let ps = line_start(&b, s - 1);
        (ns, ne, shift) = (ps, e, -((s - ps) as isize));
        let moved: Vec<char> = b[s..e]
            .iter()
            .chain(['\n'].iter())
            .chain(b[ps..s - 1].iter())
            .copied()
            .collect();
        let mut nb = b.clone();
        nb.splice(ns..ne, moved);
        return Some(Edit {
            text: nb.into_iter().collect(),
            sel: (
                (sel.0 as isize + shift) as usize,
                (sel.1 as isize + shift) as usize,
            ),
        });
    }
    if e >= b.len() {
        return None;
    }
    let ne2 = line_end(&b, e + 1);
    let shift = (ne2 - e) as isize;
    let moved: Vec<char> = b[e + 1..ne2]
        .iter()
        .chain(['\n'].iter())
        .chain(b[s..e].iter())
        .copied()
        .collect();
    let mut nb = b.clone();
    nb.splice(s..ne2, moved);
    Some(Edit {
        text: nb.into_iter().collect(),
        sel: (
            (sel.0 as isize + shift) as usize,
            (sel.1 as isize + shift) as usize,
        ),
    })
}

/// Handle a typed bracket/quote: auto-close, wrap the selection, or type over a closing char.
pub fn auto_pair(text: &str, sel: (usize, usize), typed: char, lang: Lang) -> Option<Edit> {
    let close = match typed {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '"' => '"',
        '\'' if lang == Lang::Python => '\'',
        ')' | ']' | '}' => typed,
        _ => return None,
    };
    let b: Vec<char> = text.chars().collect();
    let (lo, hi) = (sel.0.min(sel.1).min(b.len()), sel.0.max(sel.1).min(b.len()));
    let next = b.get(hi).copied();
    let prev = if lo > 0 { b.get(lo - 1).copied() } else { None };
    let closing_only = matches!(typed, ')' | ']' | '}');
    if closing_only || (typed == close && next == Some(typed) && lo == hi) {
        if next == Some(typed) && lo == hi {
            return Some(Edit {
                text: text.to_string(),
                sel: (lo + 1, lo + 1),
            });
        }
        return None;
    }
    if lo != hi {
        let mut nb = b.clone();
        nb.insert(hi, close);
        nb.insert(lo, typed);
        return Some(Edit {
            text: nb.into_iter().collect(),
            sel: (lo + 1, hi + 1),
        });
    }
    let quote = typed == close;
    if quote && prev.is_some_and(|c| c.is_alphanumeric() || c == '\\') {
        return None;
    }
    if next.is_none_or(|c| c.is_whitespace() || ")]},;".contains(c)) {
        let mut nb = b.clone();
        nb.splice(lo..lo, [typed, close]);
        return Some(Edit {
            text: nb.into_iter().collect(),
            sel: (lo + 1, lo + 1),
        });
    }
    None
}

/// 1-based `(line, column)` of char index `idx`.
pub fn line_col(text: &str, idx: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, c) in text.chars().enumerate() {
        if i >= idx {
            break;
        }
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// Char index of the start of 1-based `line` (clamped to the last line).
pub fn line_start_index(text: &str, line: usize) -> usize {
    let mut cur = 1;
    for (i, c) in text.chars().enumerate() {
        if cur >= line {
            return i;
        }
        if c == '\n' {
            cur += 1;
            if cur >= line {
                return i + 1;
            }
        }
    }
    text.chars()
        .count()
        .saturating_sub(text.chars().rev().take_while(|c| *c != '\n').count())
}

// ------------------------------------------------------------ find/replace

/// All non-overlapping matches of `needle` as `(start, end)` char ranges.
pub fn find_all(text: &str, needle: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let fold = |c: char| {
        if case_sensitive {
            c
        } else {
            c.to_lowercase().next().unwrap_or(c)
        }
    };
    let h: Vec<char> = text.chars().map(fold).collect();
    let n: Vec<char> = needle.chars().map(fold).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + n.len() <= h.len() {
        if h[i..i + n.len()] == n[..] {
            out.push((i, i + n.len()));
            i += n.len();
        } else {
            i += 1;
        }
    }
    out
}

/// Replace the char range `range` with `with`.
pub fn replace_range(text: &str, range: (usize, usize), with: &str) -> String {
    let mut b: Vec<char> = text.chars().collect();
    b.splice(range.0..range.1.min(b.len()), with.chars());
    b.into_iter().collect()
}

/// Replace every match; returns the new text and the number of replacements.
pub fn replace_all(text: &str, needle: &str, with: &str, case_sensitive: bool) -> (String, usize) {
    let matches = find_all(text, needle, case_sensitive);
    let mut out = String::new();
    let mut last = 0;
    let b: Vec<char> = text.chars().collect();
    for &(s, e) in &matches {
        out.extend(&b[last..s]);
        out.push_str(with);
        last = e;
    }
    out.extend(&b[last..]);
    (out, matches.len())
}

// ---------------------------------------------------------- the clipboard
//
// The three words every text editor's right-click menu leads with. They are plain
// functions over the buffer rather than clipboard calls, because what a menu item has to
// get right is the buffer: which half of a dragged selection is which end, where the
// caret ends up, and what a pasted block's line endings become. egui's own Ctrl+C /
// Ctrl+X / Ctrl+V path does the same thing from a keyboard event; both have to agree, or
// the menu and the shortcut would be two different editors.

/// What a clipboard action does: the text it hands to the clipboard (`None` for a paste,
/// which takes rather than gives), the text afterwards, and where the caret lands. Char
/// offsets, like every other position in this module.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipEdit {
    pub clipboard: Option<String>,
    pub text: String,
    pub caret: usize,
}

/// The selection as `(low, high)` whichever way it was dragged: egui's `primary` is
/// where the caret is, not where the selection starts, so dragging right-to-left would
/// otherwise cut an empty range and delete nothing.
fn ordered(sel: (usize, usize)) -> (usize, usize) {
    (sel.0.min(sel.1), sel.0.max(sel.1))
}

/// Copy hands over the selection and touches nothing. `None` when there is no selection:
/// there is nothing to copy, which is why the menu item is greyed rather than silently
/// doing nothing.
pub fn copy(text: &str, sel: (usize, usize)) -> Option<String> {
    let (a, b) = ordered(sel);
    if b <= a {
        return None;
    }
    Some(text.chars().skip(a).take(b - a).collect())
}

/// Cut is copy plus removal. The caret stays at the start of what was removed, which is
/// where the hand already is.
pub fn cut(text: &str, sel: (usize, usize)) -> Option<ClipEdit> {
    let (a, b) = ordered(sel);
    let clip = copy(text, sel)?;
    Some(ClipEdit {
        clipboard: Some(clip),
        text: replace_range(text, (a, b), ""),
        caret: a,
    })
}

/// Paste puts `pasted` over the selection, with the caret after what arrived. Line
/// endings are folded first: a block copied from a browser or a Windows terminal is
/// otherwise a wall of `\r`, which in an HDL port list shows as nothing and diffs as
/// everything.
pub fn paste(text: &str, sel: (usize, usize), pasted: &str) -> ClipEdit {
    let (a, b) = ordered(sel);
    let block = pasted.replace("\r\n", "\n").replace('\r', "\n");
    ClipEdit {
        clipboard: None,
        text: replace_range(text, (a, b), &block),
        caret: a + block.chars().count(),
    }
}

// ------------------------------------------------ same-word occurrence marks

/// A selection longer than this is not a term anyone is looking for, and marking it would
/// be a wall of boxes rather than a hint.
pub const MAX_MARK_CHARS: usize = 200;
/// How many marks are drawn at all. A generated netlist with 40 000 `assign` statements
/// is not a picture of anything.
pub const MAX_MARKS: usize = 1_000;

/// The word the caret sits in, as `[start, end)` char offsets; empty when there is no
/// word there. A caret pressed against the front of a word takes that word, so putting
/// the caret at the start of `counter` marks what double-clicking its middle marks.
pub fn word_at(text: &str, caret: usize) -> (usize, usize) {
    let b: Vec<char> = text.chars().collect();
    let at = caret.min(b.len());
    let word = |i: usize| b.get(i).is_some_and(|c| is_ident_char(*c));
    let anchor = if word(at) {
        at
    } else if at > 0 && word(at - 1) {
        at - 1
    } else {
        return (at, at);
    };
    let mut s = anchor;
    while s > 0 && is_ident_char(b[s - 1]) {
        s -= 1;
    }
    let mut e = anchor + 1;
    while e < b.len() && is_ident_char(b[e]) {
        e += 1;
    }
    (s, e)
}

/// What the same-word marks look for: the selection when there is one, and the word under
/// the caret when there is not. The flag says whether a match has to stand alone — whole
/// words for a whole word, any occurrence for punctuation such as `->`, where demanding a
/// boundary would mark nothing.
///
/// The distinction is what makes a partial selection honest: selecting `counte` inside
/// `counter` is a substring search and marks inside the longer name, while a
/// double-clicked `q` does not mark the `q` of `q_r`.
///
/// `None` means nothing worth marking: no word under the caret, a needle that is only
/// whitespace, or a needle too long to be a search term.
pub fn highlight_target(text: &str, sel: (usize, usize)) -> Option<(String, bool)> {
    let (a, b) = ordered(sel);
    let (a, b) = if b > a { (a, b) } else { word_at(text, a) };
    if b <= a || b - a > MAX_MARK_CHARS {
        return None;
    }
    let chars: Vec<char> = text.chars().skip(a).take(b - a).collect();
    if chars.iter().all(|c| c.is_whitespace()) {
        return None;
    }
    let all: Vec<char> = text.chars().collect();
    let glued_left = a > 0 && is_ident_char(all[a - 1]);
    let glued_right = all.get(b).is_some_and(|c| is_ident_char(*c));
    let word_like = is_ident_char(chars[0]) && !glued_left && !glued_right;
    Some((chars.into_iter().collect(), word_like))
}

/// Every place `needle` occurs, as char ranges. Whole-word matching only when asked;
/// matching is case-sensitive because Verilog, SystemVerilog and Python all are, and a
/// mark on a name that only looks like the one being read is a lie about the design.
pub fn occurrence_ranges(
    text: &str,
    needle: &str,
    whole_word: bool,
    cap: usize,
) -> Vec<(usize, usize)> {
    let mut hits = find_all(text, needle, true);
    if whole_word {
        let b: Vec<char> = text.chars().collect();
        hits.retain(|&(s, e)| {
            !(s > 0 && is_ident_char(b[s - 1])) && !b.get(e).is_some_and(|c| is_ident_char(*c))
        });
    }
    hits.truncate(cap);
    hits
}

/// The clipboard text for a Paste menu item. egui only ever has clipboard text pushed at
/// it — a Ctrl+V reaches a text widget as a `Paste` event because the window backend read
/// the selection first — so a menu item, which arrives with no such event waiting, has to
/// do that reading itself.
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .ok()
        .filter(|s| !s.is_empty())
}

// --------------------------------------------------------------- the widget

/// Editor UI state that persists between frames (shared by all open files).
#[derive(Clone, Debug)]
/// The editor's gutter strip: how wide it is, and where its two columns sit, as offsets
/// measured leftwards from the text's own left edge. Both columns come out of the same
/// numbers, which is the point: the line-number column widens with the font (more pixels per
/// digit) and the fold chevron has to widen with it. The old fixed offsets — a number ending
/// 10 px left of the text and a chevron centred 30 px left of it — put the chevron on top of
/// a two-digit line number at the default font, and further onto it at every larger one.
pub struct Gutter {
    /// Total width of the strip; the text begins this far right of the strip's left edge.
    pub w: f32,
    /// Right edge of the line number, which is drawn right-aligned here.
    pub num_right: f32,
    /// Centre of the fold chevron (and of its clickable box).
    pub chevron: f32,
    /// Width of the chevron's clickable box.
    pub chevron_w: f32,
}

/// How far a column of `digits` line numbers reaches at font `size`. The estimate is the one
/// the layout has always used; it is a function rather than an expression inside the layout so a
/// test can ask the layout the same question it was asked.
pub fn number_column_w(digits: usize, size: f32) -> f32 {
    digits.max(1) as f32 * size * 0.62
}

/// `digits` is how many characters the last line number needs, `size` the editor font.
pub fn gutter_layout(digits: usize, size: f32, folds: bool) -> Gutter {
    let text_pad = 10.0; // between the number and the line it numbers
    let num_left = text_pad + number_column_w(digits, size);
    if !folds {
        return Gutter {
            w: num_left + 12.0,
            num_right: text_pad,
            chevron: 0.0,
            chevron_w: 0.0,
        };
    }
    // The chevron is drawn as a filled triangle sized off the row (see `show`)
    // and it fits inside this box at every font size, so the strip stays the
    // width it has always been at ordinary fonts — the mark grows, the gutter
    // does not.
    let chevron_w = (size * 1.3).max(16.0);
    let gap = 6.0; // between the number column and the chevron box
    let chevron = num_left + gap + chevron_w / 2.0;
    Gutter {
        w: chevron + chevron_w / 2.0 + 6.0,
        num_right: text_pad,
        chevron,
        chevron_w,
    }
}

/// Key for the memoized syntax `LayoutJob`: buffer fingerprint plus how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JobKey {
    hash: u64,
    lang: Lang,
    light: bool,
    wrap_bits: u32,
    size_bits: u32,
}

struct JobCache {
    key: JobKey,
    job: LayoutJob,
}

pub struct EditorState {
    pub find_open: bool,
    pub replace_open: bool,
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub goto: String,
    pub font_size: f32,
    /// Current match (index into the match list) selected by next/previous.
    pub match_idx: usize,
    /// 1-based caret position of the active editor, for the status bar.
    pub caret: (usize, usize),
    pub selected_chars: usize,
    /// Word-wrap toggle (Alt+Z). Off (default) = long lines run to a horizontal
    /// scrollbar; on = lines wrap to the pane width.
    pub word_wrap: bool,
    focus_find: bool,
    focus_goto: bool,
    scroll_to: Option<usize>,
    /// The system clipboard, as read for the right-click menu that is open right now:
    /// `None` until the menu has been open long enough to ask, `Some(None)` once it has
    /// asked and found nothing usable. Asking the display server for the selection on
    /// every repaint of a held-open menu is a request per frame, so the answer is kept
    /// for the life of that menu and dropped when it closes.
    clip_cache: Option<Option<String>>,
    /// Set when the reader clicks a git change mark in the gutter: which change
    /// (index into the gutter's hunks) and where the click landed, so the app
    /// can open the diff card beside the mark. The app takes it every frame.
    pub git_click: Option<(usize, egui::Pos2)>,
    /// The open completion popup for this pane, if any: what was computed, for
    /// which caret, and which row is selected. Rebuilt every frame from the
    /// shown buffer and the project index, so it can never lag a keystroke.
    comp: Option<Comp>,
    /// The context an Esc closed, so the same question stays unanswered until
    /// the reader changes it or asks again with Ctrl+Space.
    comp_dismiss: Option<String>,
    /// Last syntax `LayoutJob`, reused while the buffer fingerprint and draw
    /// params stay put — re-tokenizing the whole buffer every frame was the cost.
    job_cache: Option<JobCache>,
}

/// One open completion popup, in **shown** coordinates like every other edit
/// the editor makes. `at` pins it to the caret it was computed for: a caret
/// that moved without a buffer edit (a click) makes the list stale, and the
/// frame's recompute replaces or clears it.
#[derive(Clone, Debug)]
struct Comp {
    at: usize,
    start: usize,
    items: Vec<crate::complete::Item>,
    sel: usize,
    /// identity of the context the list answers (mode + prefix + module), so
    /// an Esc can stay closed for *that* question and still answer the next.
    key: String,
}

impl Default for EditorState {
    fn default() -> Self {
        EditorState {
            find_open: false,
            replace_open: false,
            query: String::new(),
            replacement: String::new(),
            case_sensitive: false,
            goto: String::new(),
            font_size: 13.0,
            match_idx: 0,
            caret: (1, 1),
            selected_chars: 0,
            word_wrap: false,
            focus_find: false,
            focus_goto: false,
            scroll_to: None,
            clip_cache: None,
            git_click: None,
            comp: None,
            comp_dismiss: None,
            job_cache: None,
        }
    }
}

/// FNV-1a over the buffer bytes — the same fingerprint `draw_leaf` uses so the
/// editor and the gutter agree on "has this text changed".
pub fn text_hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn editor_id(path: &str, pane: u32) -> egui::Id {
    egui::Id::unique(("svboard-editor", path, pane))
}

/// The id of the text widget showing `path` in `pane`, for code outside this module
/// that needs the widget's own state — the search box asks it what is selected so a
/// search can start from the word under the cursor.
pub fn widget_id(path: &str, pane: u32) -> egui::Id {
    editor_id(path, pane)
}

/// True when the text editor for `path` in pane `pane` currently has keyboard
/// focus (used to make the focused pane follow editor clicks).
pub fn has_focus(ctx: &egui::Context, path: &str, pane: u32) -> bool {
    ctx.memory(|m| m.has_focus(editor_id(path, pane)))
}

fn set_selection(ctx: &egui::Context, id: egui::Id, sel: (usize, usize)) {
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(sel.0),
        CCursor::new(sel.1),
    )));
    egui::TextEdit::store_state(ctx, id, st);
}

/// What a right-press does to a selection — and what it must not do.
///
/// egui's own text handling treats **any** pressed button over a `TextEdit`
/// (its check is `pointer.any_pressed()`, right button included) as the start
/// of a selection gesture, and the button that happens to be under the press
/// never matters: at single-press granularity the caret collapses to the
/// pointer (the selection disappears one frame before the context menu
/// opens, greying out Copy), and when the press follows an earlier press
/// close to the same spot — exactly what a select-then-right-click hand does,
/// since egui's press counter ignores which button was released — it jumps to
/// word/line granularity and **reselects the word or line under the pointer**
/// over whatever the reader had selected. Both are wrong here: a right-press
/// must keep what is selected. `before` is the selection as the editor held
/// it when this frame's press happened, `shown` is what the widget now
/// reports. Return `Some((a, b))` to restore that selection (and paint it,
/// and hand it to the menu); `None` leaves egui's answer alone. Every other
/// input — left-drag select, shift-click extend, typing, caret placement —
/// stays exactly as egui decided it, and a right-press with no selection to
/// keep still places the caret the ordinary way.
fn keep_through_right_press(
    right_press: bool,
    before: Option<(usize, usize)>,
    shown: Option<(usize, usize)>,
) -> Option<(usize, usize)> {
    if !right_press {
        return None;
    }
    let (a, b) = before?;
    if a == b {
        return None; // no selection to keep
    }
    let kept = (a.min(b), a.max(b));
    match shown {
        None => Some(kept),
        Some((x, y)) if (x.min(y), x.max(y)) != kept => Some(kept),
        Some(_) => None,
    }
}

impl EditorState {
    /// The char offset a `jump` asked this editor to reveal, until the draw pass has
    /// consumed it. The drawing code reads the field directly; only the tests read it
    /// through here, which is why it is test-only.
    #[cfg(test)]
    pub fn pending_scroll(&self) -> Option<usize> {
        self.scroll_to
    }
}

/// Move the caret to a char range in `path`'s editor and scroll it into view
/// (used by go-to-definition). Selects the target so it is highlighted.
pub fn jump(
    ctx: &egui::Context,
    st: &mut EditorState,
    path: &str,
    pane: u32,
    start: usize,
    end: usize,
) {
    let id = editor_id(path, pane);
    set_selection(ctx, id, (start, end));
    st.scroll_to = Some(start);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// The thin rects to underline the shown char range `a..b` — one per visual row the
/// name spans. Word wrap can break a long line in the middle of a name, and one
/// rect across that break would underline half the editor.
/// Colours shared by the drawing code and its tests: the pair of boxes drawn around
/// a bracket/block keyword and its partner, and the pill that names what a collapsed
/// fold is hiding.
pub(crate) fn pair_hl() -> Color32 {
    Color32::from_rgba_unmultiplied(0x5b, 0xa9, 0xff, 40)
}
pub(crate) fn pair_edge() -> Color32 {
    Color32::from_rgba_unmultiplied(0x5b, 0xa9, 0xff, 150)
}
pub(crate) fn fold_mark_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(0x6b, 0x7a, 0x99, 46)
}
/// The other places the word being read occurs. Softer than a find match on purpose: a
/// find is a question that was asked, this is only an answer to "where else is this
/// name?", and it is drawn on every caret stop.
pub(crate) fn word_hl() -> Color32 {
    Color32::from_rgba_unmultiplied(0x8a, 0xb8, 0xe6, 34)
}
pub(crate) fn word_edge() -> Color32 {
    Color32::from_rgba_unmultiplied(0x8a, 0xb8, 0xe6, 110)
}
/// Which of a row's characters deserve a whitespace mark. `All` is every space and tab;
/// `Boundary` is only the whitespace with ink on one side — the gap that shifts a column
/// without being obvious, while the middle of a long run of padding stays quiet.
/// `None` and `Selection` mark nothing here: the selection filter needs the caret range,
/// which only the caller has.
pub fn ws_marks(chars: &[char], mode: Whitespace) -> Vec<usize> {
    let mut out = Vec::new();
    if mode == Whitespace::None {
        return out;
    }
    let last_ink = chars.iter().rposition(|c| !c.is_whitespace() && *c != '\n');
    for (i, c) in chars.iter().enumerate() {
        if *c != ' ' && *c != '\t' {
            continue;
        }
        if mode == Whitespace::Boundary {
            let ink_left = i.checked_sub(1).is_some_and(|j| !chars[j].is_whitespace());
            let ink_right = chars
                .get(i + 1)
                .is_some_and(|n| !n.is_whitespace() && *n != '\n');
            // trailing whitespace is the invisible bug worth marking, so a gap with
            // nothing but whitespace to its right counts as ending at ink (the line end)
            let at_end = last_ink.is_none_or(|li| i > li);
            if !ink_left && !ink_right && !at_end {
                continue;
            }
        }
        out.push(i);
    }
    out
}

/// How many columns the leading whitespace of a row spans: a space is one column, a tab
/// advances to the next stop.
pub fn indent_cols(chars: &[char], tab: usize) -> usize {
    let t = tab.max(1);
    let mut c = 0usize;
    for ch in chars {
        match ch {
            ' ' => c += 1,
            '\t' => c += t - c % t,
            _ => break,
        }
    }
    c
}

/// The width of one column of the monospace text as it is actually laid out, which is
/// what indentation guides and margin rules are measured in.
fn monospace_advance(galley: &egui::Galley) -> f32 {
    for pr in &galley.rows {
        for g in &pr.row.glyphs {
            if g.chr != '\t' {
                return g.advance_width;
            }
        }
    }
    galley.rows.first().map_or(7.0, |pr| pr.row.size.y * 0.6)
}

/// Dots for spaces, dashes for tabs. The mark sits at the height of a lower case letter,
/// which is where it reads as the gap between two words rather than as a piece of
/// punctuation: column alignment — a port list, a pin map, a register table — is
/// otherwise invisible, and an off-by-one space is a bug you can only see.
fn paint_whitespace(
    painter: &egui::Painter,
    galley: &egui::Galley,
    origin: Pos2,
    clip: Rect,
    mode: Whitespace,
    sel: Option<(usize, usize)>,
    col: Color32,
) {
    let mut base = 0usize;
    for pr in &galley.rows {
        let y0 = origin.y + pr.pos.y;
        let row_chars: Vec<char> = pr.row.glyphs.iter().map(|g| g.chr).collect();
        if y0 + pr.row.size.y >= clip.top() && y0 <= clip.bottom() {
            for i in ws_marks(&row_chars, mode) {
                let g = &pr.row.glyphs[i];
                if mode == Whitespace::Selection
                    && !sel.is_some_and(|(a, b)| (base + i) >= a && (base + i) < b)
                {
                    continue;
                }
                let x = origin.x + pr.pos.x + g.pos.x;
                let y = y0 + g.pos.y - 0.26 * g.line_height;
                if g.chr == '\t' {
                    let x1 = x + g.advance_width;
                    painter.add(Shape::dashed_line(
                        &[Pos2::new(x, y), Pos2::new(x1, y)],
                        Stroke::new(1.0, col),
                        2.0,
                        2.0,
                    ));
                    painter.line_segment(
                        [Pos2::new(x1 - 3.0, y - 2.5), Pos2::new(x1, y)],
                        Stroke::new(1.0, col),
                    );
                    painter.line_segment(
                        [Pos2::new(x1 - 3.0, y + 2.5), Pos2::new(x1, y)],
                        Stroke::new(1.0, col),
                    );
                } else {
                    painter.circle_filled(
                        Pos2::new(x + g.advance_width * 0.5, y),
                        (g.advance_width * 0.13).clamp(0.7, 1.5),
                        col,
                    );
                }
            }
        }
        // a row stands for its glyphs plus the newline that ended the paragraph, which
        // epaint leaves out of the glyph list but which still occupies a character
        base += pr.row.glyphs.len() + pr.ends_with_newline as usize;
    }
}

/// A faint rule at every level of indentation, drawn for the rows that are indented that
/// deep. It answers the question an indented block poses — which lines belong to this
/// `begin`, and is this line inside it? — without counting spaces, and it stays out of
/// the way at this alpha.
fn paint_indent_guides(
    painter: &egui::Painter,
    galley: &egui::Galley,
    origin: Pos2,
    clip: Rect,
    o: &Opts,
    adv: f32,
    col: Color32,
) {
    let stroke = Stroke::new(1.0, col);
    let t = o.tab_size.max(1);
    for pr in &galley.rows {
        let y0 = origin.y + pr.pos.y;
        if y0 + pr.row.size.y < clip.top() || y0 > clip.bottom() {
            continue;
        }
        let chars: Vec<char> = pr.row.glyphs.iter().map(|g| g.chr).collect();
        let levels = indent_cols(&chars, t) / t;
        for k in 1..=levels {
            let x = (origin.x + pr.pos.x + k as f32 * t as f32 * adv).round();
            if x < clip.left() || x > clip.right() {
                continue;
            }
            painter.line_segment(
                [
                    Pos2::new(x, y0),
                    Pos2::new(x, (y0 + pr.row.size.y).min(clip.bottom())),
                ],
                stroke,
            );
        }
    }
}

/// The margin rules: a faint vertical line at each column a line is not meant to cross,
/// running the height of the view so it reads as a margin and not as part of the text.
fn paint_rulers(
    painter: &egui::Painter,
    origin: Pos2,
    clip: Rect,
    o: &Opts,
    adv: f32,
    col: Color32,
) {
    for c in &o.rulers {
        let x = (origin.x + *c as f32 * adv).round();
        if x < clip.left() - 1.0 || x > clip.right() + 1.0 {
            continue;
        }
        painter.line_segment(
            [Pos2::new(x, clip.top()), Pos2::new(x, clip.bottom())],
            Stroke::new(1.0, col),
        );
    }
}

pub(crate) fn fold_mark_fg() -> Color32 {
    Color32::from_rgba_unmultiplied(0x8a, 0x93, 0xa8, 235)
}

/// Rects covering the shown characters `a..b` of the galley: one per visual row the
/// range spans, because word wrap can cut a name — or half of a matched pair — in two.
/// `thin` picks a rule at the baseline (the follow underline) or a box over the whole
/// row height (a matched pair).
fn text_runs(
    galley: &egui::Galley,
    origin: Pos2,
    a: usize,
    b: usize,
    clip: Rect,
    thin: Option<f32>,
) -> Vec<Rect> {
    if b <= a {
        return Vec::new();
    }
    let row_rect = |p: Rect, x0: f32, x1: f32| -> Rect {
        match thin {
            Some(t) => Rect::from_min_max(
                origin + Pos2::new(x0, p.max.y - t * 2.2).to_vec2(),
                origin + Pos2::new(x1, p.max.y - t).to_vec2(),
            ),
            None => Rect::from_min_max(
                origin + Pos2::new(x0, p.min.y - 1.5).to_vec2(),
                origin + Pos2::new(x1, p.max.y + 1.5).to_vec2(),
            ),
        }
    };
    let pa = galley.pos_from_cursor(CCursor::new(a));
    let pb = galley.pos_from_cursor(CCursor::new(b));
    let mut out: Vec<Rect> = Vec::new();
    if (pa.min.y - pb.min.y).abs() < 1.0 {
        let r = row_rect(pa, pa.min.x.min(pb.min.x), pa.min.x.max(pb.min.x));
        if r.intersects(clip) {
            out.push(r);
        }
        return out;
    }
    // the range is split by a wrap: one run per row, ending where the row ends
    let mut start = a;
    while start < b {
        let p = galley.pos_from_cursor(CCursor::new(start));
        let mut end = start + 1;
        let mut x1 = galley.pos_from_cursor(CCursor::new(end)).min.x;
        while end < b {
            let q = galley.pos_from_cursor(CCursor::new(end));
            if (q.min.y - p.min.y).abs() >= 1.0 {
                break;
            }
            x1 = q.min.x;
            end += 1;
        }
        let r = row_rect(p, p.min.x.min(x1), p.min.x.max(x1));
        if r.intersects(clip) {
            out.push(r);
        }
        start = end.max(start + 1);
    }
    out
}

/// Draw the editor for `text` inside pane `pane`. `active` marks the focused
/// pane (only it consumes the global find/replace/zoom shortcuts). Returns
/// `true` when the text was modified.
///
/// `hints` are inline decorations: `(1-based line, label)` shown right-aligned
/// at the end of that line (used for simulation value hints). `diags` are the
/// syntax diagnostics of this very buffer: the line is squiggled, the gutter gets
/// a red dot, the overview rail a red tick, and hovering names the problem.
/// `follow` are the names of this buffer that a Ctrl+Click would land on a
/// declaration for (`index::ProjectIndex::followable`): while Ctrl is held they are
/// underlined, and the pointer turns into a hand over them. `goto_req` is set to the
/// char offset under a Ctrl+Click — or under F12, which follows the name the caret
/// is in — so the caller can resolve go-to-definition (the `TextEdit` has already
/// moved the caret there).
/// The one-word kind label shown as a completion row's detail.
fn kind_detail(k: crate::index::Kind) -> &'static str {
    use crate::index::Kind::*;
    match k {
        Module => "module",
        Function => "function",
        Task => "task",
        Class => "class",
        Port => "port",
        Signal => "signal",
        Param => "param",
        Variable => "variable",
        Unknown => "name",
    }
}

/// What completion should offer at char `off` of the shown buffer: the prefix
/// start and the list, plus the key of the context the answer belongs to.
/// `None` means offer nothing — the two cheap contexts (`mod inst (…` and a
/// typed identifier) both came up empty. Split out from the popup so it is
/// testable without a window, like the rest of the editor's logic.
/// `manual` is the Ctrl+Space key: it relaxes "type at least two characters"
/// and answers even where no word is under the caret at all.
fn comp_for(
    buf: &str,
    pindex: &crate::index::ProjectIndex,
    path: &str,
    off: usize,
    manual: bool,
) -> Option<(String, usize, Vec<crate::complete::Item>)> {
    use crate::complete::*;
    const MAX_ITEMS: usize = 60;
    let cx = match context(buf, off) {
        Some(c) => c,
        None if manual => Ctx {
            mode: Mode::Word,
            prefix_start: off,
            prefix: String::new(),
            module: String::new(),
            used: Vec::new(),
        },
        None => return None,
    };
    let key = format!("{:?}|{}|{}", cx.mode, cx.prefix, cx.module);
    let items = match cx.mode {
        Mode::Ports => {
            let decls = pindex.block_decls(&cx.module, Some(path));
            if decls.is_empty() {
                return None; // unknown module: no honest port list to show
            }
            let ds: Vec<(String, Src)> = decls
                .into_iter()
                .map(|(n, k)| {
                    (
                        n,
                        if k == crate::index::Kind::Param {
                            Src::Param
                        } else {
                            Src::Port
                        },
                    )
                })
                .collect();
            port_items(&cx.module, &ds, &cx.used, &cx.prefix, MAX_ITEMS)
        }
        Mode::Word => {
            if cx.prefix.chars().count() < 2 && !manual {
                return None;
            }
            let defs: Vec<(String, String, Src)> = pindex
                .decls(path)
                .into_iter()
                .map(|d| {
                    let src = if d.kind == crate::index::Kind::Module {
                        Src::Module
                    } else {
                        Src::Word
                    };
                    (d.name, kind_detail(d.kind).to_string(), src)
                })
                .collect();
            let modules = pindex.module_names();
            let words = buffer_words(buf, 400);
            word_items(&cx.prefix, &defs, &modules, &words, SV_KEYWORDS, MAX_ITEMS)
        }
    };
    if items.is_empty() {
        None
    } else {
        Some((key, cx.prefix_start, items))
    }
}

pub fn show(
    ui: &mut egui::Ui,
    th: &Theme,
    st: &mut EditorState,
    path: &str,
    text: &mut String,
    pane: u32,
    active: bool,
    gutter: Option<&crate::git::Gutter>,
    hints: &[(usize, String)],
    diags: &[crate::diag::Diag],
    follow: &[crate::index::Follow],
    goto_req: &mut Option<usize>,
    regions: &[crate::index::Region],
    folded: &mut std::collections::BTreeSet<usize>,
    opts: &Opts,
    // Project-wide declarations: what completion can offer beyond this buffer.
    pindex: &crate::index::ProjectIndex,
    // Fingerprint of `text` from the caller (shared with gutter/diag).
    buf_hash: u64,
) -> bool {
    let ctx = ui.ctx().clone();
    let lang = lang_of(path);
    let id = editor_id(path, pane);
    let mut changed = false;

    // ---- global editor shortcuts (only the active pane reacts)
    let (mut want_find, mut want_replace, mut want_goto, mut zoom) = (false, false, false, 0i32);
    let mut want_def = false;
    let mut fold_toggle: Option<usize> = None; // real header line to fold/unfold
    if active {
        ctx.input_mut(|i| {
            want_find = i.consume_key(Modifiers::COMMAND, Key::F);
            want_replace = i.consume_key(Modifiers::COMMAND, Key::H);
            want_goto = i.consume_key(Modifiers::COMMAND, Key::G);
            // F12 follows the name the caret is in, like Ctrl+Click does.
            want_def = i.consume_key(Modifiers::NONE, Key::F12);
            // Alt+Z toggles word wrap (VS Code's default binding). On Linux/X11
            // Alt+letter ALSO emits a Text event, which the focused TextEdit
            // would otherwise insert as "z" — so strip that text event here.
            if i.consume_key(Modifiers::ALT, Key::Z) {
                st.word_wrap = !st.word_wrap;
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(t) if t == "z" || t == "Z"));
            }
            // Ctrl+Shift+[ fold, Ctrl+Shift+] unfold the block at the caret.
            if i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::OpenBracket)
                || i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::CloseBracket)
            {
                // resolve the caret's real line and toggle its fold region
                fold_toggle = Some(st.caret.0);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Equals)
                || i.consume_key(Modifiers::COMMAND, Key::Plus)
            {
                zoom = 1;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Minus) {
                zoom = -1;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Num0) {
                zoom = 0;
                st.font_size = 13.0;
            }
        });
    }
    if want_find || want_replace || want_goto {
        st.find_open = true;
        st.replace_open = want_replace || (st.replace_open && !want_find);
        st.focus_find = want_find || want_replace;
        st.focus_goto = want_goto;
    }
    st.font_size = (st.font_size + zoom as f32).clamp(8.0, 32.0);

    // Apply a fold toggle (Ctrl+Shift+[ / ]) against the caret's real line
    // *before* building the projection so the view reflects it this frame.
    if let Some(line) = fold_toggle {
        // a region may start above the caret: find the nearest enclosing header
        let mut hdr = line;
        if !regions.iter().any(|r| r.start == line) {
            hdr = regions
                .iter()
                .filter(|r| r.start <= line && r.end >= line)
                .map(|r| r.start)
                .max()
                .unwrap_or(line);
        }
        fold::toggle(folded, regions, hdr);
    }

    // Build the fold projection. With nothing folded the editor edits `text`
    // in place (no second buffer, no write-back); with folds active it edits a
    // projected copy and writes back at the end.
    let unfolded = folded.is_empty();
    let proj = fold::project(text, regions, folded);
    let mut projected = if unfolded {
        String::new()
    } else {
        proj.shown.clone()
    };
    // When folds are active, pair-matching needs the real source (a partner
    // may sit in a hidden body). Own a copy so it does not alias `buf` —
    // Rust will not let `text.as_str()` live across the `buf = text` branch.
    let text_for_pairs: Option<String> = if unfolded { None } else { Some(text.clone()) };
    let buf: &mut String = if unfolded { text } else { &mut projected };
    // Hints are keyed by real line; map to shown lines for painting.
    let hint_map: std::collections::HashMap<usize, &String> = hints
        .iter()
        .filter_map(|(l, s)| fold::shown_line_for_real(&proj, *l).map(|sl| (sl, s)))
        .collect();
    // Diagnostics are keyed by real line; a folded-away line has no shown line,
    // so its squiggle is simply hidden along with the line.
    let mut diag_map: std::collections::HashMap<usize, Vec<String>> = Default::default();
    for d in diags {
        if let Some(sl) = fold::shown_line_for_real(&proj, d.line) {
            diag_map.entry(sl).or_default().push(d.msg.clone());
        }
    }

    // ---- editing commands (applied before the TextEdit sees the keys). These
    // run against the *shown* buffer in shown coordinates; the projection
    // write-back at the end folds the edit into the real text.
    //
    // Completion state gathered along the way: `comp_want` is a Ctrl+Space
    // asking for the list now; the other two locate the caret on screen for
    // the popup, captured where the caret offset is already in hand.
    let mut comp_want = false;
    let mut caret_shown: Option<usize> = None;
    let mut comp_geo: Option<(egui::Pos2, f32)> = None;
    // egui answers an unmodified Escape at the start of the frame, before any
    // widget sees the event: `Memory::begin_pass` clears the focused widget.
    // While the completion list is open that key belongs to the list — close
    // it, remember the dismissal, and hand the editor its focus straight back,
    // or the caret is gone, Enter stops working, and a click re-opens the very
    // list the key was meant to shut.
    if st.comp.is_some()
        && !ctx.memory(|m| m.has_focus(id))
        && ctx.input(|i| i.key_pressed(egui::Key::Escape))
    {
        ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Escape);
        });
        if let Some(c) = st.comp.take() {
            st.comp_dismiss = Some(c.key);
        }
        ctx.memory_mut(|m| m.request_focus(id));
    }

    if ctx.memory(|m| m.has_focus(id)) {
        let range = egui::TextEdit::load_state(&ctx, id).and_then(|s| s.cursor.char_range());
        if let Some(r) = range {
            let sel = (r.secondary.index.0, r.primary.index.0);
            let mut edit: Option<Edit> = None;
            // An open list at this caret owns Enter/Tab/arrows/Esc this frame.
            // It is rebuilt from the buffer at the end of the frame either way,
            // so "open" here only means "there is a list to act on".
            let comp_open = st
                .comp
                .as_ref()
                .is_some_and(|c| c.at == sel.1 && !c.items.is_empty());
            enum CompKey {
                Accept,
                Close,
                Up,
                Down,
            }
            let mut comp_key: Option<CompKey> = None;
            ctx.input_mut(|i| {
                if comp_open {
                    if i.consume_key(Modifiers::NONE, Key::Escape) {
                        comp_key = Some(CompKey::Close);
                    } else if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                        comp_key = Some(CompKey::Down);
                    } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                        comp_key = Some(CompKey::Up);
                    } else if i.consume_key(Modifiers::NONE, Key::Enter)
                        || i.consume_key(Modifiers::NONE, Key::Tab)
                    {
                        // accepting wins over the newline/indent those keys
                        // would otherwise do; consume_key already took the
                        // event, so the generic branches below see nothing
                        comp_key = Some(CompKey::Accept);
                    }
                }
                if i.consume_key(Modifiers::CTRL, Key::Space) {
                    comp_want = true;
                }
                if lang != Lang::Plain {
                    if i.consume_key(Modifiers::COMMAND, Key::Slash) {
                        edit = Some(toggle_comment(buf, sel, lang));
                    }
                }
                if edit.is_none() && i.consume_key(Modifiers::SHIFT, Key::Tab) {
                    edit = Some(outdent(buf, sel, opts));
                }
                if edit.is_none() && i.consume_key(Modifiers::NONE, Key::Tab) {
                    edit = Some(indent(buf, sel, opts));
                }
                if edit.is_none() && i.consume_key(Modifiers::NONE, Key::Enter) {
                    edit = Some(newline(buf, sel, lang, opts));
                }
                if edit.is_none() && i.consume_key(Modifiers::COMMAND, Key::D) {
                    edit = Some(duplicate_lines(buf, sel));
                }
                if edit.is_none() && i.consume_key(Modifiers::ALT, Key::ArrowUp) {
                    edit = move_lines(buf, sel, true);
                }
                if edit.is_none() && i.consume_key(Modifiers::ALT, Key::ArrowDown) {
                    edit = move_lines(buf, sel, false);
                }
                if edit.is_none() && lang != Lang::Plain {
                    // auto-pairing consumes the typed character
                    let mut cur = (buf.clone(), sel);
                    let mut handled = false;
                    i.events.retain(|e| {
                        if let egui::Event::Text(t) = e {
                            let mut cs = t.chars();
                            if let (Some(c), None) = (cs.next(), cs.next()) {
                                if let Some(ed) = auto_pair(&cur.0, cur.1, c, lang) {
                                    cur = (ed.text, ed.sel);
                                    handled = true;
                                    return false;
                                }
                            }
                        }
                        true
                    });
                    if handled {
                        edit = Some(Edit {
                            text: cur.0,
                            sel: cur.1,
                        });
                    }
                }
            });
            // A popup keystroke is applied here rather than inside the input
            // closure because accepting edits the buffer — same shape as every
            // other command in this block.
            match comp_key {
                Some(CompKey::Close) => {
                    if let Some(c) = st.comp.take() {
                        st.comp_dismiss = Some(c.key);
                    }
                }
                Some(CompKey::Up) | Some(CompKey::Down) => {
                    if let Some(c) = st.comp.as_mut() {
                        let n = c.items.len().max(1);
                        c.sel = if matches!(comp_key, Some(CompKey::Down)) {
                            (c.sel + 1) % n
                        } else {
                            (c.sel + n - 1) % n
                        };
                    }
                }
                Some(CompKey::Accept) => {
                    if let Some(c) = st.comp.take() {
                        st.comp_dismiss = None;
                        let it = &c.items[c.sel.min(c.items.len() - 1)];
                        let (nt, a, b) = crate::complete::apply(buf, c.start, sel.1, it);
                        edit = Some(Edit {
                            text: nt,
                            sel: (a, b),
                        });
                    }
                }
                None => {}
            }
            if let Some(e) = edit {
                *buf = e.text;
                set_selection(&ctx, id, e.sel);
                changed = true;
            }
        }
    }

    // ---- find / replace bar (searches the shown buffer; hidden lines are not
    // searched while collapsed, matching the visible-region contract).
    let matches = if st.find_open {
        find_all(buf, &st.query, st.case_sensitive)
    } else {
        Vec::new()
    };
    if st.find_open {
        changed |= find_bar(ui, th, st, id, buf, &matches, &proj);
    }
    let matches = if st.find_open && changed {
        find_all(buf, &st.query, st.case_sensitive)
    } else {
        matches
    };

    // ---- the text area with line-number gutter
    let size = st.font_size;
    let lines = buf.matches('\n').count() + 1;
    let digits = lines.to_string().len().max(2);
    // The gutter strip is derived from the same numbers as its two columns, so a larger
    // editor font grows the line numbers and the fold chevrons together. With fixed pixel
    // offsets the chevron landed on top of the number column as soon as the font grew.
    let gut = gutter_layout(digits, size, !regions.is_empty());
    let gutter_w = gut.w;
    // Width available to the text area for wrapping: the pane's full content
    // width minus the gutter. Computed BEFORE the scroll area so it is a
    // definite finite number (inside the scroll/horizontal layout the available
    // width can read as unbounded, which is why wrapping previously did nothing).
    let pane_wrap_w = (ui.available_width() - gutter_w).max(40.0);
    // Force the wrap width from our own flag rather than trusting egui's hint:
    // finite = wrap at the pane width, INFINITY = never wrap (horizontal scroll).
    let wrap_w = if st.word_wrap {
        pane_wrap_w
    } else {
        f32::INFINITY
    };
    // Memoize the syntax LayoutJob across frames (and across layouter calls in
    // one frame) while the buffer fingerprint and draw params stay put.
    let job_cache = std::cell::RefCell::new(st.job_cache.take());
    let light = th.light;
    let mut layouter = |ui: &egui::Ui, tb: &dyn egui::TextBuffer, _wrap: f32| {
        let s = tb.as_str();
        // Fingerprint what is shown (FNV is cheap next to re-tokenizing). The
        // caller's `buf_hash` matches on quiet unfolded repaints so the
        // memoized job hits; after a keystroke `s` changes and so does the hash.
        let hash = text_hash(s);
        let _ = buf_hash; // shared with gutter/diag in draw_leaf; equals `hash` when quiet+unfolded
        let key = JobKey {
            hash,
            lang,
            light,
            wrap_bits: wrap_w.to_bits(),
            size_bits: size.to_bits(),
        };
        let mut slot = job_cache.borrow_mut();
        let job = match slot.as_ref() {
            Some(c) if c.key == key => c.job.clone(),
            _ => {
                let job = highlight(th, s, lang, wrap_w, size);
                *slot = Some(JobCache {
                    key,
                    job: job.clone(),
                });
                job
            }
        };
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut caret_line = 1;
    let mut scroll_target: Option<Rect> = None;
    // pointer state for gutter fold-chevron hover/click hit-testing (shared
    // across the render closure and consumed after it).
    let ppos = ui.input(|i| i.pointer.hover_pos());
    let pclicked = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
    let mut fold_click: Option<usize> = None;
    // The right-click menu is built from the text widget's own response, which lives
    // inside the scroll area; the selection and the caret it will act on are captured
    // while the widget is being shown, in shown coordinates, and applied after it closes.
    let mut text_resp: Option<egui::Response> = None;
    let mut menu_sel = (0usize, 0usize);
    let mut menu_caret_real = 0usize;
    // boxes of the matched pair (edges are drawn above the glyphs) and the marks
    // naming what each collapsed fold hides: `(rect, label, real header line)`
    let mut pair_boxes: Vec<Rect> = Vec::new();
    let mut fold_marks: Vec<(Rect, String, usize)> = Vec::new();
    // Syntax diagnostics: hit rects for the hover tooltip (collected while the
    // rows are painted, shown after the scroll area so it floats above it) and
    // the shown lines that need a mark on the overview rail.
    let mut diag_hits: Vec<(Rect, Vec<String>)> = Vec::new();
    let mut diag_rail: Vec<usize> = Vec::new();
    // Hovered git change marks: (rect, what the change is), so a tip naming
    // the change floats after the scroll area, like the syntax tips do.
    let mut git_tips: Vec<(Rect, String)> = Vec::new();
    // Wrap on → only a vertical scrollbar (lines fit the pane width); wrap off
    // → allow horizontal scrolling for long lines.
    let scroll = if st.word_wrap {
        egui::ScrollArea::vertical().max_width(pane_wrap_w + gutter_w)
    } else {
        egui::ScrollArea::both()
    };
    scroll
        .id_salt(("editor-scroll", path, pane))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let under = ui.painter().add(Shape::Noop);
            ui.horizontal_top(|ui| {
                ui.add_space(gutter_w);
                // The TextEdit edits the *shown* buffer in shown coordinates.
                // A right-press on the text must not cost the selection: egui
                // reads *any* pressed button (right included) as a selection
                // gesture — collapsing the caret, or re-selecting the word or
                // line under the pointer — which would grey out the menu's
                // Copy (or copy the wrong text) one frame before the menu
                // opens. Remember what was selected, and put it back if this
                // frame's right-press changed it; see `keep_through_right_press`.
                let sel_before = egui::TextEdit::load_state(ui.ctx(), id)
                    .and_then(|s| s.cursor.char_range())
                    .map(|r| (r.primary.index.0, r.secondary.index.0));
                let right_press =
                    ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary));
                let mut out = egui::TextEdit::multiline(buf)
                    .id(id)
                    .font(FontId::monospace(size))
                    .frame(egui::Frame::NONE)
                    .layouter(&mut layouter)
                    // The layouter feeds job.wrap.max_width the width egui asks
                    // for; a finite desired_width makes egui request a finite
                    // wrap → lines break. INFINITY = no wrap (horizontal scroll).
                    .desired_width(wrap_w)
                    .desired_rows(24)
                    .lock_focus(true)
                    .show(ui);
                changed |= out.response.changed();
                text_resp = Some(out.response.response.clone());
                // `out.cursor_range` is captured before egui's own pointer
                // handling runs, so the damage a right-press did is only
                // visible in the state the widget stored on the way out.
                let shown = egui::TextEdit::load_state(ui.ctx(), id)
                    .and_then(|s| s.cursor.char_range())
                    .map(|r| (r.primary.index.0, r.secondary.index.0));
                if let Some((a, b)) = keep_through_right_press(right_press, sel_before, shown) {
                    // Put it back where egui lives (so every later frame's
                    // read-out agrees) and in this frame's output (so the
                    // highlight paints and the menu's Copy has its text).
                    set_selection(ui.ctx(), id, (a, b));
                    out.cursor_range = Some(CCursorRange::two(CCursor::new(a), CCursor::new(b)));
                }
                if let Some(r) = out.cursor_range {
                    let (p, q) = (r.primary.index.0, r.secondary.index.0);
                    menu_sel = (p.min(q), p.max(q));
                    menu_caret_real = fold::caret_to_real(&proj, p);
                }
                let galley = &out.galley;
                let origin = out.galley_pos;
                let clip = ui.clip_rect();
                let mut shapes: Vec<Shape> = Vec::new();

                // The invisible part of a line: spaces and tabs marked, indentation
                // ruled at every level, and the column a line should not cross.
                let adv = monospace_advance(galley);
                let sel_shown = out.cursor_range.map(|r| {
                    let (a, b) = (r.primary.index.0, r.secondary.index.0);
                    (a.min(b), a.max(b))
                });
                if opts.whitespace != Whitespace::None {
                    paint_whitespace(
                        ui.painter(),
                        galley,
                        origin,
                        clip,
                        opts.whitespace,
                        sel_shown,
                        th.dim.gamma_multiply(0.55),
                    );
                }
                paint_indent_guides(
                    ui.painter(),
                    galley,
                    origin,
                    clip,
                    opts,
                    adv,
                    th.dim.gamma_multiply(0.22),
                );
                paint_rulers(
                    ui.painter(),
                    origin,
                    clip,
                    opts,
                    adv,
                    th.dim.gamma_multiply(0.38),
                );

                if let Some(r) = out.cursor_range {
                    // Shown line/col from `buf`, then map the line through the
                    // projection so the gutter highlights the real line. Never
                    // reborrow `text` here: when unfolded `buf` aliases it.
                    let off = r.primary.index.0;
                    let (shown_line, col) = line_col(buf, off);
                    let real_line = proj
                        .shown_line_to_real
                        .get(shown_line.saturating_sub(1))
                        .copied()
                        .unwrap_or(shown_line);
                    st.caret = (real_line, col);
                    st.selected_chars = r.primary.index.0.abs_diff(r.secondary.index.0);
                    caret_line = st.caret.0;
                    // Completion anchors to the caret cell: a rect from the
                    // same galley the glyphs are painted from, so it lands on
                    // the right row even when word wrap has moved things.
                    caret_shown = Some(off);
                    let cur = galley.pos_from_cursor(CCursor::new(off));
                    comp_geo = Some((origin + cur.min.to_vec2(), cur.height()));
                }
                // Ctrl+Click on the text area → request go-to-definition for the
                // identifier the caret landed on. The caret offset is in shown
                // coordinates; translate it to real coordinates before handing off.
                if out.response.clicked()
                    && ui.input(|i| i.modifiers.ctrl || i.modifiers.command)
                    && let Some(r) = out.cursor_range
                {
                    *goto_req = Some(fold::caret_to_real(&proj, r.primary.index.0));
                }
                // F12: the same jump, from wherever the caret already is.
                if want_def && let Some(r) = out.cursor_range {
                    *goto_req = Some(fold::caret_to_real(&proj, r.primary.index.0));
                }
                // current line highlight and find matches go behind the glyphs
                if out.response.has_focus() || ctx.memory(|m| m.has_focus(id)) {
                    let r = galley.pos_from_cursor(CCursor::new(
                        out.cursor_range.map_or(0, |c| c.primary.index.0),
                    ));
                    let y = origin.y + r.min.y;
                    shapes.push(Shape::rect_filled(
                        Rect::from_min_max(
                            Pos2::new(clip.left(), y),
                            Pos2::new(clip.right().max(origin.x + galley.size().x), y + r.height()),
                        ),
                        0.0,
                        th.hover.gamma_multiply(0.45),
                    ));
                }
                let find_col = Color32::from_rgba_unmultiplied(0xea, 0xc0, 0x4a, 70);
                let cur_col = Color32::from_rgba_unmultiplied(0xf0, 0x8a, 0x24, 120);
                for (k, &(s, e)) in matches.iter().enumerate().take(5000) {
                    let a = galley.pos_from_cursor(CCursor::new(s));
                    let z = galley.pos_from_cursor(CCursor::new(e));
                    let r = Rect::from_min_max(
                        origin + a.min.to_vec2(),
                        origin + Vec2::new(z.min.x, z.max.y),
                    );
                    if r.max.y < clip.top() - 40.0 || r.min.y > clip.bottom() + 40.0 {
                        continue;
                    }
                    let is_cur = k == st.match_idx;
                    shapes.push(Shape::rect_filled(
                        r,
                        2.0,
                        if is_cur { cur_col } else { find_col },
                    ));
                    if is_cur {
                        scroll_target = Some(r);
                    }
                }
                // The same word, everywhere else it occurs. A name at the caret gets
                // marked on every other place it appears, which is how a signal used nine
                // times in a module gets seen without starting a search or holding Ctrl.
                // Computed against the shown buffer, so a name inside a collapsed fold is
                // not marked; and when the caret sits on the only occurrence there is
                // nothing else to say, so no mark at all.
                let mark_sel = out
                    .cursor_range
                    .map(|r| {
                        let (p, q) = (r.primary.index.0, r.secondary.index.0);
                        (p.min(q), p.max(q))
                    })
                    .unwrap_or((0, 0));
                if let Some((needle, whole)) = highlight_target(&buf, mark_sel) {
                    let hits = occurrence_ranges(&buf, &needle, whole, MAX_MARKS);
                    if hits.len() > 1 {
                        for (s, e) in hits {
                            if s == mark_sel.0 && e == mark_sel.1 {
                                continue;
                            }
                            for r in text_runs(galley, origin, s, e, clip, None) {
                                shapes.push(Shape::rect_filled(r, 0.0, word_hl()));
                                shapes.push(Shape::rect_stroke(
                                    r,
                                    0.0,
                                    Stroke::new(1.0, word_edge()),
                                    egui::StrokeKind::Middle,
                                ));
                            }
                        }
                    }
                }
                // Ctrl held: a subtle underline says "this name can be followed",
                // and the pointer becomes a hand over it. The list is produced by the
                // same resolution a Ctrl+Click uses (`index::followable`), so an
                // underlined name really jumps and a name the index has never seen
                // stays plain. Underlines are cheap enough to draw only while the key
                // is down — the caller passes an empty list otherwise.
                if !follow.is_empty() {
                    let col = th.accent.gamma_multiply(0.72);
                    let hp = ui.input(|i| i.pointer.hover_pos());
                    let mut hand = false;
                    for f in follow.iter().take(4000) {
                        // real offsets -> shown offsets: a name inside a folded region
                        // has no shown offsets, so nothing to underline
                        let (Some(a), Some(b)) = (
                            fold::caret_real_to_shown(&proj, f.start),
                            fold::caret_real_to_shown(&proj, f.end),
                        ) else {
                            continue;
                        };
                        for r in text_runs(galley, origin, a, b, clip, Some(1.4)) {
                            if hp.is_some_and(|pp| r.expand(2.0).contains(pp)) {
                                hand = true;
                            }
                            shapes.push(Shape::rect_filled(r, 0.0, col));
                        }
                    }
                    if hand {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                }

                // Matching pairs: the bracket or block keyword the caret sits on, and
                // the one it belongs to, both boxed — `(` with `)`, `[` with `]`, `{`
                // with `}`, and in HDL `begin` with `end`, `case` with `endcase`,
                // `module` with `endmodule`. It answers "which block am I in, and where
                // does it stop" without scrolling for the other half. Only for a caret
                // that is a point (a selection means something else is being worked on),
                // and only the halves on screen: a partner inside a collapsed body stays
                // hidden with it rather than floating out.
                // Matching pairs: search the real buffer when folds are active
                // so a partner inside a collapsed body is found, then map each
                // half to shown coordinates (a hidden half simply vanishes).
                // Unfolded, `buf` is the real text and offsets are already real.
                if let Some(r) = out.cursor_range
                    && r.primary.index.0 == r.secondary.index.0
                {
                    let off = r.primary.index.0;
                    let pair = if let Some(real) = text_for_pairs.as_deref() {
                        fold::match_pair(real, lang, fold::caret_to_real(&proj, off))
                    } else {
                        fold::match_pair(buf, lang, off)
                    };
                    if let Some(pair) = pair {
                        for (s, e) in [pair.open, pair.close] {
                            let (a, b) = if text_for_pairs.is_some() {
                                match (
                                    fold::caret_real_to_shown(&proj, s),
                                    fold::caret_real_to_shown(&proj, e),
                                ) {
                                    (Some(a), Some(b)) => (a, b),
                                    _ => continue,
                                }
                            } else {
                                (s, e)
                            };
                            for rr in text_runs(galley, origin, a, b, clip, None) {
                                shapes.push(Shape::rect_filled(rr, 1.5, pair_hl()));
                                pair_boxes.push(rr);
                            }
                        }
                    }
                }

                // A collapsed body leaves its header line looking like every other
                // line, so the hidden part is named where it used to start: `...` plus
                // how many lines are out of sight. Clicking the mark opens it again.
                if !proj.fold_markers.is_empty() {
                    let shown_chars: Vec<char> = proj.shown.chars().collect();
                    let starts = fold::char_starts(&proj.shown);
                    for &(sl, hdr, hidden) in &proj.fold_markers {
                        if sl == 0 || sl > starts.len() {
                            continue;
                        }
                        let ls = starts[sl - 1];
                        let le = if sl < starts.len() {
                            starts[sl] - 1
                        } else {
                            shown_chars.len()
                        };
                        // the mark belongs at the end of the text, not past a run of
                        // trailing blanks
                        let mut e = le.min(shown_chars.len());
                        while e > ls && matches!(shown_chars[e - 1], ' ' | '\t') {
                            e -= 1;
                        }
                        let p = galley.pos_from_cursor(CCursor::new(e));
                        let label = if hidden == 1 {
                            " ... 1 line hidden".to_string()
                        } else {
                            format!(" ... {hidden} lines hidden")
                        };
                        let g = ui.painter().layout_no_wrap(
                            label.clone(),
                            FontId::monospace((size * 0.92).max(8.0)),
                            fold_mark_fg(),
                        );
                        let w = g.size().x;
                        let mut x = origin.x + p.max.x + 2.0;
                        if x + w > clip.right() {
                            // a long line leaves no room at the end of it: keep the
                            // mark on screen by pinning it to the right edge
                            x = (clip.right() - w - 4.0).max(clip.left() + 4.0);
                        }
                        let r = Rect::from_min_max(
                            Pos2::new(x, origin.y + p.min.y - 1.0),
                            Pos2::new(x + w, origin.y + p.max.y + 1.0),
                        );
                        shapes.push(Shape::rect_filled(r, 2.0, fold_mark_bg()));
                        fold_marks.push((r, label, hdr));
                    }
                }

                ui.painter().set(under, Shape::Vec(shapes));

                // the pair edges go on top of the glyphs, so the box is visible over
                // the character it is drawn around
                for rr in &pair_boxes {
                    ui.painter().rect_stroke(
                        *rr,
                        1.5,
                        Stroke::new(1.0, pair_edge()),
                        egui::StrokeKind::Middle,
                    );
                }
                for (r, label, hdr) in &fold_marks {
                    ui.painter().text(
                        Pos2::new(r.min.x + 2.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        FontId::monospace((size * 0.92).max(8.0)),
                        fold_mark_fg(),
                    );
                    if ppos.is_some_and(|pp| r.contains(pp)) {
                        ui.painter().rect_stroke(
                            *r,
                            2.0,
                            Stroke::new(1.0, th.accent),
                            egui::StrokeKind::Middle,
                        );
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        if pclicked {
                            fold_click = Some(*hdr);
                        }
                    }
                }

                // line numbers (real) + fold chevrons + inline value hints
                // A chevron marks EVERY foldable header line (not just collapsed
                // ones) so fold points are discoverable, VS Code style: a filled
                // triangle pointing down when the body is visible, right when it
                // is hidden. Clicking the chevron (or Ctrl+Shift+[ / ] at the
                // caret) toggles it.
                let mut shown_line = 1usize;
                let mut new_line = true;
                let hint_col = Color32::from_rgba_unmultiplied(0x9a, 0x9a, 0xaa, 210);
                // real header lines that can fold, and which are collapsed now
                let foldable: std::collections::BTreeSet<usize> =
                    regions.iter().map(|r| r.start).collect();
                let fold_hdr: std::collections::BTreeSet<usize> =
                    proj.fold_markers.iter().map(|(sl, _, _)| *sl).collect();
                for row in &galley.rows {
                    let y = origin.y + row.pos.y;
                    if new_line && y + 40.0 > clip.top() && y - 40.0 < clip.bottom() {
                        // gutter number: the real line this shown line maps to.
                        let real_line = proj
                            .shown_line_to_real
                            .get(shown_line - 1)
                            .copied()
                            .unwrap_or(shown_line);
                        let col = if st.caret.0 == real_line {
                            th.text
                        } else {
                            th.dim
                        };
                        ui.painter().text(
                            Pos2::new(origin.x - gut.num_right, y + row.size.y / 2.0),
                            egui::Align2::RIGHT_CENTER,
                            real_line.to_string(),
                            FontId::monospace(size),
                            col,
                        );
                        // fold chevron on every foldable header line
                        if foldable.contains(&real_line) || fold_hdr.contains(&shown_line) {
                            let collapsed = fold_hdr.contains(&shown_line);
                            // hoverable/clickable chevron rect in the gutter
                            let chevron = Rect::from_center_size(
                                Pos2::new(origin.x - gut.chevron, y + row.size.y / 2.0),
                                Vec2::new(gut.chevron_w, row.size.y),
                            );
                            let hover = ppos.is_some_and(|p| chevron.contains(p));
                            if hover {
                                ui.painter().rect_filled(chevron, 2.0, th.hover);
                            }
                            if hover && pclicked {
                                fold_click = Some(real_line);
                            }
                            // The mark is a filled triangle, not the ▾/▸ font
                            // glyph: at editor sizes those glyphs render to a
                            // couple of dark pixels, and a mark that small reads
                            // as gutter noise — folded headers start looking
                            // like ordinary lines. The triangle grows with the
                            // row (capped by the clickable box, so it never
                            // crowds the line numbers), and a *collapsed* one is
                            // drawn brighter than an open one, so the state of
                            // the fold is legible across the window.
                            let ccol = if hover {
                                th.accent
                            } else if collapsed {
                                th.text.gamma_multiply(0.8)
                            } else {
                                th.dim
                            };
                            let cc = Pos2::new(origin.x - gut.chevron, y + row.size.y / 2.0);
                            let r = (row.size.y * 0.38)
                                .min(gut.chevron_w * 0.40)
                                .clamp(4.0, 9.0);
                            let tri = if collapsed {
                                // pointing right: the body is out of sight
                                vec![
                                    Pos2::new(cc.x - r * 0.65, cc.y - r),
                                    Pos2::new(cc.x + r * 0.85, cc.y),
                                    Pos2::new(cc.x - r * 0.65, cc.y + r),
                                ]
                            } else {
                                // pointing down: the body shows below
                                vec![
                                    Pos2::new(cc.x - r, cc.y - r * 0.65),
                                    Pos2::new(cc.x + r, cc.y - r * 0.65),
                                    Pos2::new(cc.x, cc.y + r * 0.85),
                                ]
                            };
                            ui.painter()
                                .add(Shape::convex_polygon(tri, ccol, Stroke::NONE));
                        }
                        // Inline hint: right-aligned label at the line's edge.
                        if let Some(lbl) = hint_map.get(&shown_line) {
                            ui.painter().text(
                                Pos2::new(clip.right() - 6.0, y + row.size.y / 2.0),
                                egui::Align2::RIGHT_CENTER,
                                lbl,
                                FontId::monospace((size * 0.92).max(8.0)),
                                hint_col,
                            );
                        }
                        // Syntax diagnostics: a wavy underline beneath the text of
                        // the line the parser gave up on, plus a red dot in the
                        // gutter. Hovering the line names the problem.
                        if let Some(msgs) = diag_map.get(&shown_line) {
                            let x0 = origin.x + row.pos.x;
                            let x1 = x0 + row.size.x.max(3.0 * size);
                            let yb = y + row.size.y - 1.5;
                            let mut pts: Vec<Pos2> = Vec::new();
                            let mut x = x0;
                            let mut up = true;
                            while x <= x1 {
                                pts.push(Pos2::new(x, if up { yb - 1.5 } else { yb + 0.5 }));
                                x += 3.0;
                                up = !up;
                            }
                            ui.painter().line(pts, Stroke::new(1.2, th.bad));
                            ui.painter().circle_filled(
                                Pos2::new(origin.x - gutter_w + 10.0, y + row.size.y / 2.0),
                                2.8,
                                th.bad,
                            );
                            diag_rail.push(shown_line);
                            diag_hits.push((
                                Rect::from_min_max(
                                    Pos2::new(origin.x - gutter_w, y),
                                    Pos2::new(x1.max(origin.x + 30.0), y + row.size.y),
                                ),
                                msgs.clone(),
                            ));
                        }
                    }
                    new_line = row.ends_with_newline;
                    if new_line {
                        shown_line += 1;
                    }
                }

                // ---- git "changed lines" gutter (VS Code style) ------------
                // A thin mark sits at the left edge of the gutter, beside the
                // line number (green = added, amber = modified, red bar = a run
                // of removed lines). The same marks are mirrored on a slim
                // overview rail at the right edge so changes are visible even
                // when the corresponding lines are scrolled out of view.
                if let Some(g) = gutter {
                    use crate::git::Mark;
                    let (green, yellow, red) = (th.good, th.warn, th.bad);
                    // 1) collect every line's vertical geometry once
                    let mut line_y: Vec<(usize, f32, f32)> = Vec::new(); // line, y, h
                    {
                        // git marks are keyed by REAL line; with folds active a
                        // shown row maps to a (possibly higher) real line, so
                        // translate via the projection to keep marks aligned.
                        let mut shown = 1usize;
                        let mut new_line = true;
                        for row in &galley.rows {
                            if new_line {
                                let real = proj
                                    .shown_line_to_real
                                    .get(shown - 1)
                                    .copied()
                                    .unwrap_or(shown);
                                line_y.push((real, origin.y + row.pos.y, row.size.y));
                                shown += 1;
                            }
                            new_line = row.ends_with_newline;
                        }
                    }
                    let nlines = line_y.len().max(1) as f32;
                    let rail_x = clip.right() - 3.0;
                    // map a 1-based line number to a 0..1 overview coordinate
                    let frac =
                        |line: usize| ((line.saturating_sub(1)) as f32 / nlines).clamp(0.0, 1.0);
                    // 2) per-line gutter stripes (only lines currently visible)
                    for (ln, y, h) in &line_y {
                        if y + 40.0 <= clip.top() || y - 40.0 >= clip.bottom() {
                            continue;
                        }
                        if let Some(mk) = g.marks.get(ln).copied() {
                            let col = match mk {
                                Mark::Added => green,
                                Mark::Modified => yellow,
                            };
                            ui.painter().rect_filled(
                                Rect::from_min_max(
                                    Pos2::new(origin.x - gutter_w + 2.0, *y),
                                    Pos2::new(origin.x - gutter_w + 6.0, *y + *h),
                                ),
                                0.0,
                                col,
                            );
                        }
                    }
                    // 3) overview rail for added/modified (every line)
                    for (ln, _, _) in &line_y {
                        if let Some(mk) = g.marks.get(ln) {
                            let col = match mk {
                                Mark::Added => green,
                                Mark::Modified => yellow,
                            };
                            let t = frac(*ln);
                            ui.painter().rect_filled(
                                Rect::from_min_max(
                                    Pos2::new(rail_x, clip.top() + clip.height() * t),
                                    Pos2::new(
                                        rail_x + 3.0,
                                        clip.top() + clip.height() * (t + 1.0 / nlines),
                                    ),
                                ),
                                0.0,
                                col,
                            );
                        }
                    }
                    // 4) deletions: red bar after the anchor line + red rail tick
                    for (anchor, count) in &g.deletions {
                        let ay = line_y
                            .iter()
                            .find(|(l, _, _)| *l == *anchor)
                            .map(|(_, y, _)| *y);
                        if let Some(y) = ay
                            && y + 40.0 > clip.top()
                            && y - 40.0 < clip.bottom()
                        {
                            let h = (size * (*count as f32).min(4.0)).max(size);
                            ui.painter().line_segment(
                                [
                                    Pos2::new(origin.x - gutter_w + 4.0, y + size),
                                    Pos2::new(origin.x - gutter_w + 4.0, y + size + h),
                                ],
                                Stroke::new(2.0, red),
                            );
                        }
                        let t = frac(*anchor);
                        ui.painter().rect_filled(
                            Rect::from_min_max(
                                Pos2::new(rail_x, clip.top() + clip.height() * t),
                                Pos2::new(
                                    rail_x + 3.0,
                                    clip.top() + clip.height() * (t + 1.0 / nlines),
                                ),
                            ),
                            0.0,
                            red,
                        );
                    }
                    // 5) the clickable claim on each change. The stripe itself is
                    // 4 px — too fine to aim at — so the click target is the
                    // gutter column beside the whole changed region, the same
                    // claim VS Code puts on those lines. Hover says what the
                    // change is; click asks the app for the card that shows the
                    // diff and can put the change back.
                    let col_x = origin.x - gutter_w + 1.0;
                    for (hi, hk) in g.hunks.iter().enumerate() {
                        // the lines the region covers; a removal hangs on the
                        // line it follows (0 at the top of the file → line 1)
                        let (from, to) = if hk.n_cur() > 0 {
                            (hk.cur_start, hk.cur_end)
                        } else {
                            let a = hk.anchor().max(1);
                            (a, a)
                        };
                        let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
                        for (ln, y, h) in &line_y {
                            if *ln >= from && *ln <= to {
                                y0 = y0.min(*y);
                                y1 = y1.max(*y + *h);
                            }
                        }
                        if y1 <= clip.top() || y0 >= clip.bottom() {
                            continue;
                        }
                        let r =
                            Rect::from_min_max(Pos2::new(col_x, y0), Pos2::new(col_x + 9.0, y1));
                        let over = ppos.is_some_and(|p| r.contains(p));
                        if !over {
                            continue;
                        }
                        // widen the mark while the pointer holds it: the target
                        // has to show its own edges, not just sit under the cursor
                        let col = if hk.n_base() == 0 {
                            green
                        } else if hk.n_cur() == 0 {
                            red
                        } else {
                            yellow
                        };
                        ui.painter().rect_filled(r, 1.0, col.linear_multiply(0.35));
                        git_tips.push((r, hk.summary()));
                        if pclicked && let Some(p) = ppos {
                            st.git_click = Some((hi, p));
                        }
                    }
                }

                // red ticks on the overview rail: a syntax error stays findable
                // when its line is scrolled out of view
                if !diag_rail.is_empty() {
                    let n = galley.rows.len().max(1) as f32;
                    let rx = clip.right() - 3.0;
                    for sl in &diag_rail {
                        let t = ((*sl - 1) as f32 / n).clamp(0.0, 1.0);
                        ui.painter().rect_filled(
                            Rect::from_min_max(
                                Pos2::new(rx, clip.top() + clip.height() * t),
                                Pos2::new(rx + 3.0, clip.top() + clip.height() * (t + 1.0 / n)),
                            ),
                            0.0,
                            th.bad,
                        );
                    }
                }

                if let Some(target) = st.scroll_to.take() {
                    // `target` is a REAL char offset (goto/find); translate to
                    // the shown buffer's coordinate space for the galley.
                    let shown = fold::caret_real_to_shown(&proj, target).unwrap_or(target);
                    let r = galley.pos_from_cursor(CCursor::new(shown));
                    ui.scroll_to_rect(
                        Rect::from_min_size(origin + r.min.to_vec2(), Vec2::new(40.0, r.height()))
                            .expand(30.0),
                        None,
                    );
                }
            });
        });
    let _ = scroll_target;

    // Diagnostic tooltip. The TextEdit owns pointer interaction in the text
    // area, so the hit test is done by hand; the tip itself is an egui Area in
    // tooltip order, which floats above every pane and window and is never
    // clipped by this one.
    if let Some(p) = ppos {
        if let Some(msgs) = diag_at(&diag_hits, p) {
            egui::Area::new(egui::Id::unique(("svboard-diag-tip", path.to_string())))
                .fixed_pos(p + Vec2::new(12.0, 14.0))
                .order(egui::Order::Tooltip)
                // a label, not a widget: it must never take a click from the
                // text underneath it
                .interactable(false)
                .constrain(true)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(th.sidebar)
                        .stroke(Stroke::new(1.0, th.bad))
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
                            ui.label(
                                egui::RichText::new(if msgs.len() > 1 {
                                    format!("{} syntax errors on this line", msgs.len())
                                } else {
                                    "syntax error".to_string()
                                })
                                .strong()
                                .color(th.bad),
                            );
                            for m in msgs {
                                ui.label(egui::RichText::new(m).color(th.text));
                            }
                        });
                });
        }
    }

    // A hovered change mark says what the change is, in words, and that a click
    // opens it — the same floating Area trick as the syntax tip, so it clears the
    // pane above it and takes no click from the text underneath.
    if let Some(p) = ppos
        && let Some((_, s)) = git_tips.iter().find(|(r, _)| r.contains(p))
    {
        egui::Area::new(egui::Id::unique(("svboard-git-tip", path.to_string())))
            .fixed_pos(p + Vec2::new(12.0, 14.0))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .constrain(true)
            .show(&ctx, |ui| {
                egui::Frame::new()
                    .fill(th.sidebar)
                    .stroke(Stroke::new(1.0, th.border))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(s).strong().color(th.text));
                        ui.label(
                            egui::RichText::new("click to see the diff")
                                .small()
                                .color(th.dim),
                        );
                    });
            });
    }

    // ---- the right-click menu. The three clipboard words lead, as they do in every text
    // editor, because that is what a hand reaching for the mouse after a drag is looking
    // for; then the two things this editor has that a plain text widget does not —
    // commenting the selection, and following the declaration of the name the caret is on.
    // Every action works on the shown buffer in shown coordinates, so a menu edit reaches
    // the real text through the same fold write-back a typed character uses, and agrees
    // with what the Ctrl+C / Ctrl+X / Ctrl+V keys egui handles itself would have done.
    if let Some(resp) = text_resp {
        let mut act: Option<ClipAct> = None;
        let menu = resp.context_menu(|ui| {
            // asked once per opening, not once per repaint of a held-open menu
            if st.clip_cache.is_none() {
                st.clip_cache = Some(clipboard_text());
            }
            let have_sel = menu_sel.1 > menu_sel.0;
            let clip = st.clip_cache.clone().flatten();
            ui.add_enabled_ui(have_sel, |ui| {
                if menu_row(ui, "Cut", "Ctrl+X").clicked() {
                    act = Some(ClipAct::Cut);
                    ui.close();
                }
                if menu_row(ui, "Copy", "Ctrl+C").clicked() {
                    act = Some(ClipAct::Copy);
                    ui.close();
                }
            });
            ui.add_enabled_ui(clip.is_some(), |ui| {
                let b = menu_row(ui, "Paste", "Ctrl+V");
                if clip.is_none() {
                    b.on_disabled_hover_text(
                        "the system clipboard has nothing in it, or svboard could not read it",
                    );
                } else if b.clicked() {
                    act = Some(ClipAct::Paste);
                    ui.close();
                }
            });
            ui.separator();
            if menu_row(ui, "Select All", "Ctrl+A").clicked() {
                act = Some(ClipAct::SelectAll);
                ui.close();
            }
            ui.separator();
            if menu_row(ui, "Find", "Ctrl+F").clicked() {
                act = Some(ClipAct::Find);
                ui.close();
            }
            if menu_row(ui, "Replace", "Ctrl+H").clicked() {
                act = Some(ClipAct::Replace);
                ui.close();
            }
            if lang != Lang::Plain {
                ui.separator();
                let commented = menu_row(ui, "Toggle Comment", "Ctrl+/");
                if commented.clicked() {
                    act = Some(ClipAct::Comment);
                    ui.close();
                }
            }
            // only offered when the caret is actually on a name this file can follow —
            // the same rule that decides which names get underlined while Ctrl is held.
            // The `&&` is what keeps the item off the menu at all: a shortcut that is
            // listed for a name with no declaration is a promise the click cannot keep.
            let define = follow
                .iter()
                .any(|f| f.start <= menu_caret_real && menu_caret_real <= f.end);
            if define && menu_row(ui, "Go to Definition", "F12").clicked() {
                act = Some(ClipAct::Define);
                ui.close();
            }
        });
        if menu.is_none() {
            // closed: the next opening asks the display server again, so text copied
            // elsewhere between the two is picked up
            st.clip_cache = None;
        }
        match act {
            Some(ClipAct::Cut) => {
                if let Some(c) = cut(buf, menu_sel) {
                    if let Some(t) = c.clipboard {
                        ctx.copy_text(t);
                    }
                    *buf = c.text;
                    set_selection(&ctx, id, (c.caret, c.caret));
                    changed = true;
                }
            }
            Some(ClipAct::Copy) => {
                if let Some(t) = copy(buf, menu_sel) {
                    ctx.copy_text(t);
                }
            }
            Some(ClipAct::Paste) => {
                if let Some(t) = st.clip_cache.clone().flatten() {
                    let p = paste(buf, menu_sel, &t);
                    *buf = p.text;
                    set_selection(&ctx, id, (p.caret, p.caret));
                    changed = true;
                }
            }
            Some(ClipAct::SelectAll) => {
                let end = buf.chars().count();
                set_selection(&ctx, id, (0, end));
            }
            Some(ClipAct::Find) => {
                st.find_open = true;
                st.replace_open = false;
                st.focus_find = true;
            }
            Some(ClipAct::Replace) => {
                st.find_open = true;
                st.replace_open = true;
                st.focus_find = true;
            }
            Some(ClipAct::Comment) => {
                let e = toggle_comment(buf, menu_sel, lang);
                *buf = e.text;
                set_selection(&ctx, id, e.sel);
                changed = true;
            }
            Some(ClipAct::Define) => {
                *goto_req = Some(menu_caret_real);
            }
            None => {}
        }
    }

    // A chevron was clicked: toggle the fold for that real header line. The
    // projection is already built, so reflect it by flagging changed → the next
    // frame rebuilds `folded` (persisted in fold_cache) and re-renders.
    if let Some(hdr) = fold_click {
        // toggling mutates `folded` (persisted by the caller in fold_cache);
        // the next frame rebuilds the projection and shows the new chevron.
        fold::toggle(folded, regions, hdr);
        ctx.request_repaint();
    }

    // ---- completion: rebuild the list for this frame's caret, hang the popup
    // under it, and apply a row click *after* the list has been drawn — the
    // list is built out of the state the click would change. Shown coordinates
    // throughout; the fold write-back below carries any accepted edit into the
    // real text exactly as a typed character goes. Everything is recomputed
    // every frame, so the list never lags a keystroke or an edit elsewhere.
    let comp_live = opts.intellisense && lang == Lang::Verilog && ctx.memory(|m| m.has_focus(id));
    if comp_live {
        if let Some(off) = caret_shown {
            match comp_for(buf, pindex, path, off, comp_want) {
                // An Esc closed this exact context (mode + prefix + module);
                // the list stays shut until the reader types on or jumps, and
                // reopens the moment the context is a different question.
                Some((key, start, items))
                    if !items.is_empty()
                        && (comp_want || st.comp_dismiss.as_deref() != Some(key.as_str())) =>
                {
                    // keep the highlighted row across a retype (the arrow keys
                    // moved it a frame ago), clamped to the new list
                    let sel = st.comp.as_ref().map_or(0, |c| c.sel).min(items.len() - 1);
                    st.comp = Some(Comp {
                        at: off,
                        start,
                        items,
                        sel,
                        key,
                    });
                }
                _ => st.comp = None,
            }
        } else {
            st.comp = None;
        }
    } else {
        st.comp = None;
    }

    if let Some(c) = st.comp.as_ref()
        && let Some((pos, row_h)) = comp_geo
    {
        let mut sel = c.sel;
        let mut pick: Option<usize> = None;
        egui::Area::new(egui::Id::unique((
            "svboard-complete",
            path.to_string(),
            pane,
        )))
        .fixed_pos(pos + Vec2::new(0.0, row_h + 2.0))
        .order(egui::Order::Foreground)
        .constrain(true)
        .show(&ctx, |ui| {
            egui::Frame::new()
                .fill(th.sidebar)
                .stroke(Stroke::new(1.0, th.border))
                .corner_radius(egui::CornerRadius::same(5))
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    ui.set_max_width(430.0);
                    let shown = c.items.len().min(12);
                    for (i, it) in c.items.iter().enumerate().take(shown) {
                        ui.horizontal(|ui| {
                            let resp = ui.add(
                                egui::Button::new(egui::RichText::new(&it.label).monospace())
                                    .selected(i == sel),
                            );
                            // hover follows the pointer the way the keys do,
                            // so Enter always accepts the row under the hand
                            if resp.hovered() {
                                sel = i;
                            }
                            if resp.clicked() {
                                pick = Some(i);
                            }
                            ui.label(egui::RichText::new(&it.detail).small().color(th.dim).weak());
                        });
                    }
                    if c.items.len() > shown {
                        ui.label(
                            egui::RichText::new(format!("+ {} more", c.items.len() - shown))
                                .small()
                                .color(th.dim),
                        );
                    }
                });
        });
        if let Some(c) = st.comp.as_mut() {
            c.sel = sel;
        }
        // A click on a row accepts it — guarded on the caret not having moved,
        // exactly like the Enter/Tab path is guarded a frame earlier.
        if let Some(i) = pick
            && caret_shown == st.comp.as_ref().map(|c| c.at)
            && let Some(c) = st.comp.take()
        {
            st.comp_dismiss = None;
            let it = &c.items[i.min(c.items.len() - 1)];
            let (nt, a, b) = crate::complete::apply(buf, c.start, c.at, it);
            *buf = nt;
            set_selection(&ctx, id, (a, b));
            changed = true;
        }
    }

    st.job_cache = job_cache.into_inner();

    // Fold the (possibly edited) shown buffer back into the real text. With
    // nothing collapsed the TextEdit already mutated `text` in place; with
    // folds active, write the projection back so hidden bodies are preserved.
    if !unfolded && buf.as_str() != proj.shown.as_str() {
        *text = fold::write_back(&proj, buf);
        changed = true;
    }
    changed
}

/// One line of the editor's right-click menu: what it does, and its shortcut dimmed at
/// the right edge. An editor that names its accelerators teaches them; one that hides them
/// behind a wiki page does not.
fn menu_row(ui: &mut egui::Ui, what: &str, key: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let b = ui.button(what);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(key).weak().size(11.0));
        });
        b
    })
    .inner
}

/// What the right-click menu was asked for. Kept as a choice rather than performed inside
/// the popup: the buffer cannot be edited while its own menu is being drawn.
#[derive(Clone, Copy, PartialEq)]
enum ClipAct {
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    Replace,
    Comment,
    Define,
}

/// The messages of the line the pointer is over, if any. Scoped to the row on
/// purpose: a tip that followed the cursor anywhere in the pane would be a guess
/// about which line the reader meant. `hits` are the rows painted this frame, in
/// painter space.
fn diag_at(hits: &[(Rect, Vec<String>)], p: Pos2) -> Option<Vec<String>> {
    hits.iter()
        .find(|(r, _)| r.contains(p))
        .map(|(_, m)| m.clone())
}

/// The find/replace/go-to-line bar. Returns `true` if it modified the text.
fn find_bar(
    ui: &mut egui::Ui,
    th: &Theme,
    st: &mut EditorState,
    id: egui::Id,
    text: &mut String,
    matches: &[(usize, usize)],
    proj: &fold::Projection,
) -> bool {
    let mut changed = false;
    let mut close = false;
    let mut goto_match: Option<usize> = None;
    egui::Frame::new()
        .fill(th.sidebar)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut st.query)
                        .hint_text("Find")
                        .desired_width(200.0)
                        .id(egui::Id::unique("svb-find")),
                );
                if st.focus_find {
                    r.request_focus();
                    st.focus_find = false;
                }
                if r.changed() {
                    st.match_idx = 0;
                    if let Some(&(s, _)) = find_all(text, &st.query, st.case_sensitive).first() {
                        // scroll_to is a REAL offset; matches are shown coords.
                        st.scroll_to = Some(fold::caret_to_real(proj, s));
                    }
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let shift = ui.input(|i| i.modifiers.shift);
                let n = matches.len();
                if (enter || ui.small_button("▼").on_hover_text("Next match").clicked()) && n > 0
                {
                    goto_match = Some(if shift && enter {
                        (st.match_idx + n - 1) % n
                    } else {
                        (st.match_idx + 1) % n
                    });
                    if enter {
                        r.request_focus();
                    }
                }
                if ui
                    .small_button("▲")
                    .on_hover_text("Previous match")
                    .clicked()
                    && n > 0
                {
                    goto_match = Some((st.match_idx + n - 1) % n);
                }
                if ui
                    .selectable_label(st.case_sensitive, "Aa")
                    .on_hover_text("Match case")
                    .clicked()
                {
                    st.case_sensitive = !st.case_sensitive;
                }
                let label = if st.query.is_empty() {
                    String::new()
                } else if n == 0 {
                    "No results".to_string()
                } else {
                    format!("{} of {}", st.match_idx.min(n - 1) + 1, n)
                };
                ui.label(RichText::new(label).color(th.dim));
                ui.separator();
                ui.label(RichText::new("Go to line").color(th.dim));
                let g = ui.add(
                    egui::TextEdit::singleline(&mut st.goto)
                        .desired_width(48.0)
                        .id(egui::Id::unique("svb-goto")),
                );
                if st.focus_goto {
                    g.request_focus();
                    st.focus_goto = false;
                }
                if g.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    if let Ok(n) = st.goto.trim().parse::<usize>() {
                        // `n` is a REAL line; map it to a real char offset and to
                        // the shown offset the TextEdit caret should sit at.
                        // Identity projections store no line table — use the
                        // live buffer directly.
                        let real = if proj.is_identity() {
                            line_start_index(text, n.max(1))
                        } else {
                            fold::real_line_start(proj, n.max(1))
                        };
                        if let Some(shown) = fold::caret_real_to_shown(proj, real) {
                            set_selection(ui.ctx(), id, (shown, shown));
                        }
                        st.scroll_to = Some(real);
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                }
                if ui.small_button("✕").on_hover_text("Close (Esc)").clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    close = true;
                }
            });
            if st.replace_open {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut st.replacement)
                            .hint_text("Replace")
                            .desired_width(200.0),
                    );
                    if ui.button("Replace").clicked() && !matches.is_empty() {
                        let m = matches[st.match_idx.min(matches.len() - 1)];
                        *text = replace_range(text, m, &st.replacement);
                        changed = true;
                    }
                    if ui.button("Replace all").clicked() {
                        let (t, n) =
                            replace_all(text, &st.query, &st.replacement, st.case_sensitive);
                        if n > 0 {
                            *text = t;
                            changed = true;
                        }
                    }
                });
            }
        });
    if let Some(k) = goto_match {
        st.match_idx = k;
        let (s, e) = matches[k];
        set_selection(ui.ctx(), id, (s, e));
        // matches are shown coords; scroll_to expects a real offset.
        st.scroll_to = Some(fold::caret_to_real(proj, s));
    }
    if close {
        st.find_open = false;
        ui.memory_mut(|m| m.request_focus(id));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str, lang: Lang) -> Vec<(String, Kind)> {
        let b: Vec<char> = src.chars().collect();
        tokenize(src, lang)
            .into_iter()
            .filter(|t| t.kind != Kind::Plain)
            .map(|t| (b[t.start..t.end].iter().collect(), t.kind))
            .collect()
    }

    fn has(v: &[(String, Kind)], s: &str, k: Kind) -> bool {
        v.iter().any(|(t, kk)| t == s && *kk == k)
    }

    #[test]
    fn text_hash_is_stable_and_content_sensitive() {
        let a = text_hash("wire x;\n");
        assert_eq!(a, text_hash("wire x;\n"));
        assert_ne!(a, text_hash("wire y;\n"));
        assert_ne!(a, text_hash("wire x;"));
    }

    #[test]
    fn layout_job_cache_key_tracks_buffer_and_draw_params() {
        let base = JobKey {
            hash: text_hash("assign y = 1;"),
            lang: Lang::Verilog,
            light: false,
            wrap_bits: 200f32.to_bits(),
            size_bits: 13f32.to_bits(),
        };
        assert_eq!(base, base);
        assert_ne!(
            base,
            JobKey {
                hash: text_hash("assign y = 2;"),
                ..base
            }
        );
        assert_ne!(
            base,
            JobKey {
                light: true,
                ..base
            }
        );
        assert_ne!(
            base,
            JobKey {
                wrap_bits: 100f32.to_bits(),
                ..base
            }
        );
        assert_ne!(
            base,
            JobKey {
                size_bits: 14f32.to_bits(),
                ..base
            }
        );
        assert_ne!(
            base,
            JobKey {
                lang: Lang::Python,
                ..base
            }
        );
    }

    #[test]
    fn tokens_cover_the_text_exactly() {
        for (src, lang) in [
            (
                "module m; // c\nassign y = 8'hFF;\nendmodule\n",
                Lang::Verilog,
            ),
            ("def f(x):\n  return 'a' # c\n", Lang::Python),
        ] {
            let toks = tokenize(src, lang);
            let mut pos = 0;
            for t in &toks {
                assert_eq!(t.start, pos);
                pos = t.end;
            }
            assert_eq!(pos, src.chars().count());
        }
    }

    #[test]
    fn verilog_classes() {
        let v = kinds(
            "module top(input logic [7:0] a);\n  // note\n  assign y = a + 8'hFF; /* b */\n  `define X 1\n  $display(\"hi\");\nendmodule",
            Lang::Verilog,
        );
        assert!(has(&v, "module", Kind::Keyword));
        assert!(has(&v, "logic", Kind::Type));
        assert!(has(&v, "8'hFF", Kind::Number));
        assert!(has(&v, "// note", Kind::Comment));
        assert!(has(&v, "/* b */", Kind::Comment));
        assert!(has(&v, "`define", Kind::Directive));
        assert!(has(&v, "$display", Kind::SysTask));
        assert!(has(&v, "\"hi\"", Kind::Str));
        assert!(has(&v, "endmodule", Kind::Keyword));
    }

    #[test]
    fn verilog_unsized_literal_and_comment_in_string() {
        let v = kinds("x = '0; s = \"// not a comment\";", Lang::Verilog);
        assert!(has(&v, "'0", Kind::Number));
        assert!(has(&v, "\"// not a comment\"", Kind::Str));
        assert!(!v.iter().any(|(_, k)| *k == Kind::Comment));
    }

    #[test]
    fn python_classes() {
        let v = kinds(
            "@sb.check\ndef run(self, n=0x1F):\n    s = f\"v={n}\"  # hi\n    print(s, 1.5e-3)\n",
            Lang::Python,
        );
        assert!(has(&v, "@sb.check", Kind::Decorator));
        assert!(has(&v, "def", Kind::Keyword));
        assert!(has(&v, "run", Kind::Function));
        assert!(has(&v, "self", Kind::Builtin));
        assert!(has(&v, "0x1F", Kind::Number));
        assert!(has(&v, "f\"v={n}\"", Kind::Str));
        assert!(has(&v, "# hi", Kind::Comment));
        assert!(has(&v, "print", Kind::Builtin));
        assert!(has(&v, "1.5e-3", Kind::Number));
    }

    #[test]
    fn python_triple_quoted_and_unterminated() {
        let v = kinds("\"\"\"doc\nmore\"\"\"\nx = 'abc", Lang::Python);
        assert!(has(&v, "\"\"\"doc\nmore\"\"\"", Kind::Str));
        assert!(has(&v, "'abc", Kind::Str));
    }

    #[test]
    fn lang_detection() {
        assert_eq!(lang_of("a/b/x.SV"), Lang::Verilog);
        assert_eq!(lang_of("t.v"), Lang::Verilog);
        assert_eq!(lang_of("t.py"), Lang::Python);
        assert_eq!(lang_of("notes.txt"), Lang::Plain);
        assert_eq!(tokenize("abc", Lang::Plain).len(), 1);
    }

    #[test]
    fn newline_keeps_indent_and_opens_blocks() {
        let e = newline("    foo();", (10, 10), Lang::Verilog, &Opts::default());
        assert_eq!(e.text, "    foo();\n    ");
        assert_eq!(e.sel, (15, 15));
        let e = newline(
            "always_ff @(posedge clk) begin",
            (30, 30),
            Lang::Verilog,
            &Opts::default(),
        );
        assert_eq!(e.text, "always_ff @(posedge clk) begin\n    ");
        let e = newline("def f():", (8, 8), Lang::Python, &Opts::default());
        assert_eq!(e.text, "def f():\n    ");
        let e = newline("module m;", (9, 9), Lang::Verilog, &Opts::default());
        assert!(e.text.ends_with("\n    "));
    }

    #[test]
    fn newline_splits_begin_end_and_dedents() {
        let e = newline("begin end", (5, 5), Lang::Verilog, &Opts::default());
        assert_eq!(e.text, "begin\n    \nend");
        assert_eq!(e.sel, (5 + 1 + 4, 5 + 1 + 4));
        // closing keyword at end of line dedents itself
        let e = newline("    x;\n    end", (14, 14), Lang::Verilog, &Opts::default());
        assert_eq!(e.text, "    x;\nend\n");
        // python: return leaves the block
        let e = newline("    return 1", (12, 12), Lang::Python, &Opts::default());
        assert_eq!(e.text, "    return 1\n");
    }

    #[test]
    fn newline_replaces_selection() {
        let e = newline("ab cd", (2, 3), Lang::Plain, &Opts::default());
        assert_eq!(e.text, "ab\ncd");
        assert_eq!(e.sel, (3, 3));
    }

    #[test]
    fn indent_and_outdent() {
        let e = indent("ab", (1, 1), &Opts::default());
        assert_eq!(e.text, "a   b");
        let e = indent("a\nb\nc", (0, 3), &Opts::default());
        assert_eq!(e.text, "    a\n    b\nc");
        let e = outdent("    a\n  b\nc", (0, 11), &Opts::default());
        assert_eq!(e.text, "a\nb\nc");
        let e = outdent("\tx", (1, 1), &Opts::default());
        assert_eq!(e.text, "x");
        assert_eq!(e.sel, (0, 0));
    }

    #[test]
    fn indent_selection_excludes_line_after_trailing_newline() {
        let e = indent("a\nb\n", (0, 4), &Opts::default());
        assert_eq!(e.text, "    a\n    b\n");
    }

    #[test]
    fn comment_toggle_round_trip() {
        let src = "a = 1\n    b = 2\n";
        let on = toggle_comment(src, (0, 14), Lang::Python);
        assert_eq!(on.text, "# a = 1\n#     b = 2\n");
        let off = toggle_comment(&on.text, (0, 18), Lang::Python);
        assert_eq!(off.text, src);
        let v = toggle_comment("assign y = a;", (0, 0), Lang::Verilog);
        assert_eq!(v.text, "// assign y = a;");
        assert_eq!(
            toggle_comment(&v.text, (0, 0), Lang::Verilog).text,
            "assign y = a;"
        );
    }

    #[test]
    fn comment_toggle_skips_blank_lines() {
        let on = toggle_comment("a\n\nb", (0, 4), Lang::Verilog);
        assert_eq!(on.text, "// a\n\n// b");
    }

    #[test]
    fn duplicate_and_move_lines() {
        let e = duplicate_lines("a\nb", (0, 0));
        assert_eq!(e.text, "a\na\nb");
        assert_eq!(e.sel, (2, 2));
        let e = move_lines("a\nb\nc", (2, 2), true).unwrap();
        assert_eq!(e.text, "b\na\nc");
        assert_eq!(e.sel, (0, 0));
        let e = move_lines("a\nb\nc", (0, 0), false).unwrap();
        assert_eq!(e.text, "b\na\nc");
        assert_eq!(e.sel, (2, 2));
        assert!(move_lines("a\nb", (0, 0), true).is_none());
        assert!(move_lines("a\nb", (2, 2), false).is_none());
    }

    #[test]
    fn auto_pairing() {
        let e = auto_pair("", (0, 0), '(', Lang::Verilog).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("()", (1, 1)));
        // type over the closing bracket
        let e = auto_pair("()", (1, 1), ')', Lang::Verilog).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("()", (2, 2)));
        // wrap a selection
        let e = auto_pair("abc", (0, 3), '[', Lang::Python).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("[abc]", (1, 4)));
        // no pairing before an identifier or after a letter
        assert!(auto_pair("x", (0, 0), '(', Lang::Verilog).is_none());
        assert!(auto_pair("it", (2, 2), '\'', Lang::Python).is_none());
        // `'` is a literal marker in Verilog, never paired
        assert!(auto_pair("", (0, 0), '\'', Lang::Verilog).is_none());
        let e = auto_pair("", (0, 0), '"', Lang::Verilog).unwrap();
        assert_eq!(e.text, "\"\"");
    }

    #[test]
    fn positions() {
        let t = "ab\ncde\n\nf";
        assert_eq!(line_col(t, 0), (1, 1));
        assert_eq!(line_col(t, 4), (2, 2));
        assert_eq!(line_col(t, 7), (3, 1));
        assert_eq!(line_start_index(t, 1), 0);
        assert_eq!(line_start_index(t, 2), 3);
        assert_eq!(line_start_index(t, 4), 8);
        assert_eq!(line_start_index(t, 99), 8);
    }

    #[test]
    fn find_and_replace() {
        assert_eq!(
            find_all("Abab aB", "ab", false),
            vec![(0, 2), (2, 4), (5, 7)]
        );
        assert_eq!(find_all("Abab aB", "ab", true), vec![(2, 4)]);
        assert!(find_all("abc", "", true).is_empty());
        assert_eq!(find_all("aaaa", "aa", true), vec![(0, 2), (2, 4)]);
        assert_eq!(replace_range("hello", (1, 3), "EY"), "hEYlo");
        assert_eq!(
            replace_all("a-b-c", "-", "+", true),
            ("a+b+c".to_string(), 2)
        );
        assert_eq!(replace_all("abc", "x", "y", true), ("abc".to_string(), 0));
    }

    #[test]
    fn unicode_text_is_handled_by_char_index() {
        let e = indent("é", (1, 1), &Opts::default());
        assert_eq!(e.text, "é   ");
        assert_eq!(find_all("éé", "é", true), vec![(0, 1), (1, 2)]);
    }

    #[test]
    fn highlight_builds_a_layout_for_both_themes() {
        for th in [Theme::dark(), Theme::light()] {
            let job = highlight(
                &th,
                "module m; endmodule",
                Lang::Verilog,
                f32::INFINITY,
                13.0,
            );
            assert_eq!(job.text, "module m; endmodule");
            assert!(job.sections.len() >= 3);
        }
    }

    // --- whitespace, indentation and margins -----------------------------

    /// Spaces are drawn as dots, but only as many as the mode asks for: `all` marks every
    /// gap, `boundary` only the ones next to ink (a run of padding in the middle of a
    /// column stays quiet), `none` marks nothing.
    #[test]
    fn whitespace_marks_follow_the_mode() {
        let line = "    assign y   = a;  ";
        let chars: Vec<char> = line.chars().collect();
        let all = ws_marks(&chars, Whitespace::All);
        let boundary = ws_marks(&chars, Whitespace::Boundary);
        assert_eq!(all.len(), line.chars().filter(|c| *c == ' ').count());
        assert_eq!(ws_marks(&chars, Whitespace::None).len(), 0);
        // the first and last indentation space are next to ink (the line start counts as
        // nothing on the left, so only the one before `assign`); the two in the middle are
        // not; the three before `=` are only the one after `y`; the trailing two are the
        // one after the `;`.
        assert_eq!(
            boundary,
            vec![3, 10, 12, 14, 16, 19, 20],
            "boundary marks the gaps next to ink and the padding at the line end, but not
             the quiet middle of a run"
        );
        assert!(boundary.len() < all.len(), "boundary is the quieter view");
    }

    /// A tab and four spaces are the same four columns of indentation, and a half tab
    /// still counts as one stop.
    #[test]
    fn indentation_is_measured_in_tab_stops() {
        let sp: Vec<char> = "      x".chars().collect();
        assert_eq!(indent_cols(&sp, 4), 6);
        assert_eq!(indent_cols(&sp, 8), 6);
        let tb: Vec<char> = "\t\tx".chars().collect();
        assert_eq!(indent_cols(&tb, 4), 8);
        assert_eq!(
            indent_cols(&sp, 4) / 4,
            1,
            "six spaces is one full level deep"
        );
    }

    /// Tab indents to the next stop of the configured width, and types spaces or a tab
    /// character as configured. Shift+Tab takes one level off, which is one tab where the
    /// file uses tabs and up to a stop's worth of spaces where it uses spaces.
    #[test]
    fn the_tab_key_follows_tab_size_and_insert_spaces() {
        let o4 = Opts::default();
        let o2 = Opts {
            tab_size: 2,
            ..Opts::default()
        };
        let tabs = Opts {
            insert_spaces: false,
            ..Opts::default()
        };
        // a partial stop: from column 2 with width 4, two spaces reach the next one
        assert_eq!(indent("  ab", (2, 2), &o4).text, "    ab");
        assert_eq!(indent("  ab", (2, 2), &o2).text, "    ab");
        // a tab character goes to the same place without pretending to know the width
        assert_eq!(indent("ab", (0, 0), &tabs).text, "\tab");
        // a block: every line gets one level, at the configured width
        assert_eq!(
            indent("a\nb\n", (0, 4), &o2).text,
            "  a\n  b\n",
            "two columns deep, because that is the tab size"
        );
        assert_eq!(
            indent("a\nb\n", (0, 4), &tabs).text,
            "\ta\n\tb\n",
            "and a tab per line when the file is tab-indented"
        );
        // Shift+Tab
        assert_eq!(outdent("    a\n  b", (0, 7), &o4).text, "a\nb");
        assert_eq!(outdent("\ta", (0, 2), &o4).text, "a");
        assert_eq!(outdent("  a", (0, 3), &o2).text, "a");
        // Enter inside a block indents by the configured level, not by a constant
        let e = newline("begin", (5, 5), Lang::Verilog, &o2);
        assert_eq!(e.text, "begin\n  ");
        let e = newline("begin", (5, 5), Lang::Verilog, &tabs);
        assert_eq!(e.text, "begin\n\t");
    }

    /// The setting strings an editor uses, read the way a person types them.
    #[test]
    fn whitespace_modes_are_read_from_settings() {
        assert_eq!(Whitespace::parse("none"), Whitespace::None);
        assert_eq!(Whitespace::parse("boundary"), Whitespace::Boundary);
        assert_eq!(Whitespace::parse("selection"), Whitespace::Selection);
        assert_eq!(Whitespace::parse("all"), Whitespace::All);
        assert_eq!(
            Whitespace::parse(""),
            Whitespace::All,
            "unknown means visible"
        );
    }

    /// The caret's word: the whole thing, whichever side of it the caret is on, and
    /// nothing at all when the caret is on punctuation.
    #[test]
    fn the_word_under_the_caret_is_the_one_being_asked_about() {
        //         0    6 7   10 11 12 13 14 15 16   20 21
        //        assign  q_r  =  q  &  sel  ;
        let t = "assign q_r = q & sel;";
        assert_eq!(
            word_at(t, 8),
            (7, 10),
            "a caret inside a word takes the whole word"
        );
        assert_eq!(word_at(t, 7), (7, 10), "so does one pressed at its front");
        assert_eq!(word_at(t, 10), (7, 10), "and one at its back");
        // punctuation is not a word: nothing to mark
        assert_eq!(word_at(t, 11), (11, 11), "an operator is not a word");
        assert_eq!(word_at(t, 0), (0, 6));
        assert_eq!(
            word_at(t, t.len()),
            (t.len(), t.len()),
            "past the last char"
        );
    }

    #[test]
    fn a_whole_word_is_marked_whole_and_a_part_of_one_is_marked_wherever_it_appears() {
        let t = "reg q;\nassign q_r = q & q;\n";
        //  0   4 5 6   7    13 14  16 17 18 19 20 21 22 23 24 25
        //  reg q;  assign  q_r  =  q  &  q ;
        // the caret parked on the `;` after the first q still means that q
        let (needle, whole) = highlight_target(t, (5, 5)).expect("a word is next to the caret");
        assert_eq!((needle.as_str(), whole), ("q", true));
        assert_eq!(
            occurrence_ranges(t, &needle, whole, MAX_MARKS),
            vec![(4, 5), (20, 21), (24, 25)],
            "three whole `q`s, and not the one glued to `_r`"
        );
        // `q_` taken out of the middle of a longer name is a substring search
        let (needle, whole) = highlight_target(t, (14, 16)).expect("a selection is a search");
        assert_eq!((needle.as_str(), whole), ("q_", false));
        assert_eq!(
            occurrence_ranges(t, &needle, whole, MAX_MARKS),
            vec![(14, 16)]
        );
        // punctuation: no boundary demanded, so every `&` is one
        let (needle, whole) = highlight_target(t, (22, 23)).expect("the ampersand");
        assert_eq!((needle.as_str(), whole), ("&", false));
        assert_eq!(
            occurrence_ranges(t, &needle, whole, MAX_MARKS),
            vec![(22, 23)]
        );
        // nothing worth marking: whitespace, an operator-less caret on a blank, and a
        // selection longer than anyone's search term
        assert!(
            highlight_target(t, (1, 1)).is_some(),
            "a caret on a word counts"
        );
        assert!(
            highlight_target("  \n", (1, 2)).is_none(),
            "a space is not a word"
        );
        let long = "a".repeat(MAX_MARK_CHARS + 1);
        assert!(highlight_target(&long, (0, long.len())).is_none());
    }

    #[test]
    fn marks_are_capped_and_case_matters() {
        let t = "q q q q q".to_string();
        assert_eq!(
            occurrence_ranges(&t, "q", true, 3).len(),
            3,
            "a cap is a cap"
        );
        let mixed = "q Q q";
        assert_eq!(
            occurrence_ranges(mixed, "q", true, MAX_MARKS),
            vec![(0, 1), (4, 5)],
            "Verilog, SystemVerilog and Python are all case-sensitive, so a mark on a name\n             that only looks like the one being read is a lie about the design"
        );
    }

    #[test]
    fn cut_copy_and_paste_know_which_end_of_a_selection_is_which() {
        //  0      6 7    11 12     16
        //  assign  y = a   & b ;
        let t = "assign y = a & b;";
        // dragging right-to-left is the same selection, not an empty one
        assert_eq!(copy(t, (12, 7)).as_deref(), Some("y = a"));
        let c = cut(t, (12, 7)).expect("a selection to cut");
        assert_eq!(c.clipboard.as_deref(), Some("y = a"));
        assert_eq!(c.text, "assign  & b;");
        assert_eq!(c.caret, 7, "the caret stays where the selection began");
        assert!(cut(t, (4, 4)).is_none(), "nothing selected, nothing to cut");
        assert!(copy(t, (4, 4)).is_none(), "and nothing to copy");
        // paste puts the text over the selection and lands after it
        let p = paste(t, (11, 16), "| c");
        assert_eq!(p.text, "assign y = | c;");
        assert_eq!(p.caret, 14);
        // and a block from elsewhere stops pretending to be on one line
        let p = paste("a\nb", (1, 1), "x\r\ny\rz");
        assert_eq!(p.text, "ax\ny\nz\nb");
        assert_eq!(p.caret, 6);
    }

    /// The marks that make column alignment visible are drawn: a dot per space, and a
    /// faint rule at each margin column. With the settings off, neither is drawn.
    #[test]
    fn spaces_are_drawn_as_dots_and_margins_as_rules() {
        let th = Theme::dark();
        let text = "module top;\n    wire clk;\n        assign y = a & b;\nendmodule\n".to_string();
        let paint = |o: &Opts| -> egui::FullOutput {
            let ctx = egui::Context::default();
            let mut st = EditorState::default();
            let mut text = text.clone();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    // wide enough that column 80 — the default margin — is on screen
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(900.0, 320.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    let mut folded = std::collections::BTreeSet::new();
                    show(
                        ui,
                        &th,
                        &mut st,
                        "top.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &[],
                        &mut folded,
                        o,
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            out
        };
        let dots = |out: &egui::FullOutput| -> usize {
            out.shapes
                .iter()
                .filter(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.fill.a() > 0 && c.radius < 3.0))
                .count()
        };
        let rules = |out: &egui::FullOutput| -> usize {
            out.shapes
                .iter()
                .filter(|s| {
                    matches!(&s.shape, egui::Shape::LineSegment { points, .. }
                        if (points[0].x - points[1].x).abs() < 0.5)
                })
                .count()
        };
        let on = paint(&Opts::default());
        let off = paint(&Opts {
            whitespace: Whitespace::None,
            rulers: Vec::new(),
            ..Opts::default()
        });
        let visible_spaces = text.chars().filter(|c| *c == ' ').count().saturating_sub(1);
        assert!(
            dots(&on) >= visible_spaces,
            "every space in the line should be marked: {} dots for {} spaces",
            dots(&on),
            visible_spaces
        );
        assert_eq!(dots(&off), 0, "renderWhitespace none draws no dots");
        assert!(rules(&on) > rules(&off), "the margin rule is not drawn");
        // guides at every level of indentation, at least one per indented line
        let guides = paint(&Opts {
            whitespace: Whitespace::None,
            rulers: Vec::new(),
            ..Opts::default()
        });
        assert!(
            rules(&guides) >= 3,
            "the indented lines should each carry a guide: {}",
            rules(&guides)
        );
    }

    // --- follow-a-declaration underlines ---------------------------------

    /// The contract on either side of the underline: the caller decides *when* the
    /// follow list is passed (it passes one only while Ctrl is held), and the editor
    /// draws one thin rule per name, nothing else.
    #[test]
    fn a_follow_list_draws_one_rule_per_name_and_an_empty_one_draws_nothing() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let text = "module top;\n  counter u0 (.clk(clk));\n  wire clk;\nendmodule\n";
        let mut ix = crate::index::ProjectIndex::default();
        ix.set("top.sv", text, crate::editor::Lang::Verilog);
        ix.set(
            "counter.sv",
            "module counter;\nendmodule\n",
            crate::editor::Lang::Verilog,
        );
        let follow = ix.followable("top.sv");
        assert!(
            follow
                .iter()
                .any(|f| f.name == "counter" && f.path == "counter.sv"),
            "the module name is followable across files: {follow:?}"
        );

        let underlines = |follow: &[crate::index::Follow]| -> usize {
            let col = th.accent.gamma_multiply(0.72);
            let mut st = EditorState::default();
            let mut text = text.to_string();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    let mut folded = std::collections::BTreeSet::new();
                    show(
                        ui,
                        &th,
                        &mut st,
                        "top.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        follow,
                        &mut goto,
                        &[],
                        &mut folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            // the underline goes onto the layer *behind* the glyphs, which is set as
            // one `Shape::Vec`, so counting means walking into it
            fn count(shapes: &[egui::Shape], col: egui::Color32) -> usize {
                shapes
                    .iter()
                    .map(|s| match s {
                        egui::Shape::Vec(v) => count(v, col),
                        egui::Shape::Rect(r) if r.fill == col => 1,
                        _ => 0,
                    })
                    .sum()
            }
            out.shapes
                .iter()
                .map(|cs| count(std::slice::from_ref(&cs.shape), col))
                .sum()
        };
        let with = underlines(&follow);
        assert!(
            with >= follow.len(),
            "one rule per followable name ({} names), got {with}",
            follow.len()
        );
        assert_eq!(
            underlines(&[]),
            0,
            "no follow list, no underlines: the key is not held"
        );
    }

    /// F12 follows the name the caret is in, for hands that stay on the keyboard.
    #[test]
    fn f12_asks_for_the_definition_at_the_caret() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let text = "module top;\n  counter u0 ();\nendmodule\n";
        let mut st = EditorState::default();
        // put the caret inside the word `counter` first, the way a click would
        let off = text.find("counter").unwrap() + 3;
        jump(&ctx, &mut st, "top.sv", 0, off, off);
        let mut text = text.to_string();
        let mut got = None;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(520.0, 320.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::F12,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::default(),
                }],
                ..Default::default()
            },
            |ui| {
                let mut folded = std::collections::BTreeSet::new();
                show(
                    ui,
                    &th,
                    &mut st,
                    "top.sv",
                    &mut text,
                    0,
                    true,
                    None,
                    &[],
                    &[],
                    &[],
                    &mut got,
                    &[],
                    &mut folded,
                    &Opts::default(),
                    &crate::index::ProjectIndex::default(),
                    0,
                );
            },
        );
        out.textures_delta.clear();
        assert_eq!(
            got,
            Some(off),
            "F12 hands over the offset of the name under the caret"
        );
    }

    // --- folded code, and the matching pairs the caret is on --------------

    fn count(shapes: &[egui::Shape], col: egui::Color32) -> usize {
        shapes
            .iter()
            .map(|s| match s {
                egui::Shape::Vec(v) => count(v, col),
                egui::Shape::Rect(r) if r.fill == col => 1,
                _ => 0,
            })
            .sum()
    }

    fn marks(out: &egui::FullOutput, col: egui::Color32) -> Vec<Rect> {
        fn walk(shapes: &[egui::Shape], col: egui::Color32, out: &mut Vec<Rect>) {
            for sh in shapes {
                match sh {
                    egui::Shape::Vec(v) => walk(v, col, out),
                    egui::Shape::Rect(r) if r.fill == col => out.push(r.rect),
                    _ => {}
                }
            }
        }
        let mut v = Vec::new();
        for cs in &out.shapes {
            walk(std::slice::from_ref(&cs.shape), col, &mut v);
        }
        v
    }

    /// The gutter is worked out from the font rather than from fixed pixels, so at every size
    /// the zoom offers the fold chevron's box starts left of where the number column ends, and
    /// stays inside the strip reserved for it. The layout this replaces had a number ending 10 px
    /// and a chevron centred 30 px left of the text, which overlapped for any file with
    /// two-digit line numbers — visibly so once the font grew.
    #[test]
    fn the_fold_chevron_clears_the_line_number_column_at_every_editor_font_size() {
        for size in (8..=32).map(|s| s as f32) {
            for digits in 1..=5usize {
                let g = gutter_layout(digits, size, true);
                let chevron_left = g.chevron - g.chevron_w / 2.0;
                let num_left = g.num_right + number_column_w(digits, size);
                assert!(
                    chevron_left >= num_left + 1.0,
                    "size {size}, {digits} digits: the chevron box starts {chevron_left} px left of \
                     the text, but the number column reaches {num_left}"
                );
                assert!(
                    g.chevron + g.chevron_w / 2.0 <= g.w,
                    "size {size}, {digits} digits: the chevron is outside the {} px strip",
                    g.w
                );
                assert!(
                    num_left <= g.w,
                    "size {size}: the numbers do not fit the strip"
                );
            }
        }
    }

    /// Nothing moves in the ordinary case: at the default 13 px font the strip is within about a
    /// pixel of the width the old fixed formula gave it, at every digit count.
    #[test]
    fn the_default_font_keeps_the_gutter_it_always_had() {
        let old = |digits: usize, size: f32, folds: bool| {
            digits as f32 * size * 0.62 + if folds { 40.0 } else { 22.0 }
        };
        for (digits, folds) in [(1, true), (2, true), (3, false), (4, true), (5, true)] {
            let g = gutter_layout(digits, 13.0, folds);
            let was = old(digits, 13.0, folds);
            assert!(
                (g.w - was).abs() < 2.0,
                "{digits} digits, folds={folds}: {} px now, {was} before",
                g.w
            );
        }
    }

    /// The fold button is a filled triangle whose own mark is the click: every
    /// foldable header shows one big enough to read as a mark — the ▾/▸ font
    /// glyphs it replaces rendered to a couple of dark pixels at editor sizes —
    /// and clicking the centre of what is drawn folds the body away, so the
    /// affordance and the hit target cannot drift apart.
    #[test]
    fn the_fold_button_is_a_triangle_whose_own_mark_is_the_click_target() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let src = "module m;\n  begin\n    a;\n    b;\n  end\nendmodule\n";
        let regions = crate::index::fold_regions(src, Lang::Verilog);
        assert!(!regions.is_empty(), "this file has foldable bodies");

        let mut st = EditorState::default();
        let mut text = src.to_string();
        let mut run = |folded: &mut std::collections::BTreeSet<usize>, evs: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    show(
                        ui,
                        &th,
                        &mut st,
                        "m.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &regions,
                        folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            out
        };
        // the triangles this frame painted, as drawn (a 3-point filled path)
        let tris = |out: &egui::FullOutput| -> Vec<Rect> {
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Path(p) if p.closed && p.points.len() == 3 => {
                        Some(Rect::from_points(&p.points))
                    }
                    _ => None,
                })
                .collect()
        };

        let out = run(&mut Default::default(), vec![]);
        let marks = tris(&out);
        assert_eq!(
            marks.len(),
            2,
            "the module body and the begin block are both foldable, so both show a chevron"
        );
        for m in &marks {
            assert!(
                m.width() >= 8.0 && m.height() >= 6.0,
                "a fold button must read as a mark, not a speck: {m:?}"
            );
        }

        // click the top triangle's own centre: what you see is what you hit.
        // (st is kept alive by the closure borrow; folded is passed per call)
        let top = marks
            .iter()
            .min_by(|a, b| a.center().y.total_cmp(&b.center().y))
            .unwrap()
            .center();
        let mut folded = std::collections::BTreeSet::new();
        run(&mut folded, vec![egui::Event::PointerMoved(top)]);
        run(
            &mut folded,
            vec![
                egui::Event::PointerMoved(top),
                egui::Event::PointerButton {
                    pos: top,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ],
        );
        assert!(
            !folded.is_empty(),
            "clicking the triangle at its own centre folded a body"
        );

        // and the collapsed header answers with the triangle pointing right —
        // a point on the vertical middle of its box, not a flat edge: the
        // fold state is a shape difference, not a subtle one
        let out = run(&mut folded, vec![]);
        let still = tris(&out);
        assert_eq!(
            still.len(),
            1,
            "the hidden body's header no longer shows a chevron"
        );
        let pts = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Path(p) if p.closed && p.points.len() == 3 => Some(p.points.clone()),
                _ => None,
            })
            .next()
            .expect("the collapsed header still shows its chevron");
        let r = Rect::from_points(&pts);
        let nose = pts
            .iter()
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .expect("a point");
        assert!(
            (nose.y - r.center().y).abs() < 1.0 && nose.x > r.center().x,
            "the collapsed chevron should point right: {pts:?} in {r:?}"
        );
    }

    /// The pure half of the right-click decision, pinned without a widget.
    #[test]
    fn a_right_press_keeps_the_selection_it_found() {
        // A right-press that collapsed the selection to a caret: keep it.
        assert_eq!(
            keep_through_right_press(true, Some((4, 11)), Some((9, 9))),
            Some((4, 11))
        );
        // A right-press that reselected a *different* range (egui's
        // word/line granularity): the reader's selection still wins.
        assert_eq!(
            keep_through_right_press(true, Some((4, 11)), Some((0, 6))),
            Some((4, 11))
        );
        // egui reports no cursor at all — still keep what was there.
        assert_eq!(
            keep_through_right_press(true, Some((4, 11)), None),
            Some((4, 11))
        );
        // a right-press over a bare caret: nothing to keep, egui answers.
        assert_eq!(
            keep_through_right_press(true, Some((4, 4)), Some((9, 9))),
            None
        );
        // any other input — left-drag select, shift-click, typing — is egui's.
        assert_eq!(
            keep_through_right_press(false, Some((4, 11)), Some((9, 9))),
            None
        );
        // a selection egui left untouched needs no restoring.
        assert_eq!(
            keep_through_right_press(true, Some((4, 11)), Some((11, 4))),
            None
        );
        // a right-press where no editor held a selection: nothing to do.
        assert_eq!(keep_through_right_press(true, None, Some((9, 9))), None);
    }

    /// The bug as the hand performs it: select a word, right-click *on the
    /// highlight*, and the highlight must still be there when the context
    /// menu opens — or the menu's Copy is greyed out and right-click-copy
    /// never works. egui 0.37 treats any pressed button over a `TextEdit`
    /// as a drag-start and collapses the caret; the editor must undo that
    /// for the right button and only the right button.
    #[test]
    fn right_clicking_a_selection_keeps_it_for_the_context_menu() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let src = "module m;\n  begin\n    a;\n    b;\n  end\nendmodule\n";
        let regions = crate::index::fold_regions(src, Lang::Verilog);

        let mut st = EditorState::default();
        let mut text = src.to_string();
        let mut folded = std::collections::BTreeSet::new();
        let mut run = |evs: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    show(
                        ui,
                        &th,
                        &mut st,
                        "m.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &regions,
                        &mut folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            out
        };
        let id = editor_id("m.sv", 0);
        let selection = || {
            egui::TextEdit::load_state(&ctx, id)
                .and_then(|s| s.cursor.char_range())
                .map(|r| {
                    let (a, b) = (r.primary.index.0, r.secondary.index.0);
                    (a.min(b), a.max(b))
                })
        };

        // Frame 1: paint once so the widgets exist, and confirm the buffer
        // was painted at all (the editor draws the text; the click below
        // aims inside its allocated area — row 1, past the gutter).
        let out = run(vec![]);
        assert!(
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(_))),
            "the editor paints the buffer's text"
        );
        let at = Pos2::new(75.0, 10.0);

        // A real reader reaches the selection with the left button, and that
        // click focuses the editor — egui only maintains a selection for the
        // focused widget, so the harness takes the same first click a hand
        // would, then owns the selection the way a left-drag would leave it.
        run(vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ]);

        // Select `module m;` (chars 0..9) — deliberately wider than the one
        // word under the pointer, so egui's right-press answer (a caret at
        // the pointer, or word/line re-selection when the press count says
        // so) is visibly different from what the reader had. Hover, then
        // press, then release the right button on the highlight — the whole
        // gesture a hand makes, one frame per stage like a real window.
        set_selection(&ctx, id, (0, 9));
        run(vec![egui::Event::PointerMoved(at)]);
        run(vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
        ]);
        let on_press = selection();
        run(vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ]);
        let right_after = selection();
        assert_eq!(
            on_press,
            Some((0, 9)),
            "the highlight must survive the press frame itself"
        );
        assert_eq!(
            right_after,
            Some((0, 9)),
            "the right-press must not clear or re-select the highlight — the \
             menu's Copy acts on exactly this range"
        );

        // The menu stays open for frames; the selection must survive them too,
        // or the highlight flickers out under the reader's own click.
        run(vec![]);
        run(vec![]);
        assert_eq!(selection(), Some((0, 9)), "kept through the menu frames");

        // And the pure Copy on that kept range says what the reader meant:
        // the selected text, not a re-selected word or an empty caret.
        assert_eq!(
            copy(&text, right_after.unwrap()).as_deref(),
            Some("module m;"),
            "Copy on the kept selection yields the selection"
        );
    }

    /// A collapsed body looks like an ordinary line, which is how people end up
    /// believing text vanished. The mark names what is out of sight at the point it
    /// was hidden, and clicking the mark is a way back that does not require finding
    /// the chevron in the gutter.
    #[test]
    fn a_folded_body_says_what_it_hides_and_its_mark_opens_it_again() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let src = "module m;\n  begin\n    a;\n    b;\n  end\nendmodule\n";
        let regions = crate::index::fold_regions(src, Lang::Verilog);
        let run =
            |folded: &mut std::collections::BTreeSet<usize>, pointer: Option<Pos2>, click: bool| {
                let mut st = EditorState::default();
                let mut text = src.to_string();
                let mut events = Vec::new();
                if let Some(p) = pointer {
                    events.push(egui::Event::PointerMoved(p));
                    if click {
                        events.push(egui::Event::PointerButton {
                            pos: p,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::default(),
                        });
                    }
                }
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::Vec2::new(520.0, 320.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let mut goto = None;
                        show(
                            ui,
                            &th,
                            &mut st,
                            "m.sv",
                            &mut text,
                            0,
                            true,
                            None,
                            &[],
                            &[],
                            &[],
                            &mut goto,
                            &regions,
                            folded,
                            &Opts::default(),
                            &crate::index::ProjectIndex::default(),
                            0,
                        );
                    },
                );
                out.textures_delta.clear();
                out
            };

        // nothing collapsed: no mark anywhere
        let mut open = std::collections::BTreeSet::new();
        let out = run(&mut open, None, false);
        assert_eq!(
            count(
                &out.shapes
                    .iter()
                    .map(|cs| cs.shape.clone())
                    .collect::<Vec<_>>(),
                fold_mark_bg()
            ),
            0,
            "an open file has nothing hidden to name"
        );

        let mut folded = std::collections::BTreeSet::from([2usize]); // the `begin` line
        let out = run(&mut folded, None, false);
        let mark = marks(&out, fold_mark_bg());
        assert_eq!(mark.len(), 1, "one mark for the one collapsed body");
        let said = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .any(|t| t.contains("...") && t.contains("3 lines hidden"));
        assert!(
            said,
            "and it says how much is out of sight, in words, next to the dots"
        );

        // clicking the mark opens the fold again
        let mid = mark[0].center();
        run(&mut folded, Some(mid), true);
        assert!(
            folded.is_empty(),
            "the click toggled the fold back open: {folded:?}"
        );
        // …and the mark is gone with it
        assert_eq!(
            marks(&run(&mut folded, None, false), fold_mark_bg()).len(),
            0,
            "nothing hidden, nothing marked"
        );
    }

    /// The caret's bracket, and the one it belongs to, are boxed together — the same
    /// for `begin`/`end` and `case`/`endcase`.
    #[test]
    fn a_matched_pair_is_marked_at_both_ends() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let boxes = |src: &str, caret: usize| -> usize {
            let mut st = EditorState::default();
            jump(&ctx, &mut st, "m.sv", 0, caret, caret);
            let mut text = src.to_string();
            let regions = crate::index::fold_regions(src, Lang::Verilog);
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    let mut folded = std::collections::BTreeSet::new();
                    show(
                        ui,
                        &th,
                        &mut st,
                        "m.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &regions,
                        &mut folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            count(
                &out.shapes
                    .iter()
                    .map(|cs| cs.shape.clone())
                    .collect::<Vec<_>>(),
                pair_hl(),
            )
        };

        let boxes_at = |src: &str, caret: usize| -> Vec<Rect> {
            let mut st = EditorState::default();
            jump(&ctx, &mut st, "m.sv", 0, caret, caret);
            let mut text = src.to_string();
            let regions = crate::index::fold_regions(src, Lang::Verilog);
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    let mut folded = std::collections::BTreeSet::new();
                    show(
                        ui,
                        &th,
                        &mut st,
                        "m.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &regions,
                        &mut folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            let mut v = marks(&out, pair_hl());
            v.sort_by(|a, b| a.min.x.partial_cmp(&b.min.x).unwrap());
            v
        };

        let src = "module m;\n  assign y = (a & b);\nendmodule\n";
        // the caret drawn just inside the `(`, i.e. between it and `a`
        let inside = src.find("(a").unwrap() + 1;
        assert_eq!(
            boxes(src, inside),
            2,
            "both parens of the pair the caret is in"
        );
        let mod_at = src.find("module m").unwrap() + 3;
        assert_eq!(
            boxes(src, mod_at),
            2,
            "module and endmodule are a pair the caret can sit on"
        );
        assert_eq!(
            boxes(src, src.find("assign").unwrap() + 2),
            0,
            "an ordinary name has no partner to mark"
        );

        // and the two boxes are the two characters, not one band across the line
        let inside = src.find("(a").unwrap() + 1;
        let pair = boxes_at(src, inside);
        assert_eq!(pair.len(), 2);
        assert!(
            pair[0].max.x < pair[1].min.x,
            "the opening box is left of the closing one: {pair:?}"
        );
        assert!(
            (pair[0].max.x - pair[1].max.x).abs() > 8.0,
            "they are one character each, not one rectangle over the whole expression"
        );
    }

    /// When one half of a pair is inside a collapsed body, only the half that is on
    /// screen gets a box: the mark follows what the person can actually see.
    #[test]
    fn a_pair_half_hidden_by_a_fold_marks_only_the_half_that_shows() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let src = "module m;\n  begin\n    a;\n  end\nendmodule\n";
        let regions = crate::index::fold_regions(src, Lang::Verilog);
        let boxes = |folded: &mut std::collections::BTreeSet<usize>, caret: usize| -> usize {
            let mut st = EditorState::default();
            jump(&ctx, &mut st, "m.sv", 0, caret, caret);
            let mut text = src.to_string();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    show(
                        ui,
                        &th,
                        &mut st,
                        "m.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &regions,
                        folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            count(
                &out.shapes
                    .iter()
                    .map(|cs| cs.shape.clone())
                    .collect::<Vec<_>>(),
                pair_hl(),
            )
        };
        let begin = src.find("begin").unwrap() + 2;
        assert_eq!(boxes(&mut std::collections::BTreeSet::new(), begin), 2);
        let mut folded = std::collections::BTreeSet::from([2usize]);
        // the run that paints both the box and the mark, so their geometry can be
        // compared rather than just counted
        let st_box = {
            let mut st = EditorState::default();
            jump(&ctx, &mut st, "m.sv", 0, begin, begin);
            let mut text = src.to_string();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    show(
                        ui,
                        &th,
                        &mut st,
                        "m.sv",
                        &mut text,
                        0,
                        true,
                        None,
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &regions,
                        &mut folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            out
        };
        let pair = marks(&st_box, pair_hl());
        assert_eq!(pair.len(), 1, "only `begin` is on screen to box");
        let mark = marks(&st_box, fold_mark_bg());
        assert_eq!(mark.len(), 1, "and the hidden body is named once");
        assert_eq!(
            boxes(&mut folded, begin),
            1,
            "its `end` is hidden inside the fold, so only `begin` is boxed"
        );
        // placement: the mark belongs to the line that hides a body — on that line,
        // after its text, and inside the pane
        let (b, m) = (pair[0], mark[0]);
        assert!(
            m.center().y > b.min.y - 4.0 && m.center().y < b.max.y + 4.0,
            "the mark sits on the folding line, not on its neighbour: box {b:?} mark {m:?}"
        );
        assert!(
            m.min.x > b.max.x,
            "and past the end of that line's text: box {b:?} mark {m:?}"
        );
        assert!(
            m.max.x <= 520.0 && m.min.y >= 0.0,
            "still inside the pane: {m:?}"
        );
    }

    // --- syntax diagnostics in the editor ---------------------------------
    //
    // A squiggle nobody can see is a bug nobody can find, so the marks the
    // painter makes are asserted on the shape list, the way the canvas hover
    // tests in main.rs do.

    #[test]
    fn a_diagnostic_line_is_squiggled_marked_in_the_gutter_and_ticked_on_the_rail() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let diags = vec![crate::diag::Diag {
            line: 2,
            msg: "expected ';' near 'endmodule'".to_string(),
        }];
        let run = |pointer: Option<egui::Pos2>, diags: &[crate::diag::Diag]| {
            let mut st = EditorState::default();
            let mut text = "module m(input a);\n  wire w\nendmodule\n".to_string();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(520.0, 320.0),
                )),
                events: pointer
                    .map(|p| vec![egui::Event::PointerMoved(p)])
                    .unwrap_or_default(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let mut goto = None;
                let mut folded = std::collections::BTreeSet::new();
                show(
                    ui,
                    &th,
                    &mut st,
                    "dut.v",
                    &mut text,
                    0,
                    true,
                    None,
                    &[],
                    diags,
                    &[],
                    &mut goto,
                    &[],
                    &mut folded,
                    &Opts::default(),
                    &crate::index::ProjectIndex::default(),
                    0,
                );
            });
            out.textures_delta.clear();
            out
        };
        let marks = |out: &egui::FullOutput| -> (usize, usize, usize) {
            (
                out.shapes
                    .iter()
                    .filter(|s| {
                        matches!(&s.shape, egui::Shape::Path(p) if p.stroke.width == 1.2 && p.points.len() > 8)
                    })
                    .count(),
                out.shapes
                    .iter()
                    .filter(|s| {
                        matches!(&s.shape, egui::Shape::Circle(c) if c.fill == th.bad)
                    })
                    .count(),
                out.shapes
                    .iter()
                    .filter(|s| {
                        matches!(&s.shape, egui::Shape::Rect(r) if r.fill == th.bad && r.stroke.width == 0.0)
                    })
                    .count(),
            )
        };

        let out = run(None, &diags);
        let (squiggles, dots, ticks) = marks(&out);
        assert_eq!(squiggles, 1, "one wavy underline under the bad line");
        assert_eq!(
            dots, 1,
            "a dot in the gutter, so the mark survives long files"
        );
        assert_eq!(
            ticks, 1,
            "a tick on the overview rail, so it is findable off-screen"
        );
        assert_eq!(
            marks(&run(None, &[])),
            (0, 0, 0),
            "a clean buffer shows no marks"
        );

        // hovering the squiggled line names the problem: the reason, not a guess
        let mid = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Path(p) if p.stroke.width == 1.2 && p.points.len() > 8 => {
                    let pts = &p.points;
                    Some(pts[pts.len() / 2])
                }
                _ => None,
            })
            .expect("the squiggle is on screen");
        let tip = run(Some(mid + egui::Vec2::new(2.0, -4.0)), &diags);
        assert_eq!(
            tip.shapes
                .iter()
                .filter(|s| matches!(&s.shape, egui::Shape::Path(pp) if pp.stroke.width == 1.2))
                .count(),
            1,
            "hovering does not add a second mark"
        );

        // The reason shown on hover belongs to the row under the pointer, not to
        // the pane. The tip is painted in egui's own tooltip layer, whose shapes
        // do not come back through `run_ui`, so what can be pinned here is the
        // mapping from a pointer position to the line it names — over the row
        // rect the frame above actually painted (gutter to end of the squiggle,
        // one line box tall).
        let dot = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Circle(c) if c.fill == th.bad => Some(c.center),
                _ => None,
            })
            .expect("the gutter dot is on screen");
        let reach = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Path(pp) if pp.stroke.width == 1.2 => {
                    Some(pp.points.iter().fold(0.0f32, |a, p| a.max(p.x)))
                }
                _ => None,
            })
            .fold(0.0f32, f32::max);
        let hits = [(
            Rect::from_min_max(
                Pos2::new(dot.x - 10.0, mid.y - 12.0),
                Pos2::new(reach + 3.0, mid.y + 3.0),
            ),
            vec!["expected ';' near 'endmodule'".to_string()],
        )];
        assert_eq!(
            diag_at(&hits, mid + egui::Vec2::new(2.0, -4.0)).unwrap(),
            vec!["expected ';' near 'endmodule'".to_string()],
            "the pointer on the marked line gets its reason"
        );
        assert!(
            diag_at(&hits, Pos2::new(reach + 30.0, mid.y)).is_none(),
            "beside the text there is nothing to say"
        );
        assert!(
            diag_at(&hits, Pos2::new(dot.x, mid.y + 20.0)).is_none(),
            "one row down there is nothing to say"
        );
    }

    /// The 4 px git stripe is too fine to aim at, so each changed region also
    /// carries a wide clickable claim in the gutter column beside it. Hovering
    /// that claim widens the mark and says what the change is; clicking it
    /// reports which change was clicked, which is what opens the diff card.
    #[test]
    fn clicking_the_git_claim_names_the_change_it_wants_a_card_for() {
        let th = Theme::dark();
        let ctx = egui::Context::default();
        let base = "module m;\n  assign a = 1;\nendmodule\n";
        let src = "module m;\n  assign a = 2;\nendmodule\n";
        let g = crate::git::gutter(base, src);
        assert_eq!(g.hunks.len(), 1, "one changed line is one change");

        let mut st = EditorState::default();
        let mut text = src.to_string();
        let mut run = |pointer: Option<Pos2>, click: bool, st: &mut EditorState| {
            let mut events = Vec::new();
            if let Some(p) = pointer {
                events.push(egui::Event::PointerMoved(p));
                if click {
                    events.push(egui::Event::PointerButton {
                        pos: p,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::default(),
                    });
                }
            }
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(520.0, 320.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut goto = None;
                    let mut folded = std::collections::BTreeSet::new();
                    show(
                        ui,
                        &th,
                        st,
                        "m.sv",
                        &mut text,
                        0,
                        true,
                        Some(&g),
                        &[],
                        &[],
                        &[],
                        &mut goto,
                        &[],
                        &mut folded,
                        &Opts::default(),
                        &crate::index::ProjectIndex::default(),
                        0,
                    );
                },
            );
            out.textures_delta.clear();
            out
        };
        let rects_of = |out: &egui::FullOutput, col: Color32| -> Vec<Rect> {
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.fill == col => Some(r.rect),
                    _ => None,
                })
                .collect()
        };

        // the plain mark first: the yellow stripe on the changed line (the
        // overview rail mirrors it on the right, so keep the left one)
        let out = run(None, false, &mut st);
        let stripe = rects_of(&out, th.warn)
            .into_iter()
            .min_by(|a, b| a.min.x.total_cmp(&b.min.x))
            .expect("the changed line has a mark");

        // hovering the gutter column beside it widens the mark and names it.
        // The widened box shows the same frame the pointer moves; the tip is
        // an Area, so its words land in the next frame's output — like every
        // tooltip egui draws.
        let aim = Pos2::new(stripe.center().x + 3.0, stripe.center().y);
        let out = run(Some(aim), false, &mut st);
        let said: Vec<String> = run(Some(aim), false, &mut st)
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            said.iter().any(|s| s == "changed 1 line"),
            "the hover says what the change is: {said:?}"
        );
        assert!(
            said.iter().any(|s| s == "click to see the diff"),
            "and that a click opens it"
        );
        assert!(
            !rects_of(&out, th.warn).iter().any(|r| r.width() > 5.0),
            "the stripe itself is still thin — the widened target is its own box"
        );
        assert!(
            rects_of(&out, th.warn.linear_multiply(0.35))
                .iter()
                .any(|r| r.width() >= 9.0),
            "the claim under the pointer is a whole gutter column wide"
        );

        // clicking it tells the app which change to put a card up for
        let out = run(Some(aim), true, &mut st);
        let (hi, pos) = st.git_click.take().expect("the click reports its change");
        assert_eq!(hi, 0, "the only change in this file");
        assert_eq!(pos, aim);
        let _ = out;
    }

    // ---- completion (the popup itself is egui; the decision is `comp_for`)

    fn pindex_with(src: &str) -> crate::index::ProjectIndex {
        let mut p = crate::index::ProjectIndex::default();
        p.set("top.sv", src, Lang::Verilog);
        p
    }

    #[test]
    fn word_completion_waits_for_two_letters_then_offers_the_project() {
        let p = pindex_with("module counter(input clk);\nendmodule");
        assert!(
            comp_for("c", &p, "x.sv", 1, false).is_none(),
            "one letter is too little to answer"
        );
        let (_, start, items) = comp_for("cou", &p, "x.sv", 3, false).expect("two is enough");
        assert_eq!(start, 0, "the prefix starts the answer");
        let counter = items.iter().find(|i| i.label == "counter").expect("module");
        assert_eq!(counter.src, crate::complete::Src::Module);
        assert_eq!(counter.insert, "counter inst ()"); // accept instantiates
    }

    #[test]
    fn ctrl_space_answers_where_typing_alone_would_not() {
        let p = pindex_with("module counter(); endmodule");
        // one letter: silence without the manual key, a list with it
        assert!(comp_for("c", &p, "x.sv", 1, false).is_none());
        let (_, _, items) = comp_for("c", &p, "x.sv", 1, true).expect("Ctrl+Space asks");
        assert!(items.iter().any(|i| i.label == "counter"));
        // even with no word under the caret at all
        let (_, _, items) = comp_for("assign ", &p, "x.sv", 7, true).expect("ask anyway");
        assert!(items.iter().any(|i| i.label == "counter"));
    }

    #[test]
    fn a_connection_asks_for_the_ports_it_does_not_have_yet() {
        let p = pindex_with("module dff(input clk, input d, output q); endmodule");
        let buf = "dff f0 (.clk(clk), ";
        let (_, _, items) = comp_for(buf, &p, "x.sv", buf.len(), false).expect("ports");
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["d", "q"]); // clk already connected
        assert_eq!(items[0].insert, ".d()");
        // a module the index has never seen gets no guess
        assert!(comp_for("nope f0 (", &p, "x.sv", 9, false).is_none());
    }

    #[test]
    fn a_hierarchical_name_stays_uncompleted() {
        let p = pindex_with("module d(); endmodule");
        assert!(comp_for("x = dut.co", &p, "x.sv", 10, false).is_none());
    }

    /// One frame of the real widget, with real key events — enough to hold
    /// the whole popup story in a test: keys, caret, focus, buffer.
    fn comp_frame(
        ctx: &egui::Context,
        st: &mut EditorState,
        text: &mut String,
        p: &crate::index::ProjectIndex,
        evs: Vec<egui::Event>,
    ) {
        let th = Theme::dark();
        let mut goto = None;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(520.0, 320.0),
                )),
                events: evs,
                ..Default::default()
            },
            |ui| {
                let mut folded = std::collections::BTreeSet::new();
                show(
                    ui,
                    &th,
                    st,
                    "top.sv",
                    text,
                    0,
                    true,
                    None,
                    &[],
                    &[],
                    &[],
                    &mut goto,
                    &[],
                    &mut folded,
                    &Opts::default(),
                    p,
                    0,
                );
            },
        );
        out.textures_delta.clear();
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Escape closes the list and hands the editor straight back: focus and
    /// caret stay put, Enter breaks the line like it always did, and clicking
    /// the same spot must not bounce the dismissed list back. (Reported while
    /// wiring a module's parameters: Esc left the editor unfocused, so Enter
    /// did nothing until a click — which re-opened the same list and ate the
    /// next Enter.)
    #[test]
    fn escape_closes_the_list_and_hands_the_editor_straight_back() {
        let ctx = egui::Context::default();
        let p = pindex_with("module counter(input clk, input en, output [3:0] q); endmodule");
        let mut text = "module top;\n\tcounter c (.cl\nendmodule\n".to_string();
        let mut st = EditorState::default();
        let off = text.find(".cl").unwrap() + 3;
        jump(&ctx, &mut st, "top.sv", 0, off, off);

        comp_frame(&ctx, &mut st, &mut text, &p, vec![]);
        assert!(st.comp.is_some(), "wiring a port offers the ports list");

        comp_frame(&ctx, &mut st, &mut text, &p, vec![key(egui::Key::Escape)]);
        assert!(st.comp.is_none(), "Escape closed the list");
        assert!(
            ctx.memory(|m| m.has_focus(editor_id("top.sv", 0))),
            "Escape must not take the editor's focus — the caret stays live"
        );

        // The same question must stay dismissed: a fresh frame at an
        // unchanged caret does not bring the list back.
        comp_frame(&ctx, &mut st, &mut text, &p, vec![]);
        assert!(st.comp.is_none(), "the dismissed context stays closed");

        // Enter is the editor's key again, so the parameter list can be
        // broken onto its own lines.
        comp_frame(&ctx, &mut st, &mut text, &p, vec![key(egui::Key::Enter)]);
        assert!(
            text.contains("(.cl\n"),
            "Enter broke the line — the editor has its keys back: {text:?}"
        );
    }
}
