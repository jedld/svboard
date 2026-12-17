//! Waveform traces: what is recorded, how a value is written, and how the
//! panel lays out and paints.
//!
//! The panel used to keep one `VecDeque<bool>` per watched signal, filled once
//! per half clock cycle. That one choice decided everything the panel could
//! not do: a 26-bit counter, a contended net and an undriven bus all looked
//! like "high since it was last zero"; the newest 1600 samples were the entire
//! history; and with no time coordinate there could be no zoom, no ruler, no
//! marker, no search and no export. This module replaces it with the model the
//! simulator already has: one entry per **change** of a **width-aware,
//! four-state** value, stamped with the **time** it happened.
//!
//! Three points are the contract the rest of the panel is built on:
//!
//! * An event means "this value became true at this time" and lasts until the
//!   next event (VCD semantics), so a signal that never changes costs one
//!   entry, not one entry per cycle. History depth is now bounded by how much
//!   the design actually moves, not by how long it ran.
//! * Times are integer **femtoseconds**. The engine's clock is already that
//!   count ([`Sim::time_fs_i64`](crate::sim::Sim)), so an event is captured with
//!   the number the scheduler used to order it; every later computation in the
//!   panel is integral, and a long run cannot smear the ruler.
//! * Storage is capped ([`MAX_EV`] per trace), and unlike the old ring buffer
//!   the cap is not silent: it counts what it dropped and the panel says so.
//!
//! The engine already knew which writes were transitions — `Sim::store_bit`
//! (`sim.rs`) is the single choke point every stored-bit mutation passes
//! through, and it bumps `change_seq` only when a bit really differs.
//! [`Trace::record`] applies the same test from the panel side.

use crate::logic4::Bit;
use crate::sim::{Loc, Sim, Val};
use crate::{Theme, pal_rgb};
use eframe::egui;

// --------------------------------------------------------------------- time

/// Femtoseconds per nanosecond. The engine keeps fs as an integer and hands out
/// ns only for display; `TimeScale::precision_fs` is fs, so fs is the unit both
/// agree on.
pub const FS_PER_NS: f64 = 1_000_000.0;

/// The one place simulation time becomes waveform time. Rounding, not
/// truncating, so a 5 ns half period is exactly 5_000_000 fs.
pub fn t_fs(ns: f64) -> i64 {
    (ns * FS_PER_NS).round() as i64
}

/// A time as a reader would say it: unit chosen by magnitude.
pub fn fmt_t(fs: i64) -> String {
    let a = fs.unsigned_abs();
    let s = if a >= 1_000_000_000_000_000 {
        format!("{:.3} s", a as f64 / 1e15)
    } else if a >= 1_000_000_000_000 {
        format!("{:.3} ms", a as f64 / 1e12)
    } else if a >= 1_000_000_000 {
        format!("{:.3} us", a as f64 / 1e9)
    } else if a >= 1_000_000 {
        format!("{:.3} ns", a as f64 / 1e6)
    } else if a >= 1_000 {
        format!("{:.3} ps", a as f64 / 1e3)
    } else {
        format!("{a} fs")
    };
    if fs < 0 { format!("-{s}") } else { s }
}

/// Read a time typed by a person: `287ns`, `287 ns`, `1.5us`, `30 ps`, `-20ps`, or
/// a bare `287` (nanoseconds, the unit the ruler shows by default). The answer is
/// femtoseconds, so a typed time lands on exactly the same number the marker
/// stores from a click.
pub fn parse_time(text: &str) -> Option<i64> {
    let t: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ',')
        .collect();
    let neg = t.starts_with('-');
    let digits = t.trim_start_matches(['-', '+']);
    // a bare number has no unit at all, which is the common case: the panel's
    // ruler is in ns, so that is what a bare number means
    let cut = digits
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(digits.len());
    let (num, unit) = digits.split_at(cut);
    if num.is_empty() || num.matches('.').count() > 1 {
        return None;
    }
    let v: f64 = num.parse().ok()?;
    let mult: f64 = match unit.to_ascii_lowercase().as_str() {
        "" | "ns" => 1e6,
        "s" => 1e15,
        "ms" => 1e12,
        "us" | "\u{b5}s" | "\u{3bc}s" => 1e9,
        "ps" => 1e3,
        "fs" => 1.0,
        _ => return None,
    };
    let fs = (v * mult).round() as i64;
    Some(if neg { -fs } else { fs })
}

/// A ruler tick: same units, fewer digits, because ticks crowd each other.
pub fn fmt_tick(fs: i64) -> String {
    let a = fs.unsigned_abs();
    if a >= 1_000_000_000_000_000 {
        format!("{:.2} s", a as f64 / 1e15)
    } else if a >= 1_000_000_000_000 {
        format!("{:.2} ms", a as f64 / 1e12)
    } else if a >= 1_000_000_000 {
        format!("{:.2} us", a as f64 / 1e9)
    } else if a >= 1_000_000 {
        format!("{:.2} ns", a as f64 / 1e6)
    } else if a >= 1_000 {
        format!("{:.2} ps", a as f64 / 1e3)
    } else {
        format!("{a} fs")
    }
}

/// Ruler spacing in fs: the smallest 1/2/5-of-a-decade step that is at least
/// `min_px` wide at `px_per_fs`. `i64::MAX` when nothing fits (far too little
/// zoom), which the ruler reads as "draw no ticks" rather than "draw 10 000".
pub fn tick_step_fs(px_per_fs: f64, min_px: f32) -> i64 {
    if !(px_per_fs.is_finite() && px_per_fs > 0.0) {
        return i64::MAX;
    }
    let want = min_px as f64 / px_per_fs;
    let mut pow = 1_i64;
    for _ in 0..19 {
        for m in [1_i64, 2, 5] {
            if let Some(c) = pow.checked_mul(m)
                && c as f64 >= want
            {
                return c;
            }
        }
        match pow.checked_mul(10) {
            Some(n) => pow = n,
            None => break,
        }
    }
    i64::MAX
}

// ------------------------------------------------------------------- values

/// One recorded value, four-state and width-aware — because the signal is.
/// `Small` packs up to 64 bits as two bits of *state* per signal bit (bit `i`
/// of `lo`/`hi`: 00=0, 01=1, 10=x, 11=z); a wider signal keeps the simulator's
/// own per-bit vector, which is rare and costs the same either way.
#[derive(Clone, PartialEq, Eq)]
pub enum Snapshot {
    Small { lo: u64, hi: u64 },
    Wide(Vec<Bit>),
}

impl Snapshot {
    pub fn of(v: &Val) -> Snapshot {
        if v.bits.len() <= 64 {
            let (mut lo, mut hi) = (0u64, 0u64);
            for (i, b) in v.bits.iter().enumerate() {
                let (l, h): (u64, u64) = match b {
                    Bit::Zero => (0, 0),
                    Bit::One => (1, 0),
                    Bit::X => (0, 1),
                    Bit::Z => (1, 1),
                };
                lo |= l << i;
                hi |= h << i;
            }
            Snapshot::Small { lo, hi }
        } else {
            Snapshot::Wide(v.bits.to_vec())
        }
    }

    /// Bit `i` (0 = LSB). Reading past the value is `0`: a trace's width is
    /// fixed by its `Loc`, and a snapshot is always at least that wide.
    pub fn bit(&self, i: usize) -> Bit {
        match self {
            Snapshot::Small { lo, hi } => match ((lo >> i) & 1, (hi >> i) & 1) {
                (0, 0) => Bit::Zero,
                (1, 0) => Bit::One,
                (0, 1) => Bit::X,
                _ => Bit::Z,
            },
            Snapshot::Wide(b) => b.get(i).copied().unwrap_or(Bit::Zero),
        }
    }
}

/// How a single-bit trace is drawn. `Unknown` and `Float` are deliberately not
/// levels: drawing `x` or `z` as a high or a low is how a panel hides a bug.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    High,
    Low,
    Unknown,
    Float,
}

// ------------------------------------------------------------------- format

/// How a value is written in the value column and inside a bus band.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Fmt {
    /// scalar: one of `0/1/x/z`; ≤16 bits: decimal (signed when the signal
    /// is); wider: hex; anything carrying an unknown: binary, the only base
    /// that shows all four states without inventing a digit for them
    #[default]
    Auto,
    Bin,
    Oct,
    /// unsigned decimal
    Dec,
    /// two's-complement decimal
    Signed,
    Hex,
    Ascii,
}

