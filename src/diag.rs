// Syntax diagnostics: run whatever front end svboard has for a file's language
// and put each reported problem back on a line of the file the editor is
// showing. The editor squiggles those lines, the circuit-board view lists them,
// and `--check` prints them.
//
// Two things are deliberately kept apart:
//
//   * `Diag` — the reporting type, which knows nothing about any language;
//   * `Checker` — the analysis, one implementation per language, picked from the
//     file's `editor::Lang` by `checker()`.
//
// That split is the extension point. Supporting a new language (Tcl, an .FDC
// constraint file, TOML) means writing a `Checker` — usually a few dozen lines
// living next to whatever parsing that language already has — and adding one
// line to `checker()` below. The editor, the board overlay and `--check` all go
// through `check()`, so they pick it up with no further change. `pytb`'s Python
// checker is the worked example: Python has no Verilog-style parser here, so it
// registers a structural one instead.
use crate::{ast::GenItem, editor, lexer, parser, preproc};

/// One reported problem, placed on a line of the file the user is looking at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diag {
    /// 1-based line in the source file — not in any expanded or processed text.
    pub line: usize,
    pub msg: String,
}

/// What one file looks like once its diagnostics are in hand — the Explorer's whole
/// vocabulary, and deliberately three words: clean, something approximated, broken.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Flag {
    /// Nothing to report.
    #[default]
    Clean,
    /// It read, but svboard dropped or approximated something in it.
    Warn,
    /// It did not read.
    Bad,
}

/// Errors outrank notes: a file that cannot be parsed is the one to find first, whatever
/// else it also does.
pub fn flag_of(rep: &Report) -> Flag {
    if !rep.errors.is_empty() {
        Flag::Bad
    } else if !rep.notes.is_empty() {
        Flag::Warn
    } else {
        Flag::Clean
    }
}

/// Most diagnostics are useful; a file that has lost its way entirely should not
/// bury the UI in hundreds of near-identical rows. Checkers clamp to this.
pub const MAX_DIAGS: usize = 200;

/// What a front end says about a file, split by what it costs.
///
/// The split matters because the two want saying in different voices: an error means the
/// file cannot be read as it stands, a note means it was read and something in it had to
/// be dropped or approximated. A red row and an amber row mean those two things; merging
/// them would make a file that merely uses a `#delay` look as broken as one with a
/// missing `endmodule`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The file could not be read as written.
    pub errors: Vec<Diag>,
    /// It was read, and something in it has no behaviour here.
    pub notes: Vec<Diag>,
}

/// What a language's front end can say about a file.
pub trait Checker {
    /// Language name, for messages and tests ("verilog", "python").
    fn language(&self) -> &'static str;

    /// Problems in `text`, by line, oldest first, capped at `MAX_DIAGS` (use
    /// `normalize`). `path` says which file this is — its directory is where a
    /// Verilog `` `include `` is resolved from, and is otherwise ignorable.
    ///
    /// A checker that pulls in other files is responsible for blaming *its own*
    /// lines for problems found in them: the editor can only squiggle the file it
    /// is showing, and a line number from some other file would be misleading.
    fn check(&self, path: &str, text: &str) -> Vec<Diag>;

    /// `check`, plus what the front end had to drop or approximate. A language whose
    /// front end has nothing to approximate — Python is checked for syntax only — keeps
    /// the default and costs nothing.
    fn report(&self, path: &str, text: &str) -> Report {
        Report {
            errors: self.check(path, text),
            notes: Vec::new(),
        }
    }
}

static VERILOG: VerilogChecker = VerilogChecker;

/// The analysis for a language — registering a checker is one line here.
pub fn checker(lang: editor::Lang) -> Option<&'static dyn Checker> {
    match lang {
        editor::Lang::Verilog => Some(&VERILOG),
        editor::Lang::Python => Some(&crate::pytb::SyntaxChecker),
        editor::Lang::Plain => None,
    }
}

/// Languages svboard reports syntax problems for. `checker()` is the source of
/// truth, so this cannot drift from it.
pub fn supported() -> Vec<&'static str> {
    let mut out = Vec::new();
    for lang in [
        editor::Lang::Verilog,
        editor::Lang::Python,
        editor::Lang::Plain,
    ] {
        if let Some(c) = checker(lang) {
            out.push(c.language());
        }
    }
    out
}

