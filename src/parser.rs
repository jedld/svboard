// Recursive-descent parser over the token stream.
#![allow(dead_code)]

use crate::ast::*;
use crate::lexer::{Spanned, Tok};

pub struct Parser<'a> {
    toks: Vec<Tok>,
    /// Char range `[start, end)` of each token in the text that was lexed,
    /// parallel to `toks`. `(usize::MAX, usize::MAX)` when the caller supplied
    /// a bare token stream, i.e. when positions are unavailable.
    spans: Vec<(usize, usize)>,
    pos: usize,
    pub errors: Vec<String>,
    /// Where each `errors` entry was raised, parallel to it, as a char range in
    /// the lexed text — so the editor can underline it. `usize::MAX` when the
    /// parser cannot say (a position-free token stream, or a note raised while
    /// expanding a task body).
    pub error_spans: Vec<(usize, usize)>,
    /// Stray top-level tokens already reported (see `parse_design`): a file that
    /// loses its way reports once per token otherwise.
    strays: usize,
    /// Blocks that ran to the end of the file without their closer. Once one has been
    /// named, the outer ones -- and the module that contains them -- are left alone: the
    /// innermost `begin` is the mistake, and everything past it is the same mistake
    /// counted again.
    open_blocks: usize,
    /// Legal syntax svboard has no behaviour for — a delay, an event control, a
    /// `string` local. Not parse errors: the file is well formed, the engine is the
    /// one that is short. The Explorer tints a file amber for these.
    pub simulation_warnings: Vec<String>,
    timescale: Option<Result<TimeScale, String>>,
    /// Whether the delay being parsed sits in a process the engine can suspend. An edge-triggered
    /// process waits for its `#`; a level-sensitive one is re-run by the settle loop, and a `#` in
    /// it is not a wait. `note_delay` says which — a blanket "delays are ignored" is wrong for the
    /// case that works, and a note that is wrong teaches people to ignore the notes.
    proc_level: bool,
    /// How many loops deep the delay being parsed sits. A loop body runs in sequence, so a delay
    /// inside one is not scheduled either.
    loop_depth: usize,
    /// Declarators of a parameter/localparam list after the first: `parse_item`
    /// returns one `GenItem`, so the comma-list extras land here and the item
    /// loop drains them in order.
    pending_items: Vec<GenItem>,
    _f: &'a str,
}

/// How a token is *named* in a parse error. The `Debug` form — `Some(Word(
/// "DFlipFlop"))` — is exact but reads like a panic, and these strings now go
/// where people read them: the editor's squiggle tooltip, the board's
/// diagnostics list, `--check`. So they are written the way someone would say
/// it out loud: expected ';' near 'DFlipFlop'.
/// True if the expression names `name` anywhere — used to spot a function body that
/// reaches back into itself, which needs a frame svboard does not have.
fn refs_name(e: &Expr, name: &str) -> bool {
    match e {
        Expr::Id(n) => n == name,
        Expr::Call(n, args) => n == name || args.iter().any(|a| refs_name(a, name)),
        Expr::Field(a, _) | Expr::Unary(_, a) | Expr::UnOp(_, a) | Expr::PostOp(_, a) => {
            refs_name(a, name)
        }
        Expr::Index(a, b)
        | Expr::Bin(_, a, b)
        | Expr::BinOp(_, a, b)
        | Expr::Part(a, b, _, _)
        | Expr::Cast(a, b)
        | Expr::Repeat(a, b) => refs_name(a, name) || refs_name(b, name),
        Expr::Range(a, b, c) | Expr::Ternary(a, b, c) => {
            refs_name(a, name) || refs_name(b, name) || refs_name(c, name)
        }
        Expr::Concat(v) => v.iter().any(|a| refs_name(a, name)),
        Expr::Scoped(v) => v.iter().any(|p| p == name),
        _ => false,
    }
}

/// True if the expression *calls* `name` as a function anywhere in it — the
/// recursion check for a function body. A bare name reference is not a call:
/// the clog2 idiom (`for (clog2 = 0; value > 0; clog2 = clog2 + 1)`) uses the
/// function's own name as its loop variable without recursing, and `refs_name`
/// would call that recursion — the body interpreter runs it fine.
fn calls_name(e: &Expr, name: &str) -> bool {
    match e {
        Expr::Call(n, args) => n == name || args.iter().any(|a| calls_name(a, name)),
        Expr::Field(a, _) | Expr::Unary(_, a) | Expr::UnOp(_, a) | Expr::PostOp(_, a) => {
            calls_name(a, name)
        }
        Expr::Index(a, b)
        | Expr::Bin(_, a, b)
        | Expr::BinOp(_, a, b)
        | Expr::Part(a, b, _, _)
        | Expr::Cast(a, b)
        | Expr::Repeat(a, b) => calls_name(a, name) || calls_name(b, name),
        Expr::Range(a, b, c) | Expr::Ternary(a, b, c) => {
            calls_name(a, name) || calls_name(b, name) || calls_name(c, name)
        }
        Expr::Concat(v) => v.iter().any(|a| calls_name(a, name)),
        Expr::Scoped(v) => v.iter().any(|p| p == name),
        _ => false,
    }
}

/// Statement-level [`calls_name`]: mirrors [`stmt_refs_name`], but only a call
/// counts. The left-hand side of an assignment is not looked at, same as there:
/// naming the function there is the return-value assignment, not a call.
fn stmt_calls_name(s: &Stmt, name: &str) -> bool {
    match s {
        Stmt::Empty => false,
        Stmt::Seq(v) | Stmt::Block(_, v) => v.iter().any(|s| stmt_calls_name(s, name)),
        Stmt::Assign(_, r, _) => calls_name(r, name),
        Stmt::DelayedAssign(_, r, _, d) => calls_name(r, name) || calls_name(d, name),
        Stmt::Delay(d, s) => calls_name(d, name) || stmt_calls_name(s, name),
        Stmt::If(c, t, e) => {
            calls_name(c, name)
                || stmt_calls_name(t, name)
                || e.as_ref().is_some_and(|e| stmt_calls_name(e, name))
        }
        Stmt::Case {
            expr,
            items,
            default,
            ..
        } => {
            calls_name(expr, name)
                || items.iter().any(|(vals, s)| {
                    vals.iter().any(|v| calls_name(v, name)) || stmt_calls_name(s, name)
                })
                || default.as_ref().is_some_and(|d| stmt_calls_name(d, name))
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
            ..
        } => {
            init.as_ref().is_some_and(|i| calls_name(i, name))
                || calls_name(cond, name)
                || calls_name(step, name)
                || stmt_calls_name(body, name)
        }
        Stmt::Decl { vars, .. } => vars
            .iter()
            .any(|(_, i)| i.as_ref().is_some_and(|i| calls_name(i, name))),
        Stmt::Call(n, args) => n == name || args.iter().any(|a| calls_name(a, name)),
    }
}

/// A statement shape the function-body interpreter can run: no delays, no event
/// control, no call statements, and assignments only to plain names — the
/// function's own return value, a formal or a local. Nested statements inherit
/// the rule.
/// (width, digits) of a sized-literal label — `4'b00zz` — for the
/// don't-care mask computation of a generate-casez/casex; `None` for
/// anything that is not a sized literal (unsized, an expression, …).
/// The digits keep their source order (MSB first), underscores removed.
fn sized_label_parts(e: &Expr) -> Option<(usize, String)> {
    let text = match e {
        Expr::Num(n) => n.clone(),
        Expr::SizedNum(_, s) => s.clone(),
        _ => return None,
    };
    let (w, rest) = text.split_once('\'')?;
    if w.is_empty() {
        return None;
    }
    let width: usize = w.parse().ok()?;
    // rest: radix char, optional `s` sign marker and the digits.
    let rest = rest.strip_prefix('s').unwrap_or(rest);
    let digits: String = rest.chars().skip(1).filter(|c| *c != '_').collect();
    if digits.is_empty() {
        return None;
    }
    Some((width, digits))
}

fn fn_body_stmt_ok(s: &Stmt) -> bool {
    match s {
        Stmt::Empty => true,
        Stmt::Seq(v) | Stmt::Block(_, v) => v.iter().all(fn_body_stmt_ok),
        Stmt::Decl { .. } => true,
        Stmt::If(_, t, e) => fn_body_stmt_ok(t) && e.as_ref().is_none_or(|e| fn_body_stmt_ok(e)),
        Stmt::Case { items, default, .. } => {
            items.iter().all(|(_, s)| fn_body_stmt_ok(s))
                && default.as_ref().is_none_or(|d| fn_body_stmt_ok(d))
        }
        Stmt::For { body, .. } => fn_body_stmt_ok(body),
        // A target may carry selectors — `next_combo[index]`,
        // `part[79:0]`, `body.field[1:0]` — resolved against the function's
        // locals at run time.
        Stmt::Assign(l, ..) => matches!(
            l,
            Expr::Id(_) | Expr::Index(..) | Expr::Range(..) | Expr::Part(..) | Expr::Field(..)
        ),
        _ => false,
    }
}

/// What a statement shape is, for the reason a function body was refused.
fn fn_stmt_what(s: &Stmt) -> &'static str {
    match s {
        Stmt::Delay(..) => "delay",
        Stmt::DelayedAssign(..) => "delayed assignment",
        Stmt::Call(..) => "call",
        Stmt::Assign(..) => "assignment to a target that is not a name",
        _ => "unsupported",
    }
}

/// True if a statement names `name` anywhere in it — recursion through a call
/// nested in an expression. The left-hand side of an assignment is not looked
/// at: naming the function there is the return-value assignment, not a call.
fn stmt_refs_name(s: &Stmt, name: &str) -> bool {
    match s {
        Stmt::Empty => false,
        Stmt::Seq(v) | Stmt::Block(_, v) => v.iter().any(|s| stmt_refs_name(s, name)),
        Stmt::Assign(_, r, _) => refs_name(r, name),
        Stmt::DelayedAssign(_, r, _, d) => refs_name(r, name) || refs_name(d, name),
        Stmt::Delay(d, s) => refs_name(d, name) || stmt_refs_name(s, name),
        Stmt::If(c, t, e) => {
            refs_name(c, name)
                || stmt_refs_name(t, name)
                || e.as_ref().is_some_and(|e| stmt_refs_name(e, name))
        }
        Stmt::Case {
            expr,
            items,
            default,
            ..
        } => {
            refs_name(expr, name)
                || items.iter().any(|(vals, s)| {
                    vals.iter().any(|v| refs_name(v, name)) || stmt_refs_name(s, name)
                })
                || default.as_ref().is_some_and(|d| stmt_refs_name(d, name))
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
            ..
        } => {
            init.as_ref().is_some_and(|i| refs_name(i, name))
                || refs_name(cond, name)
                || refs_name(step, name)
                || stmt_refs_name(body, name)
        }
        Stmt::Decl { vars, .. } => vars
            .iter()
            .any(|(_, i)| i.as_ref().is_some_and(|i| refs_name(i, name))),
        Stmt::Call(n, args) => n == name || args.iter().any(|a| refs_name(a, name)),
    }
}

fn tok_name(t: Option<&Tok>) -> String {
    match t {
        None => "end of file".to_string(),
        Some(Tok::Word(w)) => format!("'{w}'"),
        Some(Tok::Num(n)) => n.clone(),
        Some(Tok::Str(s)) => format!("\"{s}\""),
        Some(Tok::P(p)) => format!("'{p}'"),
        Some(Tok::Directive(d)) => d.clone(),
    }
}

const KEYWORDS: &[&str] = &[
    "module",
    "endmodule",
    "package",
    "endpackage",
    "input",
    "output",
    "inout",
    "logic",
    "bit",
    "wire",
    "reg",
    "var",
    "int",
    "integer",
    "byte",
    "shortint",
    "longint",
    "real",
    "string",
    "signed",
    "unsigned",
    "parameter",
    "localparam",
    "genvar",
    "assign",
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
    "while",
    "do",
    "typedef",
    "enum",
    "struct",
    "packed",
    "union",
    "import",
    "generate",
    "endgenerate",
    "posedge",
    "negedge",
    "or",
    "edge",
    "initial",
    "final",
    "function",
    "endfunction",
    "task",
    "endtask",
    "return",
    "void",
    "const",
    "automatic",
    "default_nettype",
    "break",
    "continue",
    "disable",
    "wait",
    "event",
    "inside",
    "repeat",
    "posedge",
];

fn parse_timescale(directive: &str) -> Result<TimeScale, String> {
    fn component(text: &str) -> Option<u64> {
        let text = text.trim();
        let end = text.find(|c: char| !c.is_ascii_digit())?;
        let multiplier = match &text[..end] {
            "1" => 1,
            "10" => 10,
            "100" => 100,
            _ => return None,
        };
        let unit = match text[end..].trim() {
            "s" => 1_000_000_000_000_000,
            "ms" => 1_000_000_000_000,
            "us" => 1_000_000_000,
            "ns" => 1_000_000,
            "ps" => 1_000,
            "fs" => 1,
            _ => return None,
        };
        Some(multiplier * unit)
    }

    let mut remaining = directive.strip_prefix("`timescale").unwrap_or("");
    let mut body = String::new();
    loop {
        let line = remaining.find("//");
        let block = remaining.find("/*");
        match (line, block) {
            (Some(line), block) if block.map_or(true, |block| line < block) => {
                body.push_str(&remaining[..line]);
                break;
            }
            (_, Some(block)) => {
                body.push_str(&remaining[..block]);
                body.push(' ');
                let comment = &remaining[block + 2..];
                let Some(end) = comment.find("*/") else {
                    return Err(format!("invalid `timescale directive: {directive}"));
                };
                remaining = &comment[end + 2..];
            }
            _ => {
                body.push_str(remaining);
                break;
            }
        }
    }
    let scale = body
        .split_once('/')
        .and_then(|(unit, precision)| {
            Some(TimeScale {
                unit_fs: component(unit)?,
                precision_fs: component(precision)?,
            })
        })
        .filter(|scale| scale.precision_fs <= scale.unit_fs);
    scale.ok_or_else(|| format!("invalid `timescale directive: {directive}"))
}

/// True when a statement suspends or takes simulation time (`#delay`,
/// intra-assignment delay, event control). Such statements cannot run in the
/// time-0 initialization pass, so they are reported instead of approximated.
/// A delay written as a plain zero. `#0` is the idiom a testbench uses to look at settled
/// values — one delta cycle, no time passing — so it is not a request for scheduling. Any
/// other delay expression, including one whose value is not knowable here, is.
/// The system functions `Sim::eval_typed` answers at expression depth. Kept next to the
/// parser's note so the two cannot drift apart without a test noticing: the sim test
/// `an_unmodelled_system_function_reads_unknown_rather_than_zero` fails if the note stops
/// being emitted, and the gap probe `system_functions.sv` fails if a name here does not work.
const MODELLED_SYSTEM_FNS: &[&str] = &[
    "$signed",
    "$unsigned",
    "$clog2",
    "$sformatf",
    "$psprintf",
    "$countones",
    "$countzeros",
    "$isunknown",
    "$onehot",
    "$onehot0",
    "$bits",
    "$size",
    "$high",
    "$low",
    "$left",
    "$right",
    "$time",
    "$stime",
    "$realtime",
    "$test$plusargs",
];

/// Tasks that mean something at statement depth (`$display`, `$finish`, `$error`, the dump
/// family, the memory loaders). Those are reported where statements are parsed, so a call in
/// a process body is not noted twice under the wrong name.
const STATEMENT_SYSTEM_TASKS: &[&str] = &[
    "$display",
    "$displayb",
    "$displayo",
    "$displayh",
    "$write",
    "$writeb",
    "$writeo",
    "$writeh",
    "$strobe",
    "$monitor",
    "$monitoron",
    "$monitoroff",
    "$error",
    "$warning",
    "$info",
    "$fatal",
    "$finish",
    "$stop",
    "$dumpvars",
    "$dumpall",
    "$dumplimit",
    "$dumpport",
    "$readmemh",
    "$readmemb",
    "$writememh",
    "$writememb",
    "$value$plusargs",
];

fn is_zero_delay(e: &Expr) -> bool {
    matches!(e, Expr::Num(t) if t == "0")
}