impl Fmt {
    pub const ALL: [Fmt; 7] = [
        Fmt::Auto,
        Fmt::Bin,
        Fmt::Oct,
        Fmt::Dec,
        Fmt::Signed,
        Fmt::Hex,
        Fmt::Ascii,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Fmt::Auto => "auto",
            Fmt::Bin => "bin",
            Fmt::Oct => "oct",
            Fmt::Dec => "dec",
            Fmt::Signed => "signed",
            Fmt::Hex => "hex",
            Fmt::Ascii => "ascii",
        }
    }

    /// The inverse of [`Fmt::label`], for a base remembered in a session file.
    /// An unrecognised spelling is `Auto` rather than an error: a session that
    /// names a base this build does not have should still open.
    pub fn from_label(s: &str) -> Fmt {
        match s.to_ascii_lowercase().as_str() {
            "bin" | "binary" => Fmt::Bin,
            "oct" | "octal" => Fmt::Oct,
            "dec" | "decimal" => Fmt::Dec,
            "signed" => Fmt::Signed,
            "hex" | "hexadecimal" => Fmt::Hex,
            "ascii" => Fmt::Ascii,
            _ => Fmt::Auto,
        }
    }

    /// Format `s` as if it were `w` bits wide. `invert` is applied to the bits
    /// first, so what is written is what is drawn — GTKWave's invert flag is a
    /// display property, and a value column that disagreed with the glyph
    /// would be worse than no value column.
    ///
    /// `Bin`/`Oct`/`Hex` keep the `W'b…`/`W'o…`/`W'h…` prefix so width and
    /// base are never ambiguous (the board's badges write the same form);
    /// `Dec`/`Signed`/`Ascii` stay bare, because a bare number is what a
    /// reader wants in a column of numbers.
    pub fn render(self, w: usize, signed: bool, s: &Snapshot, invert: bool) -> String {
        let bits: Vec<Bit> = if invert {
            (0..w).map(|i| s.bit(i).not()).collect()
        } else {
            (0..w).map(|i| s.bit(i)).collect()
        };
        self.render_bits(w, signed, &bits)
    }

    /// The same format applied to bits in hand rather than to a recorded
    /// snapshot — what the Inspector needs when it writes a value into an edit
    /// box, so the read-out, the wave row and the box cannot disagree about what
    /// a base means.
    pub fn render_bits(self, w: usize, signed: bool, bits: &[Bit]) -> String {
        match self {
            Fmt::Auto => {
                if w <= 1 {
                    return bits[0].as_char().to_string();
                }
                if bits.iter().any(|b| matches!(b, Bit::X | Bit::Z)) {
                    return format!("{w}'b{}", bit_text(bits));
                }
                if w <= 16 {
                    if signed {
                        signed_of(bits).to_string()
                    } else {
                        unsigned_of(bits).to_string()
                    }
                } else {
                    group_text(w, 4, bits, "h")
                }
            }
            Fmt::Bin => format!("{w}'b{}", bit_text(bits)),
            Fmt::Oct => group_text(w, 3, bits, "o"),
            Fmt::Dec => unsigned_of(bits).to_string(),
            Fmt::Signed => signed_of(bits).to_string(),
            Fmt::Hex => group_text(w, 4, bits, "h"),
            Fmt::Ascii => ascii_of(w, bits),
        }
    }
}

fn bit_text(bits: &[Bit]) -> String {
    bits.iter().rev().map(|b| b.as_char()).collect()
}

pub(crate) fn unsigned_of(bits: &[Bit]) -> u128 {
    let mut v: u128 = 0;
    for (i, b) in bits.iter().enumerate().take(127) {
        if *b == Bit::One {
            v |= 1u128 << i;
        }
    }
    v
}

pub(crate) fn signed_of(bits: &[Bit]) -> i128 {
    let u = unsigned_of(bits);
    if bits.len() < 127 && bits.last() == Some(&Bit::One) {
        (u as i128).wrapping_sub(1i128 << bits.len())
    } else {
        u as i128
    }
}

/// One digit of a `group`-bits-at-a-time base. A group of nothing but `z` is
/// `z`; a group carrying an `x`, or carrying `z` together with driven bits, is
/// `x`, because no octal or hex digit can express half a bit or a contention.
fn digit(bits: &[Bit], base: usize, at: usize, group: u32) -> char {
    let mut val = 0u32;
    let (mut any_x, mut any_z, mut any_k01) = (false, false, false);
    for k in 0..group {
        let i = at + k as usize;
        if i >= bits.len() {
            break;
        }
        match bits[i] {
            Bit::Zero => {
                any_k01 = true;
            }
            Bit::One => {
                any_k01 = true;
                val |= 1 << k;
            }
            Bit::X => any_x = true,
            Bit::Z => any_z = true,
        }
    }
    if any_x || (any_z && any_k01) {
        'x'
    } else if any_z {
        'z'
    } else if base == 8 {
        std::char::from_digit(val, 8).unwrap_or('0')
    } else {
        std::char::from_digit(val, 16).unwrap_or('0')
    }
}

/// A vector in base `group` bits per digit, with the `W'h…`/`W'o…` prefix.
fn group_text(w: usize, group: u32, bits: &[Bit], base: &str) -> String {
    let mut s = String::new();
    let mut at = 0;
    while at < w {
        s.push(digit(bits, if group == 3 { 8 } else { 16 }, at, group));
        at += group as usize;
    }
    if s.is_empty() {
        s.push('0');
    }
    let rev: String = s.chars().rev().collect();
    format!("{w}'{base}{rev}")
}

fn ascii_of(w: usize, bits: &[Bit]) -> String {
    // 8-bit groups, most significant group first. Within a group, bit `k`
    // carries weight `k` — taking them the other way round turns "hi" into
    // "??" and is exactly the kind of bug a byte-wide display invites.
    let mut out = String::new();
    if w == 0 {
        return out;
    }
    let mut top = w - 1;
    loop {
        let lo = top.saturating_sub(7);
        let (mut all_unk, mut v) = (true, 0u32);
        for i in lo..=top {
            match bits[i] {
                Bit::Zero => all_unk = false,
                Bit::One => {
                    all_unk = false;
                    v |= 1 << (i - lo);
                }
                Bit::X | Bit::Z => {}
            }
        }
        out.push(if all_unk {
            'x'
        } else if (0x20..=0x7e).contains(&v) {
            char::from(v as u8)
        } else {
            '?'
        });
        if lo == 0 {
            break;
        }
        top = lo - 1;
    }
    out
}

// ------------------------------------------------------------------ traces

/// Events per trace before the panel starts dropping the oldest **and saying
/// so** in the panel header. At the 14.6 whole-design value changes per cycle
/// measured on the capstone harness that is roughly 13 000 cycles per trace and
/// about 4 MB of events; the ring buffer this replaces held 800 cycles of
/// anything, silently.
pub const MAX_EV: usize = 100_000;

/// How far past [`MAX_EV`] a trace may grow before it is trimmed back to it.
/// Trimming on every change past the cap would memmove the whole event vector
/// once per change, which is a quadratic way to remember a fixed number of
/// things; trimming a quarter of the cap at a time makes the amortised cost one
/// push, and keeps the visible count within a quarter of the stated cap.
pub const TRIM_SLACK: usize = MAX_EV / 4;

/// One transition: value `v`, from time `t_fs` until the next event.
#[derive(Clone, PartialEq)]
pub struct Ev {
    pub t_fs: i64,
    pub v: Snapshot,
}

/// The trace of one watched location.
#[derive(Clone)]
pub struct Trace {
    pub loc: Loc,
    pub name: String,
    /// A shorter name for this row, chosen by the user. The real hierarchical
    /// name stays in `name` and is what the inspector, the hover text, the copy
    /// action and an export use; the label only decides what the narrow gutter
    /// has room to say.
    pub alias: Option<String>,
    /// Index into the schematic palette for this row's colour, or `None` for
    /// "whatever the next row gets", which is what makes a wall of traces
    /// readable. Colour is a display property and lives on the row, not on the
    /// signal.
    pub color: Option<usize>,
    pub w: usize,
    pub signed: bool,
    pub fmt: Fmt,
    pub invert: bool,
    /// Oldest first; the first event is the value the signal held when the
    /// watch was added.
    pub ev: Vec<Ev>,
    /// Events discarded by [`MAX_EV`], so a truncated history is visible
    /// instead of merely shorter.
    pub dropped: usize,
}

impl Trace {
    pub fn new(loc: Loc, name: String, v: &Val, at_fs: i64) -> Trace {
        let mut t = Trace {
            loc,
            name,
            alias: None,
            color: None,
            w: v.bits.len(),
            signed: v.signed,
            fmt: Fmt::Auto,
            invert: false,
            ev: Vec::new(),
            dropped: 0,
        };
        t.record(at_fs, v);
        t
    }

    /// A trace with no starting value. A row read out of a file brings its own
    /// events, and inventing a value for the time before the file's first one
    /// would be a guess the reader has no basis for.
    pub fn blank(loc: Loc, name: String, w: usize) -> Trace {
        Trace {
            loc,
            name,
            alias: None,
            color: None,
            w,
            signed: false,
            fmt: Fmt::Auto,
            invert: false,
            ev: Vec::new(),
            dropped: 0,
        }
    }

    /// A row that is not wired to a running design - a file trace. The engine
    /// cannot be read at `usize::MAX`, and every path that would try asks this
    /// first.
    pub fn is_file_trace(&self) -> bool {
        self.loc.sig == usize::MAX
    }

    /// Record `v` at `at_fs`; nothing is stored when nothing changed.
    pub fn record(&mut self, at_fs: i64, v: &Val) {
        if self.w != v.bits.len() {
            // A re-elaborated design can hand back a different width for the
            // same name. Restart rather than draw a value whose bits no longer
            // line up with the width everything here is keyed on.
            self.w = v.bits.len();
            self.ev.clear();
            self.dropped = 0;
        }
        self.signed = v.signed;
        let s = Snapshot::of(v);
        if self.ev.last().is_none_or(|e| e.v != s) {
            self.ev.push(Ev { t_fs: at_fs, v: s });
        }
        if self.ev.len() > MAX_EV + TRIM_SLACK {
            let n = self.ev.len() - MAX_EV;
            self.ev.drain(0..n);
            self.dropped = self.dropped.saturating_add(n);
        }
    }

    /// Forget what was recorded **after** `at_fs`.
    ///
    /// This is what restoring saved state does to the waveforms. The design went
    /// back to `at_fs`, so everything after it did not happen; keeping those
    /// events would leave a row whose timestamps run backwards the moment the
    /// clock runs forward again, and a trace that draws the future as history is
    /// the kind of wrong that gets believed.
    pub fn rewind_to(&mut self, at_fs: i64) {
        if self.is_file_trace() {
            // a file's rows are what the file says; there is nothing here to forget
            return;
        }
        self.ev.retain(|e| e.t_fs <= at_fs);
    }

