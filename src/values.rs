//! What a value in an edit box says, and how it changes when the person asks
//! for a different representation.
//!
//! [`crate::waves::Fmt`] already decides how a **read-out** is drawn — padded to
//! the signal's width, prefixed with the bit count so the width is never a
//! guess. This module is the editing side of that same choice: re-writing what
//! is in the box into the newly picked base, keeping the result parseable,
//! grouping long digit runs so an 8-bit value is not a wall of ones, and saying
//! out loud when the number that was typed does not fit the signal instead of
//! quietly dropping its top bits.
use crate::logic4::Bit;
use crate::waves::{Fmt, signed_of, unsigned_of};

/// Parse a value of any width: `0x..`, `0b..`, `0o..`, `W'h..` / `'b..` / `'d..`,
/// or (possibly negative) decimal. `_` separators are ignored. The result is
/// truncated / zero-extended to `w` bits.
pub fn parse(s: &str, w: usize) -> Result<Vec<bool>, String> {
    let s: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_')
        .collect();
    if s.is_empty() {
        return Err("empty value".into());
    }
    let (neg, body) = match s.strip_prefix('-') {
        Some(r) => (true, r.to_string()),
        None => (false, s.clone()),
    };
    let lower = body.to_lowercase();
    let (radix, digits): (u32, String) = if let Some(i) = lower.find('\'') {
        let rest = &lower[i + 1..];
        let rest = rest.strip_prefix('s').unwrap_or(rest);
        match rest.chars().next() {
            Some('h') => (16, rest[1..].to_string()),
            Some('b') => (2, rest[1..].to_string()),
            Some('o') => (8, rest[1..].to_string()),
            Some('d') => (10, rest[1..].to_string()),
            _ => return Err("bad base (use h, b, o or d)".into()),
        }
    } else if let Some(h) = lower.strip_prefix("0x") {
        (16, h.to_string())
    } else if let Some(b) = lower.strip_prefix("0b") {
        (2, b.to_string())
    } else if let Some(o) = lower.strip_prefix("0o") {
        (8, o.to_string())
    } else {
        (10, lower)
    };
    if digits.is_empty() {
        return Err("no digits".into());
    }
    let mut bits: Vec<bool> = Vec::new();
    if radix == 10 {
        let mut limbs: Vec<u32> = vec![0];
        for c in digits.chars() {
            let d = c
                .to_digit(10)
                .ok_or_else(|| format!("invalid digit '{c}'"))?;
            let mut carry = d as u64;
            for l in limbs.iter_mut() {
                let v = *l as u64 * 10 + carry;
                *l = v as u32;
                carry = v >> 32;
            }
            if carry > 0 {
                limbs.push(carry as u32);
            }
        }
        for l in &limbs {
            for k in 0..32 {
                bits.push((l >> k) & 1 == 1);
            }
        }
    } else {
        let per = match radix {
            16 => 4,
            8 => 3,
            _ => 1,
        };
        for c in digits.chars().rev() {
            let d = c
                .to_digit(radix)
                .ok_or_else(|| format!("invalid digit '{c}'"))?;
            for k in 0..per {
                bits.push((d >> k) & 1 == 1);
            }
        }
    }
    bits.resize(w.max(1), false);
    if neg {
        let mut carry = true;
        for b in bits.iter_mut() {
            let inv = !*b;
            *b = inv ^ carry;
            carry = inv && carry;
        }
    }
    Ok(bits)
}

/// Group the digit run of a rendered literal in fours, counting from the least
/// significant end, so `8'b00001010` reads as `8'b0000_1010`. Only runs long
/// enough to need help get it; four digits stay four digits. The `_` is not
/// decoration — [`parse`] ignores it, so the grouped text is still a value.
fn space(raw: &str) -> String {
    let Some(i) = raw.find('\'') else {
        return raw.to_string();
    };
    let (prefix, rest) = raw.split_at(i + 1);
    // the base letter, and the `s` of a signed literal (`4'sb1010`), stay with
    // the prefix: only the digits get separators
    let mut chars = rest.chars();
    let mut base = String::new();
    if let Some(c) = chars.next() {
        base.push(c);
    }
    if chars.clone().next() == Some('s') {
        base.push('s');
        chars.next();
    }
    let digits: Vec<char> = chars.filter(|c| *c != '_').collect();
    if digits.len() <= 4 {
        return raw.to_string();
    }
    // groups of four counting from the least significant end, so they line up
    // with nibbles in hex rather than with arbitrary chunks of the string
    let rev: Vec<char> = digits.iter().rev().copied().collect();
    let mut groups: Vec<String> = rev.chunks(4).map(|c| c.iter().rev().collect()).collect();
    groups.reverse();
    format!("{prefix}{base}{}", groups.join("_"))
}

