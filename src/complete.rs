//! Completion for the HDL editor — the cheap, non-AI kind.
//!
//! There is no model here, only two questions answered honestly from text the
//! editor already has: *what word is being typed* and *what names exist*. The
//! names come from three places, each already indexed for other reasons —
//! the buffer itself, the declaration index of the file (`index::FileIndex`),
//! and the cross-file project index (`index::ProjectIndex`). The one piece of
//! real analysis is a one-statement lookback that decides *which* names are
//! relevant at the caret: inside `mod inst (…` the useful list is that module's
//! ports, everywhere else it is words, symbols and keywords.
//!
//! Everything here is pure: a caret, a buffer, and lists in; a caret, a buffer,
//! and lists out. The popup itself lives in `editor::show`, like the clipboard
//! menu — the buffer is edited in shown coordinates and reaches the real text
//! through the fold write-back, exactly as a typed character does.

/// What kind of name an item is. The popup dims this as the row's detail so a
/// module is never mistaken for a keyword that happens to share its prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Src {
    Keyword,
    Word,
    Module,
    Port,
    Param,
}

/// One completion candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// What the popup lists.
    pub label: String,
    /// The dim suffix beside the label: `module`, `port of DFlipFlop`, …
    pub detail: String,
    /// The text that replaces the typed prefix.
    pub insert: String,
    /// Chars back from the end of `insert` where the caret lands. `0` puts it
    /// after the text; `1` puts it inside the `()` of a `.name()` port.
    pub caret_back: usize,
    /// Optional char range *within `insert`* to preselect, so accepting an
    /// instance snippet leaves `inst` highlighted and typing renames it.
    pub preselect: Option<(usize, usize)>,
    pub src: Src,
}

