// SystemVerilog lexer (synthesizable subset + tolerant of testbench constructs)
#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Word(String),
    Num(String),
    P(&'static str),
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

pub fn tokenize(src: &str) -> Vec<Tok> {
    let b: Vec<char> = src.chars().collect();
    let mut i = 0usize;
    let mut out: Vec<Tok> = Vec::new();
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
            // directive: skip to end of line
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if is_word_start(c) {
            let s = i;
            while i < b.len() && is_word_cont(b[i]) {
                i += 1;
            }
            out.push(Tok::Word(b[s..i].iter().collect()));
            continue;
        }
        if c.is_ascii_digit() {
            // A digit-led word like `000_start` is not a number: tolerate it as
            // an identifier (strict tools reject it, but the design is clear).
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == '_') {
                j += 1;
            }
            if j < b.len() && is_word_cont(b[j]) {
                let s = i;
                while i < b.len() && is_word_cont(b[i]) {
                    i += 1;
                }
                out.push(Tok::Word(b[s..i].iter().collect()));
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
            out.push(Tok::Num(b[s..i].iter().collect()));
            continue;
        }
        if c == '\'' {
            // unsized literal '0 '1 'h.. when not a cast (previous token wasn't an identifier/number/')')
            let prev_is_expr = matches!(
                out.last(),
                Some(Tok::Word(_)) | Some(Tok::Num(_)) | Some(Tok::P(")"))
            );
            if !prev_is_expr {
                let nb = if i + 1 < b.len() { b[i + 1] } else { ' ' };
                if matches!(nb, '0' | '1' | 'x' | 'X' | 'z' | 'Z')
                    && !(i + 2 < b.len() && b[i + 2] == '(')
                {
                    let mut s = String::new();
                    s.push('\'');
                    s.push(nb.to_ascii_lowercase());
                    i += 2;
                    out.push(Tok::Num(s));
                    continue;
                }
                if matches!(nb, 'h' | 'H' | 'b' | 'B' | 'd' | 'D') {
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
                    out.push(Tok::Num(s.replace(' ', "")));
                    continue;
                }
            }
            out.push(Tok::P("'"));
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
            out.push(Tok::P(p));
            i += p.chars().count();
            continue;
        }
        // unknown char: skip
        i += 1;
    }
    out
}