    pub fn clear(&mut self) {
        self.ev.clear();
        self.dropped = 0;
    }

    /// The value held at `at_fs` — the last event at or before it. `None`
    /// before the trace begins: the panel draws "no data", it does not guess.
    pub fn value_at(&self, at_fs: i64) -> Option<&Snapshot> {
        let i = self.ev.partition_point(|e| e.t_fs <= at_fs);
        if i == 0 {
            None
        } else {
            Some(&self.ev[i - 1].v)
        }
    }

    /// The formatted value at `at_fs`. The panel's value column uses this when
    /// the view is parked on an older part of the run; a file summary uses it to
    /// say what a row held at the end of the file.
    // The panel formats via `value_at` + `show` directly; the VCD tests drive
    // this wrapper.
    #[cfg(test)]
    pub fn show_at(&self, at_fs: i64) -> Option<String> {
        self.value_at(at_fs).map(|s| self.show(s))
    }

    pub fn first_t(&self) -> Option<i64> {
        self.ev.first().map(|e| e.t_fs)
    }

    pub fn last_t(&self) -> Option<i64> {
        self.ev.last().map(|e| e.t_fs)
    }

    pub fn current(&self) -> Option<&Snapshot> {
        self.ev.last().map(|e| &e.v)
    }

    /// How the newest sample would be drawn. The panel paints this level and a
    /// test asserts on it, so "a floating net is not drawn as a low level" is a
    /// claim with something behind it.
    pub fn level_now(&self) -> Option<Level> {
        self.current().map(|s| self.level(s))
    }

    /// The time of the first transition strictly after `at_fs`, if any.
    pub fn next_edge(&self, at_fs: i64) -> Option<i64> {
        let i = self.ev.partition_point(|e| e.t_fs <= at_fs);
        self.ev.get(i).map(|e| e.t_fs)
    }

    /// The time of the last transition strictly before `at_fs`, if any.
    pub fn prev_edge(&self, at_fs: i64) -> Option<i64> {
        let i = self.ev.partition_point(|e| e.t_fs < at_fs);
        if i == 0 {
            None
        } else {
            Some(self.ev[i - 1].t_fs)
        }
    }

    /// Does the value printed for `s` answer to what the user typed into the
    /// search box? A search should take what the panel shows *and* what the user
    /// means, so a row drawn `8'h0c` answers to `8'h0c`, to `0c`, to `12`, and a
    /// 1-bit row answers to `1`. Unknown and floating bits answer to `x` and `z`
    /// — the point of searching is often to find where a net went undefined.
    pub fn value_matches(&self, s: &Snapshot, want: &str) -> bool {
        let want = want.trim();
        if want.is_empty() {
            return false;
        }
        // Match every base the row *could* be drawn in, not just the one it is
        // drawn in: a search for `8'h0c` should find the row whether or not the
        // user happens to have that row set to hex, and a search typed from a
        // log line arrives in whatever base the log wrote it in.
        for f in [
            Fmt::Auto,
            Fmt::Hex,
            Fmt::Bin,
            Fmt::Oct,
            Fmt::Dec,
            Fmt::Signed,
        ] {
            let shown = Fmt::render(f, self.w, self.signed, s, self.invert);
            if shown.eq_ignore_ascii_case(want) {
                return true;
            }
            // the digits alone, without the base letter: `0c` finds `8'h0c`,
            // `0111` finds `4'b0111`
            if let Some((_, digits)) = shown.split_once('\'') {
                let digits = digits.trim_start_matches(['b', 'o', 'd', 'h', 'B', 'O', 'D', 'H']);
                if digits.eq_ignore_ascii_case(want) {
                    return true;
                }
            }
        }
        // a plain number finds whatever base the row is drawn in
        if let Ok(n) = want.parse::<i128>() {
            if let Some(v) = self.unsigned_value(s) {
                if v == n {
                    return true;
                }
            }
            if let Some(v) = self.signed_value(s) {
                if v == n {
                    return true;
                }
            }
        }
        // A single character. `x` and `z` ask "did anything here go undefined",
        // which is a question about a bus as much as a wire; `0` and `1` ask
        // about a level, which only means something for a 1-bit row — matching
        // them against a bus's low bit would find half the counts on a counter.
        if want.chars().count() == 1 {
            let c = want.to_ascii_lowercase();
            let c = c.chars().next().unwrap();
            if matches!(c, 'x' | 'z') {
                let bit = if c == 'x' { Bit::X } else { Bit::Z };
                if (0..self.w).any(|i| s.bit(i) == bit) {
                    return true;
                }
            } else if self.w == 1 && matches!(c, '0' | '1') {
                let shown = match self.level(s) {
                    Level::Low => '0',
                    Level::High => '1',
                    Level::Unknown => 'x',
                    Level::Float => 'z',
                };
                if shown == c {
                    return true;
                }
            }
        }
        false
    }

    /// The unsigned number this snapshot holds, or `None` if any bit is unknown
    /// or floating — an `x` in a value is not a number, and pretending otherwise
    /// would let a search match something nobody drove.
    fn unsigned_value(&self, s: &Snapshot) -> Option<i128> {
        let bits: Vec<Bit> = (0..self.w).rev().map(|i| s.bit(i)).collect();
        if bits.iter().any(|b| matches!(b, Bit::X | Bit::Z)) {
            return None;
        }
        Some(unsigned_of(&bits) as i128)
    }

    fn signed_value(&self, s: &Snapshot) -> Option<i128> {
        if !self.signed {
            return None;
        }
        let bits: Vec<Bit> = (0..self.w).rev().map(|i| s.bit(i)).collect();
        if bits.iter().any(|b| matches!(b, Bit::X | Bit::Z)) {
            return None;
        }
        Some(signed_of(&bits))
    }

    /// Every moment this row *became* a value answering to `want`. A plateau is
    /// one entry, not one per cycle it lasted: these are transitions, which is
    /// what a search is for — where did it happen, not how long did the panel
    /// keep drawing it.
    pub fn hits_for(&self, want: &str) -> Vec<i64> {
        self.ev
            .iter()
            .filter(|e| self.value_matches(&e.v, want))
            .map(|e| e.t_fs)
            .collect()
    }

    /// The next/previous time this row became a value answering to `want`.
    pub fn find_value(&self, from_fs: i64, want: &str, back: bool) -> Option<i64> {
        if back {
            self.ev
                .iter()
                .rev()
                .find(|e| e.t_fs < from_fs && self.value_matches(&e.v, want))
                .map(|e| e.t_fs)
        } else {
            self.ev
                .iter()
                .find(|e| e.t_fs > from_fs && self.value_matches(&e.v, want))
                .map(|e| e.t_fs)
        }
    }

    /// The transition of this trace closest to `at_fs` — what a right-click on
    /// a trace snaps the marker to, because a marker placed a few pixels off a
    /// transition prints a value that looks wrong but is not.
    pub fn nearest_edge(&self, at_fs: i64) -> Option<i64> {
        // the transition *at* at_fs counts as a neighbour with distance zero:
        // a click that lands on an edge belongs to that edge, so it is the
        // candidate rather than whatever came before it
        let i = self.ev.partition_point(|e| e.t_fs <= at_fs);
        let before = if i > 0 {
            Some(self.ev[i - 1].t_fs)
        } else {
            None
        };
        let after = self.ev.get(i).map(|e| e.t_fs);
        match (before, after) {
            (None, None) => None,
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (Some(a), Some(b)) => Some(if at_fs - a <= b - at_fs { a } else { b }),
        }
    }

    /// The leaf name plus just enough scope to tell two of them apart:
    /// `top.u_alu.y` shows as `u_alu.y`, top-level `clk` stays `clk`. The full
    /// path is available on hover and in the inspector, and a bus whose bits
    /// arrived as separate wires keeps its parent either way.
    pub fn label(&self) -> String {
        if let Some(a) = &self.alias {
            if !a.trim().is_empty() {
                return a.clone();
            }
        }
        let mut p: Vec<&str> = self.name.split('.').collect();
        if p.len() > 2 {
            p.drain(0..p.len() - 2);
        }
        p.join(".")
    }

    pub fn show(&self, s: &Snapshot) -> String {
        Fmt::render(self.fmt, self.w, self.signed, s, self.invert)
    }

    /// How one event of this trace is drawn when the trace is a scalar.
    pub fn level(&self, s: &Snapshot) -> Level {
        let b = s.bit(0);
        match if self.invert { b.not() } else { b } {
            Bit::Zero => Level::Low,
            Bit::One => Level::High,
            Bit::X => Level::Unknown,
            Bit::Z => Level::Float,
        }
    }

    /// A scalar trace is a square wave; anything wider is a bus, drawn as a
    /// band that carries its value.
    pub fn is_scalar(&self) -> bool {
        self.w == 1
    }
}

/// Stamp every trace with the value its location holds at `time_ns`.
///
/// Two passes on purpose: reading every value first keeps the `&Sim` borrow from
/// overlapping the `&mut [Trace]`, and it also means the snapshot is taken at one
/// instant rather than half-way through a walk that could see the design settle
/// under it.
pub fn record_all(sim: &Sim, traces: &mut [Trace], time_ns: f64) {
    if traces.is_empty() {
        return;
    }
    let t = t_fs(time_ns);
    // file rows are not wired to the engine, so they are stepped over rather
    // than read (see `Trace::is_file_trace`)
    let vals: Vec<Option<Val>> = traces
        .iter()
        .map(|w| {
            if w.is_file_trace() {
                None
            } else {
                Some(sim.read(&w.loc))
            }
        })
        .collect();
    for (w, v) in traces.iter_mut().zip(vals) {
        if let Some(v) = v {
            w.record(t, &v);
        }
    }
}