/// Analyze `text` with the checker for `path`'s language, keeping errors and notes
/// apart. The Explorer tints a file by this; the editor squiggles only `errors`.
pub fn report(path: &str, text: &str) -> Report {
    match checker(editor::lang_of(path)) {
        Some(c) => c.report(path, text),
        None => Report::default(),
    }
}

/// Analyze `text` with the checker for `path`'s language. Empty for a language
/// svboard has no checker for — that is a gap in `checker()`, never an error.
pub fn check(path: &str, text: &str) -> Vec<Diag> {
    match checker(editor::lang_of(path)) {
        Some(c) => c.check(path, text),
        None => Vec::new(),
    }
}

/// Sort, merge exact repeats, clamp. Shared so every language's report reaches
/// the UI in the same shape.
pub(crate) fn normalize(diags: &mut Vec<Diag>) {
    diags.sort_by_key(|d| d.line);
    diags.dedup_by(|a, b| a.line == b.line && a.msg == b.msg);
    diags.truncate(MAX_DIAGS);
}

/// Char offsets of each line's start, for turning a char offset into a line.
/// `line_starts(s)[0] == 0`, and a `'\n'` belongs to the line it ends.
pub(crate) fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (n, c) in text.chars().enumerate() {
        if c == '\n' {
            starts.push(n + 1);
        }
    }
    starts
}

/// (start, end) char offsets of a 1-based line — what the editor selects to put
/// the cursor on a diagnostic. The newline is left out: selecting it parks the
/// caret on the next line, which reads as though the wrong line were marked.
pub fn line_range(text: &str, line: usize) -> (usize, usize) {
    let starts = line_starts(text);
    let i = line.saturating_sub(1).min(starts.len() - 1);
    let b = *starts.get(i + 1).unwrap_or(&text.chars().count());
    let e = if b > starts[i] && text.chars().nth(b - 1) == Some('\n') {
        b - 1
    } else {
        b
    };
    (starts[i], e)
}

// ------------------------------------------------------------------ Verilog

/// Verilog and SystemVerilog: the same front end the elaborator uses, so a
/// squiggle means exactly "svboard cannot build this" rather than what some
/// third-party linter thinks.
///
/// `` `include `` files are expanded first, because a macro or a type defined in a
/// header would otherwise read as a syntax error in the including file. A problem
/// found inside included text is blamed on the `` `include `` line that pulled it
/// in — that is the line the reader can act on in *this* file.
struct VerilogChecker;

