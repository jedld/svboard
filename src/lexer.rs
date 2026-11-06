// SystemVerilog lexer (synthesizable subset + tolerant of testbench constructs)
#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Word(String),
    Num(String),
    P(&'static str),
    Directive(String),
}

/// A token plus the half-open char range `[start, end)` it occupies in the
/// source. Used by the editor's syntax diagnostics to place error markers
/// back onto the text; the parser keeps the spans alongside its token stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Spanned {
    pub tok: Tok,
    pub start: usize,
    pub end: usize,
}

const POPS: &[&str] = &[
    "<<=", ">>=", ">>>", "===", "!==", "==", "!=", "&&", "||", "<<", ">>", "~^", "^~", "+:", "-:",
    "::", "++", "--", "+=", "-=", "*=", "/=", "|=", "&=", "^=", "<=", ">=", "~&", "~|", "{", "}",
    "(", ")", "[", "]", ",", ";", ":", ".", "+", "-", "*", "/", "%", "&", "|", "^", "~", "!", "?",
    "=", "<", ">", "#", "@", "'",
];

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}
fn is_word_cont(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Tokenize `src` (positions discarded).
pub fn tokenize(src: &str) -> Vec<Tok> {
    tokenize_spans(src).into_iter().map(|s| s.tok).collect()
}

/// Tokenize `src`, keeping each token's char range so callers (editor
/// diagnostics) can map parse errors back onto the source text.
pub fn tokenize_spans(src: &str) -> Vec<Spanned> {
    let b: Vec<char> = src.chars().collect();
    let mut i = 0usize;
    let mut out: Vec<Spanned> = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < b.len() && b[i + 1] == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < b.len() && b[i + 1] == '*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            continue;
        }
        if c == '`' {
            let start = i;
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            let directive: String = b[start..i].iter().collect();
            let name = directive[1..].split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next().unwrap_or("");
            if name == "timescale" || name == "resetall" {
                out.push(Spanned { tok: Tok::Directive(directive), start, end: i });
            }
            continue;
        }
        if is_word_start(c) {
            let s = i;
            while i < b.len() && is_word_cont(b[i]) {
                i += 1;
            }
            out.push(Spanned {
                tok: Tok::Word(b[s..i].iter().collect()),
                start: s,
                end: i,
            });
            continue;
        }
        if c.is_ascii_digit() {
            // A digit-led word like `000_start` is not a number: tolerate it as
            // an identifier (strict tools reject it, but the design is clear).
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == '_') {
                j += 1;
            }
            let mut end = j;
            let mut non_integer = false;
            if end + 1 < b.len() && b[end] == '.' && b[end + 1].is_ascii_digit() {
                non_integer = true;
                end += 1;
                while end < b.len() && (b[end].is_ascii_digit() || b[end] == '_') {
                    end += 1;
                }
            }
            if end < b.len() && matches!(b[end], 'e' | 'E') {
                let mut exponent = end + 1;
                if exponent < b.len() && matches!(b[exponent], '+' | '-') {
                    exponent += 1;
                }
                let start = exponent;
                while exponent < b.len() && (b[exponent].is_ascii_digit() || b[exponent] == '_') {
                    exponent += 1;
                }
                if exponent > start {
                    non_integer = true;
                    end = exponent;
                }
            }
            for unit in ["ms", "us", "ns", "ps", "fs", "s"] {
                let chars: Vec<char> = unit.chars().collect();
                if b[end..].starts_with(&chars)
                    && (end + chars.len() == b.len() || !is_word_cont(b[end + chars.len()]))
                {
                    end += chars.len();
                    non_integer = true;
                    break;
                }
            }
            if non_integer && (end == b.len() || !is_word_cont(b[end])) {
                out.push(Spanned {
                    tok: Tok::Num(b[i..end].iter().collect()),
                    start: i,
                    end,
                });
                i = end;
                continue;
            }
            if j < b.len() && is_word_cont(b[j]) {
                let s = i;
                while i < b.len() && is_word_cont(b[i]) {
                    i += 1;
                }
                out.push(Spanned {
                    tok: Tok::Word(b[s..i].iter().collect()),
                    start: s,
                    end: i,
                });
                continue;
            }
            let s = i;
            while i < b.len() && (b[i].is_ascii_hexdigit() || b[i] == '_') {
                i += 1;
            }
            // sized literal: 8'hFF, 8'shFF (signed) etc.
            if i < b.len() && b[i] == '\'' {
                let nb = if i + 1 < b.len() { b[i + 1] } else { ' ' };
                let sgn = matches!(nb, 's' | 'S');
                let radix_char = if sgn && i + 2 < b.len() {
                    b[i + 2]
                } else {
                    nb
                };
                if matches!(radix_char, 'b' | 'B' | 'o' | 'O' | 'h' | 'H' | 'd' | 'D') {
                    i += if sgn { 3 } else { 2 };
                    while i < b.len()
                        && (b[i].is_ascii_alphanumeric() || b[i] == '_' || b[i] == '?')
                    {
                        i += 1;
                    }
                } else {
                    // digits followed by ' -> could be cast marker; leave ' for punct
                }
            }
            out.push(Spanned {
                tok: Tok::Num(b[s..i].iter().collect()),
                start: s,
                end: i,
            });
            continue;
        }
        if c == '\'' {
            // unsized literal '0 '1 'h.. when not a cast (previous token wasn't an identifier/number/')')
            let prev_is_expr = matches!(
                out.last(),
                Some(Spanned {
                    tok: Tok::Word(_) | Tok::Num(_) | Tok::P(")"),
                    ..
                })
            );
            if !prev_is_expr {
                let nb = if i + 1 < b.len() { b[i + 1] } else { ' ' };
                if matches!(nb, '0' | '1' | 'x' | 'X' | 'z' | 'Z')
                    && !(i + 2 < b.len() && b[i + 2] == '(')
                {
                    let start = i;
                    let mut s = String::new();
                    s.push('\'');
                    s.push(nb.to_ascii_lowercase());
                    i += 2;
                    out.push(Spanned {
                        tok: Tok::Num(s),
                        start,
                        end: i,
                    });
                    continue;
                }
                if matches!(nb, 'h' | 'H' | 'b' | 'B' | 'd' | 'D') {
                    let start = i;
                    let mut s = String::new();
                    s.push('\'');
                    s.push(nb.to_ascii_lowercase());
                    i += 1;
                    while i < b.len()
                        && (b[i].is_ascii_alphanumeric()
                            || b[i] == '_'
                            || b[i] == 'x'
                            || b[i] == 'z')
                    {
                        s.push(if b[i] == '_' { ' ' } else { b[i] });
                        i += 1;
                    }
                    out.push(Spanned {
                        tok: Tok::Num(s.replace(' ', "")),
                        start,
                        end: i,
                    });
                    continue;
                }
            }
            out.push(Spanned {
                tok: Tok::P("'"),
                start: i,
                end: i + 1,
            });
            i += 1;
            continue;
        }
        let mut matched: Option<&'static str> = None;
        for p in POPS {
            if b[i..].starts_with(&p.chars().collect::<Vec<char>>()[..]) {
                matched = Some(p);
                break;
            }
        }
        if let Some(p) = matched {
            out.push(Spanned {
                tok: Tok::P(p),
                start: i,
                end: i + p.chars().count(),
            });
            i += p.chars().count();
            continue;
        }
        // unknown char: skip
        i += 1;
    }
    out
}