/// The completion context at a caret.
#[derive(Clone, Debug, PartialEq)]
pub struct Ctx {
    pub mode: Mode,
    /// char index in the shown buffer where the typed prefix starts
    pub prefix_start: usize,
    pub prefix: String,
    /// Ports mode: the module whose ports `(... )` is connecting.
    pub module: String,
    /// Ports mode: port names already connected, `(.clk(clk)` — offered again
    /// by nobody who wants to connect a port twice by accident.
    pub used: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Typing an identifier: offer words, symbols, modules, keywords.
    Word,
    /// Inside `mod inst (`: offer that module's ports and parameters.
    Ports,
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// One word backwards from `i` (exclusive): returns (start, word), or none when
/// `i` is not immediately preceded by a word.
fn word_before(b: &[char], i: usize) -> Option<(usize, String)> {
    if i == 0 || !word_char(b[i - 1]) {
        return None;
    }
    let mut s = i - 1;
    while s > 0 && word_char(b[s - 1]) {
        s -= 1;
    }
    Some((s, b[s..i].iter().collect()))
}

/// What the caret is doing in `buf` (shown buffer, shown char offsets).
///
/// Two contexts are recognised, and only those:
///
/// - **Ports**: the caret sits inside a parenthesised connection list whose
///   statement begins `module instance (` (also `module #(` for parameter
///   overrides). The lookback walks back at most `LOOKBACK` chars, stopping at
///   the statement boundaries `;` and `)`.
/// - **Word**: the caret is at the end of (or inside) an identifier. A name
///   glued after a `.` is a hierarchical reference — completing that means
///   understanding the object before the dot, which is not cheap, so it is
///   left alone rather than guessed at.
pub fn context(buf: &str, caret: usize) -> Option<Ctx> {
    const LOOKBACK: usize = 2000;
    let b: Vec<char> = buf.chars().collect();
    let caret = caret.min(b.len());

    // prefix = the identifier characters immediately before the caret
    let (prefix_start, prefix) = word_before(&b, caret).unwrap_or((caret, String::new()));

    // ---- Ports: innermost `(` still open on this statement, named by a module
    let lo = caret.saturating_sub(LOOKBACK);
    let mut depth = 0i32;
    let mut open: Option<usize> = None;
    for i in (lo..caret).rev() {
        match b[i] {
            ')' => depth += 1,
            '(' => {
                if depth == 0 {
                    open = Some(i);
                    break;
                }
                depth -= 1;
            }
            ';' => break,
            _ => {}
        }
    }
    if let Some(p) = open {
        // Two names before the `(`: `module instance (`. The names may be
        // glued to the paren (`ff0(`) or spaced (`ff0 (`), so skip whitespace
        // before reading them. The `mod (` header form — one name — is a
        // declaration, not a connection. `module #(` puts a `#` where the
        // instance would be.
        let mut j = p;
        while j > lo && b[j - 1].is_whitespace() {
            j -= 1;
        }
        let w1 = word_before(&b, j);
        let mut j = w1.as_ref().map_or(j, |(s, _)| *s);
        while j > lo && b[j - 1].is_whitespace() {
            j -= 1;
        }
        let module = if w1.is_none() && j > lo && b[j - 1] == '#' {
            // `module #(` — parameter override list
            j -= 1;
            while j > lo && b[j - 1].is_whitespace() {
                j -= 1;
            }
            word_before(&b, j).map(|(_, w)| w)
        } else if let Some((_, w)) = &w1 {
            word_before(&b, j)
                .map(|(_, m)| m)
                .or_else(|| Some(w.clone())) // `mod (` is a header: see below
        } else {
            None
        };
        // `mod (…` with nothing between: a module header's port list. Reject:
        // w1 is the module itself, not an instance.
        let header = w1.is_some() && module.as_deref() == w1.as_ref().map(|(_, w)| w.as_str());
        if let Some(m) = module.filter(|_| !header) {
            // ports already connected inside this list, up to the name being
            // typed now — a half-typed `.c` is the prefix, not a used port
            let used_end = if prefix_start > p && b[prefix_start - 1] == '.' {
                prefix_start - 1
            } else {
                caret
            };
            let mut used: Vec<String> = Vec::new();
            let mut k = p + 1;
            while k < caret.min(used_end) {
                if b[k] == '.' {
                    if let Some((_, w)) = word_before_at(&b, k + 1) {
                        used.push(w);
                        k += 1;
                        while k < caret && word_char(b[k]) {
                            k += 1;
                        }
                        continue;
                    }
                }
                k += 1;
            }
            return Some(Ctx {
                mode: Mode::Ports,
                // the insert carries its own dot: swallow one already typed,
                // so accepting `.d` replaces `.d` rather than making `..d()`
                prefix_start: if prefix_start > p && b[prefix_start - 1] == '.' {
                    prefix_start - 1
                } else {
                    prefix_start
                },
                prefix,
                module: m,
                used,
            });
        }
    }

    // ---- Word: an identifier under/just before the caret, but not a `.name`
    if prefix.is_empty() {
        return None;
    }
    if prefix_start > 0 && b[prefix_start - 1] == '.' {
        return None; // hierarchical reference — not cheaply knowable
    }
    Some(Ctx {
        mode: Mode::Word,
        prefix_start,
        prefix,
        module: String::new(),
        used: Vec::new(),
    })
}

/// Word starting exactly at `i` (used to read the name after a dot forward).
fn word_before_at(b: &[char], i: usize) -> Option<(usize, String)> {
    if i >= b.len() || !word_char(b[i]) {
        return None;
    }
    let mut e = i;
    while e < b.len() && word_char(b[e]) {
        e += 1;
    }
    Some((i, b[i..e].iter().collect()))
}

/// Case-insensitive prefix test. Verilog names are case-sensitive and matching
/// keeps that — but *starting* a name does not depend on the case you happened
/// to type first, and `FF` should find `Fifo` as readily as `fifo` finds `full`.
fn starts(prefix: &str, w: &str) -> bool {
    w.to_lowercase().starts_with(&prefix.to_lowercase())
}

/// Items for **Word** mode: this file's declarations first (a name already
/// declared nearby is the name you meant), then modules from anywhere the
/// project index has seen, then plain words of the buffer, then keywords.
/// Deduplicated by label; the prefix itself and empty short noise are out.
pub fn word_items(
    prefix: &str,
    defs: &[(String, String, Src)], // (name, detail, Word|Module) — this file's declarations
    modules: &[String],
    words: &[String],
    keywords: &[&str],
    max: usize,
) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut push = |label: String, detail: String, src: Src| {
        if label.len() < 2 || label == prefix || seen.contains(&label) {
            return;
        }
        if !starts(prefix, &label) {
            return;
        }
        seen.push(label.clone());
        // Accept a module and you instantiate it: `name inst ()` with `inst`
        // preselected (type to rename) and the caret parked inside the parens,
        // where the port context is about to ask for one.
        let (insert, caret_back, preselect) = if src == Src::Module {
            let sel_start = label.chars().count() + 1;
            (
                format!("{label} inst ()"),
                1,
                Some((sel_start, sel_start + "inst".chars().count())),
            )
        } else {
            (label.clone(), 0, None)
        };
        out.push(Item {
            label,
            detail,
            insert,
            caret_back,
            preselect,
            src,
        });
    };
    for (name, detail, src) in defs {
        push(name.clone(), detail.clone(), *src);
    }
    for m in modules {
        push(m.clone(), "module".into(), Src::Module);
    }
    for w in words {
        push(w.clone(), "word".into(), Src::Word);
    }
    for k in keywords {
        push((*k).to_string(), "keyword".into(), Src::Keyword);
    }
    out.truncate(max);
    out
}

