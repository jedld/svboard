// Minimal Verilog preprocessor: `define / `undef / `ifdef-`else-`endif /
// `include, and object- or function-like macro expansion. Enough to read the
// common public-domain Verilog examples (backtick constants, includes).
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Preproc {
    macros: HashMap<String, Macro>,
    include_dirs: Vec<PathBuf>,
    depth: usize,
    timescale: Option<String>,
    /// Line ranges (1-based, inclusive) inside the text returned by the most
    /// recent *top-level* `run` whose lines came from an `` `include `` file
    /// rather than from the requested source itself. Nested includes are
    /// covered because their text is part of the block the top-level frame
    /// splices in.
    included: Vec<(usize, usize)>,
    /// Output line → 1-based line of the requested source that produced it, for
    /// the most recent top-level `run` (`0` for a line the preprocessor itself
    /// injected). One entry per emitted line, so a diagnostic raised in the
    /// preprocessed text can be pointed back at the file on disk.
    line_map: Vec<u32>,
}

#[derive(Clone)]
struct Macro {
    args: Option<Vec<String>>, // Some(...) = function-like
    body: String,
}

impl Preproc {
    pub fn new() -> Self {
        Preproc {
            macros: HashMap::new(),
            include_dirs: Vec::new(),
            depth: 0,
            timescale: None,
            included: Vec::new(),
            line_map: Vec::new(),
        }
    }

    pub fn add_include_dir(&mut self, d: impl AsRef<Path>) {
        self.include_dirs.push(d.as_ref().to_path_buf());
    }

    /// Line ranges of the current run's output that were pulled in by an
    /// `` `include `` (see the `included` field).
    pub fn included_ranges(&self) -> &[(usize, usize)] {
        &self.included
    }

    /// Output line → source line of the requested file (see the `line_map`
    /// field). Empty until a top-level `run` fills it.
    pub fn line_map(&self) -> &[u32] {
        &self.line_map
    }

