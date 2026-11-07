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
use crate::{editor, lexer, parser, preproc};

/// One reported problem, placed on a line of the file the user is looking at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diag {
    /// 1-based line in the source file — not in any expanded or processed text.
    pub line: usize,
    pub msg: String,
}

/// Most diagnostics are useful; a file that has lost its way entirely should not
/// bury the UI in hundreds of near-identical rows. Checkers clamp to this.
pub const MAX_DIAGS: usize = 200;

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
        let dir = std::path::Path::new(path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let mut pp = preproc::Preproc::new();
        pp.add_include_dir(dir);
        let pre = pp.run(text, dir);
        let mut p = parser::Parser::with_spans(lexer::tokenize_spans(&pre), path);
        let _ = p.parse_design();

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
            if in_include(pl) {
                None
            } else {
                Some(src)
            }
        };

        let mut out: Vec<Diag> = Vec::new();
        let mut unknown = 0usize;
        for (i, msg) in p.errors.iter().enumerate() {
            let off = p
                .error_spans
                .get(i)
                .map(|s| s.0)
                .unwrap_or(usize::MAX);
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
        out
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
        assert_eq!(check("dut.v", src), vec![], "legal SV flagged: {:?}", check("dut.v", src));
        assert_eq!(check("dut.v", "module m(input a,);\nendmodule\n"), vec![]);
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
        assert_eq!(checker(editor::Lang::Verilog).unwrap().language(), "verilog");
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
            Diag { line: 9, msg: "late".into() },
            Diag { line: 2, msg: "early".into() },
            Diag { line: 2, msg: "early".into() },
            Diag { line: 5, msg: "middle".into() },
        ];
        normalize(&mut d);
        assert_eq!(
            d.iter().map(|x| x.line).collect::<Vec<_>>(),
            vec![2, 5, 9],
            "sorted, without the exact repeat"
        );
        let mut many = (0..(MAX_DIAGS * 3)).map(|i| Diag { line: i, msg: i.to_string() }).collect();
        normalize(&mut many);
        assert_eq!(many.len(), MAX_DIAGS, "a runaway file cannot flood the UI");
    }
}