/// Items for **Ports** mode: the instance's unconnected ports and parameters,
/// each inserting `.name()` with the caret between the parens — accept one and
/// the next port list is already open in front of you.
pub fn port_items(
    module: &str,
    decls: &[(String, Src)], // (name, Port|Param), source order
    used: &[String],
    prefix: &str,
    max: usize,
) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for (name, kind) in decls {
        if used.iter().any(|u| u == name) {
            continue;
        }
        if !starts(prefix, name) {
            continue;
        }
        out.push(Item {
            label: name.clone(),
            detail: format!(
                "{} of {}",
                if *kind == Src::Param { "param" } else { "port" },
                module
            ),
            insert: format!(".{}()", name),
            caret_back: 1, // between the parens
            preselect: None,
            src: *kind,
        });
        if out.len() >= max {
            break;
        }
    }
    out
}

/// Apply one accepted item: replace `buf[start..caret)` with the insert and
/// report the new caret (and the preselection range, if any) as char offsets
/// into the **new** text. Pure, so the accept path is testable without a window.
pub fn apply(buf: &str, start: usize, caret: usize, item: &Item) -> (String, usize, usize) {
    let b: Vec<char> = buf.chars().collect();
    let (start, caret) = (start.min(b.len()), caret.min(b.len()));
    let ins: Vec<char> = item.insert.chars().collect();
    let mut nb: Vec<char> = Vec::with_capacity(b.len() + ins.len());
    nb.extend_from_slice(&b[..start]);
    nb.extend_from_slice(&ins);
    nb.extend_from_slice(&b[caret..]);
    let end = start + ins.len();
    let (anchor, caretp) = match item.preselect {
        Some((s, e)) => (start + s, start + e),
        None => (
            end - item.caret_back.min(ins.len()),
            end - item.caret_back.min(ins.len()),
        ),
    };
    (nb.into_iter().collect(), anchor, caretp)
}