/// The value `bits` as text that can go straight back into the box: the base's
/// usual shape, padded to `w` bits, digit runs grouped for reading.
pub fn edit_text(fmt: Fmt, w: usize, signed: bool, bits: &[Bit]) -> String {
    let unknown = bits.iter().any(|b| matches!(b, Bit::X | Bit::Z));
    match fmt {
        // Decimal has no digit for `x`, and the renderer's answer for a half-known
        // value is a number built out of invented zeros. In an **edit box** that is
        // worse than a display-only lie: whatever shows there is what Apply will
        // drive, so `x` would quietly become 0. Binary can say what decimal
        // cannot, so decimal falls back to it — same reasoning `fmt_hex` already
        // uses for its own read-out.
        Fmt::Dec | Fmt::Signed if unknown => space(&Fmt::Bin.render_bits(w, signed, bits)),
        // A bare decimal (or a negative one) is what a reader wants, and what
        // `parse` takes back; padding digits would invent leading zeros that mean
        // nothing in base ten.
        Fmt::Dec | Fmt::Signed | Fmt::Ascii => fmt.render_bits(w, signed, bits),
        fmt => space(&fmt.render_bits(w, signed, bits)),
    }
}

/// What re-writing a typed value into another representation produced.
#[derive(Clone, Debug, PartialEq)]
pub struct Rewritten {
    /// The text to put in the box. Unchanged when the conversion could not be
    /// done — a click never eats something half-typed.
    pub text: String,
    /// What the new text could not say, in words: the number that was typed does
    /// not fit in `w` bits, or was not a value at all. `None` when the
    /// conversion was exact.
    pub note: Option<String>,
}

/// Re-write `text` as the same value in base `to`.
///
/// The value converted is the one in the **box**, not the one on the wire: what
/// the person had typed is what gets re-written, so changing base half-way
/// through entering a 16-bit mask does not throw the half away. An empty box is
/// left empty for the caller to fill with the live value.
pub fn rewrite(text: &str, w: usize, signed: bool, to: Fmt) -> Rewritten {
    let t = text.trim();
    if t.is_empty() {
        return Rewritten {
            text: String::new(),
            note: None,
        };
    }
    let bits = match parse(t, w) {
        Ok(b) => b,
        Err(e) => {
            return Rewritten {
                text: text.to_string(),
                note: Some(format!("not a value: {e}")),
            };
        }
    };
    if to == Fmt::Ascii {
        // The characters ascii shows are not something `parse` can read back, so
        // it stays a way to *look* at a value, never a way to type one.
        return Rewritten {
            text: text.to_string(),
            note: Some("ascii is for reading, not typing: type hex, binary or decimal".into()),
        };
    }
    let note = match truncation(t, w) {
        Some(n) => Some(n),
        _ if w > 1 && bits[w - 1] && matches!(to, Fmt::Dec | Fmt::Signed) => {
            // signed vs unsigned *is* a question about the top bit, so when the
            // two readings differ, say what they are
            let u = unsigned_of(&to_bits(&bits));
            let s = signed_of(&to_bits(&bits));
            Some(format!(
                "the top bit is set: read signed this is {s}, read unsigned {u}"
            ))
        }
        _ => None,
    };
    Rewritten {
        text: edit_text(to, w, signed, &to_bits(&bits)),
        note,
    }
}

/// Whether `text` needs more than `w` bits, in words — the difference between a
/// value and a truncation, which no panel should be quiet about. A negative
/// number may carry as many leading ones as it likes, because that is what sign
/// extension is, so the bits above `w` are checked against the sign rather than
/// against zero; but a negative whose kept top bit is 0 has lost its sign, and
/// -129 in 8 bits reads back as +127, which is not the number that was written.
pub fn truncation(text: &str, w: usize) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || w == 0 {
        return None;
    }
    let bits = parse(t, w).ok()?;
    let negative = t.starts_with('-');
    let wide = parse(t, w + 128).ok()?;
    if !wide.iter().skip(w).any(|&b| b != negative) && !(negative && !bits[w - 1]) {
        return None;
    }
    Some(format!(
        "{t} does not fit in {w} bit{}: only {} is kept — everything above bit {} is dropped",
        if w == 1 { "" } else { "s" },
        unsigned_of(&to_bits(&bits)),
        w - 1
    ))
}