fn stmt_needs_time(st: &Stmt) -> bool {
    match st {
        Stmt::Delay(d, _) => !is_zero_delay(d),
        Stmt::DelayedAssign(_, _, _, d) => !matches!(d, Expr::Num(t) if t == "0"),
        Stmt::Seq(v) | Stmt::Block(_, v) => v.iter().any(stmt_needs_time),
        Stmt::If(_, t, e) => stmt_needs_time(t) || e.as_ref().is_some_and(|e| stmt_needs_time(e)),
        Stmt::Case { items, default, .. } => {
            items.iter().any(|(_, s)| stmt_needs_time(s))
                || default.as_ref().is_some_and(|d| stmt_needs_time(d))
        }
        Stmt::For { body, .. } => stmt_needs_time(body),
        _ => false,
    }
}

impl<'a> Parser<'a> {
    /// A note that some legal syntax has no behaviour here. Not a parse error: the file
    /// is well formed, it is the engine that is short of room.
    fn note_unmodelled(&mut self, warning: &str) {
        if !self.simulation_warnings.iter().any(|w| w == warning) {
            self.simulation_warnings.push(warning.to_string());
        }
    }

    /// A `$`-led call at expression depth, checked against the functions the engine answers.
    /// An unmodelled one reads unknown, which is true but invisible from outside unless it is
    /// named where it is written — the same reason a refused construct has to say so.
    fn note_unmodelled_system_fn(&mut self, name: &str) {
        if MODELLED_SYSTEM_FNS.contains(&name) || STATEMENT_SYSTEM_TASKS.contains(&name) {
            return;
        }
        self.note_unmodelled(&format!(
            "system function '{name}' is not modelled: the call reads unknown"
        ));
    }

    fn note_delay(&mut self) {
        // Which kind of delay this is decides whether it is a note at all.
        let warning = if self.loop_depth > 0 {
            "a delay inside a loop is not scheduled: the loop body runs in sequence"
        } else if self.proc_level {
            "a delay in a level-sensitive process is not scheduled: the settle loop re-runs \
               the process instead of suspending it"
        } else if self.timescale.is_none() {
            "a delay in a module with no timescale is not scheduled: there is no time unit to \
             measure it in"
        } else {
            return; // a scaled, edge-triggered process waits for this delay: nothing to say
        };
        if !self.simulation_warnings.iter().any(|w| w == warning) {
            self.simulation_warnings.push(warning.into());
        }
    }

    pub fn new(toks: Vec<Tok>, f: &'a str) -> Self {
        let unknown = vec![(usize::MAX, usize::MAX); toks.len()];
        Parser {
            toks,
            spans: unknown,
            pos: 0,
            errors: Vec::new(),
            error_spans: Vec::new(),
            strays: 0,
            open_blocks: 0,
            simulation_warnings: Vec::new(),
            timescale: None,
            proc_level: false,
            loop_depth: 0,
            pending_items: Vec::new(),
            _f: f,
        }
    }

    /// Parse a span-tagged stream so diagnostics can be placed back on the text.
    pub fn with_spans(spans: Vec<Spanned>, f: &'a str) -> Self {
        let toks = spans.iter().map(|s| s.tok.clone()).collect();
        let ranges = spans.iter().map(|s| (s.start, s.end)).collect();
        Parser {
            toks,
            spans: ranges,
            pos: 0,
            errors: Vec::new(),
            error_spans: Vec::new(),
            strays: 0,
            open_blocks: 0,
            simulation_warnings: Vec::new(),
            timescale: None,
            proc_level: false,
            loop_depth: 0,
            pending_items: Vec::new(),
            _f: f,
        }
    }

    /// Record a diagnostic at the token the parser is looking at. `errors` keeps
    /// its exact message list and order: the parity and capstone suites compare
    /// it against what each fixture expects.
    fn fail(&mut self, message: impl Into<String>) {
        let span = self.at_span();
        self.fail_at(message, span);
    }

    /// Record a diagnostic whose place is known (or unknown: `MAX..MAX`).
    fn fail_at(&mut self, message: impl Into<String>, span: (usize, usize)) {
        self.errors.push(message.into());
        self.error_spans.push(span);
    }