impl Checker for VerilogChecker {
    fn language(&self) -> &'static str {
        "verilog"
    }

    fn check(&self, path: &str, text: &str) -> Vec<Diag> {
        self.report(path, text).errors
    }

    fn report(&self, path: &str, text: &str) -> Report {
        let dir = std::path::Path::new(path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let mut pp = preproc::Preproc::new();
        pp.add_include_dir(dir);
        let pre = pp.run(text, dir);
        let mut p = parser::Parser::with_spans(lexer::tokenize_spans(&pre), path);
        let design = p.parse_design();

        // The parser's error spans are char offsets in the *preprocessed* text.
        let starts = line_starts(&pre);
        let pre_line = |off: usize| -> usize {
            match starts.binary_search(&off) {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            }
        };
        // Lines the preprocessor took from an `` `include `` are the only ones a
        // source line of this file cannot be recovered from.
        let included = pp.included_ranges();
        let in_include = |line: usize| included.iter().any(|(a, b)| line >= *a && line <= *b);
        let map = pp.line_map();
        let owner = |pl: usize| -> Option<usize> {
            let src = map.get(pl).copied()? as usize;
            if in_include(pl) { None } else { Some(src) }
        };

        let mut out: Vec<Diag> = Vec::new();
        let mut unknown = 0usize;
        for (i, msg) in p.errors.iter().enumerate() {
            let off = p.error_spans.get(i).map(|s| s.0).unwrap_or(usize::MAX);
            if off == usize::MAX {
                // no span: the front end could not say where — guess from the
                // first token it complained about, which is what "unexpected"
                // errors mean
                unknown += 1;
                if unknown > 3 {
                    continue;
                }
                out.push(Diag {
                    line: 1,
                    msg: msg.clone(),
                });
                continue;
            }
            let pl = pre_line(off);
            // Which line of *this* file to blame, and whether the text the parser
            // tripped on is ours or came from an `` `include ``.
            let (mut line, msg, ours) = match owner(pl) {
                Some(src) => (src, msg.clone(), true),
                None => {
                    let src = map.get(pl).copied().unwrap_or(1) as usize;
                    (
                        src,
                        format!("cannot parse what `{src} pulls in: {msg}"),
                        false,
                    )
                }
            };
            line = line.max(1);
            // The parser marks the token it tripped on, which is usually a token
            // past what the user has to type. Move the mark to where the hand
            // actually goes: a missing ';' belongs on the statement above, and a
            // module with no `endmodule` is fixed at its header. Only for our own
            // lines — for included text the neighbouring lines belong to a file
            // this editor is not showing.
            if ours {
                if msg.starts_with("expected ';'") && token_opens_line(pl, off, &pre, &starts) {
                    line = line.saturating_sub(1).max(1);
                } else if let Some(name) = unclosed_module(&msg) {
                    line = module_header(text, &name, line).unwrap_or(line);
                }
            }
            out.push(Diag { line, msg });
        }
        normalize(&mut out);
        // What the front end read but could not give behaviour to. These are notes, not
        // errors: the file is well formed, the cycle-based engine is the one without
        // room for a `#delay` or an `@(edge)`. They reach the design as
        // `GenItem::SimulationWarning`, which is where the elaborator sees them too — the
        // same note, said the same way in both places. They carry no line for the reason
        // the parser's own position-free notes do not, so they sit on line 1, where a row
        // in the Explorer or the board's list can still name the file they came from.
        let noted = |items: &[GenItem]| -> Vec<String> {
            items
                .iter()
                .filter_map(|it| match it {
                    GenItem::SimulationWarning(m) => Some(m.clone()),
                    _ => None,
                })
                .collect()
        };
        let mut warned: Vec<String> = design
            .modules
            .iter()
            .flat_map(|m| noted(&m.items))
            .chain(design.packages.iter().flat_map(|p| noted(&p.items)))
            .collect();
        let mut notes: Vec<Diag> = warned.drain(..).map(|m| Diag { line: 1, msg: m }).collect();
        normalize(&mut notes);
        Report { errors: out, notes }
    }
}

/// True when `off` is the first non-space thing on preprocessed line `pl`: the
/// construct the parser wanted ended on the line above, so that — not the token
/// it stopped at — is the line to mark for a missing `;`.
fn token_opens_line(pl: usize, off: usize, pre: &str, starts: &[usize]) -> bool {
    let i = pl.min(starts.len().saturating_sub(1));
    let a = starts[i];
    let b = off.min(pre.len());
    a <= b && pre[a..b].chars().all(|c| c.is_whitespace())
}

/// Which module an "expected 'endmodule'" error says was left open.
fn unclosed_module(msg: &str) -> Option<String> {
    if !msg.starts_with("expected 'endmodule'") {
        return None;
    }
    // "expected 'endmodule' to close module 'm' near ...": the name is the third
    // quoted word
    Some(msg.split('\'').nth(3)?.to_string())
}