fn to_bits(bits: &[bool]) -> Vec<Bit> {
    bits.iter()
        .map(|&b| if b { Bit::One } else { Bit::Zero })
        .collect()
}

/// Every base the value panels offer. `Auto` is in the list because it is the
/// default and has to be reachable again.
pub const EDITABLE: [Fmt; 7] = Fmt::ALL;

/// The bases that can also be **typed**: a value written in one of them reads
/// back as a value. `Ascii` is not among them — the characters it shows are not
/// something [`parse`] accepts — so an editor that writes into a signal does not
/// offer it, and choosing it for a read-out leaves the edit box alone.
pub const TYPEABLE: [Fmt; 6] = [
    Fmt::Auto,
    Fmt::Bin,
    Fmt::Oct,
    Fmt::Dec,
    Fmt::Signed,
    Fmt::Hex,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn bits_of(hex: &str, w: usize) -> Vec<Bit> {
        to_bits(&parse(hex, w).unwrap())
    }

    #[test]
    fn a_switch_of_base_carries_the_typed_number_across_not_the_wire_value() {
        // what was typed is what gets converted
        let r = rewrite("10", 8, false, Fmt::Hex);
        assert_eq!(r.text, "8'h0a", "padded to the width: {r:?}");
        assert!(r.note.is_none());
        let r = rewrite(&r.text, 8, false, Fmt::Bin);
        assert_eq!(r.text, "8'b0000_1010");
        let r = rewrite(&r.text, 8, false, Fmt::Dec);
        assert_eq!(r.text, "10");
        // an underscore the grouping inserted is not a typo, it parses
        let r = rewrite(&r.text, 8, false, Fmt::Hex);
        assert_eq!(r.text, "8'h0a");
    }

    #[test]
    fn wide_values_are_padded_and_grouped_where_the_digits_start_to_blur() {
        assert_eq!(
            edit_text(Fmt::Bin, 12, false, &bits_of("0xF0", 12)),
            "12'b0000_1111_0000"
        );
        assert_eq!(edit_text(Fmt::Bin, 4, false, &bits_of("0xA", 4)), "4'b1010");
        assert_eq!(
            edit_text(Fmt::Hex, 40, false, &bits_of("0xDEADBEEF", 40)),
            "40'h00_dead_beef",
            "padded to ten digits, then grouped in fours"
        );
        // a 4-digit run stays ungrouped, 5 needs the separator
        assert_eq!(
            edit_text(Fmt::Hex, 16, false, &bits_of("0xABCD", 16)),
            "16'habcd"
        );
        assert_eq!(
            edit_text(Fmt::Hex, 20, false, &bits_of("0xABCDE", 20)),
            "20'ha_bcde"
        );
        assert_eq!(
            edit_text(Fmt::Oct, 9, false, &bits_of("0o777", 9)),
            "9'o777"
        );
    }

    #[test]
    fn the_msb_is_what_signed_and_unsigned_disagree_about_and_saying_so_is_the_point() {
        // 4'b1111: same eleven... same four bits, two readings
        assert_eq!(edit_text(Fmt::Signed, 4, false, &bits_of("0xF", 4)), "-1");
        assert_eq!(edit_text(Fmt::Dec, 4, false, &bits_of("0xF", 4)), "15");
        // switching to one of them tells you the other reading, because that
        // disagreement is the whole of two's complement
        // bare digits are decimal, so spell the four bits the way a Verilog
        // literal spells them
        let r = rewrite("4'b1111", 4, false, Fmt::Signed);
        assert_eq!(r.text, "-1");
        assert_eq!(
            r.note.as_deref(),
            Some("the top bit is set: read signed this is -1, read unsigned 15")
        );
        // and a negative number typed back in lands on the same bits
        let back = rewrite("-1", 4, true, Fmt::Hex);
        assert_eq!(back.text, "4'hf");
        assert!(
            back.note.is_none(),
            "a negative that fits is not a warning: {:?}",
            back.note
        );
    }

    #[test]
    fn a_number_wider_than_the_signal_is_reported_not_quietly_cut() {
        let r = rewrite("300", 8, false, Fmt::Hex);
        assert_eq!(r.text, "8'h2c", "44 = 300 mod 256");
        assert_eq!(
            r.note.as_deref(),
            Some("300 does not fit in 8 bits: only 44 is kept — everything above bit 7 is dropped")
        );
        // 255 fits, exactly: no note
        let r = rewrite("255", 8, false, Fmt::Hex);
        assert_eq!(r.text, "8'hff");
        assert!(r.note.is_none());
        // and -1 in 8 bits is 8'hFF, not a truncation
        let r = rewrite("-1", 8, false, Fmt::Hex);
        assert_eq!(r.text, "8'hff");
        assert!(
            r.note.is_none(),
            "a negative that fits is not a truncation: {:?}",
            r.note
        );
        // -200 does not fit in 8 bits, but its sign extension alone is not a warning
        let r = rewrite("-129", 8, false, Fmt::Hex);
        assert!(r.note.is_some(), "-129 needs 9 bits");
    }

    #[test]
    fn text_that_is_not_a_value_is_left_for_the_person_to_finish() {
        let r = rewrite("0x1", 8, false, Fmt::Bin);
        assert_eq!(r.text, "8'b0000_0001");
        let r = rewrite("0x", 8, false, Fmt::Bin);
        assert_eq!(r.text, "0x", "half-typed: untouched");
        assert_eq!(r.note.as_deref(), Some("not a value: no digits"));
        // an empty box is the caller's business (fill it with the live value)
        let r = rewrite("   ", 8, false, Fmt::Hex);
        assert_eq!(r.text, "");
        assert!(r.note.is_none());
        // ascii reads values, it does not accept them
        let r = rewrite("8'h41", 8, false, Fmt::Ascii);
        assert_eq!(r.text, "8'h41");
        assert!(r.note.is_some());
    }

    /// No base gets to invent a zero for a bit nobody drove: in an edit box what
    /// shows is what Apply writes, so an `x` rendered as `0` would drive the
    /// signal by being looked at.
    #[test]
    fn a_base_that_cannot_show_x_never_invents_a_zero_for_it() {
        let x = vec![Bit::X; 8];
        let half = vec![
            Bit::X,
            Bit::One,
            Bit::Zero,
            Bit::Z,
            Bit::One,
            Bit::One,
            Bit::One,
            Bit::Zero,
        ];
        for bits in [&x, &half] {
            for f in [
                Fmt::Dec,
                Fmt::Signed,
                Fmt::Oct,
                Fmt::Hex,
                Fmt::Bin,
                Fmt::Auto,
            ] {
                let t = edit_text(f, 8, false, bits);
                assert!(t.contains('x'), "{f:?} hid an unknown as {t}");
            }
        }
        // decimal of a driven value is still plain decimal
        assert_eq!(
            edit_text(Fmt::Dec, 8, false, &to_bits(&parse("200", 8).unwrap())),
            "200"
        );
    }

    #[test]
    fn every_base_round_trips_through_the_box_it_writes() {
        for w in [1usize, 4, 8, 12, 32, 64] {
            for fmt in EDITABLE {
                if fmt == Fmt::Ascii {
                    continue;
                }
                let v = bits_of("0xBEEF", w);
                let text = edit_text(fmt, w, false, &v);
                let back = parse(&text, w).expect("{fmt:?} wrote something unreadable: {text}");
                assert_eq!(
                    back,
                    v.iter().map(|b| *b == Bit::One).collect::<Vec<_>>(),
                    "{fmt:?} at {w} bits: {text}"
                );
            }
        }
    }

    #[test]
    fn unknowns_stay_visible_however_the_base_is_chosen() {
        // `x` has no hex digit, so a base that cannot show it falls back to the
        // one that can — inventing a 0 for half a bit would be worse
        let bits = vec![Bit::X, Bit::One, Bit::Zero, Bit::Z, Bit::One];
        let hex = edit_text(Fmt::Hex, 5, false, &bits);
        assert!(
            hex.contains('x') || hex.contains('X') || hex.contains('b'),
            "{hex}"
        );
        assert!(!hex.contains("00"), "no invented zeros: {hex}");
    }
}