    pub fn run(&mut self, src: &str, base_dir: &Path) -> String {
        let mut out = String::new();
        let top = self.depth == 0;
        if top {
            self.included.clear();
            self.line_map.clear();
            if let Some(timescale) = &self.timescale {
                out.push_str(timescale);
                out.push('\n');
                self.line_map.push(0); // injected, not from a source line
            }
        }
        // conditional stack: (taking_this_branch, any_branch_taken_so_far)
        let mut stack: Vec<(bool, bool)> = Vec::new();
        let active = |stack: &Vec<(bool, bool)>| stack.iter().all(|(a, _)| *a);
        for (i, raw) in src.lines().enumerate() {
            // every '\n' appended to `out` below must get exactly one line_map
            // entry, or the map stops agreeing with the text it describes
            let srcline = (i + 1) as u32;
            let t = raw.trim_start();
            if t.starts_with('`') {
                let word = directive_word(&t[1..]);
                match word.as_str() {
                    "include" => {
                        if active(&stack) {
                            let path = directive_arg(&t);
                            let p = resolve(&path, base_dir, &self.include_dirs);
                            if let Ok(txt) = std::fs::read_to_string(&p) {
                                if self.depth < 16 {
                                    let top_level = self.depth == 0;
                                    self.depth += 1;
                                    let inc = self.run(&txt, p.parent().unwrap_or(base_dir));
                                    self.depth -= 1;
                                    let start = out.matches('\n').count() + 1;
                                    let lines = inc.matches('\n').count() + 1; // + the blank line
                                    out.push_str(&inc);
                                    out.push('\n');
                                    if top_level {
                                        let end = out.matches('\n').count();
                                        self.included.push((start, end));
                                    }
                                    // blame the `include line itself for the text
                                    // it dragged in — that is the line to open
                                    if top {
                                        for _ in 0..lines {
                                            self.line_map.push(srcline);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    "define" => {
                        if active(&stack) {
                            let rest = t[7..].trim_start(); // after "`define"
                            let (name, body) = split_define(rest);
                            self.macros.insert(name, body);
                        }
                    }
                    "undef" => {
                        if active(&stack) {
                            let name = directive_arg(t);
                            self.macros.remove(&name);
                        }
                    }
                    "ifdef" | "ifndef" => {
                        let name = directive_arg(&t);
                        let is_def = self.macros.contains_key(&name);
                        let take = if word == "ifdef" { is_def } else { !is_def };
                        stack.push((take, take));
                        // Text trailing the directive's argument is ordinary
                        // text and must survive: the lexer never sees the
                        // directive line itself. `/*`ifdef X ... `endif*/`
                        // is how a commented-out block keeps its comment
                        // close, and losing the `*/` swallows the rest of
                        // the file into an unterminated block comment.
                        let after = &t[1 + word.len()..];
                        let after = match after.trim_start().strip_prefix('"') {
                            Some(q) => q.split_once('"').map(|(_, r)| r).unwrap_or(q),
                            None => after
                                .trim_start()
                                .split_once(char::is_whitespace)
                                .map(|(_, r)| r)
                                .unwrap_or(""),
                        };
                        if !after.trim().is_empty() {
                            out.push_str(after);
                        }
                    }
                    "elsif" | "else" if !stack.is_empty() => {
                        let (_, taken) = stack.last_mut().unwrap();
                        let take = if word == "else" {
                            !*taken
                        } else {
                            !*taken && {
                                let name = directive_arg(&t);
                                self.macros.contains_key(&name)
                            }
                        };
                        let top = stack.last_mut().unwrap();
                        top.0 = take;
                        if take {
                            top.1 = true;
                        }
                        // Trailing text survives, as for `ifdef above. For
                        // `elsif the macro-name argument is consumed with the
                        // directive, so it does not leak as a stray token.
                        let after = &t[1 + word.len()..];
                        let after = if word == "elsif" {
                            after
                                .trim_start()
                                .split_once(char::is_whitespace)
                                .map(|(_, r)| r)
                                .unwrap_or("")
                        } else {
                            after
                        };
                        if !after.trim().is_empty() {
                            out.push_str(after);
                        }
                    }
                    "endif" => {
                        stack.pop();
                        // Trailing text survives, as for `ifdef above.
                        let after = &t[1 + word.len()..];
                        if !after.trim().is_empty() {
                            out.push_str(after);
                        }
                    }
                    "timescale" => {
                        if active(&stack) {
                            let directive =
                                format!("`timescale{}", self.expand(&t["`timescale".len()..]));
                            self.timescale = Some(directive.clone());
                            out.push_str(&directive);
                        }
                        // Inactive: the directive is consumed whole; nothing
                        // survives, so its unit/precision pair does not leak
                        // into the token stream as stray literals.
                    }
                    "resetall" => {
                        if active(&stack) {
                            self.timescale = None;
                            out.push_str(raw);
                        }
                    }
                    // ignored-but-valid directives
                    "default_nettype" | "celldefine" | "endcelldefine" | "ifdef_unused" => {
                        // Trailing text survives, as for `ifdef above. For
                        // `default_nettype the nettype name is the directive's
                        // argument and is dropped with it.
                        let after = &t[1 + word.len()..];
                        let after = if word == "default_nettype" {
                            after
                                .trim_start()
                                .split_once(char::is_whitespace)
                                .map(|(_, r)| r)
                                .unwrap_or("")
                        } else {
                            after
                        };
                        if !after.trim().is_empty() {
                            out.push_str(after);
                        }
                    }
                    _ => {
                        if active(&stack) {
                            // The word is a macro reference or a directive the
                            // arms above don't claim. Macro expansion resolves
                            // the references; an unknown one is dropped by
                            // expand, and the rest of the line survives as
                            // ordinary text.
                            out.push_str(&self.expand(raw));
                        }
                        // Inactive: the line is consumed whole; nothing
                        // survives.
                    }
                }
                out.push('\n'); // preserve line count
                if top {
                    self.line_map.push(srcline);
                }
                continue;
            }
            if !active(&stack) {
                out.push('\n');
                if top {
                    self.line_map.push(srcline);
                }
                continue;
            }
            let expanded = self.expand(raw);
            out.push_str(&expanded);
            out.push('\n');
            if top {
                self.line_map.push(srcline);
            }
        }
        out
    }

    // Replace `NAME and `NAME(a,b,...) occurrences. Unknown macros are dropped.
    fn expand(&self, line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let b: Vec<char> = line.chars().collect();
        let mut i = 0usize;
        while i < b.len() {
            let c = b[i];
            if c == '`' {
                // read identifier
                let mut j = i + 1;
                while j < b.len() && (b[j].is_alphanumeric() || b[j] == '_') {
                    j += 1;
                }
                let name: String = b[i + 1..j].iter().collect();
                if name.is_empty() {
                    out.push(c);
                    i += 1;
                    continue;
                }
                match self.macros.get(&name) {
                    Some(m) => {
                        if let Some(args) = &m.args {
                            // gather call args if a '(' follows
                            if j < b.len() && b[j] == '(' {
                                let mut depth = 0usize;
                                let mut k = j;
                                let mut raw_args = String::new();
                                while k < b.len() {
                                    let ch = b[k];
                                    if ch == '(' {
                                        depth += 1;
                                        if depth == 1 {
                                            k += 1;
                                            continue;
                                        }
                                    } else if ch == ')' {
                                        depth -= 1;
                                        if depth == 0 {
                                            break;
                                        }
                                    }
                                    raw_args.push(ch);
                                    k += 1;
                                }
                                let vals: Vec<String> =
                                    raw_args.split(',').map(|s| s.trim().to_string()).collect();
                                let mut body = m.body.clone();
                                for (a, v) in args.iter().zip(vals.iter()) {
                                    body = body.replace(a, v);
                                }
                                // recurse expand the macro body once
                                out.push_str(&self.expand(&body));
                                i = k + 1;
                                continue;
                            }
                        }
                        out.push_str(&self.expand(&m.body));
                        i = j;
                        continue;
                    }
                    None => {
                        // unknown macro: drop it entirely
                        i = j;
                        continue;
                    }
                }
            }
            out.push(c);
            i += 1;
        }
        out
    }
}

/// Module names *declared by the preprocessed text itself*, as opposed to the
/// ones it only mentions because an `` `include `` dragged in another file.
/// `included` comes from `Preproc::included_ranges`. Comment text is skipped,
/// and a `module` keyword landing on an included line never starts a name.
pub fn declared_modules(text: &str, included: &[(usize, usize)]) -> Vec<String> {
    let mut names = Vec::new();
    // (word, line) pairs in source order
    let mut words: Vec<(String, usize)> = Vec::new();
    let mut line = 1usize;
    let b: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut in_block_comment = false;
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if in_block_comment {
            if c == '*' && b.get(i + 1) == Some(&'/') {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && b.get(i + 1) == Some(&'*') {
            in_block_comment = true;
            i += 2;
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_' || b[i] == '$') {
                i += 1;
            }
            words.push((b[start..i].iter().collect(), line));
            continue;
        }
        i += 1;
    }
    let owned = |ln: usize| !included.iter().any(|&(s, e)| ln >= s && ln <= e);
    for (k, (w, ln)) in words.iter().enumerate() {
        if w != "module" && w != "macromodule" || !owned(*ln) {
            continue;
        }
        // the name is the next word, whatever line it landed on
        let Some((name, _)) = words.get(k + 1) else {
            continue;
        };
        if name != "module" && !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

fn directive_word(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            break;
        }
    }
    out
}

// The argument/identifier of a directive line, after the directive word.
fn directive_arg(s: &str) -> String {
    let s = s.trim_start().trim_start_matches('`');
    let w = directive_word(s);
    let rest = s.strip_prefix(w.as_str()).unwrap_or(s).trim();
    rest.split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches('"')
        .to_string()
}

fn split_define(rest: &str) -> (String, Macro) {
    // name, possibly followed immediately by '(' for function-like
    let mut name = String::new();
    let mut idx = 0usize;
    let b: Vec<char> = rest.chars().collect();
    while idx < b.len() && (b[idx].is_alphanumeric() || b[idx] == '_') {
        name.push(b[idx]);
        idx += 1;
    }
    let mut args: Option<Vec<String>> = None;
    let mut body_start = idx;
    if idx < b.len() && b[idx] == '(' {
        // collect until matching ')'
        let mut depth = 0usize;
        let mut k = idx;
        let mut argstr = String::new();
        while k < b.len() {
            let ch = b[k];
            if ch == '(' {
                depth += 1;
                if depth == 1 {
                    k += 1;
                    continue;
                }
            } else if ch == ')' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            argstr.push(ch);
            k += 1;
        }
        args = Some(argstr.split(',').map(|s| s.trim().to_string()).collect());
        body_start = (k + 1).min(b.len());
    }
    let body: String = b[body_start..]
        .iter()
        .collect::<String>()
        .trim()
        .to_string();
    (name, Macro { args, body })
}

fn resolve(path: &str, base_dir: &Path, dirs: &[PathBuf]) -> PathBuf {
    let p = PathBuf::from(path);
    if p.is_absolute() && p.exists() {
        return p;
    }
    let cand = base_dir.join(&p);
    if cand.exists() {
        return cand;
    }
    for d in dirs {
        let c = d.join(&p);
        if c.exists() {
            return c;
        }
    }
    cand
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_modules_skips_comments_and_included_text() {
        let text = "// module in_a_line_comment(a);\n\
                    /* module in_a_block_comment(); */\n\
                    module real (a);\n\
                    endmodule\n\
                    module helper();\n\
                    endmodule\n";
        // the helper block (lines 5-6) arrived through an `include
        assert_eq!(declared_modules(text, &[(5, 6)]), vec!["real".to_string()]);
        assert_eq!(
            declared_modules(text, &[]),
            vec!["real".to_string(), "helper".to_string()]
        );
    }

    /// The ranges a real `include produces cover the whole nested block, so a
    /// declaration in an indirectly included file is not credited to the opener.
    #[test]
    fn include_ranges_follow_nested_files() {
        let dir = std::env::temp_dir().join(format!("svboard-pp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("leaf.v"), "module leaf();\nendmodule\n").unwrap();
        std::fs::write(
            dir.join("mid.v"),
            "`include \"leaf.v\"\nmodule mid();\nendmodule\n",
        )
        .unwrap();
        let mut pp = Preproc::new();
        let text = pp.run("`include \"mid.v\"\nmodule opener();\nendmodule\n", &dir);
        let names = declared_modules(&text, pp.included_ranges());
        assert_eq!(names, vec!["opener".to_string()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
