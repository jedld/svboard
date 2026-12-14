// SystemVerilog lexer (synthesizable subset + tolerant of testbench constructs)
#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Word(String),
    Num(String),
    /// A string literal, with the escapes already resolved. The text is kept whole
    /// because shredding it was not neutral: `$display("top: K = %0d wrong", k)` lexed
    /// as a `%`, a word `0d`, the word `wrong` and a `:` — which the parser then read as
    /// a task call, another task call and a stray ternary colon. One `"…"` in a testbench
    /// was four diagnostics, all pointing somewhere other than the string.
    Str(String),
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
    "::", "++", "--", "+=", "-=", "*=", "/=", "%=", "|=", "&=", "^=", "<=", ">=", "~&", "~|", "->",
    "{", "}", "(", ")", "[", "]", ",", ";", ":", ".", "+", "-", "**", "*", "/", "%", "&", "|", "^",
    "~", "!", "?", "=", "<", ">", "#", "@", "'",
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
            let name = directive[1..]
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
                .unwrap_or("");
            if name == "timescale" || name == "resetall" {
                out.push(Spanned {
                    tok: Tok::Directive(directive),
                    start,
                    end: i,
                });
            }
            continue;
        }
        if c == '"' {
            let s = i;
            i += 1;
            let mut text = String::new();
            // Verilog strings may span lines, so the scan runs to the closing quote
            // rather than to the end of the line.
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' && i + 1 < b.len() {
                    text.push(match b[i + 1] {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        '0' => '\0',
                        'v' => '\u{0b}',
                        'f' => '\u{0c}',
                        'a' => '\u{07}',
                        '\\' => '\\',
                        '"' => '"',
                        '\'' => '\'',
                        other => other,
                    });
                    i += 2;
                    continue;
                }
                text.push(b[i]);
                i += 1;
            }
            if i < b.len() {
                i += 1; // the closing quote is part of the literal, not of its text
            }
            out.push(Spanned {
                tok: Tok::Str(text),
                start: s,
                end: i,
            });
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
                let radix_char = if sgn && i + 2 < b.len() { b[i + 2] } else { nb };
                if matches!(radix_char, 'b' | 'B' | 'o' | 'O' | 'h' | 'H' | 'd' | 'D') {
                    i += if sgn { 3 } else { 2 };
                    // IEEE 1364 allows whitespace between the base specifier
                    // and the digit run (`3'h 0000_0000`, `{4'b 0001, 32'b 0}`).
                    // Only swallow it when a real digit/unknown follows, so a
                    // stray `4'b` never merges with an unrelated next token.
                    let mut probe = i;
                    while probe < b.len() && (b[probe] == ' ' || b[probe] == '\t') {
                        probe += 1;
                    }
                    if probe < b.len()
                        && probe > i
                        && (b[probe].is_ascii_hexdigit()
                            || matches!(b[probe], 'x' | 'X' | 'z' | 'Z' | '?'))
                    {
                        i = probe;
                    }
                    while i < b.len()
                        && (b[i].is_ascii_alphanumeric() || b[i] == '_' || b[i] == '?')
                    {
                        i += 1;
                    }
                } else {
                    // digits followed by ' -> could be cast marker; leave ' for punct
                }
            }
            // The only whitespace inside this slice is the separator that was
            // deliberately swallowed above; the literal text keeps none of it.
            let text: String = if b[s..i].iter().any(|c| matches!(c, ' ' | '\t')) {
                b[s..i]
                    .iter()
                    .filter(|c| !matches!(c, ' ' | '\t'))
                    .collect()
            } else {
                b[s..i].iter().collect()
            };
            out.push(Spanned {
                tok: Tok::Num(text),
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
                if matches!(nb, 'h' | 'H' | 'b' | 'B' | 'd' | 'D' | 'o' | 'O') {
                    let start = i;
                    let mut s = String::new();
                    s.push('\'');
                    s.push(nb.to_ascii_lowercase());
                    // Step past both the apostrophe and the base letter: the
                    // digit loop below must not re-read the base as a digit.
                    i += 2;
                    // unsized literals may also separate the base from the
                    // digits (`'h ffff`, `'b ??`); `'bx` is the plain form.
                    let mut probe = i;
                    while probe < b.len() && (b[probe] == ' ' || b[probe] == '\t') {
                        probe += 1;
                    }
                    if probe > i
                        && probe < b.len()
                        && (b[probe].is_ascii_hexdigit()
                            || matches!(b[probe], 'x' | 'X' | 'z' | 'Z' | '?'))
                    {
                        i = probe;
                    }
                    while i < b.len()
                        && (b[i].is_ascii_alphanumeric()
                            || b[i] == '_'
                            || b[i] == 'x'
                            || b[i] == 'z'
                            || b[i] == '?')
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

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        tokenize(src)
    }

    /// A testbench message is one token. Shredding it was not harmless: a single
    /// `$display("top: K = %0d wrong", k)` came out as a `%`, a word `0d`, the word
    /// `wrong` and a `:` — which the parser read as an unsupported task call, two more
    /// task calls and a stray ternary colon. One string was four diagnostics, and none
    /// of them said what was actually missing.
    #[test]
    fn a_string_literal_is_one_token() {
        let t = toks(r#"$display("top: K = %0d wrong", k);"#);
        assert_eq!(t[0], Tok::Word("$display".into()));
        assert_eq!(t[1], Tok::P("("));
        assert_eq!(t[2], Tok::Str("top: K = %0d wrong".into()));
        assert_eq!(t[3], Tok::P(","));
        assert_eq!(t[4], Tok::Word("k".into()));
        assert_eq!(t[5], Tok::P(")"));
        assert_eq!(t[6], Tok::P(";"));
    }

    /// The escapes mean what they mean, once, at lexing time — so a `\n` in a message is
    /// one newline in the printed line rather than two characters to be dealt with later.
    #[test]
    fn a_strings_escapes_are_resolved_when_it_is_lexed() {
        let t = toks(r#""tab	here\nnew \"q\" back\\"" "#);
        assert_eq!(t[0], Tok::Str("tab\there\nnew \"q\" back\\".into()));
    }

    /// Verilog strings may run across lines, so the scan goes to the closing quote and
    /// not to the end of the line.
    #[test]
    fn a_string_may_span_lines() {
        let t = toks("\"first\nsecond\" ;");
        assert_eq!(t[0], Tok::Str("first\nsecond".into()));
        assert_eq!(t[1], Tok::P(";"));
    }

    #[test]
    fn unsized_based_literals_keep_their_digits() {
        // The base letter is part of the literal, not a digit: `'hFF` must not
        // lex as `'hh` followed by `FF`.
        assert_eq!(
            toks("x = 'hFF;"),
            vec![
                Tok::Word("x".into()),
                Tok::P("="),
                Tok::Num("'hFF".into()),
                Tok::P(";")
            ]
        );
        assert_eq!(
            toks("x = 'b01xz;"),
            vec![
                Tok::Word("x".into()),
                Tok::P("="),
                Tok::Num("'b01xz".into()),
                Tok::P(";")
            ]
        );
        assert_eq!(
            toks("x = 'd42;"),
            vec![
                Tok::Word("x".into()),
                Tok::P("="),
                Tok::Num("'d42".into()),
                Tok::P(";")
            ]
        );
    }

    #[test]
    fn whitespace_between_base_and_digits_is_one_literal() {
        // IEEE 1364 allows `32'h 0000_0000` and `{4'b 0001, 32'b 0}`.
        assert_eq!(
            toks("x = 32'h 0000_0000;").len(),
            4,
            "a spaced sized literal must stay a single token"
        );
        assert_eq!(toks("x = 'h ff;")[2], Tok::Num("'hff".into()));
        let t = toks("x = 4'b 0001;");
        assert_eq!(t[2], Tok::Num("4'b0001".into()), "{t:?}");
    }

    #[test]
    fn a_stray_base_does_not_swallow_the_next_token() {
        // `4'b` with nothing after it stays two tokens; only a real digit run
        // is joined across the space.
        let t = toks("x = 4'b ;");
        assert_eq!(t[2], Tok::Num("4'b".into()));
        assert_eq!(t[3], Tok::P(";"));
    }

    #[test]
    fn signed_and_unsized_forms_survive() {
        assert_eq!(toks("x = 8'shFF;")[2], Tok::Num("8'shFF".into()));
        assert_eq!(toks("x = '0;")[2], Tok::Num("'0".into()));
        assert_eq!(toks("x = 'x;")[2], Tok::Num("'x".into()));
    }
}