/// A trace for every signal declared directly in `scope`, seeded with its value
/// now. This is the "watch everything here" case, used by `--stats` to price
/// recording on a real design rather than on an example.
///
/// Unpacked arrays and structs are skipped: a whole array is several locations,
/// and the panel watches one packed value per row.
pub fn watch_scope(sim: &Sim, scope: usize) -> Vec<Trace> {
    let path = sim.scopes[scope].path.clone();
    sim.scopes[scope]
        .sig_order
        .iter()
        .filter(|&&sid| sim.sigs[sid].w > 0 && sim.sigs[sid].children.is_empty())
        .map(|&sid| {
            let s = &sim.sigs[sid];
            let loc = Loc {
                sig: sid,
                path: vec![],
                lo: 0,
                w: s.w,
            };
            let v = sim.read(&loc);
            Trace::new(loc, format!("{path}.{}", s.name), &v, sim.time_fs_i64())
        })
        .collect()
}

// -------------------------------------------------------------------- view

/// Panel view state. None of it belongs to a signal: it is one window onto
/// every trace, which is what a ruler, a zoom and a marker need to exist at all.
/// The panel's window onto the traces. `Clone` but not `Copy`: it owns the search
/// marks, and a view that is duplicated (parked with a tab) should own its own
/// list rather than share one behind a `Copy`.
#[derive(Clone, Debug)]
pub struct View {
    /// Horizontal zoom in pixels per femtosecond. `<= 0` means "fit every
    /// trace into the plot", resolved per frame in [`paint`] so a run that keeps
    /// going does not silently change a zoom the user set.
    pub px_per_fs: f64,
    /// Time pinned to the right edge of the plot.
    pub t_right_fs: i64,
    /// While true, the right edge tracks simulation time as it advances.
    pub follow: bool,
    pub row_h: f32,
    pub name_w: f32,
    pub val_w: f32,
    /// Row scroll, in pixels down from the first trace.
    pub scroll: f32,
    pub marker_fs: Option<i64>,
    /// Times the panel has marked in answer to a value search: small ticks on the
    /// axis. A list rather than a boolean because "where does this happen" is
    /// usually asked about a value that happens many times, and the answer is the
    /// set of them, not the next one.
    pub hits: Vec<i64>,
    /// A second, quieter time bar: the point a duration is measured *from*. The
    /// marker answers "what was the value here"; this answers "how long was it
    /// that way", which is the other half of what a waveform panel is for, and
    /// without it the user is subtracting two ruler readings in their head.
    pub ref_fs: Option<i64>,
}

/// Row height bounds: below `MIN_ROW_H` a row cannot show a level at all.
pub const MIN_ROW_H: f32 = 12.0;
pub const MAX_ROW_H: f32 = 48.0;
/// Default horizontal zoom: pixels per clock period before any zoom input.
pub const PX_PER_CYCLE: f64 = 24.0;

impl Default for View {
    fn default() -> View {
        View {
            // set from the clock period on load; this is the fallback
            px_per_fs: PX_PER_CYCLE / 10.0,
            t_right_fs: 0,
            follow: true,
            row_h: 20.0,
            name_w: 150.0,
            val_w: 104.0,
            scroll: 0.0,
            marker_fs: None,
            hits: Vec::new(),
            ref_fs: None,
        }
    }
}

impl View {
    /// Zoom by a factor about the current right edge. Any zoom input takes the
    /// panel out of "fit" mode, because a fit that the user then zoomed would
    /// otherwise snap back next frame.
    pub fn zoom_by(&mut self, f: f64) {
        if !f.is_finite() || f <= 0.0 {
            return;
        }
        if self.px_per_fs <= 0.0 {
            self.px_per_fs = PX_PER_CYCLE / 10.0;
        }
        self.px_per_fs = (self.px_per_fs * f).clamp(1e-12, 1e12);
        self.follow = false;
    }

    /// Zoom about a screen column: the time under the cursor stays under it.
    pub fn zoom_about(&mut self, f: f64, x: f32, plot_x1: f32, px_per_fs: f64) {
        if !f.is_finite() || f <= 0.0 {
            return;
        }
        let px = if self.px_per_fs > 0.0 {
            self.px_per_fs
        } else {
            px_per_fs
        };
        if px <= 0.0 || plot_x1 <= x {
            self.zoom_by(f);
            return;
        }
        let t = self.t_right_fs as f64 - (plot_x1 - x) as f64 / px;
        self.px_per_fs = (px * f).clamp(1e-12, 1e12);
        self.t_right_fs = (t + (plot_x1 - x) as f64 / self.px_per_fs).round() as i64;
        self.follow = false;
    }

    /// Pan only if `t_fs` is off screen, just enough to bring it into view with
    /// a little air. Find-edge and marker jumps use this: a marker the user
    /// cannot see is worse than no marker at all. The geometry is passed in
    /// because it comes from the frame that was just painted, and `View` must
    /// not grow its own copy of it.
    pub fn ensure_visible(&mut self, t_fs: i64, px_per_fs: f64, plot_w: f32) {
        if px_per_fs <= 0.0 || plot_w <= 8.0 {
            return;
        }
        let win = plot_w as f64 / px_per_fs; // fs across the plot
        let px = (t_fs as f64 - (self.t_right_fs as f64 - win)) * px_per_fs;
        let air = (win * 0.05) as i64;
        if px < 8.0 {
            // off the left edge: park it a little inside the left edge
            self.t_right_fs = t_fs + win as i64 - air;
            self.follow = false;
        } else if px > plot_w as f64 - 8.0 {
            // off the right edge: a little inside the right edge
            self.t_right_fs = t_fs + air;
            self.follow = false;
        }
    }

    /// Horizontal pan in screen pixels. Scrolling back to look at the past
    /// stops following, so the design can keep running behind the user.
    pub fn pan_px(&mut self, dx: f32, px_per_fs: f64) {
        if px_per_fs <= 0.0 || dx == 0.0 {
            return;
        }
        self.t_right_fs = (self.t_right_fs as f64 + dx as f64 / px_per_fs).round() as i64;
        self.follow = false;
    }

    /// Jump the right edge to `t` (e.g. `now`, or the end of the run) without
    /// changing whether the window follows the run: `now` is a look, not a mode.
    pub fn jump_to(&mut self, t_fs: i64) {
        self.t_right_fs = t_fs;
    }

    /// Pin the right edge to simulation time and keep it there.
    pub fn follow_now(&mut self, now_fs: i64) {
        self.follow = true;
        self.t_right_fs = now_fs;
    }

    pub fn set_row_h(&mut self, h: f32) {
        self.row_h = h.clamp(MIN_ROW_H, MAX_ROW_H);
    }

    pub fn set_scroll(&mut self, s: f32, traces_h: f32, plot_h: f32) {
        self.scroll = s.clamp(0.0, (traces_h - plot_h).max(0.0));
    }

    /// Zoom so that every recorded event of every trace is visible, with a
    /// little air on both sides.
    pub fn fit(&mut self, traces: &[Trace], plot_w: f32) {
        let (mut lo, mut hi) = (i64::MAX, i64::MIN);
        for t in traces {
            if let (Some(a), Some(b)) = (t.first_t(), t.last_t()) {
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        let pw = plot_w as f64;
        if lo > hi || pw <= 8.0 {
            return;
        }
        let span = (hi - lo).max(1) as f64;
        self.px_per_fs = ((pw - 16.0).max(1.0) / span).max(1e-12);
        // 8 px of air each side, so the newest edge is not painted on the axis
        let extra = 16.0 / self.px_per_fs;
        self.t_right_fs = hi + (extra / 2.0).round() as i64;
        self.follow = false;
    }
}

// ---------------------------------------------------------------- painting

/// Height of the time ruler drawn at the top of the plot.
pub const RULER_H: f32 = 13.0;
/// Approximate width of one glyph in 10.5 pt monospace. A real galley per run
/// of a 100 000-event trace would cost more than the trace is worth; this only
/// decides whether a value fits inside a bus segment, and the value column
/// always shows it regardless.
const CHAR_W: f32 = 6.4;
/// Decimation: never draw more than this many segments per pixel of plot
/// width. The picture coarsens; the stored data does not.
const SEG_PER_PX: f32 = 3.0;

/// Geometry produced by [`paint`], so that the row overlays drawn from
/// `main.rs` (the remove button, the format menu) and every later hit test
/// share one source of truth. The old `paint_waves` and `wave_row_controls`
/// each recomputed the row arithmetic themselves, which is how they drifted.
#[derive(Clone, Debug)]
pub struct Geo {
    pub plot: egui::Rect,
    /// Rectangle of every row drawn, in trace order, starting at `first`.
    pub rows: Vec<egui::Rect>,
    /// Index of the first row drawn.
    pub first: usize,
    pub px_per_fs: f64,
    pub t_right: i64,
    /// Row pitch actually used, so a hit test does not re-derive it.
    pub row_h: f32,
}

impl Geo {
    pub fn x_of(&self, t_fs: i64) -> f32 {
        (self.plot.max.x as f64 - (self.t_right - t_fs) as f64 * self.px_per_fs) as f32
    }

    pub fn t_of(&self, x: f32) -> i64 {
        if self.px_per_fs <= 0.0 {
            return self.t_right;
        }
        (self.t_right as f64 - (self.plot.max.x - x) as f64 / self.px_per_fs).round() as i64
    }

    /// Which trace a screen row belongs to, or `None` in the ruler or below
    /// the last row.
    pub fn row_at(&self, y: f32) -> Option<usize> {
        if y < self.plot.min.y || self.row_h <= 0.0 {
            return None;
        }
        let i = ((y - self.plot.min.y) / (self.row_h + 1.0)).floor() as usize;
        if i > 4096 { None } else { Some(self.first + i) }
    }
}

/// Paint the panel: background, ruler and ticks, one row per trace, the value
/// column, and the marker line if there is one.
pub fn paint(
    painter: &egui::Painter,
    rect: egui::Rect,
    traces: &[Trace],
    view: &View,
    th: &Theme,
    now_fs: i64,
) -> Geo {
    painter.rect_filled(rect, 0.0, th.board);
    let x0 = rect.min.x + view.name_w + 6.0;
    let x1 = (rect.max.x - view.val_w - 6.0).max(x0 + 10.0);
    let plot = egui::Rect::from_min_max(
        egui::pos2(x0, rect.min.y + RULER_H),
        egui::pos2(x1, rect.max.y - 2.0),
    );
    if traces.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "\u{2301} waveform panel — inspect a port/net and press “add to waveforms”",
            egui::FontId::proportional(12.0),
            th.dim,
        );
        return Geo {
            plot,
            rows: Vec::new(),
            first: 0,
            px_per_fs: view.px_per_fs.max(0.0),
            t_right: view.t_right_fs,
            row_h: view.row_h,
        };
    }

