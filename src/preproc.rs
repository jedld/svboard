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
        }
    }

    pub fn add_include_dir(&mut self, d: impl AsRef<Path>) {
        self.include_dirs.push(d.as_ref().to_path_buf());
    }

    pub fn run(&mut self, src: &str, base_dir: &Path) -> String {
        let mut out = String::new();
        if self.depth == 0 {
            if let Some(timescale) = &self.timescale {
                out.push_str(timescale);
                out.push('\n');
            }
        }
        // conditional stack: (taking_this_branch, any_branch_taken_so_far)
        let mut stack: Vec<(bool, bool)> = Vec::new();
        let active = |stack: &Vec<(bool, bool)>| stack.iter().all(|(a, _)| *a);
        for raw in src.lines() {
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
                                    self.depth += 1;
                                    let inc = self.run(&txt, p.parent().unwrap_or(base_dir));
                                    self.depth -= 1;
                                    out.push_str(&inc);
                                    out.push('\n');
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
                    }
                    "endif" => {
                        stack.pop();
                    }
                    "timescale" if active(&stack) => {
                        let directive = format!("`timescale{}", self.expand(&t["`timescale".len()..]));
                        self.timescale = Some(directive.clone());
                        out.push_str(&directive);
                    }
                    "resetall" if active(&stack) => {
                        self.timescale = None;
                        out.push_str(raw);
                    }
                    // ignored-but-valid directives
                    "default_nettype" | "celldefine"
                    | "endcelldefine" | "ifdef_unused" => {}
                    _ => {
                        if active(&stack) && self.macros.contains_key(&word) {
                            out.push_str(&self.expand(raw));
                        }
                    }
                }
                out.push('\n'); // preserve line count
                continue;
            }
            if !active(&stack) {
                out.push('\n');
                continue;
            }
            let expanded = self.expand(raw);
            out.push_str(&expanded);
            out.push('\n');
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