/// Distinct words of a buffer, first-occurrence order, capped so a giant file
/// cannot make completion a per-frame scan of everything.
pub fn buffer_words(buf: &str, max_words: usize) -> Vec<String> {
    let cap = 512 * 1024; // do not complete from a buffer this big
    if buf.len() > cap {
        return Vec::new();
    }
    let b: Vec<char> = buf.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if word_char(b[i]) {
            let s = i;
            while i < b.len() && word_char(b[i]) {
                i += 1;
            }
            let w: String = b[s..i].iter().collect();
            if w.len() >= 2 && !out.contains(&w) {
                out.push(w);
                if out.len() >= max_words {
                    break;
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_word_gets_word_context() {
        let src = "wire cou";
        let c = context(src, src.len()).unwrap();
        assert_eq!(c.mode, Mode::Word);
        assert_eq!(c.prefix, "cou");
        assert_eq!(c.prefix_start, 5);
    }

    #[test]
    fn a_hierarchical_name_is_not_completed() {
        let src = "assign x = dut.st";
        assert!(context(src, src.len()).is_none());
    }

    #[test]
    fn an_instatement_finds_the_module_and_the_used_ports() {
        let src = "DFlipFlop ff0 (.clk(clk), .";
        let c = context(src, src.len()).unwrap();
        assert_eq!(c.mode, Mode::Ports);
        assert_eq!(c.module, "DFlipFlop");
        assert_eq!(c.used, vec!["clk".to_string()]);
    }

    #[test]
    fn a_port_list_spreading_over_lines_is_still_one_statement() {
        let src = "counter c (\n\t.up(up),\n\t";
        let c = context(src, src.len()).unwrap();
        assert_eq!(c.mode, Mode::Ports);
        assert_eq!(c.module, "counter");
        assert_eq!(c.used, vec!["up".to_string()]);
    }

    #[test]
    fn a_parameter_override_list_counts_too() {
        let src = "buf #(.WI";
        let c = context(src, src.len()).unwrap();
        assert_eq!(c.mode, Mode::Ports);
        assert_eq!(c.module, "buf");
        assert_eq!(c.prefix, "WI");
    }

    #[test]
    fn a_module_header_port_list_is_not_offered_as_a_connection() {
        let src = "module cou";
        let c = context(src, src.len()).unwrap();
        assert_eq!(c.mode, Mode::Word); // completing the module's own name
        // `mod (` — one name before the paren is a header, not a connection,
        // and the caret has no prefix there: nothing is offered.
        let hdr = "mod (";
        assert!(context(hdr, hdr.len()).is_none());
    }

    #[test]
    fn a_statement_boundary_ends_the_lookback() {
        // the previous statement mentioned a module; this one is plain
        let src = "mod a (.x(x)); assign co";
        let c = context(src, src.len()).unwrap();
        assert_eq!(c.mode, Mode::Word);
        assert_eq!(c.prefix, "co");
    }

    #[test]
    fn items_rank_definitions_then_modules_then_words_then_keywords() {
        let items = word_items(
            "co",
            &[("count".into(), "signal".into(), Src::Word)],
            &["core".into()],
            &["count".into(), "comp".into()],
            &["configure"],
            50,
        );
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["count", "core", "comp", "configure"]); // dedup: count once
        assert_eq!(items[0].src, Src::Word);
        assert_eq!(items[0].detail, "signal");
        assert_eq!(items[1].src, Src::Module);
        assert_eq!(items[3].src, Src::Keyword);
    }

    #[test]
    fn a_module_item_instantiates_with_the_instance_name_preselected() {
        let items = word_items("cou", &[], &["counter".into()], &[], &[], 50);
        let it = &items[0];
        assert_eq!(it.insert, "counter inst ()");
        assert_eq!(it.caret_back, 1);
        assert_eq!(it.preselect, Some((8, 12))); // "inst"
    }

    #[test]
    fn ports_insert_connected_forms_and_skip_ones_already_used() {
        let items = port_items(
            "DFF",
            &[
                ("clk".into(), Src::Port),
                ("d".into(), Src::Port),
                ("Q".into(), Src::Port),
                ("W".into(), Src::Param),
            ],
            &["clk".into()],
            "",
            50,
        );
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["d", "Q", "W"]);
        assert_eq!(items[0].insert, ".d()");
        assert_eq!(items[0].caret_back, 1);
    }

    #[test]
    fn applying_a_port_completion_puts_the_caret_between_the_parens() {
        let it = Item {
            label: "clk".into(),
            detail: String::new(),
            insert: ".clk()".into(),
            caret_back: 1,
            preselect: None,
            src: Src::Port,
        };
        // caret right after the `(`: the insert lands whole, caret inside `()`
        let (text, a, c) = apply("DFF f (", 7, 7, &it);
        assert_eq!(text, "DFF f (.clk()");
        assert_eq!((a, c), (12, 12)); // between ( and )
        // a typed `.c` is replaced whole — the insert carries its own dot
        let (text, _, _) = apply("DFF f (.c", 7, 9, &it);
        assert_eq!(text, "DFF f (.clk()");
    }

    #[test]
    fn applying_a_module_snippet_selects_the_instance_name() {
        let it = Item {
            label: "counter".into(),
            detail: "module".into(),
            insert: "counter inst ()".into(),
            caret_back: 1,
            preselect: Some((8, 12)),
            src: Src::Module,
        };
        let (text, a, c) = apply("\n", 0, 0, &it);
        assert_eq!(text, "counter inst ()\n");
        assert_eq!((a, c), (8, 12)); // "inst" selected
    }

    #[test]
    fn buffer_words_dedupes_and_caps() {
        let w = buffer_words("wire a; wire a; cou", 10);
        assert!(w.contains(&"wire".to_string()));
        assert!(w.contains(&"cou".to_string()));
        assert!(!w.contains(&"a".to_string())); // single chars are noise
        assert_eq!(w.iter().filter(|s| *s == "wire").count(), 1);
        assert_eq!(buffer_words("x", 10), Vec::<String>::new()); // 1 char out
    }
}