    // Resolve the effective zoom and right edge: a non-positive `px_per_fs`
    // means fit, and fitting is recomputed every frame rather than stored, so
    // a run that keeps going grows its own window instead of changing a zoom
    // the user set.
    let (px_per_fs, t_right) = if view.px_per_fs > 0.0 {
        (view.px_per_fs, view.t_right_fs)
    } else {
        let (mut lo, mut hi) = (0_i64, now_fs.max(1));
        for t in traces {
            if let (Some(a), Some(b)) = (t.first_t(), t.last_t()) {
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        let span = (hi - lo).max(1) as f64;
        let px = ((plot.width() as f64 - 16.0).max(1.0) / span).max(1e-12);
        (px, hi + (8.0 / px).round() as i64)
    };

    // Row geometry. Rows are clipped by shortening them at the plot edges
    // rather than by setting a painter clip: the painter handed to `paint` is
    // shared with the panel around it, and a clip set here would silently
    // outlive this call.
    let row_h = view.row_h;
    let step = (row_h + 1.0).max(1.0);
    let max_scroll = (traces.len() as f32 * step - plot.height()).max(0.0);
    let scroll = view.scroll.clamp(0.0, max_scroll);
    let first = (scroll / step).floor() as usize;
    let count = (((plot.height() / step).floor() as usize) + 1).min(traces.len() - first);
    let rows: Vec<egui::Rect> = (0..count)
        .map(|i| {
            let y = (plot.min.y + i as f32 * step - scroll).max(plot.min.y);
            let y1 = (y + row_h).min(plot.max.y);
            egui::Rect::from_min_max(egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y1.max(y)))
        })
        .collect();
    let geo = Geo {
        plot,
        rows: rows.clone(),
        first,
        px_per_fs,
        t_right,
        row_h: step,
    };

    paint_ruler(painter, plot, t_right, px_per_fs, th);

    // Values are read at the marker when there is one, otherwise at the right
    // edge: the column answers "what was this then?" for any window, which is
    // the single thing the old panel could not answer at all.
    let t_ref = view.marker_fs.unwrap_or(t_right);
    let gutter = view.name_w + 4.0;

    for (i, row) in rows.iter().enumerate() {
        let ti = first + i;
        if ti >= traces.len() {
            break;
        }
        let tr = &traces[ti];
        paint_name(painter, rect.min.x, gutter, *row, tr, th);
        paint_trace(
            painter,
            plot,
            *row,
            tr,
            th,
            row_color(tr, ti),
            t_right,
            px_per_fs,
        );
        if let Some(v) = tr.value_at(t_ref) {
            painter.text(
                egui::pos2(plot.max.x + 5.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                tr.show(v),
                egui::FontId::monospace(10.5),
                th.text,
            );
        }
        painter.line_segment(
            [
                egui::pos2(rect.min.x + gutter, row.max.y + 0.5),
                egui::pos2(rect.max.x - 2.0, row.max.y + 0.5),
            ],
            egui::Stroke::new(0.5, th.border),
        );
    }

    if let Some(m) = view.marker_fs
        && m <= t_right
    {
        let mx = geo.x_of(m);
        if mx >= plot.min.x - 0.5 {
            painter.line_segment(
                [
                    egui::pos2(mx, rect.min.y + 2.0),
                    egui::pos2(mx, rect.max.y - 2.0),
                ],
                egui::Stroke::new(1.4, th.warn),
            );
        }
    }
    // search marks: quiet ticks along the bottom of the plot, so "how often does
    // that happen, and where" is answerable by looking rather than by clicking
    // through one at a time
    if !view.hits.is_empty() {
        for &h in &view.hits {
            if h > t_right {
                continue;
            }
            let x = geo.x_of(h);
            if x < plot.min.x - 0.5 || x > plot.max.x + 0.5 {
                continue;
            }
            painter.line_segment(
                [egui::pos2(x, plot.max.y - 5.0), egui::pos2(x, plot.max.y)],
                egui::Stroke::new(1.6, th.warn),
            );
        }
    }
    if let Some(r) = view.ref_fs
        && r <= t_right
    {
        let rx = geo.x_of(r);
        if rx >= plot.min.x - 0.5 {
            painter.line_segment(
                [
                    egui::pos2(rx, rect.min.y + 2.0),
                    egui::pos2(rx, rect.max.y - 2.0),
                ],
                egui::Stroke::new(1.0, th.dim),
            );
            // The duration, written where the two bars are: a measurement the
            // user has to compute from two ruler labels is not a measurement.
            if let Some(m) = view.marker_fs {
                let x = ((rx + geo.x_of(m)) / 2.0).clamp(plot.min.x + 30.0, plot.max.x - 30.0);
                painter.text(
                    egui::pos2(x, plot.min.y + 3.0),
                    egui::Align2::CENTER_TOP,
                    format!("\u{394} {}", fmt_t(m - r)),
                    egui::FontId::monospace(10.0),
                    th.warn,
                );
            }
        }
    }
    // "now": the right edge is the window, not necessarily the present, so the
    // present gets its own line whenever it is inside the window.
    if now_fs <= t_right {
        let nx = geo.x_of(now_fs);
        if nx >= plot.min.x - 0.5 {
            painter.line_segment(
                [
                    egui::pos2(nx, rect.min.y + 2.0),
                    egui::pos2(nx, plot.min.y - 1.0),
                ],
                egui::Stroke::new(1.4, th.accent),
            );
        }
    }
    geo
}

fn paint_ruler(
    painter: &egui::Painter,
    plot: egui::Rect,
    t_right: i64,
    px_per_fs: f64,
    th: &Theme,
) {
    let step = tick_step_fs(px_per_fs, 64.0);
    if step == i64::MAX || step <= 0 {
        return;
    }
    let geo = Geo {
        plot,
        rows: Vec::new(),
        first: 0,
        px_per_fs,
        t_right,
        row_h: 0.0,
    };
    let t_left = geo.t_of(plot.min.x);
    let mut t = t_left.div_euclid(step) * step;
    let mut guard = 0usize;
    while t <= t_right && guard < 2000 {
        let x = geo.x_of(t);
        if x >= plot.min.x - 0.5 {
            painter.line_segment(
                [egui::pos2(x, plot.min.y), egui::pos2(x, plot.max.y)],
                egui::Stroke::new(1.0, th.border),
            );
            painter.text(
                egui::pos2(x + 2.0, plot.min.y - 2.0),
                egui::Align2::LEFT_BOTTOM,
                fmt_tick(t),
                egui::FontId::proportional(9.0),
                th.dim,
            );
        }
        t = t.saturating_add(step);
        guard += 1;
    }
}

/// The name gutter: hierarchical tail, left aligned, truncated to fit rather
/// than run under the plot. Truncation keeps the *tail*, because that is the
/// part that distinguishes `u_alu.y` from `u_mul.y`.
/// The colour a row is drawn in: its own if it was given one, otherwise the
/// palette slot for its position, which is what keeps a stack of traces apart
/// without the user having to name every colour.
fn row_color(tr: &Trace, ti: usize) -> egui::Color32 {
    match tr.color {
        Some(c) => pal_rgb(c),
        None => pal_rgb(ti),
    }
}

fn paint_name(
    painter: &egui::Painter,
    x_min: f32,
    gutter: f32,
    row: egui::Rect,
    tr: &Trace,
    th: &Theme,
) {
    let font = egui::FontId::proportional(10.5);
    let avail = (gutter - 22.0).max(16.0);
    let label = tr.label();
    let mut shown = label.as_str().to_string();
    while shown.chars().count() > 1
        && painter
            .layout_no_wrap(shown.clone(), font.clone(), th.text)
            .rect
            .width()
            > avail
    {
        shown.pop();
        shown.push('…');
    }
    // A watched net that reads unknown or floating is usually the interesting
    // one — undriven, contended, or not driven from this scope at all — so its
    // name is tinted instead of looking like every other row.
    let col = match tr.level_now() {
        Some(Level::Unknown) => th.warn,
        Some(Level::Float) => th.dim,
        _ => th.text,
    };
    painter.text(
        egui::pos2(x_min + 4.0, row.center().y),
        egui::Align2::LEFT_CENTER,
        shown,
        font,
        col,
    );
}

/// Draw one trace inside the visible window. Events outside it are skipped by
/// binary search, and a window holding more events than pixels is decimated,
/// so a 100 000-event trace in a 900 px pane costs the same as a 20-event one.
fn paint_trace(
    painter: &egui::Painter,
    plot: egui::Rect,
    row: egui::Rect,
    tr: &Trace,
    th: &Theme,
    col: egui::Color32,
    t_right: i64,
    px_per_fs: f64,
) {
    if tr.ev.is_empty() {
        return;
    }
    let geo = Geo {
        plot,
        rows: Vec::new(),
        first: 0,
        px_per_fs,
        t_right,
        row_h: 0.0,
    };
    let t_left = geo.t_of(plot.min.x);
    let from = tr.ev.partition_point(|e| e.t_fs < t_left).saturating_sub(1);
    let to = tr.ev.partition_point(|e| e.t_fs <= t_right);
    let to = to.min(tr.ev.len());
    let visible = to.saturating_sub(from);
    if visible == 0 {
        return;
    }
    let cap = (plot.width() * SEG_PER_PX).max(16.0) as usize;
    let stride = (visible / cap.max(1)).max(1);

    let y_hi = row.min.y + 2.0;
    let y_lo = (row.max.y - 3.0).max(y_hi);
    let mid = (y_hi + y_lo) / 2.0;

    if tr.is_scalar() {
        let mut path: Vec<egui::Pos2> = Vec::new();
        let mut prev: Option<Level> = None;
        let mut i = from;
        while i < to {
            let e = &tr.ev[i];
            let x0 = geo.x_of(e.t_fs.max(t_left));
            let x1 = tr
                .ev
                .get(i + 1)
                .map(|n| geo.x_of(n.t_fs.min(t_right + 1)))
                .unwrap_or(plot.max.x)
                .min(plot.max.x);
            let lv = tr.level(&e.v);
            match lv {
                Level::High | Level::Low => {
                    let y = if lv == Level::High { y_hi } else { y_lo };
                    if let Some(p) = prev {
                        let py = match p {
                            Level::High => y_hi,
                            Level::Low => y_lo,
                            _ => mid,
                        };
                        if py != y {
                            path.push(egui::pos2(x0, py));
                        }
                    }
                    path.push(egui::pos2(x0, y));
                    path.push(egui::pos2(x1, y));
                }
                Level::Float => {
                    paint_float(painter, x0, x1, mid, col);
                }
                Level::Unknown => {
                    paint_unknown(painter, x0, x1, y_hi, y_lo, th.warn);
                }
            }
            prev = Some(lv);
            i += stride;
        }
        if path.len() > 1 {
            painter.add(egui::Shape::line(path, egui::Stroke::new(1.4, col)));
        }
        return;
    }

    // a bus: a band from low rail to high rail, the value written inside any
    // segment wide enough to hold it, and a cross marking each transition
    let fill = col.gamma_multiply(0.28);
    let mut i = from;
    while i < to {
        let e = &tr.ev[i];
        let x0 = geo.x_of(e.t_fs.max(t_left)).max(plot.min.x);
        let x1 = tr
            .ev
            .get(i + 1)
            .map(|n| geo.x_of(n.t_fs.min(t_right + 1)))
            .unwrap_or(plot.max.x)
            .min(plot.max.x);
        if x1 > x0 + 0.5 {
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(x0, y_hi), egui::pos2(x1, y_lo)),
                0.0,
                fill,
            );
            for (a, b) in [
                (egui::pos2(x0, y_hi), egui::pos2(x1, y_hi)),
                (egui::pos2(x0, y_lo), egui::pos2(x1, y_lo)),
            ] {
                painter.line_segment([a, b], egui::Stroke::new(1.0, col));
            }
            if x0 > plot.min.x + 1.0 {
                let s = 5.0f32.min((x1 - x0) / 2.0).min((y_lo - y_hi) / 2.0);
                painter.line_segment(
                    [egui::pos2(x0 - s, y_hi), egui::pos2(x0 + s, y_lo)],
                    egui::Stroke::new(1.0, col),
                );
                painter.line_segment(
                    [egui::pos2(x0 - s, y_lo), egui::pos2(x0 + s, y_hi)],
                    egui::Stroke::new(1.0, col),
                );
            }
            let txt = tr.show(&e.v);
            if row.height() > 10.0 && (x1 - x0) > txt.chars().count() as f32 * CHAR_W + 6.0 {
                painter.text(
                    egui::pos2((x0 + x1) / 2.0, row.center().y),
                    egui::Align2::CENTER_CENTER,
                    txt,
                    egui::FontId::monospace(10.5),
                    th.text,
                );
            }
        }
        i += stride;
    }
}