/// The line of `name`'s `module` header, searching up from `from` — an unclosed
/// module is fixed at its header, not where the file ran out.
fn module_header(text: &str, name: &str, from: usize) -> Option<usize> {
    for l in (1..=from).rev() {
        let (s, e) = line_range(text, l);
        let t = text[s..e].trim_start();
        let rest = match t
            .strip_prefix("module ")
            .or_else(|| t.strip_prefix("macromodule "))
        {
            Some(r) => r,
            None => continue,
        };
        let word: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
            .collect();
        if word == name {
            return Some(l);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_semicolon_is_placed_on_the_statement_that_needs_it() {
        let src = "module m(input a);\n  wire w\nendmodule\n";
        let d = check("dut.v", src);
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].line, 2, "not the 'endmodule' it tripped over: {d:?}");
        assert!(d[0].msg.contains(';'), "{:?}", d[0].msg);
    }

    /// A `//` comment that runs past the end of a line -- common when a file is pasted out
    /// of a document -- can swallow the statement and the `end` that closes a `begin`. The
    /// old report said the module was never closed, on line 1, and invented a call to a task
    /// named `endcase`. Both blamed everything except the line that needs editing.
    #[test]
    fn an_unclosed_block_is_placed_on_the_block_not_on_the_end_of_the_file() {
        let src = "module mux_case(\n\
                    input [1:0] sel,\n\
                    input a, b,\n\
                    output reg y\n\
                 );\n\
                    always @(*) begin\n\
                        case (sel)\n\
                            2'b00: begin   // note   y = a;             end\n\
                            2'b01: y = b;\n\
                        endcase\n\
                    end\n\
                 endmodule\n";
        let rep = report("dut.sv", src);
        assert!(
            rep.errors
                .iter()
                .any(|d| d.line > 1 && d.msg.contains("never closed by 'end'")),
            "a block that never got its `end` is named, inside the body where it is \
             missing, and not as a module problem on line 1: {:?}",
            rep.errors
        );
        assert!(
            rep.errors
                .iter()
                .any(|d| d.line >= 8 && d.msg.contains("endcase")),
            "the `endcase` that closes nothing is the clue to where the block went: {:?}",
            rep.errors
        );
        assert!(
            !rep.errors.iter().any(|d| d.msg.contains("endmodule")),
            "a module left open by an unclosed block is the same mistake counted again: {:?}",
            rep.errors
        );
        assert!(
            !rep.errors.iter().any(|d| d.msg.contains("task call"))
                && !rep.notes.iter().any(|d| d.msg.contains("task call")),
            "a keyword is never a call to a task named after it: errors {:?} notes {:?}",
            rep.errors,
            rep.notes
        );
    }

    #[test]
    fn a_closer_with_nothing_to_close_says_so() {
        let src = "module m(input a, output reg y);\n\
                    always @(*) begin\n\
                        y = a;\n\
                        endcase\n\
                    end\n\
                 endmodule\n";
        let rep = report("dut.sv", src);
        assert!(
            rep.errors
                .iter()
                .any(|d| d.line == 4 && d.msg.contains("endcase")),
            "an `endcase` with no `case` open is a syntax problem on line 4: {:?}",
            rep.errors
        );
    }

    #[test]
    fn an_unclosed_module_is_placed_on_its_header() {
        let d = check("dut.v", "module m(input a);\n  wire w;\n");
        assert!(
            d.iter().any(|x| x.line == 1 && x.msg.contains("endmodule")),
            "the header is where a missing endmodule is fixed: {d:?}"
        );
    }

    #[test]
    fn a_header_macro_expands_so_only_the_real_mistake_is_reported() {
        let dir = std::env::temp_dir().join(format!("svdiag_h_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("defs.vh"), "`define W 4\n").unwrap();
        let path = dir.join("top.v");
        let src = "`include \"defs.vh\"\nmodule t(input a);\n  wire [W-1:0] q\nendmodule\n";
        std::fs::write(&path, src).unwrap();
        let d = check(path.to_str().unwrap(), src);
        assert_eq!(d.len(), 1, "`W` is not a syntax error: {d:?}");
        assert_eq!(d[0].line, 3, "expected the `wire` line, got {d:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_problem_inside_an_include_is_blamed_on_the_include_line() {
        let dir = std::env::temp_dir().join(format!("svdiag_i_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("bad.v"),
            "module b(input a);\n  assign q = ~;\nendmodule\n",
        )
        .unwrap();
        let path = dir.join("top.v");
        let src = "// comment\n`include \"bad.v\"\nmodule t;\nendmodule\n";
        std::fs::write(&path, src).unwrap();
        let d = check(path.to_str().unwrap(), src);
        assert!(
            d.iter()
                .any(|x| x.line == 2 && x.msg.starts_with("cannot parse what")),
            "the include line should carry the message: {d:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_clean_design_has_no_diagnostics() {
        let src = "module m(input a, output q);\n  assign q = ~a;\nendmodule\n";
        assert_eq!(check("dut.v", src), vec![]);
    }

    #[test]
    fn valid_port_lists_are_not_flagged() {
        // a trailing comma and a port list broken over lines are both legal:
        // squiggling them would teach people to distrust the squiggles
        let src = "module m(\n  input a,\n  input b\n);\n  wire w;\nendmodule\n";
        assert_eq!(
            check("dut.v", src),
            vec![],
            "legal SV flagged: {:?}",
            check("dut.v", src)
        );
        assert_eq!(check("dut.v", "module m(input a,);\nendmodule\n"), vec![]);
    }

    /// The two halves of what the front end says are kept apart, because the Explorer
    /// paints them apart: red for a file that cannot be read, amber for one it read and
    /// had to approximate something in.
    #[test]
    fn a_note_is_not_reported_as_an_error() {
        let broken = report("m.v", "module m(input a);\n  assign a = ;\nendmodule\n");
        assert!(!broken.errors.is_empty(), "{broken:?}");
        assert_eq!(flag_of(&broken), Flag::Bad);

        // legal syntax whose behaviour svboard does not have: a note, not an error
        let approx = report(
            "m.v",
            "module m(input clk);\n  reg q;\n  task sync;\n    @(negedge clk) q = 1'b1;\n  endtask\nendmodule\n",
        );
        assert!(approx.errors.is_empty(), "{:?}", approx.errors);
        assert!(
            !approx.notes.is_empty(),
            "the event control should be noted"
        );
        assert_eq!(flag_of(&approx), Flag::Warn);

        // and a file with both is the one to hunt down first
        let both = report(
            "m.v",
            "module m(input clk, input a);\n  reg q;\n  task sync;\n    @(negedge clk) q = 1'b1;\n  endtask\n  assign a = ;\nendmodule\n",
        );
        assert!(!both.errors.is_empty() && !both.notes.is_empty());
        assert_eq!(flag_of(&both), Flag::Bad, "errors outrank notes");

        // `check` stays what it always was: the errors half, nothing else. Every
        // existing caller — the editor's squiggles, the board's list — depends on that.
        assert_eq!(
            check(
                "m.v",
                "module m(input clk);\n  reg q;\n  task sync;\n    @(negedge clk) q = 1'b1;\n  endtask\nendmodule\n"
            ),
            vec![]
        );
        assert_eq!(report("m.v", "module m; endmodule\n"), Report::default());
        // a language with nothing to approximate leaves the notes empty
        assert_eq!(report("t.py", "def wait():\n  return 1\n").notes, vec![]);
    }

    #[test]
    fn line_range_selects_one_source_line() {
        let (s, e) = line_range("abc\ndefg\nhi", 2);
        assert_eq!((&"abc\ndefg\nhi"[s..e]), "defg", "not the newline after it");
        let (s2, e2) = line_range("abc", 9);
        assert_eq!((s2, e2), (0, 3));
    }

    // --- the extension point itself -----------------------------------------

    #[test]
    fn every_language_is_dispatched_or_declared_unsupported() {
        // implementing a Checker is not enough; it has to be reachable through
        // `checker()`, which is the only registration the UI ever consults
        assert_eq!(
            checker(editor::Lang::Verilog).unwrap().language(),
            "verilog"
        );
        assert_eq!(checker(editor::Lang::Python).unwrap().language(), "python");
        assert!(checker(editor::Lang::Plain).is_none());
        assert_eq!(supported(), vec!["verilog", "python"]);
    }

    #[test]
    fn check_dispatches_on_the_file_name() {
        // Python is checked by the Python checker, not the Verilog one: this file
        // would be gibberish Verilog, and it has no syntax problem as Python.
        assert_eq!(check("tb.py", "def wait():\n  return 1\n"), vec![]);
        // and a Python mistake is not reported as a Verilog error
        let d = check("tb.py", "def wait()\n  return 1\n");
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].line, 1, "{d:?}");
        // a language with no checker reports nothing rather than guessing
        assert_eq!(check("notes.txt", "definitely (( not ( parseable"), vec![]);
    }

    #[test]
    fn normalize_orders_and_clamps_any_language_report() {
        let mut d = vec![
            Diag {
                line: 9,
                msg: "late".into(),
            },
            Diag {
                line: 2,
                msg: "early".into(),
            },
            Diag {
                line: 2,
                msg: "early".into(),
            },
            Diag {
                line: 5,
                msg: "middle".into(),
            },
        ];
        normalize(&mut d);
        assert_eq!(
            d.iter().map(|x| x.line).collect::<Vec<_>>(),
            vec![2, 5, 9],
            "sorted, without the exact repeat"
        );
        let mut many = (0..(MAX_DIAGS * 3))
            .map(|i| Diag {
                line: i,
                msg: i.to_string(),
            })
            .collect();
        normalize(&mut many);
        assert_eq!(many.len(), MAX_DIAGS, "a runaway file cannot flood the UI");
    }
}