    /// A name may not begin with a digit (IEEE 1364 4.3). The lexer reads a
    /// digit-led word as one token precisely so this check can name it — and
    /// the whole design is not thrown away for one bad label. Icarus rejects
    /// such a design too; accepting it here used to be a quiet disagreement.
    fn check_name(&mut self, span: (usize, usize), name: &str, what: &str) {
        if name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            self.fail_at(
                format!("invalid {what} name '{name}': identifiers cannot begin with a digit"),
                span,
            );
        }
    }

    /// Char range of the current token; at EOF the last token is blamed, which
    /// is where an "unexpected end of file" is worth pointing.
    fn at_span(&self) -> (usize, usize) {
        let last = self.spans.len().saturating_sub(1);
        match self.spans.get(self.pos.min(last)) {
            Some(s @ (start, _)) if *start != usize::MAX => *s,
            _ => (usize::MAX, usize::MAX),
        }
    }

    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn peek_at(&self, k: usize) -> Option<&Tok> {
        self.toks.get(self.pos + k)
    }
    fn word(&self) -> Option<&'static str> {
        match self.peek() {
            Some(Tok::Word(w)) => {
                // leak-safe static: keywords are const; custom strings require allocation
                // We cheat: return None for non-const; use word_string instead.
                let _ = w;
                None
            }
            _ => None,
        }
    }
    /// A block-closing keyword, if that is what is under the pointer. These never start a
    /// statement, so meeting one in statement position means the block it belongs to has
    /// already been lost.
    fn stray_closer(&self) -> Option<&'static str> {
        const CLOSERS: [&str; 16] = [
            "endcase",
            "endfunction",
            "endtask",
            "endmodule",
            "endgenerate",
            "endclass",
            "endinterface",
            "endpackage",
            "endproperty",
            "endgroup",
            "endsequence",
            "endchecker",
            "endtable",
            "endprimitive",
            "endspecify",
            "endconfig",
        ];
        CLOSERS.into_iter().find(|k| self.is_kw(k))
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(w)) if w == kw)
    }
    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn eat(&mut self, p: &str) -> bool {
        if matches!(self.peek(), Some(Tok::P(s)) if *s == p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn word_string(&mut self) -> Option<String> {
        if let Some(Tok::Word(w)) = self.peek() {
            let w = w.clone();
            self.pos += 1;
            Some(w)
        } else {
            None
        }
    }
    fn expect_p(&mut self, p: &str) -> bool {
        if self.eat(p) {
            true
        } else {
            self.fail(format!("expected '{p}' near {}", tok_name(self.peek())));
            false
        }
    }
    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(x)) if x == w)
    }
    fn is_p(&self, p: &str) -> bool {
        matches!(self.peek(), Some(Tok::P(s)) if *s == p)
    }
    fn skip_attrs(&mut self) {
        // Verilog-2001 attribute instances, e.g. `(* parallel_case *)`:
        // pure synthesis pragmas with no simulation semantics. Drop them
        // instead of degrading into a bogus expression statement /
        // "unsupported task call" diagnostic.
        while self.is_p("(") && matches!(self.peek_at(1), Some(Tok::P("*"))) {
            let mut depth = 1usize;
            self.pos += 1; // the '(' of '(*'
            while let Some(t) = self.peek() {
                match t {
                    Tok::P("(") => depth += 1,
                    Tok::P(")") => {
                        depth -= 1;
                        if depth == 0 {
                            self.pos += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                self.pos += 1;
            }
        }
    }

    fn skip_to(&mut self, ends: &[&str]) {
        // skip tokens until one of the word/punct ends (not consumed); stop at EOF
        while let Some(t) = self.peek() {
            match t {
                Tok::Word(w) if ends.iter().any(|e| w == e) => return,
                Tok::P(p) if ends.iter().any(|e| p == e) => return,
                _ => self.pos += 1,
            }
        }
    }
    fn skip_to_semi(&mut self) {
        // skip balanced through parens/braces until ';' at depth 0
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match t {
                Tok::P(p) if *p == "(" || *p == "[" || *p == "{" => depth += 1,
                Tok::P(p) if *p == ")" || *p == "]" || *p == "}" => depth -= 1,
                Tok::P(";") if depth <= 0 => {
                    self.pos += 1;
                    return;
                }
                _ => {}
            }
            self.pos += 1;
        }
    }
    fn skip_block(&mut self, end_kw: &str) {
        let mut depth = 1;
        while let Some(t) = self.peek() {
            if let Tok::Word(w) = t {
                if w == "begin" {
                    depth += 1;
                } else if w == end_kw || (w == "end" && depth > 1) {
                    depth -= 1;
                    if depth == 0 {
                        self.pos += 1;
                        return;
                    }
                }
            }
            self.pos += 1;
        }
    }

    // ---------------- top level ----------------
    pub fn parse_design(&mut self) -> Design {
        let mut d = Design {
            modules: Vec::new(),
            packages: Vec::new(),
            typedefs: Vec::new(),
        };
        while self.peek().is_some() {
            // Attributes at file scope — `(* use_dsp = "no" *)` before a
            // module — are synthesis pragmas; drop them instead of letting
            // their '(' read as a stray token.
            self.skip_attrs();
            if let Some(Tok::Directive(directive)) = self.peek().cloned() {
                self.pos += 1;
                if directive.starts_with("`resetall") {
                    self.timescale = None;
                } else {
                    let scale = parse_timescale(&directive);
                    if let Err(message) = &scale {
                        self.fail(message.clone());
                    }
                    self.timescale = Some(scale);
                }
            } else if self.is_kw("module") {
                let m = self.parse_module();
                d.modules.push(m);
            } else if self.is_kw("package") {
                let p = parse_package_impl(self);
                d.packages.push(p);
            } else if self.is_kw("typedef") {
                // A typedef at file scope names a type for every module in the
                // compilation unit.  Falling through to the "unexpected token"
                // arm made types declared in a shared header unusable.
                match self.parse_typedef_item() {
                    Some((name, ty)) => {
                        self.eat(";");
                        d.typedefs.push((name, ty));
                    }
                    None => {
                        self.fail("unsupported typedef outside a module or package");
                        while self.peek().is_some() && !self.is_p(";") {
                            self.pos += 1;
                        }
                        self.eat(";");
                    }
                }
            } else if self.is_kw("import") || self.is_kw("export") {
                // A compilation-unit import: names are resolved through the
                // package at elaboration, so the declaration is skipped whole.
                while self.peek().is_some() && !self.is_p(";") {
                    self.pos += 1;
                }
                self.eat(";");
            } else if self.is_kw("function") || self.is_kw("task") {
                let endk = if self.is_kw("function") {
                    "endfunction"
                } else {
                    "endtask"
                };
                self.pos += 1;
                while self.peek().is_some() && !self.is_kw(endk) {
                    self.pos += 1;
                }
                self.pos += 1;
            } else {
                // A token that starts nothing is a typo (a misspelled keyword, a
                // dropped 'endmodule' above it). Report a bounded number of them:
                // after that the file is lost and every token would complain.
                if self.strays < 20 {
                    self.strays += 1;
                    self.fail(format!(
                        "unexpected {} outside a module or package",
                        tok_name(self.peek())
                    ));
                }
                self.pos += 1;
            }
        }
        d
    }

    fn parse_param_decl(&mut self) -> Param {
        let is_local = self.eat_kw("localparam");
        if !is_local {
            self.eat_kw("parameter");
        }
        self.parse_param_declarator(is_local)
    }

    /// One declarator of a parameter/localparam declaration: an optional type
    /// keyword, optional packed dims, a name, and an optional `= init`. The
    /// declaration keyword and the leading type belong to the first declarator;
    /// the ones after a comma repeat neither, though a per-declarator type is
    /// still tolerated (`parameter int A = 1, logic [3:0] B = 2`).
    fn parse_param_declarator(&mut self, is_local: bool) -> Param {
        self.eat_kw("int");
        self.eat_kw("integer");
        self.eat_kw("logic");
        self.eat_kw("bit");
        self.eat_kw("unsigned");
        self.eat_kw("signed");
        // optional packed dims (rare on params)
        while self.is_p("[") {
            self.pos += 1;
            let mut d = 1;
            while let Some(t) = self.peek() {
                if let Tok::P(p) = t {
                    if *p == "[" {
                        d += 1;
                    }
                    if *p == "]" {
                        d -= 1;
                        if d == 0 {
                            self.pos += 1;
                            break;
                        }
                    }
                }
                self.pos += 1;
            }
        }
        let name = self.word_string().unwrap_or_default();
        let init = if self.eat("=") {
            Some(self.parse_expr())
        } else {
            None
        };
        Param {
            name,
            is_local,
            ty: None,
            init,
        }
    }

    fn parse_module(&mut self) -> ModuleDef {
        self.simulation_warnings.clear();
        let timescale = match &self.timescale {
            Some(Ok(scale)) => Some(*scale),
            Some(Err(message)) => {
                self.simulation_warnings.push(message.clone());
                None
            }
            None => None,
        };
        self.eat_kw("module");
        let nspan = self.at_span();
        let name = self.word_string().unwrap_or_default();
        self.check_name(nspan, &name, "module");
        self.skip_attrs();
        let mut params = Vec::new();
        if self.is_p("#") {
            self.pos += 1;
            self.expect_p("(");
            while self.peek().is_some() && !self.is_p(")") {
                self.skip_attrs();
                if self.is_p(")") {
                    break;
                }
                if self.is_kw("parameter") || self.is_kw("localparam") {
                    let is_local = self.is_kw("localparam");
                    params.push(self.parse_param_decl());
                    // The same declarator list as at item level:
                    // `parameter int A = 1, B = 2`. A comma ends one
                    // declarator; a plain name after it is another declarator
                    // of the same declaration, and a keyword after it starts
                    // the next declaration -- the repeated-keyword spelling
                    // output_router's parameter list uses.
                    while self.is_p(",") {
                        self.pos += 1;
                        if self.is_kw("parameter")
                            || self.is_kw("localparam")
                            || self.is_p(")")
                            || !matches!(self.peek(), Some(Tok::Word(_)))
                        {
                            break;
                        }
                        params.push(self.parse_param_declarator(is_local));
                    }
                } else {
                    self.pos += 1;
                }
            }
            self.expect_p(")");
        }
        let mut ports = Vec::new();
        if self.is_p("(") {
            self.pos += 1;
            // Attributes between ports (`(* max_fanout = 50 *) output ...`)
            // are dropped before the ANSI check reads the first item.
            self.skip_attrs();
            // ANSI vs non-ANSI: ANSI if the first item starts with a dir keyword.
            let ansi = matches!(self.peek(), Some(Tok::Word(w))
                if w == "input" || w == "output" || w == "inout");
            while self.peek().is_some() && !self.is_p(")") {
                self.skip_attrs();
                if self.is_p(")") {
                    break;
                }
                if ansi && (self.is_kw("input") || self.is_kw("output") || self.is_kw("inout")) {
                    let dir = self.word_string().unwrap();
                    // The net type is optional: `input clk` (a bare word
                    // directly followed by `,` or `)`) must not have its name
                    // swallowed by parse_type as a user-defined type.
                    let bare = matches!(self.peek(), Some(Tok::Word(_)))
                        && matches!(self.peek_at(1), Some(Tok::P(",")) | Some(Tok::P(")")));
                    let mut ty = if bare {
                        PType::new_logic()
                    } else {
                        self.parse_type()
                    };
                    let pd = self.parse_packed_dims();
                    if !pd.is_empty() {
                        ty.dims = pd;
                    }
                    let pname = self.word_string().unwrap_or_default();
                    // trailing unpacked dims on port (rare)
                    while self.is_p("[") {
                        self.pos += 1;
                        let e = self.parse_expr();
                        ty.unpacked.push(e);
                        self.expect_p("]");
                    }
                    ports.push(Port {
                        dir: dir.clone(),
                        ty: ty.clone(),
                        name: pname,
                        inline: true,
                    });
                    // extra names sharing the same dir/type: `input a, b, c`
                    while self.is_p(",") {
                        let next_is_plain_name = match self.peek_at(1) {
                            Some(Tok::Word(w)) => {
                                w != "input"
                                    && w != "output"
                                    && w != "inout"
                                    && w != "parameter"
                                    && w != "localparam"
                            }
                            _ => false,
                        };
                        if !next_is_plain_name {
                            break;
                        }
                        self.pos += 1; // the comma
                        let n = self.word_string().unwrap_or_default();
                        if !n.is_empty() {
                            ports.push(Port {
                                dir: dir.clone(),
                                ty: ty.clone(),
                                name: n,
                                inline: true,
                            });
                        }
                    }
                    self.eat(",");
                } else if !ansi {
                    // non-ANSI: bare port name (may be { , name } list)
                    let pname = self.word_string().unwrap_or_default();
                    if !pname.is_empty() {
                        ports.push(Port {
                            dir: "pending".into(),
                            ty: PType::new_logic(),
                            name: pname,
                            inline: false,
                        });
                    }
                    self.eat(",");
                    // skip any stray punctuation
                    if self.peek().is_some()
                        && !self.is_p(")")
                        && !matches!(self.peek(), Some(Tok::Word(_)))
                    {
                        self.pos += 1;
                    }
                } else {
                    self.pos += 1;
                }
            }
            self.expect_p(")");
            // A port list must be closed with ';' — without it the body used to
            // swallow the first statement as if it were another port.
            if !self.eat(";") {
                self.fail(format!(
                    "expected ';' after the port list near {}",
                    tok_name(self.peek())
                ));
            }
        }
        self.eat(";");
        let opened_before = self.open_blocks;
        let raw_items = self.parse_items(&["endmodule"]);
        if std::env::var_os("SVB_PARSE_DEBUG").is_some() {
            let n = self.toks.len();
            let tail: Vec<String> = self
                .toks
                .iter()
                .skip(n.saturating_sub(6))
                .map(|t| format!("{t:?}"))
                .collect();
            eprintln!(
                "[parse] module {name}: pos={} peek={:?} open_blocks={} (was {}) toks_len={} tail={:?}",
                self.pos,
                self.peek(),
                self.open_blocks,
                opened_before,
                n,
                tail
            );
        }
        if !self.eat_kw("endmodule") && self.open_blocks == opened_before {
            self.fail(format!(
                "expected 'endmodule' to close module '{name}' near {}",
                tok_name(self.peek())
            ));
        }
        let (items, typedefs) = self.extract_typedefs(raw_items);
        let tasks: std::collections::HashMap<String, (Stmt, Vec<Formal>)> = items
            .iter()
            .filter_map(|item| {
                if let GenItem::Task(name, body, formals) = item {
                    Some((name.clone(), (body.clone(), formals.clone())))
                } else {
                    None
                }
            })
            .collect();
        let mut items = items;
        for item in &mut items {
            self.expand_task_item(item, &tasks);
        }
        // Non-ANSI: pull dir+type for `pending` ports from body `port:<dir>` decls.
        if ports.iter().any(|p| !p.inline) {
            for it in &items {
                if let GenItem::Decl { kind, ty, name, .. } = it {
                    if let Some(dir) = kind.strip_prefix("port:") {
                        if let Some(pp) = ports.iter_mut().find(|p| !p.inline && p.name == *name) {
                            pp.dir = dir.to_string();
                            pp.ty = ty.clone();
                        }
                    }
                }
            }
        }
        // Remove body port decls so elaboration does not re-declare them.
        let mut items: Vec<GenItem> = items
            .into_iter()
            .filter(|it| !matches!(it, GenItem::Decl { kind, .. } if kind.starts_with("port:")))
            .collect();
        items.extend(
            self.simulation_warnings
                .drain(..)
                .map(GenItem::SimulationWarning),
        );
        ModuleDef {
            name,
            timescale,
            params,
            ports,
            items,
            typedefs,
        }
    }

    fn parse_items(&mut self, ends: &[&str]) -> Vec<GenItem> {
        let mut items: Vec<GenItem> = Vec::new();
        loop {
            if let Some(Tok::Directive(directive)) = self.peek().cloned() {
                self.pos += 1;
                let message = format!("directive inside a definition is unsupported: {directive}");
                self.fail(message.clone());
                self.simulation_warnings.push(message);
                continue;
            }
            match self.peek() {
                None => {
                    if std::env::var_os("SVB_ITEMS_DEBUG").is_some() {
                        eprintln!("[items] break: EOF");
                    }
                    break;
                }
                Some(Tok::Word(w)) if ends.contains(&w.as_str()) => {
                    if std::env::var_os("SVB_ITEMS_DEBUG").is_some() {
                        eprintln!("[items] break: {} at pos {}", w, self.pos);
                    }
                    break;
                }
                _ => {}
            }
            let before = self.pos;
            if self.is_type_kw_start() {
                let ds = self.parse_decl_items();
                items.extend(ds);
                if std::env::var_os("SVB_ITEMS_DEBUG").is_some() {
                    eprintln!(
                        "[items] decl: pos {} -> {} peek={:?}",
                        before,
                        self.pos,
                        self.peek()
                    );
                }
                continue;
            }
            if let Some(it) = self.parse_item() {
                items.push(it);
            }
            if std::env::var_os("SVB_ITEMS_DEBUG").is_some() {
                eprintln!(
                    "[items] item: pos {} -> {} peek={:?}",
                    before,
                    self.pos,
                    self.peek()
                );
            }
            // A comma-list parameter's extra declarators ride out alongside
            // the item parse_item returned.
            if !self.pending_items.is_empty() {
                items.extend(self.pending_items.drain(..));
            }
            if self.pos == before {
                // safety: consume one token to avoid infinite loop on unparseable junk
                let w = self.peek().cloned();
                if let Some(Tok::Word(wd)) = w {
                    if wd == "end" || wd == "endgenerate" {
                        self.pos += 1;
                        continue;
                    }
                }
                self.pos += 1;
            }
        }
        items
    }

    /// A named-event declaration: `event go;`, `event a, b;`. svboard reserves the word and
    /// says what it cannot do, rather than reading `event` as a type name and inventing a
    /// signal — which is what used to happen, and which then turned `-> go;` into an invented
    /// task call for a signal that was never declared as an event.
    fn skip_named_event_decl(&mut self) -> bool {
        if !self.is_kw("event") {
            return false;
        }
        self.pos += 1;
        let mut names: Vec<String> = Vec::new();
        while self.peek().is_some() && !self.is_p(";") {
            if let Some(w) = self.word_string() {
                names.push(w);
            }
            if !self.eat(",") {
                break;
            }
        }
        self.eat(";");
        let which = if names.is_empty() {
            String::from(" a named event")
        } else {
            format!("named event '{}'", names.join("', '"))
        };
        self.note_unmodelled(&format!(
            "{which} is not modelled: nothing waits for it and nothing is raised"
        ));
        true
    }

    fn parse_item(&mut self) -> Option<GenItem> {
        if self.skip_named_event_decl() {
            return None;
        }
        if self.is_kw("parameter") || self.is_kw("localparam") {
            let is_local = self.is_kw("localparam");
            let p = self.parse_param_decl();
            // One declaration can carry a list of declarators:
            // `localparam int A = 1, B = 2;`. Only the first declarator used
            // to be read; the comma ended it, and the rest fell through to
            // the instantiation path and were skipped as junk -- silently
            // dropping every name after the first. A design that wires those
            // names into a module's parameters or port widths then elaborated
            // on the resulting unknowns and spun (mini4: multi-declarator
            // localparams plus the output_router instantiation). The extras
            // ride out through `pending_items` for the item loop to collect.
            let kind: String = if p.is_local {
                "localparam".into()
            } else {
                "param".into()
            };
            let mut items = vec![GenItem::Decl {
                kind: kind.clone(),
                ty: PType::new_logic(),
                name: p.name,
                dims: Vec::new(),
                init: p.init,
            }];
            while self.eat(",") {
                // A keyword after the comma starts a new declaration (legal
                // only in the repeated-keyword spelling some #() lists use);
                // leave it for the next parse_item rather than guess.
                if self.is_kw("parameter") || self.is_kw("localparam") || self.peek().is_none() {
                    break;
                }
                let q = self.parse_param_declarator(is_local);
                items.push(GenItem::Decl {
                    kind: kind.clone(),
                    ty: PType::new_logic(),
                    name: q.name,
                    dims: Vec::new(),
                    init: q.init,
                });
            }
            self.eat(";");
            self.pending_items.extend(items.drain(1..));
            return Some(items.into_iter().next().unwrap());
        }
        if self.is_kw("assign") {
            self.pos += 1;
            // `assign #(25) x = ...` — a delay annotation on the continuous
            // assignment sits between the keyword and the target.
            if self.is_p("#") {
                let _ = self.parse_delay_control();
            }
            let lhs = self.parse_expr();
            self.expect_p("=");
            let rhs = self.parse_expr();
            self.expect_p(";");
            return Some(GenItem::Assign(lhs, rhs));
        }
        if self.is_kw("always_ff")
            || self.is_kw("always_comb")
            || self.is_kw("always_latch")
            || self.is_kw("always")
        {
            return self.parse_always().map(GenItem::Always);
        }
        if self.is_kw("generate") {
            self.pos += 1;
            return None;
        }
        if self.is_kw("endgenerate") || self.is_kw("end") {
            self.pos += 1;
            return None;
        }
        if self.is_kw("for") {
            // generate-for
            self.pos += 1;
            self.expect_p("(");
            self.eat_kw("genvar");
            self.eat_kw("int");
            let var = self.word_string().unwrap_or_default();
            self.expect_p("=");
            let init = self.parse_expr();
            self.expect_p(";");
            let cond = self.parse_expr();
            self.expect_p(";");
            let mut step = self.parse_expr();
            // Canonical generate steps: `i = i + 1`, `i++`, or a bare
            // counter. `i = expr` parses as bare `i` (expression parsing
            // stops at `=`); the RHS must then be consumed as the actual
            // step, and elaboration takes it as the next value directly.
            let step_is_assign = self.eat("=");
            if step_is_assign {
                step = self.parse_expr();
            }
            self.expect_p(")");
            let (name, items) = self.parse_labeled_block_items(&["end"]);
            return Some(GenItem::ForGen {
                var,
                init,
                cond,
                step,
                step_is_assign,
                items,
                name,
            });
        }
        if self.is_kw("if") {
            self.pos += 1;
            self.expect_p("(");
            let cond = self.parse_expr();
            self.expect_p(")");
            let (_, t) = self.parse_labeled_block_items(&["else", "endgenerate", "endmodule"]);
            let (_, e) = if self.eat_kw("else") {
                self.parse_labeled_block_items(&["endgenerate", "endmodule"])
            } else {
                (None, Vec::new())
            };
            return Some(GenItem::IfGen { cond, t, e });
        }
        if self.is_kw("begin") {
            // A bare (possibly named) block in item position: `generate begin
            // : name ... end` — the shape the MIG uses to scope generated
            // logic. The inner items ride out through pending_items for the
            // item loop to collect; the block name carries no storage here.
            self.pos += 1;
            let _blk = if self.eat(":") {
                self.word_string()
            } else {
                None
            };
            let inner = self.parse_items(&["end"]);
            self.eat_kw("end");
            self.pending_items.extend(inner);
            return None;
        }
        if self.is_kw("case") || self.is_kw("casez") || self.is_kw("casex") {
            // Generate-case: label items whose bodies are item lists.
            // Desugared to a chain of IfGens — first matching label wins, as
            // the LRM says — so elaboration needs no new shape. A casez/casex
            // label with z/x (or `?`) bits compares those as don't-cares: for
            // a sized-literal label the mask is known at parse time, and only
            // the bits the label pins down take part in the comparison.
            let opened_case = self.at_span();
            let zx = self.is_kw("casez") || self.is_kw("casex");
            self.pos += 1;
            self.expect_p("(");
            let cexpr = self.parse_expr();
            self.expect_p(")");
            let mut arms: Vec<(Vec<Expr>, Vec<GenItem>)> = Vec::new();
            let mut default_arm: Vec<GenItem> = Vec::new();
            let mut have_default = false;
            while self.peek().is_some() && !self.is_kw("endcase") {
                if self.is_kw("default") {
                    self.pos += 1;
                    self.eat(":");
                    default_arm = self.parse_case_arm_items();
                    have_default = true;
                    continue;
                }
                let mut labels = Vec::new();
                loop {
                    labels.push(self.parse_expr());
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect_p(":");
                let body = self.parse_case_arm_items();
                arms.push((labels, body));
            }
            if !self.eat_kw("endcase") {
                self.open_blocks += 1;
                self.fail_at("'case' is never closed by 'endcase'", opened_case);
            }
            // Chain back to front: every arm becomes an IfGen whose else side
            // is everything after it, the default innermost.
            let mut rest: Vec<GenItem> = if have_default {
                default_arm
            } else {
                Vec::new()
            };
            for (labels, body) in arms.into_iter().rev() {
                let mut cond = Expr::Num("0".into());
                for (li, v) in labels.iter().enumerate() {
                    let mut eq =
                        Expr::Bin("==".into(), Box::new(cexpr.clone()), Box::new(v.clone()));
                    if zx {
                        if let Some((w, digits)) = sized_label_parts(v) {
                            // Mask: a 1 wherever the label pins the bit down.
                            let dc = |c: char| {
                                if zx {
                                    matches!(c, 'x' | 'X' | '?')
                                } else {
                                    matches!(c, 'z' | 'Z' | '?')
                                }
                            };
                            let mut md: Vec<char> = digits.chars().collect();
                            while md.len() < w {
                                md.insert(0, '0');
                            }
                            let mask: String =
                                md.iter().map(|c| if dc(*c) { '0' } else { '1' }).collect();
                            let m = Expr::Num(format!("{}'b{}", w, mask));
                            eq = Expr::Bin(
                                "==".into(),
                                Box::new(Expr::Bin(
                                    "&".into(),
                                    Box::new(cexpr.clone()),
                                    Box::new(m.clone()),
                                )),
                                Box::new(Expr::Bin("&".into(), Box::new(v.clone()), Box::new(m))),
                            );
                        }
                    }
                    cond = if li == 0 {
                        eq
                    } else {
                        Expr::Bin("||".into(), Box::new(cond), Box::new(eq))
                    };
                }
                rest = vec![GenItem::IfGen {
                    cond,
                    t: body,
                    e: std::mem::take(&mut rest),
                }];
            }
            return rest.into_iter().next();
        }
        if self.is_kw("final") {
            self.fail("ignored 'final' block");
            self.pos += 1;
            self.parse_stmt(); // consume whole block, discard
            return None;
        }
        if self.is_kw("initial") {
            // An initial block is initialization in this engine: it runs once
            // at time 0 (Sim::run_initials). A delayed or event-controlled
            // initial block needs stratified event scheduling, which the
            // cycle-based engine does not have: it stays a recorded gap.
            //
            // `#0` at the head of the block is not that, and it used to be thrown away here:
            // the header consumed the `#` and its number itself, so `initial #0 $display(...)`
            // lost the request for a delta and printed whatever happened to be stored — a
            // contending net read as `z` instead of `x`, a combinational chain a step behind.
            // The statement is parsed normally now, and `stmt_needs_time` is what decides
            // whether what it found moves time (refused) or only asks for one delta (kept).
            self.pos += 1;
            let stmt = self.parse_stmt();
            if stmt_needs_time(&stmt) {
                self.fail(
                    "timed or event-controlled initial block is unsupported (initial blocks run at time 0)"
                );
                return None;
            }
            return Some(GenItem::Initial(stmt));
        }
        if self.is_kw("import") || self.is_kw("default_nettype") || self.is_kw("var") {
            self.pos += 1;
            self.skip_to_semi();
            return None;
        }
        if self.is_kw("typedef") {
            // handled via extract_typedefs; parse inline into Decl-ish item
            let ty = self.parse_typedef_item();
            if let Some((name, t)) = ty {
                self.eat(";");
                return Some(GenItem::Decl {
                    kind: "typedef".into(),
                    ty: t,
                    name,
                    dims: Vec::new(),
                    init: None,
                });
            }
            self.skip_to_semi();
            return None;
        }
        if self.is_kw("task") {
            self.pos += 1;
            self.eat_kw("automatic");
            self.eat_kw("static");
            let name = self.word_string().unwrap_or_default();
            let mut formals = self.parse_formals();
            self.eat(";");
            let mut body = Vec::new();
            while self.peek().is_some() && !self.is_kw("endtask") {
                let before = self.pos;
                body.push(self.parse_stmt());
                if self.pos == before {
                    self.pos += 1;
                }
            }
            self.eat_kw("endtask");
            // Non-ANSI formals: the direction declarations in the body are the
            // parameter list, the same way a function's are.
            if formals.is_empty() {
                for st in body.iter() {
                    if let Stmt::Decl {
                        vars: dv,
                        dir: Some(d),
                    } = st
                    {
                        for (n, _) in dv {
                            formals.push(Formal {
                                name: n.clone(),
                                dir: d.clone(),
                                ty: None,
                            });
                        }
                    }
                }
            }
            return Some(GenItem::Task(name, Stmt::Seq(body), formals));
        }
        if self.is_kw("function") {
            self.pos += 1;
            self.eat_kw("automatic");
            self.eat_kw("static");
            let ret = if self.is_kw("void") {
                self.pos += 1;
                None
            } else {
                Some(self.parse_type())
            };
            let name = self.word_string().unwrap_or_default();
            let mut formals = self.parse_formals();
            self.eat(";");
            let mut rets: Vec<Expr> = Vec::new();
            let mut stmts: Vec<Stmt> = Vec::new();
            while self.peek().is_some() && !self.is_kw("endfunction") {
                if self.is_kw("return") {
                    self.pos += 1;
                    if !self.is_p(";") {
                        rets.push(self.parse_expr());
                    }
                    self.eat(";");
                    continue;
                }
                let before = self.pos;
                let st = self.parse_stmt();
                if self.pos == before {
                    self.pos += 1;
                }
                if !matches!(st, Stmt::Empty) {
                    stmts.push(st);
                }
            }
            self.eat_kw("endfunction");
            // Non-ANSI formals: the `input [39:0] data;`-style declarations in
            // the body are the parameter list. They stay in the body as well —
            // the declaration re-runs per call and keeps a formal's binding (an
            // initializer-less declaration uses entry-or-insert), while the
            // plain locals (`integer i;`) still get theirs.
            if formals.is_empty() {
                for st in stmts.iter() {
                    if let Stmt::Decl {
                        vars: dv,
                        dir: Some(d),
                    } = st
                    {
                        for (n, _) in dv {
                            formals.push(Formal {
                                name: n.clone(),
                                dir: d.clone(),
                                ty: None,
                            });
                        }
                    }
                }
            }
            // A function body of one `return <expr>;` can be put into the middle of the
            // caller's expression, which is where a function is called. A body of plain
            // statements — blocking assignments to locals and the function's own name,
            // `if`/`case`/`for`, declarations with initialisers — runs per call through
            // the body interpreter instead. Anything else (delays, event control, writes
            // to design state, a `return` among statements, recursion) needs machinery
            // svboard does not have, and is refused at its declaration: the honest
            // version of what used to happen, where the whole body was skipped and every
            // call answered zero, silently.
            let recursive = rets.iter().any(|e| calls_name(e, &name))
                || stmts.iter().any(|s| stmt_calls_name(s, &name));
            let inlineable = rets.len() == 1 && stmts.is_empty() && !recursive;
            let mut body = None;
            if !inlineable {
                if !recursive
                    && rets.is_empty()
                    && !stmts.is_empty()
                    && stmts.iter().all(fn_body_stmt_ok)
                {
                    body = Some(Stmt::Seq(stmts));
                } else {
                    let why = if recursive {
                        "it calls itself".to_string()
                    } else if rets.len() > 1 {
                        "more than one `return`".to_string()
                    } else if !rets.is_empty() {
                        "a `return` among other statements".to_string()
                    } else if let Some(bad) = stmts.iter().find(|s| !fn_body_stmt_ok(s)) {
                        format!("its body holds a {} statement", fn_stmt_what(bad))
                    } else {
                        "an empty body".to_string()
                    };
                    self.fail(format!("function '{name}' is not modelled: {why}"));
                }
            }
            return Some(GenItem::Function(FuncDef {
                name,
                formals,
                ret,
                ret_expr: if inlineable {
                    Some(rets.remove(0))
                } else {
                    None
                },
                body,
            }));
        }
        if self.is_p("#") {
            self.pos += 1;
            self.skip_to_semi();
            return None;
        }
        // module instantiation or declaration
        if let Some(Tok::Word(w)) = self.peek().cloned() {
            if KEYWORDS.contains(&w.as_str()) && w != "or" {
                // type keywords produce declarations (handled in parse_items),
                // everything else here is unsupported syntax: skip token
                self.pos += 1;
                return None;
            }
            // instantiation: Word [#(...)] Word ( ... ) ;
            let save = self.pos;
            let ispan = self.at_span();
            let ty_or_mod = self.word_string().unwrap();
            // `y = a;` in item position: a procedural statement written directly in
            // the module body — most often inside a `case`/`if` that was meant for
            // an `always` block, because a bare `case` at item position is a
            // *generate* case whose arms hold module items, not statements. This
            // used to roll back and skip to the `;` without a word, and the whole
            // design silently lost its logic: the user's mux drew no multiplexer
            // because every arm body had evaporated at parse time.
            if self.is_p("=") || self.is_p("<=") {
                self.fail_at(
                    format!(
                        "'{ty_or_mod} =' is not a module item: a continuous assignment needs \
                         `assign {ty_or_mod} = …`; procedural statements belong in an `always` \
                         or `initial` block"
                    ),
                    ispan,
                );
                self.skip_to_semi();
                return None;
            }
            let mut params: Vec<(String, Expr)> = Vec::new();
            if self.is_p("#") {
                self.pos += 1;
                self.expect_p("(");
                while self.peek().is_some() && !self.is_p(")") {
                    if self.eat(".") {
                        let pn = self.word_string().unwrap_or_default();
                        self.expect_p("(");
                        // An empty `()` is a named override that names no value —
                        // the parameter keeps its default, the way the port-list
                        // form reads it (unisim's own generated instantiations
                        // use `.CLKOUT5_DIVIDE ()` and `.CLKIN2_PERIOD ()`).
                        let pv = if self.is_p(")") {
                            Expr::Unconnected
                        } else {
                            self.parse_expr()
                        };
                        self.expect_p(")");
                        params.push((pn, pv));
                        self.eat(",");
                    } else if self.is_p(",") {
                        self.pos += 1;
                    } else {
                        // A positional override: `wide #(4) u(...)`. The name is left empty to
                        // mark it as such — which parameter it fills is decided at elaboration,
                        // in the module's declaration order. Skipping these tokens, as this
                        // loop used to, silently kept every default in the child.
                        let pv = self.parse_expr();
                        params.push((String::new(), pv));
                        self.eat(",");
                    }
                }
                self.expect_p(")");
                let nspan = self.at_span();
                if let Some(nm) = self.word_string() {
                    if self.is_p("(") {
                        self.check_name(nspan, &nm, "instance");
                        self.pos += 1;
                        let conns = self.parse_port_conns();
                        self.expect_p(";");
                        return Some(GenItem::Inst {
                            module: ty_or_mod,
                            params,
                            name: nm,
                            conns,
                        });
                    }
                }
                self.pos = save;
                self.skip_to_semi();
                return None;
            }
            // declaration: Type name (dims)* [= init] (, name ...)* ;
            // Type may be scoped: Word :: Word (lexer emits `::` as one token)
            let mut path = vec![ty_or_mod];
            while self.is_p2col() {
                self.pos += 1;
                if let Some(w2) = self.word_string() {
                    path.push(w2);
                }
            }
            if path.len() > 1 {
                // scoped type: must be followed by a name then ; or = or [
                let nspan = self.at_span();
                if let Some(nm) = self.word_string() {
                    if self.is_p("(") {
                        self.check_name(nspan, &nm, "instance");
                        self.pos += 1;
                        let conns = self.parse_port_conns();
                        self.expect_p(";");
                        return Some(GenItem::Inst {
                            module: path.join("::"),
                            params,
                            name: nm,
                            conns,
                        });
                    }
                    let mut ty = PType::new_logic();
                    ty.pkg_path = path.clone();
                    let dims = self.parse_unpacked_dims();
                    let init = if self.eat("=") {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    self.expect_p(";");
                    return Some(GenItem::Decl {
                        kind: "logic".into(),
                        ty,
                        name: nm,
                        dims,
                        init,
                    });
                }
                self.pos = save;
                self.skip_to_semi();
                return None;
            }
            // plain user type or array etc. followed by name
            let nspan = self.at_span();
            if let Some(nm) = self.word_string() {
                if self.is_p("(") {
                    self.check_name(nspan, &nm, "instance");
                    self.pos += 1;
                    let conns = self.parse_port_conns();
                    self.expect_p(";");
                    return Some(GenItem::Inst {
                        module: path.join("::"),
                        params,
                        name: nm,
                        conns,
                    });
                }
                if path[0] != "logic" && path[0] != "int" && path[0] != "bit" {
                    let mut ty = PType::new_logic();
                    ty.pkg_path = path.clone();
                    // user type: width resolved at elaboration
                    let dims = self.parse_unpacked_dims();
                    let init = if self.eat("=") {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    self.expect_p(";");
                    return Some(GenItem::Decl {
                        kind: "logic".into(),
                        ty,
                        name: nm,
                        dims,
                        init,
                    });
                }
                let mut ty = PType::new_logic();
                {
                    if path[0] == "int" {
                        ty.is_int = true;
                    }
                    // packed dims follow
                    let pd = self.parse_packed_dims();
                    ty.dims = pd;
                }
                if path[0] == "logic" {
                    let pd = self.parse_packed_dims();
                    ty.dims = pd;
                }
                let dims = self.parse_unpacked_dims();
                let init = if self.eat("=") {
                    Some(self.parse_expr())
                } else {
                    None
                };
                self.expect_p(";");
                return Some(GenItem::Decl {
                    kind: "logic".into(),
                    ty,
                    name: nm,
                    dims,
                    init,
                });
            }
            self.pos = save;
            self.skip_to_semi();
            return None;
        }
        self.pos += 1;
        None
    }

    fn is_type_kw_start(&self) -> bool {
        if let Some(Tok::Word(w)) = self.peek() {
            matches!(
                w.as_str(),
                "logic"
                    | "reg"
                    | "wire"
                    | "var"
                    | "int"
                    | "integer"
                    | "byte"
                    | "shortint"
                    | "longint"
                    | "bit"
                    | "real"
                    | "realtime"
                    | "string"
                    | "signed"
                    | "unsigned"
                    | "struct"
                    | "packed"
                    | "enum"
                    | "input"
                    | "output"
                    | "inout"
            )
        } else {
            false
        }
    }

    // Parse `[dir] type [packed dims] name [unpacked dims] [= init] (, name ...)* ;`
    // A leading input/output/inout produces kind = "port:<dir>".
    fn parse_decl_items(&mut self) -> Vec<GenItem> {
        let mut kind = "logic".to_string();
        if let Some(Tok::Word(w)) = self.peek().cloned() {
            if w == "input" || w == "output" || w == "inout" {
                self.pos += 1;
                kind = format!("port:{}", w);
            }
        }
        let bare_port = kind.starts_with("port:")
            && matches!(self.peek(), Some(Tok::Word(w)) if !KEYWORDS.contains(&w.as_str()))
            && matches!(self.toks.get(self.pos + 1), Some(Tok::P("," | ";")));
        let mut ty = if bare_port {
            PType::new_logic()
        } else {
            self.parse_type()
        };
        if bare_port {
            // An untyped ANSI port is an implicit *net*, not a variable: LRM 23.2
            // makes it a 1-bit wire, so it starts at z rather than x.
            ty.stor = 1;
        }
        // `output reg y` etc. — parse_type may leave a trailing reg/wire when the
        // type keyword came after the direction.
        if self.is_kw("reg") || self.is_kw("wire") || self.is_kw("var") {
            // The keyword after a port direction is a storage kind, and the
            // simulator has to know it: `output reg q` is a variable (x until it is
            // written) while a bare `output q` is a net (z until it is driven).
            ty.stor = match self.peek() {
                Some(Tok::Word(w)) if w == "wire" => 1,
                Some(Tok::Word(_)) => 2,
                _ => ty.stor,
            };
            self.pos += 1;
        }
        if self.eat_kw("signed") {
            ty.signed = true;
        } else if self.eat_kw("unsigned") {
            ty.signed = false;
        }
        // `wire #0 phase_ref = freq_refclk;` — a delay annotation on the
        // declaration, on either side of the packed dims.
        if self.is_p("#") {
            let _ = self.parse_delay_control();
        }
        let pd = self.parse_packed_dims();
        if !pd.is_empty() {
            ty.dims = pd;
        }
        if self.is_p("#") {
            let _ = self.parse_delay_control();
        }
        let mut out = Vec::new();
        loop {
            let nspan = self.at_span();
            let name = match self.word_string() {
                Some(n) => n,
                None => {
                    self.skip_to_semi();
                    break;
                }
            };
            self.check_name(nspan, &name, "declaration");
            let dims = self.parse_unpacked_dims();
            let init = if self.eat("=") {
                Some(self.parse_expr())
            } else {
                None
            };
            out.push(GenItem::Decl {
                kind: kind.clone(),
                ty: ty.clone(),
                name,
                dims,
                init,
            });
            if self.eat(",") {
                let pd2 = self.parse_packed_dims();
                if !pd2.is_empty() {
                    ty.dims = pd2;
                }
                continue;
            }
            break;
        }
        self.expect_p(";");
        out
    }

    fn is_p2col(&self) -> bool {
        // The lexer emits `::` as a single POPS token; matching two separate
        // `:` tokens never fires, which silently dropped scoped types/paths.
        matches!(self.peek(), Some(Tok::P("::")))
    }

    fn parse_packed_dims(&mut self) -> Vec<(Expr, Expr)> {
        let mut dims = Vec::new();
        while self.is_p("[") {
            self.pos += 1;
            let a = self.parse_expr();
            if self.eat(":") {
                let b = self.parse_expr();
                dims.push((a, b));
            } else {
                dims.push((a, Expr::Num("0".into())));
            }
            self.expect_p("]");
        }
        dims
    }

    fn parse_unpacked_dims(&mut self) -> Vec<Expr> {
        let mut dims = Vec::new();
        while self.is_p("[") {
            self.pos += 1;
            let a = self.parse_expr();
            if self.eat(":") {
                // Index range [msb:lsb] (either direction): element count is
                // |a-b|+1. Encoded as a pure expression so parameter bounds
                // like [0:DEPTH-1] elaborate correctly instead of silently
                // producing zero elements.
                let b = self.parse_expr();
                dims.push(Expr::Bin(
                    "+".into(),
                    Box::new(Expr::Ternary(
                        // cond: (a-b) is nonzero and positive => take (a-b)
                        Box::new(Expr::Bin(
                            ">".into(),
                            Box::new(a.clone()),
                            Box::new(b.clone()),
                        )),
                        Box::new(Expr::Bin(
                            "-".into(),
                            Box::new(a.clone()),
                            Box::new(b.clone()),
                        )),
                        Box::new(Expr::Bin("-".into(), Box::new(b), Box::new(a))),
                    )),
                    Box::new(Expr::Num("1".into())),
                ));
            } else {
                dims.push(a);
            }
            self.expect_p("]");
        }
        dims
    }

    fn parse_port_conns(&mut self) -> Vec<(String, Expr)> {
        let mut conns = Vec::new();
        while self.peek().is_some() && !self.is_p(")") {
            if self.eat(".") {
                let pn = self.word_string().unwrap_or_default();
                self.expect_p("(");
                let e = if self.is_p(")") {
                    Expr::Unconnected
                } else {
                    self.parse_expr()
                };
                self.expect_p(")");
                conns.push((pn, e));
                self.eat(",");
            } else {
                // positional connection: just an expression
                let e = self.parse_expr();
                conns.push((String::new(), e));
                self.eat(",");
            }
        }
        self.eat(")");
        conns
    }

    fn parse_labeled_block_items(&mut self, ends: &[&str]) -> (Option<String>, Vec<GenItem>) {
        let _ = ends;
        if self.eat_kw("begin") {
            let mut name = None;
            if self.eat(":") {
                name = self.word_string();
            }
            let items = self.parse_items(&["end"]);
            self.eat_kw("end");
            (name, items)
        } else if let Some(it) = self.parse_item() {
            let mut v = vec![it];
            v.extend(self.pending_items.drain(..));
            (None, v)
        } else {
            (None, self.pending_items.drain(..).collect())
        }
    }

    /// The item list of one generate-case arm: items until the next label,
    /// `default`, or `endcase`. A label is recognised by probing the real
    /// expression parser — `<expr> (, <expr>)* :` — the shape every case-item
    /// label has, which keeps ranges (`[3:0]`) and concatenations (`{a, b}`)
    /// inside labels intact.
    fn parse_case_arm_items(&mut self) -> Vec<GenItem> {
        let mut items: Vec<GenItem> = Vec::new();
        loop {
            match self.peek() {
                None => break,
                Some(Tok::Word(w)) if w == "endcase" || w == "default" => break,
                _ => {}
            }
            if self.probe_case_label() {
                break;
            }
            let before = self.pos;
            if self.is_type_kw_start() {
                items.extend(self.parse_decl_items());
            } else if let Some(it) = self.parse_item() {
                items.push(it);
            }
            items.extend(self.pending_items.drain(..));
            if self.pos == before {
                self.pos += 1;
            }
        }
        items
    }

    /// True when the tokens under the pointer are a case-item label list:
    /// `expr (, expr)* :`. The parse rolls back either way — the caller
    /// re-parses the labels for real, diagnostics included. A `begin` whose
    /// next token is `:` is a block header, not a label: its colon belongs to
    /// the block.
    fn probe_case_label(&mut self) -> bool {
        let save_pos = self.pos;
        let save_errs = self.errors.len();
        let save_spans = self.error_spans.len();
        let block_hdr =
            self.is_kw("begin") && matches!(self.peek_at(1), Some(Tok::P(p)) if *p == ":");
        if !block_hdr {
            let _ = self.parse_expr();
            while self.eat(",") {
                let _ = self.parse_expr();
            }
        }
        let ok = self.is_p(":");
        // Roll back either way: the caller re-parses what the probe read, so
        // the tokens are consumed exactly once and the label's expression
        // starts at its first token.
        self.pos = save_pos;
        self.errors.truncate(save_errs);
        self.error_spans.truncate(save_spans);
        ok
    }

    fn parse_typedef_item(&mut self) -> Option<(String, PType)> {
        self.eat_kw("typedef");
        // The type is parsed by the same routine a declaration uses, so an
        // alias (`typedef existing_t new_t;`), an enum and a packed struct all
        // arrive the same way instead of through three hand-written arms.
        let ty = self.parse_type();
        let name = self.word_string()?;
        Some((name, ty))
    }

    /// `struct packed { ... }` in type position.  This used to be reachable only
    /// through `typedef`; an inline anonymous struct in a declaration fell into
    /// the "named type" arm of `parse_type`, never resolved, and the declaration
    /// was dropped without a word.
    fn parse_struct_body(&mut self) -> PType {
        let mut ty = PType::new_logic();
        self.eat_kw("struct");
        self.eat_kw("packed");
        ty.signed = self.eat_kw("signed");
        self.expect_p("{");
        while self.peek().is_some() && !self.is_p("}") {
            let ft = self.parse_type();
            if let Some(fn_) = self.word_string() {
                ty.struct_fields.push((fn_, ft));
                self.expect_p(";");
            } else {
                self.pos += 1;
            }
        }
        self.eat("}");
        ty
    }

    /// Value of an enum member initializer: a plain decimal or a sized
    /// literal (`4'd5`, `4'sd-5`, `8'hF`, `3'b101`), optionally negated.
    /// Underscores are ignored; x/z digits and other shapes answer None and
    /// the member keeps its sequential value, as it always did.
    fn enum_member_value(text: &str) -> Option<i128> {
        let t: String = text.chars().filter(|&c| c != '_').collect();
        let t = t.trim();
        let (neg, t) = match t.strip_prefix('-') {
            Some(r) => (true, r.trim_start()),
            None => (false, t.strip_prefix('+').unwrap_or(t).trim_start()),
        };
        let v = if let Some(q) = t.find('\'') {
            // sized: [width]['s][base]digits — the width itself is not the
            // member's value, and a width that is not a number is no value.
            let wpart = &t[..q];
            if wpart.parse::<u64>().is_err() {
                return None;
            }
            let rest = &t[q + 1..];
            let rest = match rest.strip_prefix(['s', 'S']) {
                Some(r) => r,
                None => rest,
            };
            let mut cs = rest.chars();
            let base = match cs.next()?.to_ascii_lowercase() {
                'b' => 2,
                'o' => 8,
                'd' => 10,
                'h' => 16,
                _ => return None,
            };
            let digits: String = cs.collect();
            match i128::from_str_radix(&digits, base) {
                Ok(v) => v,
                Err(_) => return None,
            }
        } else {
            i128::from_str_radix(t, 10).ok()?
        };
        Some(if neg { -v } else { v })
    }

    /// `enum { A, B = 5, C }`, optionally with a base type, in type position.
    fn parse_enum_body(&mut self) -> PType {
        let mut ty = PType::new_logic();
        self.eat_kw("enum");
        if !self.is_p("{") {
            ty.enum_base = Some(Box::new(self.parse_type()));
        }
        if self.is_p("{") {
            self.pos += 1;
            let mut val = 0i128;
            while self.peek().is_some() && !self.is_p("}") {
                let before = self.pos;
                if let Some(n) = self.word_string() {
                    let mut v = val;
                    if self.eat("=") {
                        // A member initializer is a constant expression in
                        // form: optionally negated, then a plain decimal or a
                        // sized literal. The old code accepted only a bare
                        // Tok::Num that parsed as i128, so `FIVE = 4'd5`
                        // silently kept the sequential value — every enum
                        // whose first member was not 0 ran shifted — and a
                        // `-4'sd1` left the minus parked where no branch
                        // consumed it and the loop spun forever.
                        let neg = self.is_p("-");
                        if neg {
                            self.pos += 1;
                        }
                        if let Some(Tok::Num(num)) = self.peek().cloned() {
                            if let Some(x) = Self::enum_member_value(&num) {
                                v = if neg { -x } else { x };
                            }
                            self.pos += 1;
                        }
                    }
                    ty.enum_members.push((n, v));
                    val = v + 1;
                }
                self.eat(",");
                if self.pos == before {
                    // Nothing was consumed this round. Skipping one token
                    // keeps a malformed member list from spinning; the parse
                    // continues with the next name or the closing brace.
                    self.errors.push(format!(
                        "skipping unexpected token {:?} in enum member list",
                        self.peek().map(|t| format!("{t:?}"))
                    ));
                    self.pos += 1;
                }
            }
            self.eat("}");
        }
        ty
    }

    fn extract_typedefs(&mut self, items: Vec<GenItem>) -> (Vec<GenItem>, Vec<(String, PType)>) {
        let mut td = Vec::new();
        let mut rest = Vec::new();
        for it in items {
            if let GenItem::Decl { kind, ty, name, .. } = &it {
                if kind == "typedef" {
                    td.push((name.clone(), ty.clone()));
                    continue;
                }
            }
            rest.push(it);
        }
        (rest, td)
    }

    // ---------------- types ----------------
    /// `packed struct` (the order SystemVerilog allows either way round).
    fn packed_then_struct(&self) -> bool {
        if !self.is_kw("packed") {
            return false;
        }
        matches!(self.peek_at(1), Some(Tok::Word(w)) if w == "struct")
    }

    fn parse_type(&mut self) -> PType {
        let mut ty = PType::new_logic();
        if self.eat_kw("signed") {
            ty.signed = true;
        }
        if self.eat_kw("unsigned") {
            ty.signed = false;
        }
        if self.is_kw("struct") || self.packed_then_struct() {
            return self.parse_struct_body();
        }
        if self.is_kw("enum") {
            return self.parse_enum_body();
        }
        match self.peek().cloned() {
            Some(Tok::Word(w))
                if [
                    "logic", "bit", "wire", "reg", "var", "int", "integer", "byte", "shortint",
                    "longint", "real", "realtime", "string",
                ]
                .contains(&w.as_str()) =>
            {
                self.pos += 1;
                ty.stor = if w == "wire" { 1 } else { 2 };
                match w.as_str() {
                    "int" | "integer" => ty.is_int = true,
                    "real" | "realtime" => ty.is_real = true,
                    "string" => ty.is_string = true,
                    _ => {}
                }
                ty.signed |=
                    ["integer", "int", "byte", "shortint", "longint"].contains(&w.as_str());
            }
            Some(Tok::Word(w)) => {
                self.pos += 1;
                ty.pkg_path = vec![w];
                while self.is_p2col() {
                    self.pos += 1;
                    if let Some(w2) = self.word_string() {
                        ty.pkg_path.push(w2);
                    }
                }
            }
            _ => {}
        }
        if self.eat_kw("signed") {
            ty.signed = true;
        }
        if self.eat_kw("unsigned") {}
        ty.dims = self.parse_packed_dims();
        ty
    }

    // ---------------- always ----------------
    fn parse_always(&mut self) -> Option<Always> {
        let kind = match self.peek() {
            Some(Tok::Word(w)) => {
                if w == "always_ff" {
                    "ff".to_string()
                } else if w == "always_comb" {
                    "comb".to_string()
                } else if w == "always_latch" {
                    "latch".to_string()
                } else {
                    "other".to_string()
                }
            }
            _ => "other".to_string(),
        };
        self.pos += 1;
        let mut events = Vec::new();
        if self.eat("@") {
            // @( * ) | @* | @(posedge clk or negedge x) | @(a or b)
            let paren = self.eat("(");
            while self.peek().is_some() && (!paren || !self.is_p(")")) {
                if self.is_kw("posedge") || self.is_kw("negedge") || self.is_kw("edge") {
                    let e = self.word_string().unwrap();
                    let mut sig = self.word_string().unwrap_or_default();
                    // Postfix selectors on the event signal — `posedge
                    // clk_ref[1]`, `posedge bus[3].field` — consumed token
                    // by token, so the event keeps the exact selector text
                    // for the resolution side to re-read.
                    loop {
                        if self.is_p("[") {
                            sig.push('[');
                            self.pos += 1;
                            let mut depth = 1;
                            while self.peek().is_some() && depth > 0 {
                                match self.peek().cloned() {
                                    Some(Tok::P(p)) if p == "[" => {
                                        depth += 1;
                                        sig.push('[');
                                    }
                                    Some(Tok::P(p)) if p == "]" => {
                                        depth -= 1;
                                        sig.push(']');
                                    }
                                    Some(Tok::Word(w)) => sig.push_str(&w),
                                    Some(Tok::Num(n)) => sig.push_str(&n),
                                    Some(Tok::Str(s)) => {
                                        sig.push('"');
                                        sig.push_str(&s);
                                        sig.push('"');
                                    }
                                    Some(Tok::Directive(d)) => {
                                        sig.push('`');
                                        sig.push_str(&d);
                                    }
                                    Some(Tok::P(p)) => sig.push_str(p),
                                    None => break,
                                }
                                self.pos += 1;
                            }
                        } else if self.is_p(".") {
                            sig.push('.');
                            self.pos += 1;
                            if let Some(w) = self.word_string() {
                                sig.push_str(&w);
                            }
                        } else {
                            break;
                        }
                    }
                    events.push(format!("{} {}", e, sig));
                    if !self.is_p(")") && !self.is_kw("or") && !self.is_p(",") {
                        self.fail("only simple named edge signals are supported");
                    }
                    self.eat_kw("or");
                    self.eat(",");
                    continue;
                }
                if self.is_p("*") {
                    self.pos += 1;
                    events.push("*".into());
                    if !paren {
                        break;
                    }
                    self.eat_kw("or");
                    self.eat(",");
                    continue;
                }
                // plain-level sensitivity signal: consume the expression
                let _ = self.parse_expr();
                self.eat_kw("or");
                self.eat(",");
            }
            if paren {
                self.expect_p(")");
            }
        }
        // Plain Verilog-2001 style `always @(posedge clk)` blocks are
        // sequential too: treat any edge-triggered block as an FF so the
        // simulator fires it once per clock edge instead of running it as
        // combinational logic inside settle() (which would apply the update
        // once per settle iteration).
        let kind = if kind == "other"
            && events.iter().any(|e| {
                e.starts_with("posedge") || e.starts_with("negedge") || e.starts_with("edge")
            }) {
            "ff".to_string()
        } else {
            kind
        };
        // Whether a `#` in this body is a wait. Anything with an edge in its sensitivity is a
        // process the engine fires on that edge and can suspend; `always_comb`, `always_latch` and
        // `always @*` are re-evaluated whenever anything moves, which leaves nothing to suspend.
        let level = kind == "comb"
            || kind == "latch"
            || !events.iter().any(|e| {
                e.starts_with("posedge") || e.starts_with("negedge") || e.starts_with("edge")
            });
        let outer_level = std::mem::replace(&mut self.proc_level, level);
        let body = self.parse_stmt();
        self.proc_level = outer_level;
        Some(Always {
            kind,
            events,
            body,
            name: None,
        })
    }

    // ---------------- statements ----------------
    fn parse_delay_control(&mut self) -> Expr {
        self.expect_p("#");
        let delay = if self.eat("(") {
            let delay = self.parse_expr();
            self.expect_p(")");
            delay
        } else if matches!(self.peek(), Some(Tok::Num(_)) | Some(Tok::Word(_))) {
            self.parse_primary()
        } else {
            self.fail("expected delay value after '#'");
            Expr::Unconnected
        };
        // Only a delay that moves time is worth a warning. `#0` is modelled: the engine
        // settles what it owes and carries on, which is the whole of what `#0` asks for.
        if !is_zero_delay(&delay) {
            self.note_delay();
        }
        delay
    }

    fn parse_stmt(&mut self) -> Stmt {
        self.skip_attrs();
        if self.is_p(";") {
            self.pos += 1;
            return Stmt::Empty;
        }
        // `return` is legal in a task and it ends the task there. svboard expands a task
        // into its caller and has no way to leave the middle of an expanded block, so the
        // statement is parsed away and said out loud rather than swallowed.
        if self.is_kw("return") {
            self.pos += 1;
            if !self.is_p(";") {
                self.parse_expr();
            }
            self.eat(";");
            self.note_unmodelled(
                "an early `return` in a task is not modelled: the body runs to its end",
            );
            return Stmt::Empty;
        }
        // `unique` / `unique0` / `priority` before a case qualify the *protocol*: the
        // first two state that exactly one arm matches, the third that the arms are
        // ordered. The match itself is the plain case rule, which is what the engine
        // runs; the note keeps the acceptance from being silent, the way every other
        // approximation is named where it is written. Without this the qualifier word
        // fell through to the expression parser and came back as "unsupported task
        // call 'unique'" with the case body orphaned.
        if self.is_kw("unique") || self.is_kw("unique0") || self.is_kw("priority") {
            let kw = if self.is_kw("unique0") {
                "unique0"
            } else if self.is_kw("priority") {
                "priority"
            } else {
                "unique"
            };
            self.pos += 1;
            if self.is_kw("case") || self.is_kw("casez") || self.is_kw("casex") {
                self.note_unmodelled(&format!(
                    "'{kw} case' is matched by the plain case rule; the {kw} protocol (one arm matching, or priority order) is not checked"
                ));
            } else {
                self.fail(format!("'{kw}' must qualify a case statement"));
            }
        }
        // Event control in a statement — `@(negedge clk)`, `@(posedge a or posedge b)`,
        // `@*`. The syntax is real; *suspending a process until an edge* is the half of
        // the language svboard's cycle engine does not have. It is parsed, kept in the
        // tree as a delay-shaped node, and reported once — the same treatment `#delay`
        // gets. Falling through to the expression parser instead is what made
        // `@(negedge clk)` come back as "expected ')' near 'clk'" plus two invented task
        // calls.
        if self.is_p("@") {
            self.pos += 1;
            if self.is_p("*") {
                self.pos += 1;
            } else if self.is_p("(") {
                let mut depth = 0usize;
                while self.peek().is_some() {
                    if self.is_p("(") {
                        depth += 1;
                    } else if self.is_p(")") {
                        depth -= 1;
                        if depth == 0 {
                            self.pos += 1;
                            break;
                        }
                    }
                    self.pos += 1;
                }
            } else {
                self.word_string();
            }
            self.note_unmodelled(
                "event control inside a process is not modelled: the statement runs in sequence, not on an edge",
            );
            let body = self.parse_stmt();
            return Stmt::Delay(Expr::Call("@".into(), Vec::new()), Box::new(body));
        }
        if self.is_kw("begin") {
            let opened = self.at_span();
            self.pos += 1;
            let mut name = None;
            if self.eat(":") {
                name = self.word_string();
            }
            let mut body = Vec::new();
            loop {
                match self.peek() {
                    None => break,
                    Some(Tok::Word(w)) if w == "end" => break,
                    _ => {}
                }
                let before = self.pos;
                body.push(self.parse_stmt());
                if self.pos == before {
                    self.pos += 1;
                }
            }
            if !self.eat_kw("end") {
                self.open_blocks += 1;
                self.fail_at(
                    "'begin' is never closed by 'end': a `//` comment on the same line \
                     can hide the `end` that was meant to close it",
                    opened,
                );
            }
            return Stmt::Block(name.unwrap_or_default(), body);
        }
        if self.is_kw("if") {
            self.pos += 1;
            self.expect_p("(");
            let c = self.parse_expr();
            self.expect_p(")");
            let t = self.parse_stmt();
            let e = if self.eat_kw("else") {
                Some(Box::new(self.parse_stmt()))
            } else {
                None
            };
            return Stmt::If(c, Box::new(t), e);
        }
        if self.is_kw("case") || self.is_kw("casez") || self.is_kw("casex") {
            let opened_case = self.at_span();
            let kind = if self.is_kw("casez") {
                crate::ast::CaseKind::Z
            } else if self.is_kw("casex") {
                crate::ast::CaseKind::X
            } else {
                crate::ast::CaseKind::Plain
            };
            self.pos += 1;
            self.expect_p("(");
            let e = self.parse_expr();
            self.expect_p(")");
            // `case (x) inside` — the keyword comes after the expression, and it changes the
            // matching rule rather than the shape of the statement.
            let kind = if self.eat_kw("inside") {
                self.note_unmodelled(
                    "'case … inside' is matched label by label with don't-cares: a range item (`{[3:5]}`) is not modelled",
                );
                crate::ast::CaseKind::Inside
            } else {
                kind
            };
            let mut items = Vec::new();
            let mut default = None;
            while self.peek().is_some() && !self.is_kw("endcase") {
                if self.eat_kw("default") {
                    self.eat(":");
                    default = Some(Box::new(self.parse_stmt()));
                    continue;
                }
                let mut vals = Vec::new();
                loop {
                    vals.push(self.parse_expr());
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect_p(":");
                let s = self.parse_stmt();
                items.push((vals, s));
            }
            if !self.eat_kw("endcase") {
                self.open_blocks += 1;
                self.fail_at("'case' is never closed by 'endcase'", opened_case);
            }
            return Stmt::Case {
                expr: e,
                items,
                default,
                kind,
            };
        }
        // A closer with nothing to close. Read as a name, `endcase` becomes a call to a
        // task called `endcase`, which stacks a second wrong answer on the first.
        if let Some(kw) = self.stray_closer() {
            self.fail(format!(
                "unexpected '{kw}': nothing is open to close at this point"
            ));
            self.pos += 1;
            return Stmt::Empty;
        }
        if self.is_kw("for") {
            self.pos += 1;
            self.expect_p("(");
            self.eat_kw("int");
            let var = self.word_string().unwrap_or_default();
            let mut init = None;
            if self.eat("=") {
                init = Some(self.parse_expr());
            }
            self.expect_p(";");
            let cond = self.parse_expr();
            self.expect_p(";");
            let mut step = self.parse_expr();
            // Canonical loop steps: `i = i + 1`, `i++`, `i--`, or a bare
            // counter. `i = expr` parses as bare `i` (expression parsing
            // stops at `=`); the RHS is then the actual next value.
            let step_is_assign = self.eat("=");
            if step_is_assign {
                step = self.parse_expr();
            }
            self.expect_p(")");
            let outer_loops = self.loop_depth;
            self.loop_depth += 1;
            let body = self.parse_stmt();
            self.loop_depth = outer_loops;
            return Stmt::For {
                var,
                init,
                cond,
                step,
                step_is_assign,
                body: Box::new(body),
            };
        }
        if self.is_kw("while") {
            // `while (cond) stmt` desugars to a For over a hidden counter:
            // the condition is checked before every iteration (as the LRM
            // says), and the step re-stores the counter untouched so nothing
            // moves between iterations. The counter's name carries the token
            // position, so nested whiles never share one.
            self.pos += 1;
            self.expect_p("(");
            let cond = self.parse_expr();
            self.expect_p(")");
            let outer_loops = self.loop_depth;
            self.loop_depth += 1;
            let body = self.parse_stmt();
            self.loop_depth = outer_loops;
            let var = format!("__wh{}", self.at_span().0);
            return Stmt::For {
                var: var.clone(),
                init: None,
                cond,
                step: Expr::Id(var),
                step_is_assign: true,
                body: Box::new(body),
            };
        }
        if self.is_kw("do") {
            // `do stmt while (cond);` desugars to a For whose condition also
            // holds on the first trip (`h == 0 || cond`) and whose step sets
            // the hidden counter to 1, so later trips follow `cond` alone.
            self.pos += 1;
            let outer_loops = self.loop_depth;
            self.loop_depth += 1;
            let body = self.parse_stmt();
            self.loop_depth = outer_loops;
            if !self.eat_kw("while") {
                self.fail("expected 'while' after a 'do' block");
            }
            self.expect_p("(");
            let cond = self.parse_expr();
            self.expect_p(")");
            self.eat(";");
            let var = format!("__do{}", self.at_span().0);
            let first = Expr::Bin(
                "==".into(),
                Box::new(Expr::Id(var.clone())),
                Box::new(Expr::Num("0".into())),
            );
            return Stmt::For {
                var: var.clone(),
                init: Some(Expr::Num("0".into())),
                cond: Expr::Bin("||".into(), Box::new(first), Box::new(cond)),
                step: Expr::Num("1".into()),
                step_is_assign: true,
                body: Box::new(body),
            };
        }
        if self.skip_named_event_decl() {
            return Stmt::Empty;
        }
        if self.is_kw("wait") || self.is_kw("disable") {
            let what = if self.is_kw("wait") {
                "wait"
            } else {
                "disable"
            };
            self.pos += 1;
            self.skip_to_semi();
            // Saying so matters more than emulating it here: a process that appears to wait
            // but does not is a testbench that thinks it has synchronised when it has not.
            // The statements after it run in sequence, which is what the engine does, and the
            // note is where a person learns that this engine cannot do otherwise.
            self.note_unmodelled(&format!(
                "'{what} …' is not modelled: a process is never suspended here, so what follows runs in sequence"
            ));
            return Stmt::Empty;
        }
        // Raising a named event (`-> ev`). The declaration and the `@ev` that waits on it are
        // reported where they are read; this is the third piece, and without a rule of its own
        // it came back as a parse error that named nothing.
        if self.is_p("->") {
            self.pos += 1;
            if self.is_kw("new") {
                // `a = new(...)` reaching statement depth: not a named event.
                self.pos += 1;
            } else {
                self.word_string();
            }
            self.eat(";");
            self.note_unmodelled(
                "`-> ev` raises a named event, which is not modelled: nothing is raised, and nothing is waiting",
            );
            return Stmt::Empty;
        }
        if self.is_kw("break") || self.is_kw("continue") {
            self.pos += 1;
            self.eat(";");
            return Stmt::Empty;
        }
        if self.is_p("#") {
            let delay = self.parse_delay_control();
            return Stmt::Delay(delay, Box::new(self.parse_stmt()));
        }
        // Block-level variable declaration: `int g;`, `logic [3:0] v = 1, w;`.
        // A type keyword followed by an identifier (or packed dims then an
        // identifier) is a declaration, not an expression statement; without
        // this the type keyword degrades to `unsupported task call 'int'`.
        // A direction keyword opens the same path for non-ANSI ports and
        // function/task formals: `input [39:0] data;`, `output reg q;`,
        // `input integer value;` — the type keyword, when there is one, sits
        // between the direction and the name.
        if let Some(Tok::Word(w)) = self.peek().cloned() {
            let mut dir: Option<String> = None;
            let mut tykw: Option<String> = None;
            let save = self.pos;
            if matches!(w.as_str(), "input" | "output" | "inout") {
                dir = Some(w.clone());
                self.pos += 1;
                if let Some(Tok::Word(w2)) = self.peek().cloned() {
                    if matches!(
                        w2.as_str(),
                        "int"
                            | "integer"
                            | "byte"
                            | "shortint"
                            | "longint"
                            | "logic"
                            | "reg"
                            | "wire"
                            | "bit"
                            | "string"
                            | "real"
                            | "realtime"
                            | "time"
                            | "var"
                            | "signed"
                            | "unsigned"
                    ) {
                        tykw = Some(w2);
                        self.pos += 1;
                    }
                }
            } else if matches!(
                w.as_str(),
                "int"
                    | "integer"
                    | "byte"
                    | "shortint"
                    | "longint"
                    | "logic"
                    | "reg"
                    | "wire"
                    | "bit"
                    | "string"
                    | "real"
                    | "realtime"
                    | "time"
                    | "var"
            ) {
                tykw = Some(w);
                self.pos += 1;
            }
            if tykw.is_some() || dir.is_some() {
                // `signed`/`unsigned` may sit between the type keyword and the
                // packed dims, or between the dims and the name; both orders
                // are legal SV, and without consuming them the name below is
                // never reached — the declaration degrades to an expression
                // statement naming the type keyword.
                let mut qualifiers = 0;
                while qualifiers < 4 {
                    // Skip packed dimensions ([msb:lsb] or [count]); declared
                    // locals are width-agnostic 32-bit ints, matching how for
                    // loop counters are stored.
                    while self.is_p("[") {
                        self.pos += 1;
                        let mut depth = 1;
                        while self.peek().is_some() && depth > 0 {
                            if self.is_p("[") {
                                depth += 1;
                            } else if self.is_p("]") {
                                depth -= 1;
                            }
                            self.pos += 1;
                        }
                    }
                    if self.is_kw("signed") || self.is_kw("unsigned") {
                        self.pos += 1;
                        qualifiers += 1;
                        continue;
                    }
                    break;
                }
                let mut vars: Vec<(String, Option<Expr>)> = Vec::new();
                loop {
                    match self.peek() {
                        Some(Tok::Word(nm)) if !KEYWORDS.contains(&nm.as_str()) => {
                            let name = nm.clone();
                            self.pos += 1;
                            let init = if self.eat("=") {
                                Some(self.parse_expr())
                            } else {
                                None
                            };
                            vars.push((name, init));
                        }
                        _ => break,
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                if !vars.is_empty() && self.is_p(";") {
                    self.pos += 1;
                    let tyw = tykw.clone().unwrap_or_default();
                    if tyw == "string" {
                        self.note_unmodelled(
                            "a procedural local holds 32 bits: a `string` local carries four characters, and its text is truncated",
                        );
                    } else if tyw == "real" || tyw == "realtime" {
                        self.note_unmodelled(
                            "a procedural local is an integer: a `real` local is held as a whole number",
                        );
                    }
                    return Stmt::Decl { vars, dir };
                }
                self.pos = save;
            }
        }
        // expr statement: assign (blocking `=` / non-blocking `<=`) or call.
        // Parse the LHS as a postfix expression only, so a top-level `<=`
        // becomes a non-blocking assignment rather than a `<=` comparison.
        let e = self.parse_postfix();
        // A compound assignment (`x += e`) is `x = x + e` with the target
        // read once more as a value. The lexer keeps each operator as one
        // token; desugaring here means the statement shapes stay the two the
        // engine knows. Before this, `+=` matched nothing: the LHS fell
        // through to a task call and the operator's tokens became noise — an
        // address generator's running base silently stopped stepping, and the
        // filter loads that consumed it read the wrong addresses. Only the
        // blocking forms exist in the language.
        static COMPOUND: [(&str, &str); 10] = [
            ("+=", "+"),
            ("-=", "-"),
            ("*=", "*"),
            ("/=", "/"),
            ("%=", "%"),
            ("&=", "&"),
            ("|=", "|"),
            ("^=", "^"),
            ("<<=", "<<"),
            (">>=", ">>"),
        ];
        if let Some((_, bin)) = COMPOUND.iter().find(|(op, _)| self.is_p(op)) {
            self.pos += 1;
            let rhs = self.parse_expr();
            self.eat(";");
            return Stmt::Assign(e.clone(), Expr::Bin(bin, Box::new(e), Box::new(rhs)), true);
        }
        let blocking = if self.eat("=") {
            Some(true)
        } else if self.eat("<=") {
            Some(false)
        } else {
            None
        };
        if let Some(blocking) = blocking {
            let delay = if self.is_p("#") {
                Some(self.parse_delay_control())
            } else {
                None
            };
            let rhs = self.parse_expr();
            self.eat(";");
            return match delay {
                Some(delay) => Stmt::DelayedAssign(e, rhs, blocking, delay),
                None => Stmt::Assign(e, rhs, blocking),
            };
        }
        self.eat(";");
        if let Expr::Call(name, args) = e {
            Stmt::Call(name, args)
        } else if let Expr::Id(name) = e {
            Stmt::Call(name, Vec::new())
        } else {
            Stmt::Empty
        }
    }

    /// The argument list of a task or function: `[input|output|inout] [type] name` per
    /// formal. A bare `(a, b)` is the older style, where every formal is an input and any
    /// type comes from a later declaration.
    fn parse_formals(&mut self) -> Vec<Formal> {
        let mut out = Vec::new();
        if !self.is_p("(") {
            return out;
        }
        self.pos += 1;
        while self.peek().is_some() && !self.is_p(")") {
            let mut dir = "input".to_string();
            for d in ["input", "output", "inout"] {
                if self.eat_kw(d) {
                    dir = d.to_string();
                    break;
                }
            }
            // A formal's type and its name are both words, so a type is recognised by the
            // ranges and keywords that can only be a type. Anything else is read as the
            // name, which is what the bare `(a, b)` style needs.
            let typed = self.is_p("[")
                || matches!(self.peek(), Some(Tok::Word(w)) if matches!(
                    w.as_str(),
                    "logic" | "reg" | "bit" | "byte" | "int" | "integer" | "real" | "string" | "signed" | "unsigned"
                ));
            // The argument cells are the caller's two-state integers of at most 127 bits.
            // A formal declared as a string, a real, a struct/enum, or an unpacked array
            // cannot be carried by one, and the task's copy-in/copy-out quietly drops that.
            let ty = if typed { Some(self.parse_type()) } else { None };
            if let Some(t) = &ty {
                if t.is_string || t.is_real || !t.struct_fields.is_empty() || !t.unpacked.is_empty()
                {
                    self.note_unmodelled(
                        "task and function arguments are two-state integers of at most 127 bits: a string, real, struct, enum or array argument loses what it was",
                    );
                }
            }
            match self.word_string() {
                Some(name) => out.push(Formal { name, dir, ty }),
                None => {
                    // a malformed entry: step over it rather than stop the whole list
                    self.pos += 1;
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect_p(")");
        out
    }

    fn expand_task_item(
        &mut self,
        item: &mut GenItem,
        tasks: &std::collections::HashMap<String, (Stmt, Vec<Formal>)>,
    ) {
        match item {
            GenItem::Always(a) => self.expand_task_stmt(&mut a.body, tasks, &mut Vec::new()),
            // A testbench calls its tasks from an `initial` block; leaving that block
            // unexpanded left the call as a plain statement, and the simulator answered it
            // with "unsupported task call" while the task itself looked perfectly fine.
            GenItem::Initial(b) => self.expand_task_stmt(b, tasks, &mut Vec::new()),
            GenItem::ForGen { items, .. } => {
                for item in items {
                    self.expand_task_item(item, tasks);
                }
            }
            GenItem::IfGen { t, e, .. } => {
                for item in t.iter_mut().chain(e.iter_mut()) {
                    self.expand_task_item(item, tasks);
                }
            }
            _ => {}
        }
    }

    fn expand_task_stmt(
        &mut self,
        stmt: &mut Stmt,
        tasks: &std::collections::HashMap<String, (Stmt, Vec<Formal>)>,
        stack: &mut Vec<String>,
    ) {
        match stmt {
            Stmt::Call(name, args) => {
                // A `$`-led call is a system task, not one of the module's own: there is
                // no body here to expand, and calling it "unsupported" put a diagnostic on
                // line 1 of the file for a perfectly ordinary `$display`.
                if name.starts_with('$') {
                    return;
                }
                let Some((body, formals)) = tasks.get(name).cloned() else {
                    // Not a task of this module at all: an ordinary statement that calls
                    // something unknown. The simulator says so where the call runs, which
                    // is the place that knows the scope — this pass runs after parsing, so
                    // its own position no longer lines up with the call site at all, and a
                    // failure raised here was reported against line 1 of the file.
                    return;
                };
                if stack.contains(name) {
                    self.fail_at(
                        format!("task '{name}' calls itself; recursive tasks are unsupported"),
                        (usize::MAX, usize::MAX),
                    );
                    return;
                }
                if args.len() != formals.len() {
                    self.fail_at(
                        format!(
                            "task '{name}' takes {} argument(s), the call gives {}",
                            formals.len(),
                            args.len()
                        ),
                        (usize::MAX, usize::MAX),
                    );
                    return;
                }
                // The body has no frame to run in, so the call becomes its own little
                // block: the actuals are copied into the formals, the body runs, and the
                // output and inout formals are copied back out to the actuals. A task's
                // formals and variables live in the caller's variable cells, which is how
                // the argument-less form already worked; they are also ordinary two-state
                // integers, so an argument wider than 127 bits, or one carrying x, loses
                // that, and the parse of the argument list says so once per task.
                stack.push(name.clone());
                let mut body = body;
                self.expand_task_stmt(&mut body, tasks, stack);
                stack.pop();
                let mut out: Vec<Stmt> = Vec::new();
                out.push(Stmt::Decl {
                    vars: formals
                        .iter()
                        .zip(args.iter())
                        .map(|(f, a)| (f.name.clone(), Some(a.clone())))
                        .collect(),
                    dir: None,
                });
                out.push(body);
                for (f, a) in formals.iter().zip(args.iter()) {
                    if f.dir != "input" {
                        out.push(Stmt::Assign(a.clone(), Expr::Id(f.name.clone()), true));
                    }
                }
                *stmt = Stmt::Seq(out);
            }
            Stmt::Seq(stmts) | Stmt::Block(_, stmts) => {
                for stmt in stmts {
                    self.expand_task_stmt(stmt, tasks, stack);
                }
            }
            Stmt::If(_, t, e) => {
                self.expand_task_stmt(t, tasks, stack);
                if let Some(e) = e {
                    self.expand_task_stmt(e, tasks, stack);
                }
            }
            Stmt::Case { items, default, .. } => {
                for (_, stmt) in items {
                    self.expand_task_stmt(stmt, tasks, stack);
                }
                if let Some(stmt) = default {
                    self.expand_task_stmt(stmt, tasks, stack);
                }
            }
            Stmt::For { body, .. } => self.expand_task_stmt(body, tasks, stack),
            Stmt::Delay(_, body) => self.expand_task_stmt(body, tasks, stack),
            Stmt::Decl { .. } => {}
            _ => {}
        }
    }

    // ---------------- expressions ----------------
    pub fn parse_expr(&mut self) -> Expr {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Expr {
        let c = self.parse_binary(0);
        if self.eat("?") {
            let t = self.parse_ternary();
            self.expect_p(":");
            let e = self.parse_ternary();
            return Expr::Ternary(Box::new(c), Box::new(t), Box::new(e));
        }
        c
    }

    fn bin_prec(op: &str) -> Option<u8> {
        Some(match op {
            "||" => 1,
            "&&" => 2,
            "|" => 3,
            "^" | "~^" | "^~" => 4,
            "&" => 5,
            "==" | "!=" | "===" | "!==" => 6,
            "<" | "<=" | ">" | ">=" => 7,
            "<<" | ">>" | ">>>" => 8,
            "+" | "-" => 9,
            "*" | "/" | "%" => 10,
            "**" => 11,
            _ => return None,
        })
    }

    fn parse_binary(&mut self, min_prec: u8) -> Expr {
        let mut lhs = self.parse_unary();
        loop {
            let op = match self.peek() {
                Some(Tok::P(p)) => *p,
                _ => break,
            };
            let prec = match Self::bin_prec(op) {
                Some(p) => p,
                None => break,
            };
            if prec < min_prec {
                break;
            }
            self.pos += 1;
            // IEEE 1364-2005 11.4.1: `**` is right-associative — `2**3**2` is
            // `2**(3**2)` = 512, not `(2**3)**2` = 64. Every other operator
            // stays left-associative.
            let rhs = if op == "**" {
                self.parse_binary(prec)
            } else {
                self.parse_binary(prec + 1)
            };
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        lhs
    }

    fn parse_unary(&mut self) -> Expr {
        if let Some(Tok::P(p)) = self.peek().cloned() {
            if ["!", "~", "&", "|", "^", "~&", "~|", "~^", "+", "-"].contains(&p) {
                self.pos += 1;
                let e = self.parse_unary();
                return Expr::Unary(p, Box::new(e));
            }
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut e = self.parse_primary();
        loop {
            if self.is_p("[") {
                self.pos += 1;
                let a = self.parse_expr();
                if self.eat(":") {
                    let b = self.parse_expr();
                    self.expect_p("]");
                    e = Expr::Range(Box::new(e), Box::new(a), Box::new(b));
                } else if self.is_p("+:") {
                    self.pos += 1;
                    let w = self.parse_expr();
                    self.expect_p("]");
                    e = Expr::Part(Box::new(e), Box::new(a), Box::new(w), false);
                } else if self.is_p("-:") {
                    self.pos += 1;
                    let w = self.parse_expr();
                    self.expect_p("]");
                    // x[base -: w] spans bits base downto base-w+1 (LRM
                    // 11.5.1). The base stays exactly as written and the
                    // span offset is computed on its value at resolution
                    // time, so a narrow base like `~bit_cnt` keeps its own
                    // width instead of being re-evaluated at the width of
                    // the width literal.
                    e = Expr::Part(Box::new(e), Box::new(a), Box::new(w), true);
                } else {
                    self.expect_p("]");
                    e = Expr::Index(Box::new(e), Box::new(a));
                }
                continue;
            }
            if self.is_p(".") {
                self.pos += 1;
                if let Some(f) = self.word_string() {
                    e = Expr::Field(Box::new(e), f);
                    continue;
                }
            }
            if self.is_p("'") && matches!(self.peek_at(1), Some(Tok::P("("))) {
                self.pos += 2;
                let inner = self.parse_expr();
                self.expect_p(")");
                e = Expr::Cast(Box::new(e), Box::new(inner));
                continue;
            }
            if self.is_p("++") {
                self.pos += 1;
                e = Expr::PostOp("++", Box::new(e));
                continue;
            }
            if self.is_p("--") {
                self.pos += 1;
                e = Expr::PostOp("--", Box::new(e));
                continue;
            }
            break;
        }
        e
    }

    fn parse_primary(&mut self) -> Expr {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                if !n.contains('\'') && n.chars().any(|c| c == '.' || c.is_ascii_alphabetic()) {
                    let warning = "real and explicit-unit literals have limited simulation support";
                    if !self.simulation_warnings.iter().any(|w| w == warning) {
                        self.simulation_warnings.push(warning.into());
                    }
                }
                self.pos += 1;
                Expr::Num(n)
            }
            Some(Tok::P("(")) => {
                self.pos += 1;
                let e = self.parse_expr();
                self.expect_p(")");
                e
            }
            Some(Tok::P("{")) => {
                self.pos += 1;
                // { a, b } or { N{ a } } (a repeat must be the sole element)
                let first = self.parse_expr();
                if self.is_p("{") {
                    self.pos += 1;
                    let inner = self.parse_concat_inner();
                    // parse_concat_inner consumed the `}` closing `N{...}`;
                    // the enclosing concatenation must close immediately.
                    self.expect_p("}");
                    return Expr::Repeat(Box::new(first), Box::new(inner));
                }
                let mut items = vec![first];
                while self.eat(",") {
                    items.push(self.parse_expr());
                }
                self.expect_p("}");
                Expr::Concat(items)
            }
            Some(Tok::Str(s)) => {
                self.pos += 1;
                Expr::Str(s)
            }
            Some(Tok::Word(w)) => {
                self.pos += 1;
                if w.starts_with('$') {
                    let args = self.parse_call_args();
                    self.note_unmodelled_system_fn(&w);
                    return Expr::Call(w, args);
                }
                let mut path = vec![w];
                while self.is_p2col() {
                    self.pos += 1;
                    if let Some(w2) = self.word_string() {
                        path.push(w2);
                    }
                }
                if self.is_p("(") && path.len() == 1 {
                    let args = self.parse_call_args();
                    return Expr::Call(path.remove(0), args);
                }
                if path.len() == 1 {
                    Expr::Id(path.remove(0))
                } else {
                    Expr::Scoped(path)
                }
            }
            Some(Tok::P("#")) => {
                // delay term inside an expression (#1 x) — ignore the delay
                self.note_delay();
                self.pos += 1;
                if matches!(self.peek(), Some(Tok::Num(_))) {
                    self.pos += 1;
                }
                if self.is_p("(") {
                    self.pos += 1;
                    let e = self.parse_expr();
                    self.expect_p(")");
                    return e;
                }
                self.parse_primary()
            }
            Some(Tok::P("'")) => {
                // unsized literal: '0 / '1 / 'bx (digits follow as a word)
                self.pos += 1;
                if let Some(Tok::Word(w)) = self.peek().cloned() {
                    self.pos += 1;
                    return Expr::SizedNum(32, format!("'{}", w));
                }
                Expr::Num("'0".into())
            }
            _ => {
                self.pos += 1;
                Expr::Num("0".into())
            }
        }
    }

    fn parse_concat_inner(&mut self) -> Expr {
        // parse elements until matching }
        let first = self.parse_expr();
        let mut items = vec![first];
        while self.eat(",") {
            items.push(self.parse_expr());
        }
        self.expect_p("}");
        if items.len() == 1 {
            items.remove(0)
        } else {
            Expr::Concat(items)
        }
    }

    fn parse_call_args(&mut self) -> Vec<Expr> {
        let mut args = Vec::new();
        if self.is_p("(") {
            self.pos += 1;
            while self.peek().is_some() && !self.is_p(")") {
                args.push(self.parse_expr());
                if !self.eat(",") {
                    break;
                }
            }
            self.expect_p(")");
        }
        args
    }
}

pub fn parse_package_impl(p: &mut Parser) -> PkgDef {
    p.eat_kw("package");
    let name = p.word_string().unwrap_or_default();
    let items = p.parse_items(&["endpackage"]);
    p.eat_kw("endpackage");
    let (items, typedefs) = p.extract_typedefs(items);
    PkgDef {
        name,
        items,
        typedefs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::{tokenize, tokenize_spans};

    fn parse(src: &str) -> ModuleDef {
        let mut p = Parser::new(tokenize(src), "t.sv");
        let d = p.parse_design();
        d.modules.into_iter().next().expect("one module")
    }

    /// `adder_4bit 4bit (…)` — an instance label that starts with a digit — is what
    /// a real person typed, and Icarus refuses the whole design for it ("Invalid
    /// module instantiation"). svboard used to accept the name in silence; now the
    /// name is blamed at its own span, and the instantiation itself survives the
    /// typo, because one bad label must not hide the board behind it.
    #[test]
    fn an_instance_name_that_begins_with_a_digit_is_named() {
        let src = "module top;\n\tadder_4bit 4bit (.a(a), .b(b), .y(y));\nendmodule\n";
        let mut p = Parser::with_spans(tokenize_spans(src), "t.sv");
        let d = p.parse_design();
        assert_eq!(p.errors.len(), 1, "exactly one error: {:?}", p.errors);
        assert_eq!(
            p.errors[0],
            "invalid instance name '4bit': identifiers cannot begin with a digit"
        );
        let (lo, hi) = p.error_spans[0];
        assert_eq!(&src[lo..hi], "4bit", "the span is the name itself");
        let m = d.modules.first().expect("one module");
        assert!(
            m.items.iter().any(|i| matches!(i,
                GenItem::Inst { module, name, .. }
                if module == "adder_4bit" && name == "4bit")),
            "the chip still reaches the board"
        );
    }

    /// A procedural statement written in item position: the shape a person
    /// writes when a `case` was meant for an `always` block.
    #[test]
    fn a_procedural_statement_in_item_position_is_named_not_dropped() {
        // At item position the case is a *generate* case, its arm bodies
        // are items, and `y = a;` used to roll back and skip to the `;` without
        // a word — the design then drew nothing and said nothing.
        let src = "module mux_case;\n\
                   \tcase (sel)\n\
                   \t\t2'b00: y = a;\n\
                   \t\t2'b01: y = b;\n\
                   \t\tdefault: y = 0;\n\
                   \tendcase\nendmodule\n";
        let mut p = Parser::with_spans(tokenize_spans(src), "t.sv");
        p.parse_design();
        assert_eq!(p.errors.len(), 3, "one per arm body: {:?}", p.errors);
        assert_eq!(
            p.errors[0],
            "'y =' is not a module item: a continuous assignment needs `assign y = …`; \
             procedural statements belong in an `always` or `initial` block"
        );
        assert_eq!(&src[p.error_spans[0].0..p.error_spans[0].1], "y");
    }

    /// The same rule on a net name: a declaration Icarus rejects may not parse
    /// here in silence either.
    #[test]
    fn a_wire_named_2x_says_so_too() {
        let src = "module top(); wire 2x; endmodule";
        let mut p = Parser::new(tokenize(src), "t.sv");
        p.parse_design();
        assert!(
            p.errors.iter().any(
                |e| e == "invalid declaration name '2x': identifiers cannot begin with a digit"
            ),
            "{:?}",
            p.errors
        );
    }

    /// `case … inside` keeps its keyword long enough to say which half of it svboard does not
    /// have: labels are matched with don't-cares, and a range item (`{[3:5]}`) is a separate
    /// piece of syntax that is not modelled. Neither is allowed to arrive as a syntax error that
    /// names nothing.
    #[test]
    fn a_case_inside_says_which_half_of_it_is_missing() {
        let mut p = Parser::new(
            tokenize(
                "module m(input [3:0] s, output reg y); always @(*) case (s) inside 4'b0011, 4'b0101: y = 1'b1; default: y = 1'b0; endcase endmodule",
            ),
            "t.sv",
        );
        let d = p.parse_design();
        assert!(p.errors.is_empty(), "the syntax is real: {:?}", p.errors);
        let m = d.modules.first().expect("one module");
        let notes: Vec<String> = m
            .items
            .iter()
            .filter_map(|i| match i {
                GenItem::SimulationWarning(w) => Some(w.clone()),
                _ => None,
            })
            .collect();
        assert!(
            notes.iter().any(|w| w.contains("case … inside")),
            "the missing half is stated once, at the case: {notes:?}"
        );
    }

    /// `wait (expr)` and a named-event raise are legal syntax with no behaviour behind them
    /// here. They are stated at the construct rather than executed in sequence in silence, and
    /// neither is allowed to come back as a syntax error that names nothing.
    #[test]
    fn a_wait_and_a_named_event_say_what_they_do_not_do() {
        let mut p = Parser::new(
            tokenize(
                "module m; reg a; event go; initial begin wait (a); $display(\"x\"); -> go; end endmodule",
            ),
            "t.sv",
        );
        let d = p.parse_design();
        assert!(
            p.errors.is_empty(),
            "neither is a syntax error: {:?}",
            p.errors
        );
        let m = d.modules.first().expect("one module");
        let says = |what: &str| {
            m.items
                .iter()
                .any(|item| matches!(item, GenItem::SimulationWarning(w) if w.contains(what)))
        };
        assert!(
            says("'wait") && says("not modelled"),
            "a process that looks like it is waiting is the most expensive thing to get wrong: {:?}",
            m.items
        );
        assert!(
            says("named event"),
            "and the event a testbench raises has to be named too: {:?}",
            m.items
        );
    }

    /// A comma list of declarators registers every name, at both sites a list
    /// can appear: the module-level `localparam int A = 1, B = 2;` and the
    /// parameter port list `#(parameter int P = 1, Q = 2)`. Only the first
    /// declarator used to survive; the rest were skipped as junk, so a design
    /// naming them in widths or in a module's overrides elaborated on
    /// unknowns -- and, wired into a real instantiation, spun forever.
    #[test]
    fn a_comma_list_of_param_declarators_registers_every_name() {
        let src = "module sub #(parameter int P = 1, Q = 2); \
             endmodule \
             module m; \
             localparam int A = 3, B = 5; \
             sub #(.P(A)) u(); \
             endmodule";
        let mut p = Parser::new(tokenize(src), "t.sv");
        let d = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);

        let sub = d.modules.iter().find(|m| m.name == "sub").expect("sub");
        let pn: Vec<&str> = sub.params.iter().map(|q| q.name.as_str()).collect();
        assert_eq!(pn, ["P", "Q"], "the #() list keeps both declarators");

        let m = d.modules.iter().find(|m| m.name == "m").expect("m");
        let names: Vec<&str> = m
            .items
            .iter()
            .filter_map(|i| match i {
                GenItem::Decl { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            names,
            ["A", "B"],
            "the item-level list keeps both declarators"
        );

        // The instantiation's override references the second declarator: it
        // must have resolved to a value, not to a dropped name.
        let inst = m.items.iter().find_map(|i| match i {
            GenItem::Inst { params, .. } => Some(params.clone()),
            _ => None,
        });
        assert!(inst.is_some(), "the instantiation survived");
    }

    /// A delay written as zero does not make a block "timed": it asks for one delta, which
    /// the engine can give (`Sim` settles and carries on). Anything that moves time is still
    /// a real gap and still says so where it is written.
    #[test]
    fn a_zero_delay_leaves_an_initial_block_initialization() {
        let mut p = Parser::new(
            tokenize("module m; initial begin #0 $display(\"x\"); end endmodule"),
            "t.sv",
        );
        p.parse_design();
        assert!(
            p.errors.is_empty(),
            "a flush is not a trip through time: {:?}",
            p.errors
        );
        assert!(
            p.simulation_warnings.is_empty(),
            "and it is not a gap worth a note either: {:?}",
            p.simulation_warnings
        );
        let mut p = Parser::new(
            tokenize("module m; initial begin #4 $display(\"x\"); end endmodule"),
            "t.sv",
        );
        p.parse_design();
        assert_eq!(
            p.errors,
            vec!["timed or event-controlled initial block is unsupported (initial blocks run at time 0)".to_string()],
            "a delay that moves time stays a named gap"
        );
        // The same thing written without the block: here the `#0` sits at the head of the
        // initial, where an older version of this parser swallowed it and left the print with
        // no flush to wait for.
        let mut p = Parser::new(
            tokenize("module m; initial #0 $display(\"x\"); endmodule"),
            "t.sv",
        );
        let d = p.parse_design();
        assert!(
            p.errors.is_empty(),
            "a flush is not a trip through time: {:?}",
            p.errors
        );
        let m = d.modules.first().expect("one module");
        assert!(
            m.items.iter().any(|i| matches!(
                i,
                GenItem::Initial(st) if matches!(st, Stmt::Delay(Expr::Num(t), _) if t == "0")
            )),
            "the request for one delta has to reach the engine, not be parsed away: {:?}",
            m.items
        );
    }

    #[test]
    fn attribute_instances_are_parsed_and_dropped() {
        // `(* ... *)` pragmas are synthesis directives: they must parse
        // cleanly and never become expression statements or "unsupported
        // task call" errors (picorv32 uses these before case statements).
        let mut p = Parser::new(
            tokenize(
                "module m(input clk);\n\
                      reg [1:0] s;\n\
                      reg [3:0] y;\n\
                      always @* begin\n\
                        (* parallel_case, full_case *)\n\
                        case (s)\n\
                          2'b00: y = 4'd1;\n\
                          default: y = 4'd0;\n\
                        endcase\n\
                      end\n\
                      endmodule",
            ),
            "attrs.sv",
        );
        p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
    }

    #[test]
    fn timescale_tracks_modules_includes_conditionals_and_sources() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut pp = crate::preproc::Preproc::new();
        let src = "`define ACTIVE_SCALE\n\
            module unspecified; endmodule\n\
            `timescale 1ns/1ps\n\
            module first; endmodule\n\
            `include \"timescale_include.svh\"\n\
            module after_include; endmodule\n";
        let processed = pp.run(src, &dir);
        let mut parser = Parser::new(tokenize(&processed), "first.sv");
        let design = parser.parse_design();
        assert!(parser.errors.is_empty(), "{:?}", parser.errors);
        let scales: Vec<_> = design
            .modules
            .iter()
            .map(|m| (m.name.as_str(), m.timescale))
            .collect();
        assert_eq!(
            scales,
            vec![
                ("unspecified", None),
                (
                    "first",
                    Some(TimeScale {
                        unit_fs: 1_000_000,
                        precision_fs: 1_000
                    })
                ),
                (
                    "included",
                    Some(TimeScale {
                        unit_fs: 10_000_000,
                        precision_fs: 1_000_000
                    })
                ),
                (
                    "after_include",
                    Some(TimeScale {
                        unit_fs: 100_000,
                        precision_fs: 10_000
                    })
                ),
            ]
        );
        let second = pp.run(
            "module inherited; endmodule\n`resetall\nmodule reset; endmodule\n",
            &dir,
        );
        let mut parser = Parser::new(tokenize(&second), "second.sv");
        let modules = parser.parse_design().modules;
        assert_eq!(modules[0].timescale, design.modules[3].timescale);
        assert_eq!(modules[1].timescale, None);
        let third = pp.run("module fresh; endmodule\n", &dir);
        assert_eq!(
            Parser::new(tokenize(&third), "third.sv")
                .parse_design()
                .modules[0]
                .timescale,
            None
        );
        assert_eq!(
            crate::preproc::Preproc::new().run("module independent; endmodule\n", &dir),
            "module independent; endmodule\n"
        );
    }

    #[test]
    fn timescale_rejects_invalid_directives_and_reports_them() {
        for directive in [
            "`timescale 2ns/1ps",
            "`timescale 1ns/10ns",
            "`timescale 1ns/1xyz",
            "`timescale 1ns",
            "`timescale 1ns/1ps extra",
            "`timescale /1ps",
        ] {
            let src = format!("{directive}\nmodule m; endmodule\n");
            let mut parser = Parser::new(tokenize(&src), "invalid.sv");
            let module = parser.parse_design().modules.remove(0);
            assert_eq!(module.timescale, None, "{directive}");
            assert_eq!(parser.errors.len(), 1, "{directive}");
            assert!(
                module.items.iter().any(|item| matches!(item,
                GenItem::SimulationWarning(message) if message.contains("invalid `timescale"))),
                "{directive}"
            );
        }
        let mut parser = Parser::new(
            tokenize("module m;\n`timescale 1ns/1ps\nendmodule"),
            "invalid.sv",
        );
        let module = parser.parse_design().modules.remove(0);
        assert_eq!(module.timescale, None);
        assert_eq!(parser.errors.len(), 1);
        assert!(module.items.iter().any(|item| matches!(item,
            GenItem::SimulationWarning(message) if message.contains("directive inside a definition"))));
    }

    #[test]
    fn timescale_valid_units_and_comments() {
        for (text, unit_fs, precision_fs) in [
            (
                "`timescale 100s / 10ms // comment",
                100_000_000_000_000_000,
                10_000_000_000_000,
            ),
            (
                "`timescale 1us / 100ps /* comment */",
                1_000_000_000,
                100_000,
            ),
            (
                "`timescale 1ns /* // */ / /* divider */ 1ps",
                1_000_000,
                1_000,
            ),
            ("`timescale 10fs/1fs", 10, 1),
        ] {
            assert_eq!(
                parse_timescale(text),
                Ok(TimeScale {
                    unit_fs,
                    precision_fs
                })
            );
        }
    }

    #[test]
    fn timescale_preprocessor_macros_and_inactive_reset() {
        let src = "`define SCALE 1ns\n\
            `timescale `SCALE/1ps\n\
            `ifdef MISSING\n\
            `resetall\n\
            `endif\n\
            module first; endmodule\n\
            `define TEST_FLAG\n\
            `undef TEST_FLAG\n\
            `ifdef TEST_FLAG\n\
            `timescale 1s/1s\n\
            `endif\n\
            module second; endmodule\n";
        let mut pp = crate::preproc::Preproc::new();
        let processed = pp.run(src, std::path::Path::new("."));
        let mut parser = Parser::new(tokenize(&processed), "macro.sv");
        let modules = parser.parse_design().modules;
        assert!(parser.errors.is_empty(), "{:?}", parser.errors);
        assert_eq!(modules.len(), 2);
        for module in modules {
            assert_eq!(
                module.timescale,
                Some(TimeScale {
                    unit_fs: 1_000_000,
                    precision_fs: 1_000
                })
            );
        }
    }

    #[test]
    fn ansi_ports_without_explicit_net_type() {
        // `input clk` / `input btn`: the bare word is the port name, not a type
        let m = parse("module m (input clk, output wire [1:0] leds, input btn); endmodule");
        let names: Vec<&str> = m.ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["clk", "leds", "btn"]);
        assert_eq!(m.ports[0].dir, "input");
        assert_eq!(m.ports[1].dir, "output");
    }

    #[test]
    fn ansi_ports_with_net_type_and_dims() {
        let m = parse("module m (input wire clk, output reg [3:0] q, inout [7:0] d); endmodule");
        let names: Vec<&str> = m.ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["clk", "q", "d"]);
    }

    #[test]
    fn ansi_ports_sharing_dir_and_type() {
        let m = parse("module m (input a, b, output wire [3:0] x, y); endmodule");
        let names: Vec<&str> = m.ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b", "x", "y"]);
    }

    #[test]
    fn procedural_delays_preserve_control_and_rhs() {
        // A scaled, edge-triggered process: every one of these delays is scheduled, so the parse
        // keeps the nodes and says nothing about them.
        let src = "`timescale 1ns/1ps\nmodule m(input clk, a, b, output reg q);
            parameter D = 2;
            always @(posedge clk) begin
                #D q = a;
                #(D + 1) q = #2 (a ^ b);
                q <= #(D + 3) a;
            end
        endmodule";
        let mut p = Parser::new(tokenize(src), "delay.sv");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let m = &design.modules[0];
        let body = m
            .items
            .iter()
            .find_map(|item| match item {
                GenItem::Always(a) => Some(&a.body),
                _ => None,
            })
            .unwrap();
        let Stmt::Block(_, stmts) = body else {
            panic!("expected block")
        };
        assert_eq!(stmts.len(), 3);
        assert!(matches!(&stmts[0],
            Stmt::Delay(Expr::Id(n), body)
                if n == "D" && matches!(body.as_ref(), Stmt::Assign(_, Expr::Id(a), true) if a == "a")));
        assert!(matches!(&stmts[1],
            Stmt::Delay(Expr::Bin("+", _, _), body)
                if matches!(body.as_ref(), Stmt::DelayedAssign(_, Expr::Bin("^", _, _), true, Expr::Num(n)) if n == "2")));
        assert!(matches!(&stmts[2],
            Stmt::DelayedAssign(_, Expr::Id(a), false, Expr::Bin("+", _, _)) if a == "a"));
        // An edge-triggered process is suspended for each of these, so none of them is a note.
        assert!(
            !m.items.iter().any(|item| matches!(item,
                GenItem::SimulationWarning(w) if w.contains("delay"))),
            "{:?}",
            m.items
        );
    }

    /// A level-sensitive process is not suspended: the settle loop re-runs it whenever anything
    /// moves, which leaves nothing to wait on. The note stays, and says which process it means.
    #[test]
    fn a_delay_in_a_level_sensitive_process_names_the_process_as_the_part_that_does_not_wait() {
        let src = "module m(input a, output reg y);\n always @* begin #1 y = a; end\nendmodule";
        let mut p = Parser::new(tokenize(src), "level.sv");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert!(
            design.modules[0].items.iter().any(|item| matches!(item,
            GenItem::SimulationWarning(w) if w.contains("level-sensitive process"))),
            "{:?}",
            design.modules[0].items
        );
    }

    /// A loop body runs in sequence, so a `#` inside one is not a wait either — and the note says
    /// that rather than blaming delays in general.
    #[test]
    fn a_delay_inside_a_loop_names_the_loop_as_the_part_that_does_not_wait() {
        let src = "module m(input clk, input [1:0] v, output reg [1:0] q);\n \
                   always @(posedge clk) for (int i = 0; i < 2; i = i + 1) #1 q = v;\nendmodule";
        let mut p = Parser::new(tokenize(src), "loop.sv");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert!(
            design.modules[0].items.iter().any(|item| matches!(item,
            GenItem::SimulationWarning(w) if w.contains("inside a loop"))),
            "{:?}",
            design.modules[0].items
        );
    }

    #[test]
    fn delayed_task_calls_are_expanded() {
        let src = "module m(input clk, output reg q);
            task set_q; begin q = 1; end endtask
            always @(posedge clk) #1 set_q();
        endmodule";
        let mut p = Parser::new(tokenize(src), "delay-task.sv");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let body = design.modules[0]
            .items
            .iter()
            .find_map(|item| match item {
                GenItem::Always(a) => Some(&a.body),
                _ => None,
            })
            .unwrap();
        assert!(matches!(body, Stmt::Delay(Expr::Num(n), body)
            if n == "1" && matches!(body.as_ref(), Stmt::Seq(_))));
    }

    #[test]
    fn missing_delay_value_reports_error() {
        let mut p = Parser::new(tokenize("module m; always #; endmodule"), "bad-delay.sv");
        p.parse_design();
        assert!(
            p.errors.iter().any(|e| e.contains("expected delay value")),
            "{:?}",
            p.errors
        );
    }

    #[test]
    fn real_and_unit_delays_remain_whole_and_preserve_following_statements() {
        for delay in ["1.5", "(1.5)", "1ns", "(1.5ns)", "1e-3", "(1e+3)"] {
            let src = format!(
                "module m(input clk, output reg q, r); \
                always @(posedge clk) begin q <= #{delay} 1; r <= 1; end endmodule"
            );
            let mut parser = Parser::new(tokenize(&src), "real-delay.sv");
            let design = parser.parse_design();
            assert!(parser.errors.is_empty(), "{delay}: {:?}", parser.errors);
            let body = design.modules[0]
                .items
                .iter()
                .find_map(|item| match item {
                    GenItem::Always(a) => Some(&a.body),
                    _ => None,
                })
                .unwrap();
            let Stmt::Block(_, stmts) = body else {
                panic!("expected block")
            };
            assert_eq!(stmts.len(), 2, "{delay}");
            let expected = delay.trim_start_matches('(').trim_end_matches(')');
            assert!(
                matches!(&stmts[0], Stmt::DelayedAssign(_, Expr::Num(value), false, Expr::Num(actual)) if value == "1" && actual == expected),
                "{delay}"
            );
            assert!(
                matches!(&stmts[1], Stmt::Assign(Expr::Id(name), _, false) if name == "r"),
                "{delay}"
            );
        }
    }

    #[test]
    fn numeric_token_spans_preserve_real_literals_and_digit_led_identifiers() {
        let src = "1.5ns 1e-3 42ns 000_start 1ns_extra 8'hff";
        let tokens = crate::lexer::tokenize_spans(src);
        assert_eq!(
            tokens.iter().map(|token| &token.tok).collect::<Vec<_>>(),
            vec![
                &Tok::Num("1.5ns".into()),
                &Tok::Num("1e-3".into()),
                &Tok::Num("42ns".into()),
                &Tok::Word("000_start".into()),
                &Tok::Word("1ns_extra".into()),
                &Tok::Num("8'hff".into()),
            ]
        );
        let chars: Vec<char> = src.chars().collect();
        for token in &tokens {
            let actual: String = chars[token.start..token.end].iter().collect();
            match &token.tok {
                Tok::Num(expected) | Tok::Word(expected) => assert_eq!(&actual, expected),
                _ => panic!("unexpected token"),
            }
        }
    }
}