/// `z`: a mid-rail line drawn in dashes, because a solid mid-rail line looks
/// like a weak driver, not a floating one.
fn paint_float(painter: &egui::Painter, x0: f32, x1: f32, y: f32, col: egui::Color32) {
    let mut x = x0;
    while x < x1 {
        let a = egui::pos2(x, y);
        let b = egui::pos2((x + 4.0).min(x1), y);
        painter.line_segment([a, b], egui::Stroke::new(1.4, col));
        x += 8.0;
    }
}

/// `x`: a band across the whole row height plus crosses, so it cannot be read
/// as either level.
fn paint_unknown(
    painter: &egui::Painter,
    x0: f32,
    x1: f32,
    y_hi: f32,
    y_lo: f32,
    col: egui::Color32,
) {
    painter.rect_filled(
        egui::Rect::from_min_max(egui::pos2(x0, y_hi), egui::pos2(x1, y_lo)),
        0.0,
        col.gamma_multiply(0.35),
    );
    let mid = (y_hi + y_lo) / 2.0;
    let s = ((y_lo - y_hi) / 2.0 * 0.7).max(1.0);
    let mut x = x0 + 3.0;
    while x < x1 {
        painter.line_segment(
            [egui::pos2(x - s, mid - s), egui::pos2(x + s, mid + s)],
            egui::Stroke::new(1.0, col),
        );
        painter.line_segment(
            [egui::pos2(x - s, mid + s), egui::pos2(x + s, mid - s)],
            egui::Stroke::new(1.0, col),
        );
        x += 9.0;
    }
}

// ------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    /// A restored design is taken back in time, so the rows watching it have to
    /// forget what came after. Keeping those events would leave a trace whose
    /// timestamps run backwards as soon as the clock moves forward again.
    #[test]
    fn a_row_forgets_what_was_recorded_after_the_design_was_taken_back() {
        let loc = Loc {
            sig: 3,
            path: vec![],
            lo: 0,
            w: 4,
        };
        let mut t = Trace::new(loc, "tb.d".into(), &val("4'b0000"), 0);
        for (ns, v) in [(10.0, "4'b0001"), (20.0, "4'b0011"), (30.0, "4'b0111")] {
            t.record(t_fs(ns), &val(v));
        }
        assert_eq!(t.ev.len(), 4, "the first value plus three changes");
        t.rewind_to(t_fs(15.0));
        assert_eq!(
            t.ev.iter().map(|e| e.t_fs).collect::<Vec<_>>(),
            vec![0, t_fs(10.0)],
            "what happened after 15 ns did not happen"
        );
        // and running forward from there appends, in order, as it always did
        t.record(t_fs(18.0), &val("4'b1111"));
        assert_eq!(t.ev.last().unwrap().t_fs, t_fs(18.0));
        assert!(
            t.ev.windows(2).all(|w| w[0].t_fs <= w[1].t_fs),
            "the row is still oldest first"
        );

        // A file's rows are what the file says: there is nothing here to forget.
        let mut f = Trace::new(
            Loc {
                sig: usize::MAX,
                path: vec![],
                lo: 0,
                w: 4,
            },
            "file.d".into(),
            &val("4'b0000"),
            0,
        );
        f.record(t_fs(10.0), &val("4'b1111"));
        f.rewind_to(0);
        assert_eq!(f.ev.len(), 2, "a file row keeps what the file recorded");
    }

    #[test]
    fn a_typed_time_becomes_the_same_integer_the_panel_stores() {
        assert_eq!(parse_time("287ns"), Some(t_fs(287.0)));
        assert_eq!(parse_time("287 ns"), Some(t_fs(287.0)));
        assert_eq!(
            parse_time("287"),
            Some(t_fs(287.0)),
            "a bare number is ns, the unit the ruler shows by default"
        );
        assert_eq!(parse_time("1.5us"), Some(t_fs(1500.0)));
        assert_eq!(parse_time("30 ps"), Some(30_000));
        assert_eq!(parse_time("-20ps"), Some(-20_000));
        // the micro sign is what a person pastes out of a log or a PDF
        assert_eq!(parse_time("1\u{b5}s"), Some(t_fs(1000.0)));
        assert_eq!(parse_time("1\u{3bc}s"), Some(t_fs(1000.0)));
        assert_eq!(parse_time("1s"), Some(1_000_000_000_000_000));
        // not times, said plainly rather than parsed into something close
        assert_eq!(parse_time(""), None);
        assert_eq!(parse_time("ns"), None, "a unit with no number");
        assert_eq!(parse_time("287x"), None);
        assert_eq!(parse_time("1.2.3ns"), None);
        assert_eq!(parse_time("soon"), None);
    }

    use crate::logic4::Bit;
    use crate::sim::Val;

    /// A four-state literal for the tests, written the way the board writes
    /// them: `4'b01xz`, `8'hf0`, `12'd7`, `6'o43`. A bare string is binary.
    fn val(text: &str) -> Val {
        let (w, rest) = match text.find('\'') {
            Some(i) => (text[..i].parse::<usize>().unwrap(), &text[i + 1..]),
            None => (text.len(), text),
        };
        let kind = rest.chars().next().unwrap();
        let body: String = rest[1..].chars().filter(|c| *c != '_').collect();
        let mut lsb: Vec<Bit> = Vec::new();
        if kind == 'd' {
            let n: u128 = body.parse().unwrap_or(0);
            for i in 0..w {
                lsb.push(if (n >> i) & 1 == 1 {
                    Bit::One
                } else {
                    Bit::Zero
                });
            }
        } else {
            let base: u32 = match kind {
                'b' => 2,
                'o' => 8,
                'h' => 16,
                _ => 2,
            };
            let group: u32 = if base == 2 {
                1
            } else if base == 8 {
                3
            } else {
                4
            };
            let mut msb: Vec<Bit> = Vec::new();
            for c in body.chars() {
                match c {
                    'x' | 'X' => msb.extend((0..group).map(|_| Bit::X)),
                    'z' | 'Z' => msb.extend((0..group).map(|_| Bit::Z)),
                    c => {
                        let v = c.to_digit(base).expect("an octal/hex/binary digit");
                        for k in (0..group).rev() {
                            msb.push(if (v >> k) & 1 == 1 {
                                Bit::One
                            } else {
                                Bit::Zero
                            });
                        }
                    }
                }
            }
            while msb.len() < w {
                msb.insert(0, Bit::Zero);
            }
            if msb.len() > w {
                // keep the low `w` bits, exactly as an over-wide literal would
                msb.drain(0..msb.len() - w);
            }
            lsb = msb.into_iter().rev().collect();
        }
        Val {
            bits: lsb.into(),
            signed: false,
        }
    }

    fn snap(text: &str) -> Snapshot {
        Snapshot::of(&val(text))
    }

    fn loc(w: usize) -> Loc {
        Loc {
            sig: 1,
            path: vec![],
            lo: 0,
            w,
        }
    }

    fn trace(name: &str, w: usize) -> Trace {
        Trace {
            loc: loc(w),
            name: name.into(),
            alias: None,
            color: None,
            w,
            signed: false,
            fmt: Fmt::Auto,
            invert: false,
            ev: vec![],
            dropped: 0,
        }
    }

    #[test]
    fn test_literal_helper_agrees_with_the_simulators_own_literals() {
        // the tests are only worth as much as this helper; check it against the
        // parser's own understanding of the same text
        for (src, want) in [
            ("4'b0101", 5u64),
            ("8'hf0", 240),
            ("12'd7", 7),
            ("6'b100011", 35),
            ("16'h6869", 0x6869),
        ] {
            let v = val(src);
            let w = src[..src.find('\'').unwrap()].parse::<usize>().unwrap();
            assert_eq!(v.bits.len(), w, "{src} width");
            assert_eq!(v.as_u64(), want, "{src} value");
        }
        assert_eq!(val("4'b0101").binary(), "0101");
        assert_eq!(val("4'b01xz").binary(), "01xz");
    }

    #[test]
    fn time_is_exact_integer_fs() {
        assert_eq!(t_fs(0.0), 0);
        assert_eq!(t_fs(5.0), 5_000_000);
        assert_eq!(t_fs(12.5), 12_500_000);
        assert_eq!(t_fs(0.000_001), 1);
        assert_eq!(fmt_t(t_fs(1520.0)), "1.520 us");
        assert_eq!(fmt_t(t_fs(0.5)), "500.000 ps");
        assert_eq!(fmt_t(999), "999 fs");
        assert_eq!(fmt_t(t_fs(2000.0)), "2.000 us");
        assert_eq!(fmt_t(-t_fs(2.0)), "-2.000 ns");
        assert_eq!(fmt_tick(t_fs(20.0)), "20.00 ns");
    }

    #[test]
    fn ruler_steps_are_decades_of_1_2_5() {
        // 1 px per ns (1e-6 px/fs): a 64 px gap wants 100 ns
        assert_eq!(tick_step_fs(1e-6, 64.0), 100_000_000);
        // 0.1 px per ns: 64 px wants 640 ns, so the next 1/2/5 step up
        assert_eq!(tick_step_fs(1e-7, 64.0), 1_000_000_000);
        // absurd zoom: no step fits, and the ruler draws nothing rather than
        // thousands of lines
        assert_eq!(tick_step_fs(1e-18, 64.0), i64::MAX);
    }

    #[test]
    fn snapshots_keep_every_state_and_width() {
        for src in ["1'b1", "4'b01xz", "32'hdeadbeef", "70'b1"] {
            let w = src[..src.find('\'').unwrap()].parse::<usize>().unwrap();
            let v = val(src);
            let s = Snapshot::of(&v);
            for i in 0..w {
                assert_eq!(s.bit(i), v.bits[i], "{src} bit {i}");
            }
        }
        // Small up to 64 bits, Wide past that; the observable bits are the same
        assert!(matches!(
            Snapshot::of(&val("64'h0")),
            Snapshot::Small { .. }
        ));
        assert!(matches!(Snapshot::of(&val("65'b0")), Snapshot::Wide(_)));
        let w65 = Snapshot::of(&val("65'b1"));
        assert_eq!(w65.bit(0), Bit::One);
        assert_eq!(w65.bit(64), Bit::Zero);
    }

    #[test]
    fn bases_write_the_same_digits_the_board_badges_do() {
        let a = snap("4'b1010");
        assert_eq!(Fmt::render(Fmt::Auto, 4, false, &a, false), "10");
        assert_eq!(Fmt::render(Fmt::Hex, 4, false, &a, false), "4'ha");
        assert_eq!(Fmt::render(Fmt::Bin, 4, false, &a, false), "4'b1010");
        assert_eq!(
            Fmt::render(Fmt::Oct, 6, false, &snap("6'b100011"), false),
            "6'o43"
        );
        assert_eq!(
            Fmt::render(Fmt::Dec, 4, false, &snap("4'b1111"), false),
            "15"
        );
        assert_eq!(
            Fmt::render(Fmt::Signed, 4, true, &snap("4'b1111"), false),
            "-1"
        );
        // signedness comes from the signal, not from the format
        assert_eq!(
            Fmt::render(Fmt::Auto, 4, true, &snap("4'b1111"), false),
            "-1"
        );
        // a 26-bit bus, which is the case the old panel drew as "high"
        // 26 bits is 7 hex digits, so the top nibble prints as 0 — the same
        // thing the board's own value badges print (README: "never elided")
        assert_eq!(
            Fmt::render(Fmt::Auto, 26, false, &snap("26'h4c4b20"), false),
            "26'h04c4b20"
        );
        // ascii, most significant byte first
        // Verilog packs a string with the first character in the high byte,
        // so "hi" is 16'h6869, not 16'h6968
        assert_eq!(
            Fmt::render(Fmt::Ascii, 16, false, &snap("16'h6869"), false),
            "hi"
        );
        assert_eq!(
            Fmt::render(Fmt::Ascii, 16, false, &snap("16'h6968"), false),
            "ih"
        );
        assert_eq!(
            Fmt::render(Fmt::Ascii, 8, false, &snap("8'h07"), false),
            "?"
        );
    }

    #[test]
    fn unknowns_never_become_a_digit_that_is_not_there() {
        // lo bits 1 and 3 driven; bits 4,6 are x and bits 5,7 are z
        let mix = Snapshot::Small {
            lo: 0b1010_1010,
            hi: 0b1111_0000,
        };
        assert_eq!(Fmt::render(Fmt::Hex, 8, false, &mix, false), "8'hxa");
        assert_eq!(Fmt::render(Fmt::Auto, 8, false, &mix, false), "8'bzxzx1010");
        assert_eq!(Fmt::render(Fmt::Bin, 8, false, &mix, false), "8'bzxzx1010");
        // an entirely undriven byte is `z`, not 0 and not x
        // z is the 11 code in both halves of the two-bit state encoding
        let allz = Snapshot::Small {
            lo: 0b1111_1111,
            hi: 0b1111_1111,
        };
        assert_eq!(Fmt::render(Fmt::Hex, 8, false, &allz, false), "8'hzz");
        assert_eq!(Fmt::render(Fmt::Auto, 1, false, &allz, false), "z");
        // z against driven bits in the same digit is x: no digit can show both
        let partly = Snapshot::Small {
            lo: 0b0000_0001,
            hi: 0b0000_1000,
        };
        assert_eq!(Fmt::render(Fmt::Hex, 4, false, &partly, false), "4'hx");
    }

    #[test]
    fn invert_changes_what_is_printed_and_how_it_is_drawn() {
        let a = snap("4'b1010");
        assert_eq!(Fmt::render(Fmt::Hex, 4, false, &a, false), "4'ha");
        assert_eq!(Fmt::render(Fmt::Hex, 4, false, &a, true), "4'h5");
        let one = snap("1'b1");
        assert_eq!(Fmt::render(Fmt::Auto, 1, false, &one, false), "1");
        assert_eq!(Fmt::render(Fmt::Auto, 1, false, &one, true), "0");
        let t = trace("top.clk", 1);
        assert_eq!(t.level(&one), Level::High);
        assert_eq!(
            Trace {
                invert: true,
                ..t.clone()
            }
            .level(&one),
            Level::Low
        );
        let z = Snapshot::Small { lo: 1, hi: 1 };
        let x = Snapshot::Small { lo: 0, hi: 1 };
        assert_eq!(t.level(&z), Level::Float);
        assert_eq!(t.level(&x), Level::Unknown);
    }

    #[test]
    fn a_trace_records_changes_not_cycles() {
        let mut t = Trace::new(loc(8), "top.cnt".into(), &val("8'd0"), 0);
        for step in 0..10 {
            t.record(step * 10, &val("8'd0"));
        }
        assert_eq!(t.ev.len(), 1, "an unchanged value costs one entry");
        t.record(100, &val("8'd1"));
        t.record(150, &val("8'd2"));
        assert_eq!(t.ev.len(), 3);
        assert!(
            t.value_at(-1).is_none(),
            "before the trace begins there is no data"
        );
        assert_eq!(t.value_at(0).map(|s| t.show(s)), Some("0".into()));
        assert_eq!(t.value_at(120).map(|s| t.show(s)), Some("1".into()));
        assert_eq!(t.value_at(100_000).map(|s| t.show(s)), Some("2".into()));
        assert_eq!(t.next_edge(0), Some(100));
        assert_eq!(t.next_edge(100), Some(150));
        assert_eq!(t.prev_edge(150), Some(100));
        assert_eq!(t.prev_edge(0), None);
        // nearest_edge snaps to whichever side is closer
        assert_eq!(t.nearest_edge(140), Some(150));
        assert_eq!(t.nearest_edge(120), Some(100));
        assert_eq!(t.nearest_edge(100), Some(100));
    }

    #[test]
    fn the_cap_drops_the_oldest_and_says_so() {
        let mut t = Trace::new(loc(1), "top.clk".into(), &val("1'b0"), 0);
        let changes = (MAX_EV + TRIM_SLACK + 7) as i64;
        for i in 1..=changes {
            t.record(i, &val(if i % 2 == 0 { "1'b0" } else { "1'b1" }));
        }
        assert!(t.ev.len() <= MAX_EV + TRIM_SLACK, "the cap holds");
        assert!(t.ev.len() >= MAX_EV, "and it keeps the whole cap");
        assert!(t.dropped > 0, "truncation must be visible, not silent");
        assert_eq!(t.dropped + t.ev.len(), changes as usize + 1);
        assert_eq!(t.first_t(), Some(t.dropped as i64));
    }

    #[test]
    fn a_reelaborated_width_restarts_the_trace_instead_of_lying() {
        let mut t = Trace::new(loc(8), "top.x".into(), &val("8'd3"), 0);
        t.record(10, &val("12'd3"));
        assert_eq!(t.ev.len(), 1);
        assert_eq!(t.w, 12);
        assert_eq!(t.dropped, 0);
    }

    #[test]
    fn a_value_search_answers_however_the_row_is_printed() {
        let mut t = trace("top.q", 8);
        t.record(t_fs(0.0), &val("8'h00"));
        t.record(t_fs(10.0), &val("8'h0c"));
        t.record(t_fs(20.0), &val("8'bzzzzzzzz"));
        // one row, four ways of naming it
        for want in ["8'h0c", "0c", "12", "8'b00001100", " 12 "] {
            assert!(
                t.value_matches(&t.ev[1].v, want),
                "{want:?} should find a row drawn 8'h0c"
            );
        }
        for want in ["11", "0d", "c0"] {
            assert!(!t.value_matches(&t.ev[1].v, want), "{want:?} should not");
        }
        // undefined bits are searchable in their own right: half the reason to
        // search is finding where a net went x or z
        assert!(
            t.value_matches(&t.ev[2].v, "z"),
            "a floating row answers to z"
        );
        assert!(
            !t.value_matches(&t.ev[0].v, "z"),
            "a driven 0 is not floating"
        );
        assert!(
            !t.value_matches(&t.ev[1].v, "1"),
            "a bus is not matched by its low bit"
        );
        t.record(t_fs(30.0), &val("8'h0x"));
        assert!(
            t.value_matches(&t.ev[3].v, "x"),
            "one unknown bit inside a known-looking bus is findable"
        );
        assert!(
            !t.value_matches(&t.ev[1].v, "x"),
            "a fully driven bus is not"
        );
        assert_eq!(t.hits_for("12"), vec![t_fs(10.0)]);
        assert_eq!(t.hits_for("z"), vec![t_fs(20.0)]);
        assert_eq!(t.find_value(t_fs(0.0), "0c", false), Some(t_fs(10.0)));
        assert_eq!(t.find_value(t_fs(15.0), "0c", true), Some(t_fs(10.0)));
        assert_eq!(
            t.find_value(t_fs(10.0), "0c", false),
            None,
            "a search finds where a row *became* the value, not every moment it held it"
        );
        // a scalar row answers to a bare level character
        let mut c = trace("top.clk", 1);
        c.record(t_fs(0.0), &val("1'b0"));
        c.record(t_fs(5.0), &val("1'b1"));
        assert_eq!(c.hits_for("1"), vec![t_fs(5.0)]);
        assert_eq!(c.hits_for("0"), vec![t_fs(0.0)]);
        assert_eq!(
            c.hits_for(""),
            Vec::<i64>::new(),
            "an empty search marks nothing"
        );
    }

    #[test]
    fn a_labeled_row_shows_the_label_and_keeps_the_name_it_was_found_by() {
        let mut t = trace("top.u_core.mem_axi_awaddr", 32);
        assert_eq!(t.label(), "u_core.mem_axi_awaddr");
        t.alias = Some("awaddr".into());
        assert_eq!(t.label(), "awaddr", "the gutter shows what the user typed");
        assert_eq!(
            t.name, "top.u_core.mem_axi_awaddr",
            "identity stays the signal: hover, copy, the inspector and an export all use it"
        );
        // colour is a display property of the row, not of the signal
        assert_eq!(row_color(&t, 3), pal_rgb(3), "auto colour follows position");
        t.color = Some(7);
        assert_eq!(row_color(&t, 3), pal_rgb(7), "a chosen slot is honoured");
        t.color = None;
        assert_eq!(
            row_color(&t, 3),
            pal_rgb(3),
            "and giving it back puts it back"
        );
    }

    #[test]
    fn labels_keep_the_part_that_tells_signals_apart() {
        assert_eq!(trace("top.clk", 1).label(), "top.clk");
        assert_eq!(trace("top.u_core.u_alu.y", 1).label(), "u_alu.y");
        assert_eq!(trace("top.g_pe[0].q", 1).label(), "g_pe[0].q");
    }

    #[test]
    fn zoom_and_pan_stop_following_the_run() {
        let mut v = View::default();
        v.follow_now(1000);
        assert_eq!(v.t_right_fs, 1000);
        assert!(v.follow);
        v.pan_px(25.0, 2.5);
        assert!(!v.follow);
        assert_eq!(v.t_right_fs, 1010, "25 px at 2.5 px/fs is 10 fs");
        let before = v.px_per_fs;
        v.zoom_by(2.0);
        assert_eq!(v.px_per_fs, before * 2.0);
        v.zoom_by(0.0); // nonsense input changes nothing
        v.zoom_by(-3.0);
        assert_eq!(v.px_per_fs, before * 2.0);
    }

    #[test]
    fn zoom_about_keeps_the_time_under_the_cursor() {
        let mut v = View::default();
        v.px_per_fs = 1.0;
        v.t_right_fs = 1000;
        let geo = |v: &View| Geo {
            plot: egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(500.0, 10.0)),
            rows: vec![],
            first: 0,
            px_per_fs: v.px_per_fs,
            t_right: v.t_right_fs,
            row_h: 0.0,
        };
        // the cursor sits at x=400, 100 px inside a right edge of x=500
        assert_eq!(geo(&v).t_of(400.0), 900);
        v.zoom_about(4.0, 400.0, 500.0, 1.0);
        assert_eq!(v.px_per_fs, 4.0);
        assert_eq!(
            geo(&v).t_of(400.0),
            900,
            "the time under the cursor is the same"
        );
    }

    #[test]
    fn fit_brings_the_whole_recorded_run_into_view() {
        let mut t = Trace::new(loc(1), "top.a".into(), &val("1'b0"), t_fs(0.0));
        t.record(t_fs(500.0), &val("1'b1"));
        let mut v = View::default();
        v.fit(&[t], 1000.0);
        let span_px = (t_fs(500.0) - t_fs(0.0)) as f64 * v.px_per_fs;
        assert!(span_px <= 1000.0, "fit must fit: {span_px} px");
        assert!(
            span_px > 800.0,
            "fit should not leave a huge margin: {span_px} px"
        );
        assert!(!v.follow);
    }

    #[test]
    fn a_jump_only_pans_when_the_target_is_off_screen() {
        let mut v = View::default();
        // 1 px per fs, right edge at 1000 fs, 500 px wide => window is 500..1000
        v.px_per_fs = 1.0;
        v.t_right_fs = 1000;
        v.ensure_visible(700, 1.0, 500.0);
        assert_eq!(v.t_right_fs, 1000, "already visible, so nothing moves");
        v.ensure_visible(1200, 1.0, 500.0);
        assert_eq!(v.t_right_fs, 1225, "panned forward, with 25 fs of air");
        assert!(!v.follow, "a jump out of the window stops following");
        v.ensure_visible(400, 1.0, 500.0);
        assert_eq!(
            v.t_right_fs, 875,
            "panned back, 400 now 25 fs inside the left edge"
        );
        // no geometry yet (nothing painted): a jump must not invent a window
        let before = v.t_right_fs;
        v.ensure_visible(9_000_000, 0.0, 0.0);
        assert_eq!(v.t_right_fs, before);
    }

    #[test]
    fn row_hit_testing_maps_a_screen_y_to_a_trace() {
        let g = Geo {
            plot: egui::Rect::from_min_max(egui::pos2(0.0, 10.0), egui::pos2(100.0, 110.0)),
            rows: vec![
                egui::Rect::from_min_max(egui::pos2(0.0, 10.0), egui::pos2(100.0, 30.0)),
                egui::Rect::from_min_max(egui::pos2(0.0, 31.0), egui::pos2(100.0, 51.0)),
            ],
            first: 3,
            px_per_fs: 1.0,
            t_right: 0,
            row_h: 20.0,
        };
        assert_eq!(g.row_at(9.0), None, "the ruler is not a row");
        assert_eq!(g.row_at(10.0), Some(3));
        assert_eq!(g.row_at(31.0), Some(4));
    }
}
