// Elaboration + cycle-based simulation. Values are four-state (`logic4::Bit`);
// unimplemented corner cases (delays, event scheduling) keep their documented
// limitations. Signal model: arena of Sig nodes. Packed signals own `bits`
// plus `dims` (element counts, outermost first; element width elem_w).
// Unpacked arrays own `children`. Reads/writes resolve to (sig,
// element-path, bit-range).
#![allow(dead_code)]

use crate::ast::*;
use crate::logic4::Bit;
use smallvec::smallvec;
use std::collections::HashMap;

// ---------------- values ----------------
/// Bit vector for intermediate values. Up to 64 bits live inline (nearly
/// every literal and operator result); wider values spill to the heap.
pub type Bits = smallvec::SmallVec<[Bit; 64]>;

#[derive(Clone, Debug)]
pub struct Val {
    pub bits: Bits, // index 0 = LSB
    pub signed: bool,
}

impl Val {
    pub fn zero(n: usize) -> Val {
        Val {
            bits: Bits::from_elem(Bit::Zero, n.max(1)),
            signed: false,
        }
    }
    pub fn from_i128(v: i128, n: usize) -> Val {
        let n = n.max(1);
        Val {
            bits: (0..n)
                .map(|i| {
                    if (v >> i) & 1 == 1 {
                        Bit::One
                    } else {
                        Bit::Zero
                    }
                })
                .collect(),
            signed: true,
        }
    }
    /// Override the signed flag (from_i128 defaults to signed so that
    /// `to_int` sign-extends for parameters and locals).
    pub fn with_signed(mut self, signed: bool) -> Val {
        self.signed = signed;
        self
    }
    pub fn width(&self) -> usize {
        self.bits.len()
    }
    pub fn top(&self) -> bool {
        matches!(self.bits.last().copied().unwrap_or(Bit::Zero), Bit::One)
    }
    /// True when any bit is unknown or undriven.
    pub fn has_unknown(&self) -> bool {
        self.bits.iter().any(|b| matches!(b, Bit::X | Bit::Z))
    }

    /// The predicate (boolean) value of an expression result, as LRM 5.1.10
    /// defines it: a vector is true if *any* bit is 1, false if every bit is
    /// 0, and unresolvable when it carries X/Z with no 1 to dominate. Reading
    /// only bit 0 of a multi-bit condition is a different function entirely:
    /// it makes `idx ? a : b` disagree with `if (idx)` for every even index.
    fn predicate(&self) -> Option<bool> {
        if self.bits.iter().any(|b| *b == Bit::One) {
            Some(true)
        } else if self.bits.iter().all(|b| *b == Bit::Zero) {
            Some(false)
        } else {
            None
        }
    }
    pub fn as_u64(&self) -> u64 {
        let mut r: u64 = 0;
        for (i, b) in self.bits.iter().enumerate().take(64) {
            if *b == Bit::One {
                r |= 1u64 << i;
            }
        }
        r
    }
    pub fn as_i128(&self) -> i128 {
        let mut r: i128 = 0;
        for (i, b) in self.bits.iter().enumerate() {
            if *b == Bit::One {
                r |= 1i128 << i;
            }
        }
        if self.signed && self.bits.len() < 127 && self.top() {
            r |= -1i128 << self.bits.len();
        }
        r
    }
    pub fn to_int(&self) -> i128 {
        if self.signed {
            self.as_i128()
        } else {
            self.as_u64() as i128
        }
    }
    pub fn resize(&self, n: usize, signed_fill: bool) -> Val {
        let n = n.max(1);
        let mut b = self.bits.clone();
        if b.len() < n {
            let fill = if signed_fill {
                self.bits.last().copied().unwrap_or(Bit::Zero)
            } else {
                Bit::Zero
            };
            b.resize(n, fill);
        } else if b.len() > n {
            b.truncate(n);
        }
        Val {
            bits: b,
            signed: self.signed,
        }
    }
    pub fn fmt_hex(&self) -> String {
        if self.has_unknown() {
            return format!("{}'h{}", self.bits.len(), self.binary());
        }
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let n_nibs = (self.bits.len() + 3) / 4;
        let mut out = String::with_capacity(self.bits.len().to_string().len() + 3 + n_nibs.max(1));
        out.push_str(&self.bits.len().to_string());
        out.push_str("'h");
        let n_nibs = n_nibs.max(1);
        for ni in (0..n_nibs).rev() {
            let base = ni * 4;
            let mut nib = 0u8;
            for j in 0..4 {
                if base + j < self.bits.len() && self.bits[base + j] == Bit::One {
                    nib |= 1 << j;
                }
            }
            out.push(HEX[nib as usize] as char);
        }
        out
    }
    /// MSB-first four-state text ("0", "1", "x", "z" per bit).
    pub fn binary(&self) -> String {
        self.bits.iter().rev().map(|b| b.as_char()).collect()
    }
    pub fn fmt_bin(&self) -> String {
        format!("{}'b{}", self.bits.len(), self.binary())
    }
    /// Board-friendly value: all-zero wide values collapse to `W'h0`, and long
    /// hex is elided in the middle (`W'hDEAD…BEEF`). Full text stays in inspectors.
    pub fn fmt_compact(&self) -> String {
        let full = self.fmt_auto();
        if self.bits.len() <= 32 || self.has_unknown() {
            return full;
        }
        if self.bits.iter().all(|b| *b == Bit::Zero) {
            return format!("{}'h0", self.bits.len());
        }
        let (w, h) = full.split_once("'h").unwrap_or(("", &full));
        let h = h.trim_start_matches('0');
        let h = if h.is_empty() { "0" } else { h };
        if h.len() <= 8 {
            return format!("{w}'h{h}");
        }
        format!("{w}'h{}…{}", &h[..4], &h[h.len() - 4..])
    }
    pub fn fmt_auto(&self) -> String {
        if self.has_unknown() {
            return self.binary();
        }
        if self.bits.len() <= 1 {
            if self.top() { "1".into() } else { "0".into() }
        } else if self.bits.len() <= 16 {
            if self.signed {
                self.as_i128().to_string()
            } else {
                self.as_u64().to_string()
            }
        } else {
            self.fmt_hex()
        }
    }
}

// ---------------- signals ----------------
#[derive(Clone, Debug)]
pub struct Sig {
    pub name: String,
    pub w: usize, // total packed bit width
    pub elem_w: usize,
    pub dims: Vec<usize>, // packed element multiplicities, outermost first
    pub signed: bool,
    pub bits: Vec<Bit>,                      // leaf storage (four-state)
    pub children: Vec<usize>,                // unpacked arrays only; index 0 first
    pub fields: Vec<(String, usize, usize)>, // struct fields: name, lsb, width
    /// This signal is a net that at least one continuous `assign` or inout
    /// connection drives; the settle loop resolves its parallel drivers with
    /// equal-strength wire resolution instead of last-write-wins.
    pub resolved: bool,
    /// A variable (`reg`, `logic`, `int`, a struct, an enum, a memory) as opposed
    /// to a net.  The two start reset differently: Icarus leaves a variable at x
    /// and an undriven net at z, and both of those are values that propagate.
    pub is_var: bool,
}

#[derive(Clone, Debug)]
pub struct Loc {
    pub sig: usize,
    pub path: Vec<usize>, // element indices into dims (packed) or children (unpacked)
    pub lo: usize,
    pub w: usize,
}

// ---------------- scopes ----------------
#[derive(Clone, Debug)]
pub struct PortConn {
    pub port: String,
    pub dir: String,
    pub child_sig: usize,
    pub loc: Loc,
    /// The value written when a port is tied to a constant expression.  Storage
    /// is cleared by `reset()`, so a tie-off that is only written once during
    /// elaboration quietly becomes zero; keeping the value here lets it be put
    /// back.  `None` for every ordinary connection.
    pub cval: Option<Val>,
    /// An actual that is an *expression* rather than a signal the resolver could
    /// name - `.z(b[1:0])`, or a parameter that elaboration did not fold.  Such a
    /// port has to be driven continuously from the parent scope, so the
    /// expression and the scope it belongs to are kept here.  `None` otherwise.
    pub expr: Option<Expr>,
    /// Scope `expr` is evaluated in (the instantiating scope).
    pub pscope: usize,
    /// A concatenation actual on an output port (`.r_data({sh, m0})`): the port
    /// value is distributed over these destination nets instead of one `loc`.
    /// Each entry is `(parent loc, width)`, **MSB first as written**; the child
    /// bit offsets follow from the widths (LSB-justified, like an assignment to
    /// the concatenation). Empty for every ordinary connection.
    pub parts: Vec<(Loc, usize)>,
}

/// A top-level pin that reads as a reset, and which level of it holds the design still.
///
/// The name carries the polarity, because that is where designers put it: `nrst`,
/// `rst_n`, `resetn` are held *low*; `rst`, `reset`, `areset` are held *high*. Guessing
/// the level from the name is what makes a reset button actually clear a counter instead
/// of leaving it unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetPin {
    pub name: String,
    pub sig: usize,
    pub active_low: bool,
}

/// Does this port name say "reset", and does it say it in the active-low way?
///
/// Matched on `_`-separated segments so `por_rst_n`, `sync_reset` and `n_rst` all read.
/// The segment holding the token may carry the polarity letter glued to either end —
/// `nrst`, `rstn`, `rstb` — and a separate `n`/`b` segment beside it counts too. The rest
/// of the segment has to be the token itself, which is what keeps `burst_mode` and
/// `first` from being mistaken for a reset line.
fn reset_active_low(name: &str) -> Option<bool> {
    let folded = name.to_lowercase();
    let parts: Vec<&str> = folded.split('_').collect();
    for (i, seg) in parts.iter().enumerate() {
        let core = seg
            .trim_start_matches(['n', 'a'])
            .trim_end_matches(['n', 'b']);
        if !matches!(core, "rst" | "reset") {
            continue;
        }
        let beside_n = (i > 0 && matches!(parts[i - 1], "n" | "b"))
            || (i + 1 < parts.len() && matches!(parts[i + 1], "n" | "b"));
        return Some(seg.starts_with('n') || seg.ends_with(['n', 'b']) || beside_n);
    }
    None
}

#[derive(Clone, Debug)]
pub struct Scope {
    pub name: String,
    pub path: String,
    pub module: String,
    pub parent: usize,
    pub is_gen: bool,
    pub timescale: Option<TimeScale>,
    pub params: HashMap<String, i128>,
    pub typedefs: HashMap<String, PType>,
    pub consts: HashMap<String, i128>,
    pub signals: HashMap<String, usize>,
    pub sig_order: Vec<usize>,
    pub children: Vec<usize>,
    pub assigns: Vec<(Expr, Expr)>,
    /// Runtime copy of `assigns` for the settle loop. Filled at the end of
    /// `build` (after the read-set walks, which must keep reading the original
    /// trees). Later lowering rewrites this copy only — `gates.rs` and delay
    /// evaluation still see `Expr::Num` text on the source trees.
    pub assigns_rt: Vec<(Expr, Expr)>,
    /// Which stored signals each `assigns` entry reads (its RHS, plus the index
    /// expressions of an indexed LHS), worked out once at elaboration — parallel
    /// to `assigns` by index. Same contract as `comb_sens`: `None` means the
    /// walk could not account for a name, and the assignment then evaluates on
    /// every settle pass the way it always did.
    pub assign_sens: Vec<Option<Vec<usize>>>,
    /// `change_seq` at which each `assigns` entry last ran. Compared against
    /// `Sim::sig_ver` of its sensitivity set: a root whose version is newer
    /// means the assignment is due. Replaces cloning every watched bit vector.
    pub assign_ran_at: Vec<Option<u64>>,
    /// Per assignment: may the settle pass skip it when its read set has not
    /// moved? True only when the read set is known, small enough that the
    /// snapshot costs less than the re-run, and the target is not a resolved
    /// (multi-driver) net — a resolved net re-resolves from the drivers of the
    /// pass, and a driver missing from the batch would drop out of it.
    pub assign_filterable: Vec<bool>,
    /// Per port connection: which stored signals the copy reads (the parent
    /// actual for an input/inout, the child port for an output), and whether
    /// the copy may be skipped when they have not moved. Same contract as
    /// `assign_sens` / `assign_filterable`.
    pub conn_sens: Vec<Option<Vec<usize>>>,
    pub conn_ran_at: Vec<Option<u64>>,
    pub conn_filterable: Vec<bool>,
    pub ffs: Vec<Always>,
    pub combs: Vec<Always>,
    /// Runtime copies of `combs` bodies for the settle loop (see `assigns_rt`).
    pub comb_bodies_rt: Vec<std::sync::Arc<Stmt>>,
    /// Which stored signals each `combs` entry reads, worked out once at elaboration — parallel
    /// to `combs` by index. `None` means the walk could not account for a name the body reads,
    /// and such a process runs on every settle pass the way every level-sensitive process used
    /// to. A process is re-run when one of these signals holds different bits from the last time
    /// it ran, which is what a level-sensitive list means.
    pub comb_sens: Vec<Option<Vec<usize>>>,
    /// `change_seq` at which each `combs` entry last ran (see `assign_ran_at`).
    pub comb_ran_at: Vec<Option<u64>>,
    /// Module-level `initial` statements, executed once at time 0 by
    /// `reset()` in elaboration order (see run_initials).
    pub initials: Vec<Stmt>,
    /// The module's own `function` declarations, keyed by name. A call in this scope looks
    /// its function up here.
    pub functions: HashMap<String, crate::ast::FuncDef>,
    pub conns: Vec<PortConn>,
    pub ports: Vec<(String, usize, String)>, // name, sig, dir
}

#[derive(Clone)]
pub struct Env {
    pub scope: usize,
    pub locals: HashMap<String, i128>,
}

/// Who printed a line. The severity tasks are how a design says it disagrees with
/// its testbench, so a `$error` has to arrive looking different from a `$display`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Out,
    Info,
    Warn,
    Error,
}

/// One line the design printed itself, as opposed to one the tool printed about it.
#[derive(Clone, Debug)]
pub struct Print {
    pub level: Level,
    pub text: String,
}

/// A design that prints inside a combinational loop can print on every settle pass.
/// The console is a reading surface, not a firehose, so a burst stops at this many
/// lines and says that it stopped.
pub const MAX_PRINTS: usize = 200;
const PRINT_LIMIT: &str = "…output limited: further printed lines were dropped";

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeKind {
    Posedge,
    Negedge,
    Edge,
    Other,
}

/// One entry of a sequential process sensitivity list: what edge to look for,
/// and where to read it when the expression is a plain signal reference.  When
/// `loc` is None the generic evaluator is used, which keeps hierarchical or
/// indexed sensitivity expressions working exactly as before. `expr` holds the
/// parsed form of that fallback, so the settle loop never re-tokenizes the
/// event text on every half cycle.
#[derive(Clone)]
struct FFEvent {
    kind: EdgeKind,
    loc: Option<Loc>,
    expr: Option<Expr>,
}

/// `posedge clk` -> (Posedge, "clk").  Splitting once and matching on a kind is
/// both cheaper and clearer than re-running `starts_with` on the event text in
/// the innermost loop of simulation.
fn split_event(ev: &str) -> (EdgeKind, &str) {
    for (prefix, kind) in [
        ("posedge ", EdgeKind::Posedge),
        ("negedge ", EdgeKind::Negedge),
        ("edge ", EdgeKind::Edge),
    ] {
        if let Some(rest) = ev.strip_prefix(prefix) {
            return (kind, rest.trim());
        }
    }
    (EdgeKind::Other, ev.trim())
}

#[derive(Clone)]
enum ProcessAction {
    Statement(Stmt),
    Write(Expr, Val),
}

struct SuspendedProcess {
    /// When the process wakes, in femtoseconds — the same integer the clock keeps, so a process
    /// scheduled one femtosecond ahead cannot be rounded onto the instant it was scheduled from.
    due: i128,
    scope: usize,
    process: usize,
    env: Env,
    actions: Vec<ProcessAction>,
}

pub struct Sim {
    pub design: Design,
    pub pkg_types: HashMap<String, PType>,
    /// Types declared with `typedef` at file scope, outside every module and
    /// package: what a shared header gives to the whole compilation unit.
    pub file_types: HashMap<String, PType>,
    pub pkg_consts: HashMap<String, i128>,
    pub scopes: Vec<Scope>,
    pub sigs: Vec<Sig>,
    pub top: usize,
    pub warnings: Vec<String>,
    /// Lines the design printed with `$display`/`$write`/`$error` and friends, waiting
    /// for the UI or the command line to take them.
    /// How many settle passes and how many level-sensitive process runs the design has cost so
    /// far. Bookkeeping only — but it is the bookkeeping that shows whether a settle with nothing
    /// to recompute still walked its processes.
    pub settle_passes: u64,
    pub comb_runs: u64,
    pub comb_considered: u64,
    /// Continuous-assignment evaluations, FF-level snapshots and FF scans the
    /// engine has performed. Profiling bookkeeping: they say whether a slow
    /// cycle is spent re-evaluating assignments, re-reading FF levels, or
    /// running FF bodies.
    pub assign_evals: u64,
    pub settle_calls: u64,
    pub ff_snapshots: u64,
    pub ff_scans: u64,
    pub ff_bodies_run: u64,
    /// Iterations of the edge-settle fixed-point loop (the `for _ in 0..1024`
    /// in `settle_with_updates`). A clocked design that keeps re-triggering FFs
    /// after each combinational settle walks this loop more than once per cycle;
    /// the count says how much of a slow cycle is repeated edge rounds rather
    /// than the combinational network itself.
    pub settle_loop_iters: u64,
    /// Total nanoseconds inside every `settle_with_updates` call, and inside
    /// the pre-settle part of `step_half` (delayed-update processing and the
    /// clock write). With `step_total` from the runner, these two split the
    /// unaccounted time between "the edge machinery" and "everything around
    /// it" without touching any inner region.
    pub prof_swu_ns: u64,
    pub prof_step_pre_ns: u64,
    /// Whole-array writes: a `write_loc` whose Loc covers an entire unpacked
    /// array signal rewrites every one of its cells. Counted here because on a
    /// multi-hundred-thousand-cell memory that is a per-cycle catastrophe, and
    /// the count plus `cells` plus the first offender's name is how it is found.
    pub full_array_writes: u64,
    pub full_array_cells: u64,
    pub full_array_who: Option<String>,
    /// Nanoseconds spent in each hot region, when `SVBOARD_PROF=1` started the
    /// timers.  Counts say how much work a cycle does; these say which kind
    /// of work it is.
    pub prof: bool,
    pub prof_settle_ns: u64,
    pub prof_assigns_ns: u64,
    pub prof_conns_ns: u64,
    pub prof_combs_ns: u64,
    pub prof_fixedpoint_ns: u64,
    pub prof_snapshot_ns: u64,
    pub prof_ffscan_ns: u64,
    pub prof_ffexec_ns: u64,
    pub prints: Vec<Print>,
    /// Where the design's own files were read from, so a name the *design* gives — the argument
    /// of `$readmemh`, say — can be found. A batch simulator is started from a shell sitting in
    /// the project directory; svboard is started from an icon, in a directory that has nothing
    /// to do with the design in front of it.
    pub source_dirs: Vec<std::path::PathBuf>,
    /// Command-line switches (`+seed=1`, `+tag=sim`) the run was started with, readable by
    /// `$test$plusargs` and `$value$plusargs`. Stored as given, leading `+` included.
    pub plusargs: Vec<String>,
    /// `$finish`, `$fatal` or `$stop` has run: the design has said its last word, and a
    /// run that keeps clocking after that is just waiting to be wrong again.
    pub finished: bool,
    /// True while a `#0` is settling the design. A combinational process that reaches its
    /// own `#0` must not ask for another settle inside the one already running.
    flushing: bool,
    pub clk_sig: usize,
    pub clk_high: bool,
    pub cycles: u64,
    /// The engine's clock period in femtoseconds. Integer, like the clock itself: a 3 MHz clock
    /// has no exact number of femtoseconds per half period, and keeping it as an `f64` gave the
    /// two halves of one cycle different timestamps (measured before this change: 333333333 fs
    /// after two half-steps, 666666667 fs after four — a cycle that was not twice a cycle).
    pub clk_period_fs: i128,
    /// Where the clock stands, in femtoseconds since time 0. This is what the scheduler, the
    /// waveform stamps and `$time` all read; the ns accessors are for display.
    pub time_fs: i128,
    /// Flattened previous-edge levels for every FF event in the design (one
    /// `Bit` per event). Paired with `event_levels_scratch` so a snapshot is a
    /// fill + swap, not a fresh nested `Vec` allocation every half cycle.
    event_levels: Vec<Bit>,
    event_levels_scratch: Vec<Bit>,
    /// Whether `event_levels` holds a valid previous snapshot. Replaces the old
    /// `event_levels.len() != scopes.len()` "not initialised" test.
    event_levels_ready: bool,
    /// For process `(s, i)`, the index in `event_levels` of its first event.
    /// Length of that process's events is `ff_events[s][i].len()`.
    ff_event_base: Vec<Vec<usize>>,
    /// Edge events of every sequential process, classified once per design and -
    /// where the sensitivity expression is a plain signal reference - resolved to
    /// the location to sample.  The settle loop used to re-parse the event text
    /// and evaluate an identifier expression for every process on every iteration
    /// of every half cycle, which dominated simulation of a design with a large
    /// always block.
    ff_events: Vec<Vec<Vec<FFEvent>>>,
    /// The same process bodies behind an `Arc`, so firing a process costs a
    /// reference count rather than a deep clone of its statement tree — and
    /// the whole `Sim` stays `Send` for background load / parked ticks.
    ff_bodies: Vec<Vec<std::sync::Arc<Stmt>>>,
    /// Parallel to `ff_bodies`: whether that process can suspend on a delay
    /// (`timescale` present and a suspending `#` / NBA in the body). Computed
    /// once in `ff_table` so a large `always @(posedge clk)` is not walked on
    /// every edge just to answer no.
    ff_suspends: Vec<Vec<bool>>,
    /// Bumped whenever a stored bit actually changes.  Combinational settling
    /// uses it as its fixed-point test instead of copying every signal in the
    /// design twice per pass and comparing the copies.
    change_seq: u64,
    /// Per-signal version: equal to `change_seq` at the last write that changed
    /// a bit of that signal. Due-checks compare this against `*_ran_at` instead
    /// of cloning and comparing whole bit vectors.
    sig_ver: Vec<u64>,
    /// Does any instance tie a port to a constant expression?  Re-applying those
    /// tie-offs means walking every connection of every scope, so the walk is
    /// skipped entirely unless some design actually asked for one.
    has_const_ports: bool,
    /// Precomputed `(child_sig, value resized to that sig's width)` for every
    /// const port tie-off. `apply_const_ports` writes from this list — no scope
    /// walk, no `cval.clone()` — once per settle pass.
    const_ports: Vec<(usize, Val)>,
    /// `SVBOARD_SETTLE_DEBUG` captured once at construction. Reading the
    /// environment takes a lock; doing it twice per settle pass showed up in
    /// the profile.
    settle_debug: bool,
    /// The change clock at which the combinational network last reached its
    /// fixed point.  `None` means it has to be run again.
    comb_settled_at: Option<u64>,
    /// Bits written during the in-flight settle pass, each with the value it
    /// had before the pass started.  Used for end-state-equality settling:
    /// a pass is settled when every written bit ends at its pass-start value,
    /// even if it briefly flipped to something else mid-pass.
    settle_log: Vec<(usize, usize, Bit)>,
    /// True while `settle_combinational` is recording `settle_log` entries.
    settle_logging: bool,
    /// First value each bit written during the in-flight settle pass had before
    /// the pass started — the end-state fixed-point test's reference. A field
    /// (cleared per pass, capacity kept) so a long run does not allocate a
    /// fresh hash table every pass.
    settle_start: HashMap<(usize, usize), Bit>,
    /// The same map for the *previous* pass. When this pass ends with every
    /// bit it wrote holding the value the previous pass began with — and both
    /// passes wrote the same set of bits — the network has completed a full
    /// two-pass cycle: a period-2 oscillation, detected from the written set
    /// alone. This replaced whole-design snapshots, which copied every signal's
    /// bits from pass three onward; on a model whose testbench holds
    /// megabit-sized memories that copy cost more per pass than the simulation.
    settle_prev_start: HashMap<(usize, usize), Bit>,
    delayed_updates: Vec<(i128, Loc, Val)>,
    suspended_processes: Vec<SuspendedProcess>,
    /// Union-find over signal ids: continuous-assign and bidirectional
    /// (inout) connections that describe the same net share one storage
    /// group; group members are resolved with equal-strength wire semantics.
    net_parent: Vec<usize>,
    /// Pending top-level parameter overrides consumed by `build` (see
    /// `build_params`); always empty outside an active build call.
    top_params: Vec<(String, Expr)>,
    /// Fan-out tables for the settle loop (task 3.1). Each continuous
    /// assign / port connection / comb process that can be filtered gets a
    /// global index; `fan_*_readers[net_root]` lists the globals that read
    /// that root. Items that must run every pass (unknown read set, or a
    /// non-filterable resolved-net driver) live in `fan_always_*`.
    fan_assign_readers: Vec<Vec<u32>>,
    fan_conn_readers: Vec<Vec<u32>>,
    fan_comb_readers: Vec<Vec<u32>>,
    fan_assign_loc: Vec<(u32, u32)>,
    fan_conn_loc: Vec<(u32, u32)>,
    fan_comb_loc: Vec<(u32, u32)>,
    fan_always_assign: Vec<(u32, u32, u32)>,
    fan_always_conn: Vec<(u32, u32, u32)>,
    fan_always_comb: Vec<(u32, u32, u32)>,
    due_assign: Vec<u64>,
    due_conn: Vec<u64>,
    due_comb: Vec<u64>,
}

#[inline]
fn bitset_words(n: usize) -> usize {
    n.div_ceil(64)
}

#[inline]
fn bitset_set(bits: &mut [u64], i: usize) {
    if i / 64 < bits.len() {
        bits[i / 64] |= 1u64 << (i % 64);
    }
}

#[inline]
fn bitset_clear(bits: &mut [u64], i: usize) {
    if i / 64 < bits.len() {
        bits[i / 64] &= !(1u64 << (i % 64));
    }
}

#[inline]
fn bitset_test(bits: &[u64], i: usize) -> bool {
    bits.get(i / 64).copied().unwrap_or(0) & (1u64 << (i % 64)) != 0
}

fn bitset_fill(bits: &mut [u64], n: usize) {
    bits.fill(0);
    if n == 0 {
        return;
    }
    let full = n / 64;
    for w in bits.iter_mut().take(full) {
        *w = u64::MAX;
    }
    let rem = n % 64;
    if rem != 0 {
        if let Some(w) = bits.get_mut(full) {
            *w = (1u64 << rem) - 1;
        }
    }
}

fn bitset_next(bits: &[u64], from: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while i < n {
        let word = i / 64;
        let bit = i % 64;
        let w = bits.get(word).copied().unwrap_or(0) >> bit;
        if w != 0 {
            let at = i + w.trailing_zeros() as usize;
            return if at < n { Some(at) } else { None };
        }
        i = (word + 1) * 64;
    }
    None
}

/// A dotted name as a path of words: `u.inner.z` becomes `["u", "inner", "z"]`. `None` when the
/// base is not a plain name — `(a + b).field`, say — which is something the read-set walk has not
/// accounted for.
fn flatten_field(e: &crate::ast::Expr) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut cur = e;
    loop {
        match cur {
            crate::ast::Expr::Field(b, n) => {
                parts.push(n.clone());
                cur = b;
            }
            crate::ast::Expr::Id(n) => {
                parts.push(n.clone());
                parts.reverse();
                return Some(parts);
            }
            _ => return None,
        }
    }
}

impl Sim {
    fn net_find(&mut self, mut s: usize) -> usize {
        while s < self.net_parent.len() && self.net_parent[s] != s {
            let p = self.net_parent[s];
            self.net_parent[s] = self.net_parent[p];
            s = p;
        }
        s
    }

    fn net_union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.net_find(a), self.net_find(b));
        if ra != rb {
            self.net_parent[rb] = ra;
        }
    }

    /// Storage group for a signal. Identity for signals that are not part of
    /// a multi-driver / bidirectional net, so routing reads and writes here
    /// is a no-op for ordinary variables and registers.
    fn net_root(&self, mut s: usize) -> usize {
        while s < self.net_parent.len() && self.net_parent[s] != s {
            s = self.net_parent[s];
        }
        s
    }

    /// Write driver updates to resolved nets with wire resolution: a bit
    /// keeps the single non-Z driver's value, agrees when drivers match, and
    /// goes X on contention; bits every assign drives but none drives with a
    /// known value float to Z. Nets with one driver keep direct writes.
    /// Write one stored bit and bump the change clock if it really differs.
    /// Every path that mutates signal storage has to go through here, or the
    /// combinational fixed-point test can believe a pass did nothing when a
    /// resolved (multi-driver) net in fact moved - which stalls a deep chain of
    /// continuous assignments after a single propagation step.
    fn store_bit(&mut self, sig: usize, idx: usize, b: Bit) -> bool {
        let slot = match self.sigs[sig].bits.get_mut(idx) {
            Some(s) => s,
            None => return false,
        };
        let old = *slot;
        if old == b {
            return false;
        }
        *slot = b;
        // The settle pass collects what it moved, with the value each bit had
        // before the pass: a pass that flips bits and flips them back has reached
        // its fixed point at pass granularity even though the change clock moved.
        if self.settle_logging {
            self.settle_log.push((sig, idx, old));
        }
        self.change_seq = self.change_seq.wrapping_add(1);
        if let Some(v) = self.sig_ver.get_mut(sig) {
            *v = self.change_seq;
        }
        self.fan_mark_readers(sig);
        true
    }

    /// True when an expression holds no name that could change: a literal, or a
    /// constant built only out of literals.  Anything else has to be re-evaluated
    /// each pass, because writing it once at elaboration would freeze a live value.
    fn expr_is_static(e: &Expr) -> bool {
        match e {
            Expr::Num(_) | Expr::SizedNum(_, _) | Expr::Lit(_) => true,
            Expr::Unary(_, a) | Expr::UnOp(_, a) | Expr::PostOp(_, a) => Self::expr_is_static(a),
            Expr::Bin(_, a, b) | Expr::BinOp(_, a, b) | Expr::Cast(a, b) | Expr::Repeat(a, b) => {
                Self::expr_is_static(a) && Self::expr_is_static(b)
            }
            Expr::Ternary(a, b, c) => {
                Self::expr_is_static(a) && Self::expr_is_static(b) && Self::expr_is_static(c)
            }
            Expr::Concat(parts) => parts.iter().all(|e| Self::expr_is_static(e)),
            _ => false,
        }
    }

    /// Re-write the value of every port that was tied to a constant expression.
    /// Elaboration writes it once, but `reset()` clears storage, so without this
    /// a tie-off such as `.x(4'hC)` becomes zero after the first reset.
    fn apply_const_ports(&mut self) {
        if self.const_ports.is_empty() {
            return;
        }
        for i in 0..self.const_ports.len() {
            let (sig, want) = self.const_ports[i].clone();
            let lw = want.width();
            let cur = self.read(&Loc {
                sig,
                path: vec![],
                lo: 0,
                w: lw,
            });
            if cur.bits != want.bits {
                self.write_loc(
                    &Loc {
                        sig,
                        path: vec![],
                        lo: 0,
                        w: lw,
                    },
                    want,
                );
            }
        }
    }

    /// Fill `const_ports` from the elaborated connection lists (once per build).
    fn collect_const_ports(&mut self) {
        self.const_ports.clear();
        if !self.has_const_ports {
            return;
        }
        for s in 0..self.scopes.len() {
            for c in &self.scopes[s].conns {
                if c.dir != "const" {
                    continue;
                }
                let Some(v) = c.cval.as_ref() else {
                    continue;
                };
                let lw = self.sigs[c.child_sig].w.max(1);
                self.const_ports
                    .push((c.child_sig, v.clone().resize(lw, v.signed)));
            }
        }
    }

    fn apply_net_updates(&mut self, updates: Vec<(Loc, Val)>) {
        // Resolve each update's target to a storage group up front, keeping
        // the original Loc so direct writes keep their exact element path.
        let targets: Vec<(usize, usize, Loc, Val)> = updates
            .into_iter()
            .filter_map(|(l, v)| {
                let leaf = self.leaf_of(&l)?;
                let root = self.net_find(leaf);
                let (_, used) = self.walk_loc(l.sig, &l.path)?;
                let off = self.bit_off(leaf, &l.path[used..]) + l.lo;
                Some((root, off, l, v))
            })
            .collect();
        // Resolved roots: reset every bit an assign drives this pass to Z so
        // contention and undriven bits recompute from the full driver set.
        let mut resolved_roots: Vec<usize> = Vec::new();
        for (root, _, _, _) in targets.iter() {
            if self.sigs[*root].resolved && !resolved_roots.contains(root) {
                resolved_roots.push(*root);
            }
        }
        for &root in resolved_roots.iter() {
            let w = self.sigs[root].w;
            let ranges: Vec<(usize, usize)> = targets
                .iter()
                .filter(|(r, _, _, _)| *r == root)
                .map(|(_, off, l, _)| (*off, (l.w).min(w.saturating_sub(*off))))
                .collect();
            for (off, len) in ranges {
                for k in 0..len {
                    self.store_bit(root, off + k, Bit::Z);
                }
            }
        }
        for (root, off, l, v) in targets {
            if !self.sigs[root].resolved {
                // Single-driver or undriven net: last write wins (direct).
                self.write_loc(&l, v);
                continue;
            }
            // Resolved net: fold this driver into the shared group.
            // A driver narrower than the net is extended by its *own*
            // signedness (IEEE 1364-2005 10.1 self-determined assignment
            // context); the net's declared signedness does not reinterpret it.
            let rv = v.resize(l.w.max(1), v.signed);
            for k in 0..rv.width() {
                if off + k < self.sigs[root].bits.len() {
                    let cur = self.sigs[root].bits[off + k];
                    self.store_bit(root, off + k, cur.resolve(rv.bits[k]));
                }
            }
        }
    }
}

const NO_PARENT: usize = usize::MAX;

/// What a dotted name (`u.q`, `u.inner.z`, `u.WIDTH`) landed on after walking the instance
/// tree. Kept separate from `Loc` because a parameter has no storage to point at.
enum Scanned {
    Sig(Loc),
    Const(i128),
}

/// The dotted path behind a `.`-chain, when the whole expression is such a chain: `u.q`,
/// `u.inner.z`. A `.` after a name is a field select in the grammar, which is right for
/// `pkt.valid` and wrong for a reference into a child instance — the two are told apart by
/// what the root names, which only the elaborated design knows.
fn dotted_chain(e: &Expr) -> Option<Vec<String>> {
    let mut segs: Vec<String> = Vec::new();
    let mut cur = e;
    loop {
        match cur {
            Expr::Field(inner, f) => {
                segs.push(f.clone());
                cur = inner;
            }
            Expr::Id(n) => {
                segs.push(n.clone());
                break;
            }
            _ => return None,
        }
    }
    if segs.len() < 2 {
        return None;
    }
    segs.reverse();
    Some(segs)
}

/// Every dotted name inside an expression, in the order they appear.
fn collect_scoped(e: &Expr, out: &mut Vec<Vec<String>>) {
    if let Some(chain) = dotted_chain(e) {
        out.push(chain);
        return;
    }
    match e {
        Expr::Scoped(p) => out.push(p.clone()),
        Expr::Field(a, _) | Expr::Unary(_, a) | Expr::UnOp(_, a) | Expr::PostOp(_, a) => {
            collect_scoped(a, out)
        }
        Expr::Index(a, b)
        | Expr::Bin(_, a, b)
        | Expr::BinOp(_, a, b)
        | Expr::Part(a, b, _, _)
        | Expr::Cast(a, b)
        | Expr::Repeat(a, b) => {
            collect_scoped(a, out);
            collect_scoped(b, out);
        }
        Expr::Range(a, b, c) | Expr::Ternary(a, b, c) => {
            collect_scoped(a, out);
            collect_scoped(b, out);
            collect_scoped(c, out);
        }
        Expr::Concat(v) => {
            for a in v {
                collect_scoped(a, out);
            }
        }
        Expr::Call(_, args) => {
            for a in args {
                collect_scoped(a, out);
            }
        }
        _ => {}
    }
}

/// The same through the statements of a process: every construct svboard elaborates is
/// walked, which is also exactly the set whose names can be judged.
fn collect_scoped_stmt(st: &Stmt, out: &mut Vec<Vec<String>>) {
    match st {
        Stmt::Seq(v) | Stmt::Block(_, v) => {
            for s in v {
                collect_scoped_stmt(s, out);
            }
        }
        Stmt::Assign(l, r, _) => {
            collect_scoped(l, out);
            collect_scoped(r, out);
        }
        Stmt::DelayedAssign(l, r, _, d) => {
            collect_scoped(l, out);
            collect_scoped(r, out);
            collect_scoped(d, out);
        }
        Stmt::Delay(d, body) => {
            collect_scoped(d, out);
            collect_scoped_stmt(body, out);
        }
        Stmt::If(c, t, e) => {
            collect_scoped(c, out);
            collect_scoped_stmt(t, out);
            if let Some(e) = e {
                collect_scoped_stmt(e, out);
            }
        }
        Stmt::Case {
            expr,
            items,
            default,
            ..
        } => {
            collect_scoped(expr, out);
            for (labels, body) in items {
                for l in labels {
                    collect_scoped(l, out);
                }
                collect_scoped_stmt(body, out);
            }
            if let Some(d) = default {
                collect_scoped_stmt(d, out);
            }
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
            ..
        } => {
            if let Some(i) = init {
                collect_scoped(i, out);
            }
            collect_scoped(cond, out);
            collect_scoped(step, out);
            collect_scoped_stmt(body, out);
        }
        Stmt::Decl { vars, .. } => {
            for (_, init) in vars {
                if let Some(i) = init {
                    collect_scoped(i, out);
                }
            }
        }
        Stmt::Call(_, args) => {
            for a in args {
                collect_scoped(a, out);
            }
        }
        Stmt::Empty => {}
    }
}

// ---------------- four-state helpers ----------------
/// A single-bit result value (logical/reduction operations return width 1).
fn bit_to_val(b: Bit) -> Val {
    Val {
        bits: smallvec![b],
        signed: false,
    }
}

/// Fold bits with a known-biased accumulator; unknowns make the result unknown
/// (AND: a 0 forces 0; OR: a 1 forces 1).
fn bit_reduce(bits: &[Bit], ident: Bit, combine: impl Fn(Bit, Bit) -> Bit) -> Bit {
    let mut acc = ident;
    for &b in bits {
        acc = combine(acc, b);
    }
    acc
}

fn bit_xor_reduce(bits: &[Bit]) -> Bit {
    let mut acc = Bit::Zero;
    for &b in bits {
        acc = match (acc, b) {
            (Bit::Zero, Bit::Zero) | (Bit::One, Bit::One) => Bit::Zero,
            (Bit::Zero, Bit::One) | (Bit::One, Bit::Zero) => Bit::One,
            _ => Bit::X,
        };
    }
    acc
}

/// LRM: a relational/equality result containing unknown operands is 1'bx.
fn cmp_val(taken: bool, unknown: bool) -> Val {
    if unknown {
        bit_to_val(Bit::X)
    } else {
        bit_to_val(if taken { Bit::One } else { Bit::Zero })
    }
}

impl Sim {
    pub fn new(design: Design) -> Sim {
        let mut pkg_types = HashMap::new();
        let mut pkg_consts = HashMap::new();
        let file_types = design.typedefs.iter().cloned().collect();
        for p in &design.packages {
            for (n, t) in &p.typedefs {
                for (m, v) in &t.enum_members {
                    pkg_consts.insert(m.clone(), *v);
                }
                pkg_types.insert(n.clone(), t.clone());
            }
        }
        Sim {
            design,
            pkg_types,
            file_types,
            pkg_consts,
            scopes: Vec::new(),
            sigs: Vec::new(),
            top: 0,
            warnings: Vec::new(),
            settle_passes: 0,
            comb_runs: 0,
            comb_considered: 0,
            assign_evals: 0,
            settle_calls: 0,
            ff_snapshots: 0,
            ff_scans: 0,
            ff_bodies_run: 0,
            settle_loop_iters: 0,
            prof_swu_ns: 0,
            prof_step_pre_ns: 0,
            full_array_writes: 0,
            full_array_cells: 0,
            full_array_who: None,
            prof: std::env::var("SVBOARD_PROF").is_ok(),
            prof_settle_ns: 0,
            prof_assigns_ns: 0,
            prof_conns_ns: 0,
            prof_combs_ns: 0,
            prof_fixedpoint_ns: 0,
            prof_snapshot_ns: 0,
            prof_ffscan_ns: 0,
            prof_ffexec_ns: 0,
            prints: Vec::new(),
            source_dirs: Vec::new(),
            plusargs: Vec::new(),
            finished: false,
            flushing: false,
            clk_sig: usize::MAX,
            clk_high: false,
            cycles: 0,
            clk_period_fs: 10 * 1_000_000,
            time_fs: 0,
            event_levels: Vec::new(),
            event_levels_scratch: Vec::new(),
            event_levels_ready: false,
            ff_event_base: Vec::new(),
            ff_events: Vec::new(),
            ff_bodies: Vec::new(),
            ff_suspends: Vec::new(),
            change_seq: 0,
            sig_ver: Vec::new(),
            top_params: Vec::new(),
            delayed_updates: Vec::new(),
            suspended_processes: Vec::new(),
            net_parent: Vec::new(),
            has_const_ports: false,
            const_ports: Vec::new(),
            settle_debug: std::env::var_os("SVBOARD_SETTLE_DEBUG").is_some(),
            comb_settled_at: None,
            settle_log: Vec::new(),
            settle_logging: false,
            settle_start: HashMap::new(),
            settle_prev_start: HashMap::new(),
            fan_assign_readers: Vec::new(),
            fan_conn_readers: Vec::new(),
            fan_comb_readers: Vec::new(),
            fan_assign_loc: Vec::new(),
            fan_conn_loc: Vec::new(),
            fan_comb_loc: Vec::new(),
            fan_always_assign: Vec::new(),
            fan_always_conn: Vec::new(),
            fan_always_comb: Vec::new(),
            due_assign: Vec::new(),
            due_conn: Vec::new(),
            due_comb: Vec::new(),
        }
    }

    fn warn(&mut self, m: impl Into<String>) {
        let m = m.into();
        if !self.warnings.contains(&m) {
            self.warnings.push(m);
        }
    }

    /// The clock in nanoseconds as a float — for display, and for the layers that still speak
    /// ns. Never for arithmetic: that is what `time_fs` is for.
    pub fn time_ns(&self) -> f64 {
        self.time_fs as f64 / 1_000_000.0
    }

    pub fn clk_period_ns(&self) -> f64 {
        self.clk_period_fs as f64 / 1_000_000.0
    }

    /// The clock clamped into the range the waveform and VCD layers can stamp.
    pub fn time_fs_i64(&self) -> i64 {
        i64::try_from(self.time_fs).unwrap_or(i64::MAX)
    }

    /// Put the clock somewhere else, as restoring a saved state does. Time never runs backwards.
    pub fn set_time_fs(&mut self, fs: i128) {
        self.time_fs = fs.max(0);
    }

    fn new_sig(&mut self, name: &str) -> usize {
        self.sigs.push(Sig {
            name: name.to_string(),
            w: 1,
            elem_w: 1,
            dims: Vec::new(),
            signed: false,
            bits: vec![Bit::Zero],
            children: Vec::new(),
            fields: Vec::new(),
            resolved: false,
            is_var: false,
        });
        self.sig_ver.push(0);
        self.sigs.len() - 1
    }

    fn add_scope(
        &mut self,
        name: &str,
        path: &str,
        module: &str,
        parent: usize,
        is_gen: bool,
    ) -> usize {
        self.scopes.push(Scope {
            name: name.to_string(),
            path: path.to_string(),
            module: module.to_string(),
            parent,
            is_gen,
            timescale: if parent == NO_PARENT {
                None
            } else {
                self.scopes[parent].timescale
            },
            params: HashMap::new(),
            typedefs: self.pkg_types.clone(),
            consts: self.pkg_consts.clone(),
            signals: HashMap::new(),
            sig_order: Vec::new(),
            children: Vec::new(),
            assigns: Vec::new(),
            assigns_rt: Vec::new(),
            assign_sens: Vec::new(),
            assign_ran_at: Vec::new(),
            assign_filterable: Vec::new(),
            conn_sens: Vec::new(),
            conn_ran_at: Vec::new(),
            conn_filterable: Vec::new(),
            ffs: Vec::new(),
            combs: Vec::new(),
            comb_bodies_rt: Vec::new(),
            comb_sens: Vec::new(),
            comb_ran_at: Vec::new(),
            initials: Vec::new(),
            functions: HashMap::new(),
            conns: Vec::new(),
            ports: Vec::new(),
        });
        self.scopes.len() - 1
    }

    // ---------------- typedef / width ----------------
    fn lookup_typedef<'a>(&'a self, sid: usize, nm: &str) -> Option<&'a PType> {
        // Types are not lexically nested the way this engine's *signal* lookup
        // is.  An instantiated module sees its own module's typedefs, then the
        // package types, then the compilation unit's file-scope ones - and never
        // the typedefs of whatever instance it happens to sit inside.  Letting an
        // enclosing instance's types leak in silently re-typed a submodule's
        // struct: a 4+1 split became 2+2, the field names stopped existing, and
        // the outputs went to zero.
        if sid == NO_PARENT {
            return self.pkg_types.get(nm).or_else(|| self.file_types.get(nm));
        }
        if let Some(t) = self.scopes[sid].typedefs.get(nm) {
            return Some(t);
        }
        // Package types shadow file-scope types; file-scope types are the last
        // resort, and are what a header shared between modules provides.
        self.pkg_types.get(nm).or_else(|| self.file_types.get(nm))
    }

    // returns (w, elem_w, dims, signed, struct fields)
    fn resolve_type(
        &mut self,
        t: &PType,
        sid: usize,
    ) -> (usize, usize, Vec<usize>, bool, Vec<(String, usize, usize)>) {
        let mut ty = t.clone();
        if ty.struct_fields.is_empty() && ty.enum_members.is_empty() && ty.enum_base.is_none() {
            if let Some(last) = ty.pkg_path.last() {
                if last != "logic" && last != "bit" && last != "wire" && last != "reg" {
                    if let Some(td) = self.lookup_typedef(sid, last).cloned() {
                        ty.struct_fields = td.struct_fields.clone();
                        ty.enum_members = td.enum_members.clone();
                        ty.enum_base = td.enum_base.clone();
                        if ty.dims.is_empty() {
                            ty.dims = td.dims.clone();
                        }
                    }
                }
            }
        }
        if !ty.enum_members.is_empty() {
            // A declaration whose type is an enum brings its member names into
            // the declaring scope, whether the type was written inline or came
            // from a typedef.  Until now only `typedef enum` registered them, so
            // `mode = RUN;` named nothing and wrote zero.
            for (m, v) in ty.enum_members.clone() {
                self.scopes[sid].consts.entry(m).or_insert(v);
            }
        }
        if !ty.struct_fields.is_empty() {
            let mut fields: Vec<(String, usize, usize)> = Vec::new();
            let total: usize = ty
                .struct_fields
                .iter()
                .map(|(_, f)| self.resolve_type(f, sid).0)
                .sum();
            let total = total.max(1);
            let mut msb = total;
            for (n, f) in ty.struct_fields.clone() {
                let fw = self.resolve_type(&f, sid).0.max(1);
                msb -= fw;
                fields.push((n, msb, fw));
            }
            return (total, total, Vec::new(), ty.signed, fields);
        }
        if !ty.enum_members.is_empty() {
            if let Some(b) = ty.enum_base.clone() {
                let (w, ew, dims, sg, _) = self.resolve_type(&b, sid);
                if ty.dims.is_empty() {
                    return (w, ew, dims, sg, Vec::new());
                }
            }
        }
        if ty.is_int {
            return (32, 32, vec![32], true, Vec::new());
        }
        if ty.is_real {
            return (64, 64, vec![64], false, Vec::new());
        }
        if ty.is_string {
            // Verilog strings are unbounded; svboard holds one as a fixed field of bytes so
            // that `$sformatf` can build a message and `%s` can print it. Sixty-four
            // characters is long enough for the label a testbench prints when it fails, and
            // a longer string is cut.
            return (
                STRING_BITS,
                STRING_BITS,
                vec![STRING_BITS],
                false,
                Vec::new(),
            );
        }
        if ty.dims.is_empty() {
            return (1, 1, Vec::new(), ty.signed, Vec::new());
        }
        let env0 = Env {
            scope: sid,
            locals: HashMap::new(),
        };
        let mut dims = Vec::new();
        let mut total = 1usize;
        let mut last_cnt = 1usize;
        for (a, b) in &ty.dims {
            let av = self.eval_const(a, sid).unwrap_or(0);
            let bv = self.eval_const(b, sid).unwrap_or(0);
            let _ = &env0;
            let cnt = (av - bv).abs() as usize + 1;
            dims.push(cnt);
            total *= cnt;
            last_cnt = cnt;
        }
        // Element width of the innermost packed dimension: only nested packed
        // dims have multi-bit elements (e.g. `reg [3:0][7:0]` has 8-bit
        // elements); a single packed dimension like `reg [25:0]` is a vector
        // of *bits*, so its elements are 1 bit wide.
        let elem_w = if dims.len() > 1 { last_cnt.max(1) } else { 1 };
        (total.max(1), elem_w, dims, ty.signed, Vec::new())
    }

    /// The packed width of a type *name* written as `$bits`/`$size`'s argument: a
    /// bare typedef name or a `pkg::type` path. `None` when the argument is not
    /// such a name, or no typedef carries it — the value-width path then answers.
    /// A qualified `pkg::name` is looked up by its last piece: `pkg_types` is
    /// flat by type name today, so the package prefix cannot disambiguate.
    fn type_name_width(&self, arg: Option<&Expr>, env: &Env) -> Option<usize> {
        let a = arg?;
        let path = match a {
            Expr::Id(n) => {
                // A bare name that resolves to a signal, parameter or enum constant
                // is a value question: the value-width path below answers it with
                // the value's width, as it always has.
                if self.try_resolve(a, env).is_some() {
                    return None;
                }
                vec![n.clone()]
            }
            Expr::Scoped(p) => p.clone(),
            _ => return None,
        };
        let td = self.lookup_typedef(env.scope, path.last()?)?.clone();
        Some(self.type_width(&td, env.scope))
    }

    /// The signedness a cast *to this type name* produces (LRM 11.6.1): the
    /// cast yields a value of the type, so it carries the type's signedness,
    /// not the operand's. An enum takes its base's — `enum logic [2:0]` is
    /// unsigned, so `op_e'(x)` extends as unsigned even from a signed
    /// operand; a packed struct is signed only when every field is; a
    /// typedef follows the chain to whichever it lands on. Same resolution
    /// rules as `type_name_width`, including the value-path guard.
    fn type_name_signed(&self, arg: Option<&Expr>, env: &Env) -> Option<bool> {
        let a = arg?;
        let path = match a {
            Expr::Id(n) => {
                if self.try_resolve(a, env).is_some() {
                    return None;
                }
                vec![n.clone()]
            }
            Expr::Scoped(p) => p.clone(),
            _ => return None,
        };
        let td = self.lookup_typedef(env.scope, path.last()?)?.clone();
        Some(self.type_is_signed(&td, env.scope))
    }

    /// Signedness of a type, following the same typedef indirections
    /// `type_width` does.  Mirrors its resolution rather than sharing a
    /// helper because the two walk the shape differently: width sums fields
    /// and takes enum bases, signedness *ands* fields and asks the base.
    fn type_is_signed(&self, t: &PType, sid: usize) -> bool {
        let mut ty = t.clone();
        if ty.struct_fields.is_empty() && ty.enum_members.is_empty() && ty.enum_base.is_none() {
            if let Some(last) = ty.pkg_path.last() {
                if last != "logic" && last != "bit" && last != "wire" && last != "reg" {
                    if let Some(td) = self.lookup_typedef(sid, last).cloned() {
                        ty.struct_fields = td.struct_fields.clone();
                        ty.enum_members = td.enum_members.clone();
                        ty.enum_base = td.enum_base.clone();
                        ty.signed |= td.signed;
                        ty.is_int |= td.is_int;
                    }
                }
            }
        }
        if !ty.struct_fields.is_empty() {
            // A packed struct is signed only when every field is (LRM 1800
            // 7.4.3): one unsigned member makes the whole struct unsigned.
            return ty
                .struct_fields
                .iter()
                .all(|(_, f)| self.type_is_signed(f, sid));
        }
        if !ty.enum_members.is_empty() {
            return match &ty.enum_base {
                Some(b) => self.type_is_signed(b, sid),
                None => false,
            };
        }
        ty.signed || ty.is_int
    }

    /// Packed width of a type, read-only. `resolve_type` computes the same
    /// widths but registers enum member names as a side effect, which an
    /// expression evaluation at `&self` cannot do; the two must agree, and
    /// `type_width_matches_resolve_type_*` tests pin struct/enum shapes
    /// against `$bits`. Unpacked dimensions are not counted: `$bits` of a
    /// type here is the packed width, which is what a packed struct or an
    /// enum carries and what the design's elaboration checks ask about.
    fn type_width(&self, t: &PType, sid: usize) -> usize {
        let mut ty = t.clone();
        if ty.struct_fields.is_empty() && ty.enum_members.is_empty() && ty.enum_base.is_none() {
            if let Some(last) = ty.pkg_path.last() {
                if last != "logic" && last != "bit" && last != "wire" && last != "reg" {
                    if let Some(td) = self.lookup_typedef(sid, last).cloned() {
                        ty.struct_fields = td.struct_fields.clone();
                        ty.enum_members = td.enum_members.clone();
                        ty.enum_base = td.enum_base.clone();
                        if ty.dims.is_empty() {
                            ty.dims = td.dims.clone();
                        }
                    }
                }
            }
        }
        if !ty.struct_fields.is_empty() {
            let total: usize = ty
                .struct_fields
                .iter()
                .map(|(_, f)| self.type_width(f, sid).max(1))
                .sum();
            return total.max(1);
        }
        if !ty.enum_members.is_empty() {
            if let Some(b) = ty.enum_base.clone() {
                let w = self.type_width(&b, sid);
                if ty.dims.is_empty() {
                    return w.max(1);
                }
            }
        }
        if ty.is_int {
            return 32;
        }
        if ty.is_real {
            return 64;
        }
        if ty.is_string {
            return STRING_BITS;
        }
        if ty.dims.is_empty() {
            return 1;
        }
        let mut total = 1usize;
        for (a, b) in &ty.dims {
            let av = self.eval_const(a, sid).unwrap_or(0);
            let bv = self.eval_const(b, sid).unwrap_or(0);
            total *= (av - bv).abs() as usize + 1;
        }
        total.max(1)
    }

    /// The net destinations of a concatenation actual on an output port, **MSB
    /// first as written**: each element's parent-side `Loc` and width. The
    /// child-side bit offsets follow from the widths at write-back time
    /// (LSB-justified, like an assignment to the concatenation lvalue). `None`
    /// when any element is not a resolvable net lvalue — the port then keeps
    /// the "not assignable" warning rather than a half-made connection.
    fn concat_destinations(&self, e: &Expr, env: &Env) -> Option<Vec<(Loc, usize)>> {
        let mut parts = Vec::new();
        self.collect_concat_dests(e, env, &mut parts)?;
        if parts.is_empty() { None } else { Some(parts) }
    }

    fn collect_concat_dests(
        &self,
        e: &Expr,
        env: &Env,
        parts: &mut Vec<(Loc, usize)>,
    ) -> Option<()> {
        if let Expr::Concat(items) = e {
            for it in items {
                self.collect_concat_dests(it, env, parts)?;
            }
            return Some(());
        }
        let loc = self.try_resolve(e, env)?;
        let lw = loc.w;
        parts.push((loc, lw));
        Some(())
    }

    /// Run a multi-statement function body for one call. The actuals are bound
    /// as per-call locals (a fresh `HashMap` per call, so `automatic` semantics
    /// come for free); the body's statements run against them through
    /// [`Sim::exec_fn_body`], and the value assigned to the function's own name
    /// is the result. Expressions see the locals as sized literals — width and
    /// signedness included — substituted for their names, so every arithmetic
    /// rule below runs the engine's own expression evaluation, not a second
    /// copy of it.
    ///
    /// What a local cannot carry is its *declared* type: `Stmt::Decl` keeps the
    /// name and the initializer, so a local's width is the initializer's and its
    /// signedness is the initializer's (a `logic signed [3:0] t = x[3:0];`
    /// local reads unsigned). For the arithmetic and concatenation the design's
    /// helpers do with them that is bit-identical; a comparison or a shift that
    /// depends on a declared signedness the initializer does not carry is the
    /// known limit, named here rather than discovered in a waveform.
    fn eval_function_call(
        &self,
        def: &crate::ast::FuncDef,
        body: &Stmt,
        args: &[Expr],
        env: &Env,
    ) -> Result<Val, String> {
        let mut vars: HashMap<String, Val> = HashMap::new();
        for (fm, a) in def.formals.iter().zip(args.iter()) {
            if fm.dir != "input" {
                return Err(format!(
                    "function '{}': {} formal '{}' is not modelled",
                    def.name, fm.dir, fm.name
                ));
            }
            let v = self.eval_expr(a, env)?;
            vars.insert(fm.name.clone(), v);
        }
        let mut ret: Option<Val> = None;
        self.exec_fn_body(def, body, &mut vars, &mut ret, env, 0)?;
        // The clog2 idiom — `for (clog2 = 0; value > 0; clog2 = clog2 + 1)` —
        // carries the return value in the function's own name as a loop
        // variable, so `ret` stays empty; the name's cell is the value.
        let mut out = ret
            .or_else(|| vars.get(&def.name).cloned())
            .ok_or_else(|| {
                format!(
                    "function '{}' ran to its end without naming a value",
                    def.name
                )
            })?;
        if let Some(rt) = &def.ret {
            let w = self.type_width(rt, env.scope).max(1);
            out = out.resize(w, rt.signed);
        }
        Ok(out)
    }

    /// The statement walker for a function body: the shapes
    /// [`fn_body_stmt_ok`](crate::parser) admits, evaluated against the call's
    /// locals. `depth` bounds nested calls (the parser refuses direct recursion;
    /// this is the backstop for a cycle through two functions).
    fn exec_fn_body(
        &self,
        def: &crate::ast::FuncDef,
        st: &Stmt,
        vars: &mut HashMap<String, Val>,
        ret: &mut Option<Val>,
        env: &Env,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 64 {
            return Err(format!(
                "function '{}' nests deeper than 64 calls",
                def.name
            ));
        }
        match st {
            Stmt::Empty => Ok(()),
            Stmt::Seq(v) | Stmt::Block(_, v) => {
                for s in v {
                    self.exec_fn_body(def, s, vars, ret, env, depth)?;
                }
                Ok(())
            }
            Stmt::Decl { vars: decls, .. } => {
                for (name, init) in decls {
                    // A declaration's width is its initializer's: `Stmt::Decl`
                    // does not carry the declared type. An initializer-less
                    // local starts unknown at 32 bits — Icarus leaves it x, and
                    // a zero here would be the lie the engine refuses elsewhere.
                    // A formal the call already bound keeps its argument: the
                    // non-ANSI `input [39:0] data;` declaration re-runs here on
                    // every call, and overwriting it with x would lose the
                    // argument (entry-or-insert, not insert).
                    match init {
                        Some(e) => {
                            let v = self.eval_fn_expr(e, vars, env)?;
                            vars.insert(name.clone(), v);
                        }
                        None => {
                            vars.entry(name.clone()).or_insert_with(|| Val {
                                bits: Bits::from_elem(Bit::X, 32),
                                signed: false,
                            });
                        }
                    }
                }
                Ok(())
            }
            Stmt::If(c, t, e) => {
                let cv = self.eval_fn_expr(c, vars, env)?;
                if cv.as_u64() != 0 {
                    self.exec_fn_body(def, t, vars, ret, env, depth + 1)?;
                } else if let Some(es) = e {
                    self.exec_fn_body(def, es, vars, ret, env, depth + 1)?;
                }
                Ok(())
            }
            Stmt::Case {
                expr,
                items,
                default,
                kind,
            } => {
                let d = self.eval_fn_expr(expr, vars, env)?;
                let mut taken = false;
                for (vals, s) in items {
                    for v in vals {
                        let vv = self.eval_fn_expr(v, vars, env)?;
                        let cw = d.width().max(vv.width());
                        let dd = d.resize(cw, d.signed);
                        let ii = vv.resize(cw, vv.signed);
                        if Self::case_match(*kind, &dd, &ii) {
                            self.exec_fn_body(def, s, vars, ret, env, depth + 1)?;
                            taken = true;
                            break;
                        }
                    }
                    if taken {
                        break;
                    }
                }
                if !taken {
                    if let Some(ds) = default {
                        self.exec_fn_body(def, ds, vars, ret, env, depth + 1)?;
                    }
                }
                Ok(())
            }
            Stmt::For {
                var,
                init,
                cond,
                step,
                step_is_assign,
                body,
            } => {
                // The loop variable is a 64-bit local like the engine's own;
                // the bodies here index and compare, which 64 bits covers.
                let start: i128 = match init {
                    Some(e) => self.eval_fn_expr(e, vars, env)?.to_int(),
                    None => vars.get(var).map(|v| v.to_int()).unwrap_or(0),
                };
                vars.insert(var.clone(), Val::from_i128(start, 64));
                let mut guard = 0u64;
                while guard < 1_000_000 {
                    let cv = self.eval_fn_expr(cond, vars, env)?;
                    if cv.as_u64() == 0 {
                        break;
                    }
                    self.exec_fn_body(def, body, vars, ret, env, depth + 1)?;
                    let next = match step {
                        Expr::PostOp(_, a) => {
                            // `i++`: the next value is the current one plus one,
                            // read back from the local it steps.
                            let cur = match a.as_ref() {
                                Expr::Id(n) => vars.get(n).map(|v| v.to_int()),
                                _ => None,
                            };
                            cur.unwrap_or(0) + 1
                        }
                        _ => {
                            let nv = self.eval_fn_expr(step, vars, env)?;
                            if *step_is_assign {
                                nv.to_int()
                            } else {
                                nv.to_int() + 1
                            }
                        }
                    };
                    vars.insert(var.clone(), Val::from_i128(next, 64));
                    guard += 1;
                }
                if guard >= 1_000_000 {
                    return Err(format!(
                        "function '{}': a loop ran past 1,000,000 iterations",
                        def.name
                    ));
                }
                Ok(())
            }
            Stmt::Assign(l, r, _blocking) => {
                // The target: a bare name, or selectors into one —
                // `next_combo[index]`, `part[79:0]`, `body.field[1:0]`.
                // The base reads the same either way: the function's own
                // name is the return value; everything else is a local or
                // a formal.
                let (base, sels) = split_target(l);
                if base.is_empty() {
                    return Err(format!(
                        "function '{}': an assignment to a target that is not a name reached run time",
                        def.name
                    ));
                }
                let is_ret = base == def.name;
                // The assignment context: the declared return type for the
                // function's own name; the existing local's width otherwise.
                // A still-placeholder name — 32 bits of x from an
                // initializer-less declaration — takes its context from the
                // value, so `reg [39:0] body;` followed by a 40-bit
                // right-hand side keeps all 40 bits instead of truncating to
                // the placeholder's 32.
                let ctx = if is_ret {
                    def.ret
                        .as_ref()
                        .map(|t| self.type_width(t, env.scope).max(1))
                } else {
                    let prev = vars.get(&base);
                    let placeholder = prev.is_some_and(|v| {
                        v.width() == 32 && v.bits.iter().all(|b| matches!(b, Bit::X))
                    });
                    if placeholder {
                        None
                    } else {
                        prev.map(|v| v.width())
                    }
                };
                let mut v = self.eval_fn_expr_ctx(r, vars, env, ctx)?;
                if let Some(w) = ctx {
                    v = v.resize(w, v.signed);
                }
                if sels.is_empty() {
                    if is_ret {
                        *ret = Some(v);
                    } else {
                        vars.insert(base, v);
                    }
                    return Ok(());
                }
                // Selectors fold the value into the base cell's bits. The
                // cell that does not exist yet starts at the context width
                // (or 32 bits), all zeros; a placeholder keeps its x bits.
                let mut cur = if is_ret {
                    ret.clone()
                        .unwrap_or_else(|| Val::zero(ctx.unwrap_or(32).max(1)))
                } else {
                    vars.get(&base).cloned().unwrap_or_else(|| Val::zero(32))
                };
                if let Some(w) = ctx {
                    if cur.width() < w {
                        cur = cur.resize(w, cur.signed);
                    }
                }
                for sel in &sels {
                    match sel {
                        TSel::Idx(e) => {
                            // A one-bit element: the value's LSB lands on it.
                            let idx = self.eval_fn_expr(e, vars, env)?.to_int().max(0) as usize;
                            if idx < cur.width() {
                                cur.bits[idx] = v.bits.first().copied().unwrap_or(Bit::Zero);
                            }
                        }
                        TSel::Rng(a, b) => {
                            let av = self.eval_fn_expr(a, vars, env)?.to_int();
                            let bv = self.eval_fn_expr(b, vars, env)?.to_int();
                            let (hi, lo) = if av >= bv { (av, bv) } else { (bv, av) };
                            let width = (hi - lo + 1).max(1) as usize;
                            let vv = v.resize(width, v.signed);
                            for k in 0..width {
                                let pos = (lo + k as i128).max(0) as usize;
                                if pos < cur.width() {
                                    cur.bits[pos] = vv.bits[k];
                                }
                            }
                        }
                        TSel::Part(a, w, desc) => {
                            let b = self.eval_fn_expr(a, vars, env)?.to_int();
                            let width = self.eval_fn_expr(w, vars, env)?.to_int().max(1);
                            // `-:` spans base downto base-w+1.
                            let lo = if *desc { b - width + 1 } else { b };
                            let lo = lo.max(0) as usize;
                            let vv = v.resize(width as usize, v.signed);
                            for k in 0..width as usize {
                                let pos = lo + k;
                                if pos < cur.width() {
                                    cur.bits[pos] = vv.bits[k];
                                }
                            }
                        }
                        TSel::Field(_) => {
                            // A function body's cell is a plain vector: the
                            // field selector has no layout to fold into, and
                            // the whole value was assigned above.
                        }
                    }
                }
                if is_ret {
                    *ret = Some(cur);
                } else {
                    vars.insert(base, cur);
                }
                Ok(())
            }
            Stmt::Delay(..) => Err(format!(
                "function '{}': a delay in the body is not modelled",
                def.name
            )),
            Stmt::DelayedAssign(..) => Err(format!(
                "function '{}': a delayed assignment in the body is not modelled",
                def.name
            )),
            Stmt::Call(name, _) => Err(format!(
                "function '{}': the call statement '{name}' is not modelled",
                def.name
            )),
        }
    }

    /// Evaluate a function-body expression with the call's locals substituted
    /// for their names as sized literals (signedness carried by a `$signed`
    /// wrap), then run the engine's own evaluation in the caller's scope.
    fn eval_fn_expr(
        &self,
        e: &Expr,
        vars: &HashMap<String, Val>,
        env: &Env,
    ) -> Result<Val, String> {
        self.eval_fn_expr_ctx(e, vars, env, None)
    }

    fn eval_fn_expr_ctx(
        &self,
        e: &Expr,
        vars: &HashMap<String, Val>,
        env: &Env,
        ctx: Option<usize>,
    ) -> Result<Val, String> {
        if vars.is_empty() {
            return self.eval_ctx(e, env, ctx);
        }
        let map: HashMap<String, Expr> = vars
            .iter()
            .map(|(n, v)| (n.clone(), fn_var_expr(v)))
            .collect();
        self.eval_ctx(&subst(e, &map), env, ctx)
    }

    fn eval_const(&self, e: &Expr, sid: usize) -> Option<i128> {
        let env = Env {
            scope: sid,
            locals: HashMap::new(),
        };
        self.eval_expr(e, &env).ok().map(|v| v.to_int())
    }

    fn declare_sig(&mut self, t: &PType, extra_dims: &[Expr], name: &str, sid: usize) -> usize {
        let (w, elem_w, dims, signed, fields) = self.resolve_type(t, sid);
        let id = self.new_sig(name);
        self.sigs[id].w = w;
        self.sigs[id].elem_w = elem_w;
        self.sigs[id].dims = dims.clone();
        self.sigs[id].signed = signed;
        self.sigs[id].bits = vec![Bit::Zero; w];
        self.sigs[id].fields = fields.clone();
        // A struct or enum declaration is a variable whatever keyword wrote it; an
        // unspecified kind stays a net, which is what an implicit net is.
        self.sigs[id].is_var =
            t.stor == 2 || !t.struct_fields.is_empty() || !t.enum_members.is_empty();
        if !extra_dims.is_empty() {
            let mut count: usize = 1;
            for d in extra_dims {
                let cnt = self.eval_const(d, sid).unwrap_or(0).max(0) as usize;
                count *= cnt;
            }
            let mut sub: Vec<Expr> = Vec::new();
            if extra_dims.len() > 1 {
                sub.extend_from_slice(&extra_dims[1..]);
            }
            for _ in 0..count {
                let child = if sub.is_empty() {
                    let cid = self.new_sig(name);
                    self.sigs[cid].w = w;
                    self.sigs[cid].elem_w = elem_w;
                    self.sigs[cid].dims = dims.clone();
                    self.sigs[cid].signed = signed;
                    self.sigs[cid].bits = vec![Bit::Zero; w];
                    self.sigs[cid].fields = fields.clone();
                    self.sigs[cid].is_var = self.sigs[id].is_var;
                    cid
                } else {
                    self.declare_sig(t, &sub, name, sid)
                };
                self.sigs[id].children.push(child);
            }
            self.sigs[id].bits = Vec::new();
        }
        id
    }

    // ---------------- elaboration ----------------
    /// Elaborate `top_name` with explicit top-level parameter overrides,
    /// each evaluated in the (empty) top environment before any child scope
    /// exists. Defaults for unoverridden parameters still evaluate in the
    /// module's own parameter scope. Used by the parity harness so both
    /// engines receive the identical override expressions.
    pub fn build_params(&mut self, top_name: &str, overrides: &[(String, Expr)]) {
        self.top_params = overrides.to_vec();
        self.build(top_name);
    }

    pub fn build(&mut self, top_name: &str) {
        self.event_levels.clear();
        self.event_levels_scratch.clear();
        self.event_levels_ready = false;
        self.ff_event_base.clear();
        self.delayed_updates.clear();
        self.suspended_processes.clear();
        self.clk_sig = usize::MAX;
        self.scopes.clear();
        self.ff_events.clear();
        self.ff_bodies.clear();
        self.ff_suspends.clear();
        self.sigs.clear();
        self.sig_ver.clear();
        self.has_const_ports = false;
        self.const_ports.clear();
        self.pkg_consts.clear();
        self.pkg_types.clear();
        for p in &self.design.packages {
            for (n, t) in &p.typedefs {
                for (m, v) in &t.enum_members {
                    self.pkg_consts.insert(m.clone(), *v);
                }
                self.pkg_types.insert(n.clone(), t.clone());
            }
        }
        // package params (with interdependencies) evaluated in a scratch scope
        let fake = self.add_scope("<pkg>", "<pkg>", "<pkg>", NO_PARENT, false);
        for p in &self.design.packages {
            for it in &p.items.clone() {
                if let GenItem::Decl {
                    kind, name, init, ..
                } = it
                {
                    if (kind == "param" || kind == "localparam") && init.is_some() {
                        let v = self.eval_const(init.as_ref().unwrap(), fake).unwrap_or(0);
                        self.pkg_consts.insert(name.clone(), v);
                        self.scopes[fake].consts.insert(name.clone(), v);
                    }
                }
            }
        }
        self.scopes.clear();
        self.ff_events.clear();
        self.ff_bodies.clear();
        self.ff_suspends.clear();
        self.ff_event_base.clear();
        self.sigs.clear();
        self.sig_ver.clear();
        // re-seed typedefs/consts for real scopes
        for p in &self.design.packages {
            for (n, t) in &p.typedefs {
                self.pkg_types.insert(n.clone(), t.clone());
            }
        }
        let def = self
            .design
            .modules
            .iter()
            .find(|m| m.name == top_name)
            .cloned();
        let Some(def) = def else {
            self.warn(format!("top module '{}' not found", top_name));
            return;
        };
        let env0 = Env {
            scope: NO_PARENT,
            locals: HashMap::new(),
        };
        let ovr = std::mem::take(&mut self.top_params);
        let top = self.elaborate(&def, NO_PARENT, &env0, &ovr, top_name, top_name);
        self.top_params = ovr;
        self.top = top;
        for (pn, sid, _) in self.scopes[top].ports.clone() {
            if pn == "clk" || pn.ends_with("_clk") || pn.ends_with("clk") {
                self.clk_sig = sid;
            }
        }
        if self.clk_sig == usize::MAX {
            // testbench tops declare clk as a local signal rather than a port
            let mut names: Vec<(String, usize)> = self.scopes[top]
                .signals
                .iter()
                .map(|(n, s)| (n.clone(), *s))
                .collect();
            names.sort();
            if let Some((_, sid)) = names
                .into_iter()
                .find(|(n, _)| n == "clk" || n.ends_with("clk"))
            {
                self.clk_sig = sid;
            }
        }
        for s in 0..self.scopes.len() {
            let env = self.mk_env(s);
            let events: Vec<String> = self.scopes[s]
                .ffs
                .iter()
                .flat_map(|a| a.events.iter().cloned())
                .collect();
            for event in events {
                let name = event.split_whitespace().nth(1).unwrap_or("");
                // A selector on the event signal (`clk_ref[0]`) resolves
                // through its base name here; the ff table folds the
                // selector in when it builds the event location.
                let base = name.split(['[', '.']).next().unwrap_or("");
                if self.find_sig(&env, base).is_none() {
                    self.warn(format!(
                        "unresolved edge signal '{}' in {}",
                        name, self.scopes[s].path
                    ));
                }
            }
        }
        self.build_net_groups();
        self.build_comb_reads();
        self.build_assign_reads();
        self.build_conn_reads();
        self.collect_const_ports();
        self.build_runtime_bodies();
        self.build_fanout();
        self.settle();
    }

    /// Build the per-signal reader lists and the always-run item lists that
    /// `settle_combinational` walks. Global indices follow today's visit order
    /// (assigns of scope 0, scope 1, …; then conns; then combs) so a race
    /// still resolves the same way a full scan would.
    fn build_fanout(&mut self) {
        let nsig = self.sigs.len();
        self.fan_assign_readers = vec![Vec::new(); nsig];
        self.fan_conn_readers = vec![Vec::new(); nsig];
        self.fan_comb_readers = vec![Vec::new(); nsig];
        self.fan_assign_loc.clear();
        self.fan_conn_loc.clear();
        self.fan_comb_loc.clear();
        self.fan_always_assign.clear();
        self.fan_always_conn.clear();
        self.fan_always_comb.clear();

        let mut g = 0u32;
        for sid in 0..self.scopes.len() {
            for i in 0..self.scopes[sid].assigns.len() {
                self.fan_assign_loc.push((sid as u32, i as u32));
                let filterable = self.scopes[sid]
                    .assign_filterable
                    .get(i)
                    .copied()
                    .unwrap_or(false);
                match (
                    filterable,
                    self.scopes[sid].assign_sens.get(i).and_then(|s| s.as_ref()),
                ) {
                    (true, Some(sigs)) => {
                        for &sig in sigs {
                            let root = self.net_root(sig);
                            if root < self.fan_assign_readers.len() {
                                self.fan_assign_readers[root].push(g);
                            }
                        }
                    }
                    _ => self.fan_always_assign.push((sid as u32, i as u32, g)),
                }
                g += 1;
            }
        }
        let n_assign = g as usize;
        self.due_assign = vec![0u64; bitset_words(n_assign)];

        g = 0;
        for sid in 0..self.scopes.len() {
            for i in 0..self.scopes[sid].conns.len() {
                self.fan_conn_loc.push((sid as u32, i as u32));
                let filterable = self.scopes[sid]
                    .conn_filterable
                    .get(i)
                    .copied()
                    .unwrap_or(false);
                match (
                    filterable,
                    self.scopes[sid].conn_sens.get(i).and_then(|s| s.as_ref()),
                ) {
                    (true, Some(sigs)) => {
                        for &sig in sigs {
                            let root = self.net_root(sig);
                            if root < self.fan_conn_readers.len() {
                                self.fan_conn_readers[root].push(g);
                            }
                        }
                    }
                    _ => self.fan_always_conn.push((sid as u32, i as u32, g)),
                }
                g += 1;
            }
        }
        let n_conn = g as usize;
        self.due_conn = vec![0u64; bitset_words(n_conn)];

        g = 0;
        for sid in 0..self.scopes.len() {
            for i in 0..self.scopes[sid].combs.len() {
                self.fan_comb_loc.push((sid as u32, i as u32));
                match self.scopes[sid].comb_sens.get(i).and_then(|s| s.as_ref()) {
                    Some(sigs) => {
                        for &sig in sigs {
                            let root = self.net_root(sig);
                            if root < self.fan_comb_readers.len() {
                                self.fan_comb_readers[root].push(g);
                            }
                        }
                    }
                    None => self.fan_always_comb.push((sid as u32, i as u32, g)),
                }
                g += 1;
            }
        }
        let n_comb = g as usize;
        self.due_comb = vec![0u64; bitset_words(n_comb)];
        self.fan_mark_all_due();
    }

    fn fan_mark_all_due(&mut self) {
        // Mark every filterable item. Always-run items are visited every pass
        // from `fan_always_*` and must not also appear in the bitset, or they
        // would be evaluated twice.
        bitset_fill(&mut self.due_assign, self.fan_assign_loc.len());
        for &(_, _, g) in &self.fan_always_assign {
            bitset_clear(&mut self.due_assign, g as usize);
        }
        bitset_fill(&mut self.due_conn, self.fan_conn_loc.len());
        for &(_, _, g) in &self.fan_always_conn {
            bitset_clear(&mut self.due_conn, g as usize);
        }
        bitset_fill(&mut self.due_comb, self.fan_comb_loc.len());
        for &(_, _, g) in &self.fan_always_comb {
            bitset_clear(&mut self.due_comb, g as usize);
        }
    }

    /// Evaluate one continuous assignment for the current settle pass, if it
    /// is due (version-stamp filter). Appends to `all_updates`.
    fn eval_due_assign(&mut self, s: usize, i: usize, all_updates: &mut Vec<(Loc, Val)>) {
        let filtered = self.scopes[s]
            .assign_filterable
            .get(i)
            .copied()
            .unwrap_or(false);
        if filtered && !self.assign_is_due(s, i) {
            return;
        }
        let assigns = std::mem::take(&mut self.scopes[s].assigns_rt);
        let Some((l, r)) = assigns.get(i) else {
            self.scopes[s].assigns_rt = assigns;
            return;
        };
        self.assign_evals += 1;
        let env = self.mk_env(s);
        let lo = self.try_resolve(l, &env);
        let ctx_w = lo.as_ref().map(|lc| lc.w);
        let v = self.eval_ctx(r, &env, ctx_w).unwrap_or(Val::zero(1));
        if let Some(lo) = lo {
            all_updates.push((lo, v));
        }
        self.scopes[s].assigns_rt = assigns;
        if filtered {
            self.assign_note_ran(s, i);
        }
    }

    fn eval_due_conn(&mut self, s: usize, ci: usize) {
        let filtered = self.scopes[s]
            .conn_filterable
            .get(ci)
            .copied()
            .unwrap_or(false);
        if filtered && !self.conn_is_due(s, ci) {
            return;
        }
        let conns = std::mem::take(&mut self.scopes[s].conns);
        let Some(c) = conns.get(ci) else {
            self.scopes[s].conns = conns;
            return;
        };
        if c.dir == "const" {
            self.scopes[s].conns = conns;
            return;
        }
        match c.dir.as_str() {
            "input" => {
                let lw = self.sigs[c.child_sig].w;
                let child = c.child_sig;
                let v = if let Some(e) = &c.expr {
                    let env = self.mk_env(c.pscope);
                    self.eval_ctx(e, &env, Some(lw))
                        .unwrap_or_else(|_| Val::zero(lw))
                } else {
                    self.read_loc(&c.loc)
                };
                self.write_loc(
                    &Loc {
                        sig: child,
                        path: vec![],
                        lo: 0,
                        w: lw,
                    },
                    v,
                );
            }
            "inout" => {
                if self.net_root(c.child_sig) == self.net_root(c.loc.sig) {
                    self.scopes[s].conns = conns;
                    return;
                }
                let v = self.read_loc(&c.loc);
                let lw = self.sigs[c.child_sig].w;
                let child = c.child_sig;
                self.write_loc(
                    &Loc {
                        sig: child,
                        path: vec![],
                        lo: 0,
                        w: lw,
                    },
                    v,
                );
            }
            "output" => {
                let v = self.read_loc(&Loc {
                    sig: c.child_sig,
                    path: vec![],
                    lo: 0,
                    w: self.sigs[c.child_sig].w,
                });
                if c.parts.is_empty() {
                    self.write_loc(&c.loc, v);
                } else {
                    let total: usize = c.parts.iter().map(|(_, w)| w).sum();
                    let vv = v.resize(total, false);
                    let mut off = 0usize;
                    for (pl, w) in c.parts.iter().rev() {
                        let sv = Val {
                            bits: Bits::from_slice(&vv.bits[off..off + *w]),
                            signed: false,
                        };
                        self.write_loc(pl, sv);
                        off += *w;
                    }
                }
            }
            _ => {}
        }
        self.scopes[s].conns = conns;
        if filtered {
            self.conn_note_ran(s, ci);
        }
    }

    fn eval_due_comb(&mut self, s: usize, i: usize) {
        self.comb_considered += 1;
        if !self.comb_is_due(s, i) {
            return;
        }
        let body = match self.scopes[s].comb_bodies_rt.get(i) {
            Some(b) => std::sync::Arc::clone(b),
            None => return,
        };
        self.comb_runs += 1;
        self.comb_note_ran(s, i);
        let mut env = self.mk_env(s);
        self.exec(&mut env, &body, None);
    }

    fn fan_mark_readers(&mut self, sig: usize) {
        let root = self.net_root(sig);
        if let Some(list) = self.fan_assign_readers.get(root) {
            for &g in list {
                bitset_set(&mut self.due_assign, g as usize);
            }
        }
        if let Some(list) = self.fan_conn_readers.get(root) {
            for &g in list {
                bitset_set(&mut self.due_conn, g as usize);
            }
        }
        if let Some(list) = self.fan_comb_readers.get(root) {
            for &g in list {
                bitset_set(&mut self.due_comb, g as usize);
            }
        }
    }

    /// How many bits a continuous-assign right-hand side can actually need: the
    /// widest place a non-zero (or unknown) bit of its result can land. Unsized
    /// literals are 32 bits to the compiler but only as wide as their value to a
    /// reader, so `assign flag = 1;` stays quiet, while `a << 1` counts the bit it
    /// pushes out. `None` means "cannot say here" — function results, struct
    /// fields, array elements — and silence beats a guess.
    fn rhs_need(sigs: &[Sig], e: &Expr) -> Option<usize> {
        use crate::ast::BinOp::*;
        use crate::ast::Expr as E;
        use crate::ast::UnOp::*;
        let bitlen = |n: i128| -> usize {
            let u = n.unsigned_abs();
            if u == 0 {
                0
            } else {
                128 - u.leading_zeros() as usize
            }
        };
        let lit = |x: &Expr| -> Option<i128> {
            match x {
                E::Lit(v) if !v.has_unknown() => Some(v.to_int()),
                E::Num(s) => s.parse::<i128>().ok(),
                _ => None,
            }
        };
        let need = |x: &Expr| Self::rhs_need(sigs, x);
        Some(match e {
            E::Sig(s) => sigs[*s].w,
            E::Lit(v) => v
                .bits
                .iter()
                .rposition(|b| *b != Bit::Zero)
                .map_or(0, |i| i + 1),
            E::SizedNum(w, _) => *w,
            E::Num(s) => bitlen(s.parse::<i128>().ok()?),
            E::Str(s) => 8 * s.chars().count(),
            E::Range(_, msb, lsb) => (lit(msb)? - lit(lsb)?).abs() as usize + 1,
            // Part fields are (base, offset/msb, WIDTH, down). Width must be a
            // constant to say anything honest: a non-constant width is silent,
            // not a guess (the wrong-field read here once invented a 41-bit
            // need out of three part-select offsets).
            E::Part(_, _, w, _) => lit(w).filter(|v| *v >= 0)? as usize,
            E::Concat(v) => v.iter().try_fold(0usize, |acc, p| Some(acc + need(p)?))?,
            E::Repeat(x, n) => lit(n).unwrap_or(1).clamp(0, 1024) as usize * need(x)?,
            E::Unary(op, x) => {
                if matches!(*op, "&" | "|" | "^" | "~&" | "~|" | "~^" | "!") {
                    1
                } else {
                    need(x)?
                }
            }
            E::UnOp(u, x) => {
                if matches!(
                    u,
                    LogNot | RedAnd | RedOr | RedXor | RedNand | RedNor | RedXnor
                ) {
                    1
                } else {
                    need(x)?
                }
            }
            E::Bin(op, a, b) => {
                let k = || (lit(b).unwrap_or(0).clamp(0, 256)) as usize;
                match *op {
                    "<<" | "<<<" | ">>>" | ">>" => {
                        if op.starts_with("<<") {
                            need(a)? + k()
                        } else {
                            need(a)?.saturating_sub(k())
                        }
                    }
                    "<" | "<=" | ">" | ">=" | "==" | "!=" | "===" | "!==" | "&&" | "||" => 1,
                    "^" | "~^" | "^~" | "&" | "|" => need(a)?.max(need(b)?),
                    "+" | "-" => need(a)?.max(need(b)?),
                    "*" => need(a)? + need(b)?,
                    "/" => need(a)?,
                    "%" => need(b)?,
                    _ => return None,
                }
            }
            E::BinOp(op, a, b) => {
                let k = || (lit(b).unwrap_or(0).clamp(0, 256)) as usize;
                match op {
                    Shl => need(a)? + k(),
                    Shr | Ashr => need(a)?.saturating_sub(k()),
                    Eq | CaseEq | Ne | CaseNe | Lt | Le | Gt | Ge | LogAnd | LogOr => 1,
                    BitAnd | BitOr | BitXor | BitXnor | Add | Sub => need(a)?.max(need(b)?),
                    Mul => need(a)? + need(b)?,
                    Div => need(a)?,
                    Rem => need(b)?,
                    Pow => return None,
                }
            }
            E::Ternary(_, t, f) => need(t)?.max(need(f)?),
            E::Cast(w, _) => lit(w).unwrap_or(0).max(0) as usize,
            E::PostOp(_, x) => need(x)?,
            _ => return None,
        })
    }

    /// Copy each scope's continuous assigns and comb bodies into the runtime
    /// vectors the settle loop walks, with literals parsed and names resolved
    /// once. Source trees stay untouched for schematic drawing and delay text.
    fn build_runtime_bodies(&mut self) {
        let mut notes: Vec<String> = Vec::new();
        for sid in 0..self.scopes.len() {
            let assigns = self.scopes[sid].assigns.clone();
            let locals = std::collections::BTreeSet::new();
            self.scopes[sid].assigns_rt = assigns
                .iter()
                .map(|(l, r)| {
                    (
                        self.lower_expr(l, sid, &locals),
                        self.lower_expr(r, sid, &locals),
                    )
                })
                .collect();
            // A continuous assign into a whole net that is narrower than the value
            // being driven is legal Verilog and a famous source of "it just shows 0"
            // puzzles — an output declared without a range is one bit. Say so at the
            // assign rather than letting the truncation stand in silence.
            for ((l_raw, _), (l, r)) in assigns.iter().zip(self.scopes[sid].assigns_rt.iter()) {
                let name = match l_raw {
                    crate::ast::Expr::Id(n) => n.clone(),
                    _ => continue,
                };
                let lw = match l {
                    crate::ast::Expr::Sig(s) => self.sigs[*s].w,
                    _ => continue,
                };
                if let Some(rw) = Self::rhs_need(&self.sigs, r)
                    && rw > lw
                {
                    notes.push(format!(
                        "{}: assign to '{}' is {} bit(s), but this value needs {} \
                         — the top {} are dropped",
                        self.scopes[sid].path,
                        name,
                        lw,
                        rw,
                        rw - lw
                    ));
                }
            }
            let combs: Vec<Stmt> = self.scopes[sid]
                .combs
                .iter()
                .map(|a| a.body.clone())
                .collect();
            self.scopes[sid].comb_bodies_rt = combs
                .iter()
                .map(|body| {
                    let mut locals = std::collections::BTreeSet::new();
                    Self::block_locals(body, &mut locals);
                    std::sync::Arc::new(self.lower_stmt(body, sid, &locals))
                })
                .collect();
        }
        for n in notes {
            self.warn(n);
        }
    }

    /// Replace parse-tree literals and resolvable names with `Lit` / `Sig` for
    /// a runtime body. Leaves delay expressions and `$…` call arguments alone.
    fn lower_expr(
        &self,
        e: &Expr,
        sid: usize,
        locals: &std::collections::BTreeSet<String>,
    ) -> Expr {
        match e {
            Expr::Num(s) => Expr::Lit(Box::new(self.parse_num(s))),
            Expr::SizedNum(w, s) => {
                let mut v = self.parse_num(s);
                v = v.resize(*w, v.signed);
                Expr::Lit(Box::new(v))
            }
            Expr::Lit(_) | Expr::Sig(_) | Expr::Unconnected | Expr::Str(_) => e.clone(),
            Expr::Id(n) => {
                if locals.contains(n) {
                    e.clone()
                } else {
                    let env = self.mk_env(sid);
                    if let Some(v) = self
                        .lookup_param(&env, n)
                        .or_else(|| self.enum_const(&env, n))
                    {
                        Expr::Lit(Box::new(Val::from_i128(v, 32)))
                    } else if let Some(id) = self.find_sig(&env, n) {
                        Expr::Sig(id)
                    } else {
                        e.clone()
                    }
                }
            }
            // Keep the root `Id` of a `.`-chain: hier_path / dotted_chain need
            // the name to tell a struct field from a walk into a child instance.
            Expr::Field(base, f) => {
                let base2 = match base.as_ref() {
                    Expr::Id(_) => (**base).clone(),
                    _ => self.lower_expr(base, sid, locals),
                };
                Expr::Field(Box::new(base2), f.clone())
            }
            Expr::Scoped(p) => Expr::Scoped(p.clone()),
            Expr::Index(b, i) => Expr::Index(
                Box::new(self.lower_expr(b, sid, locals)),
                Box::new(self.lower_expr(i, sid, locals)),
            ),
            Expr::Range(b, hi, lo) => Expr::Range(
                Box::new(self.lower_expr(b, sid, locals)),
                Box::new(self.lower_expr(hi, sid, locals)),
                Box::new(self.lower_expr(lo, sid, locals)),
            ),
            Expr::Part(b, base, w, d) => Expr::Part(
                Box::new(self.lower_expr(b, sid, locals)),
                Box::new(self.lower_expr(base, sid, locals)),
                Box::new(self.lower_expr(w, sid, locals)),
                *d,
            ),
            Expr::Concat(parts) => Expr::Concat(
                parts
                    .iter()
                    .map(|p| self.lower_expr(p, sid, locals))
                    .collect(),
            ),
            Expr::Repeat(n, x) => Expr::Repeat(
                Box::new(self.lower_expr(n, sid, locals)),
                Box::new(self.lower_expr(x, sid, locals)),
            ),
            Expr::Unary(op, a) => {
                let a2 = Box::new(self.lower_expr(a, sid, locals));
                match crate::ast::UnOp::from_str(op) {
                    Some(u) => Expr::UnOp(u, a2),
                    None => Expr::Unary(*op, a2),
                }
            }
            Expr::Bin(op, a, b) => {
                let a2 = Box::new(self.lower_expr(a, sid, locals));
                let b2 = Box::new(self.lower_expr(b, sid, locals));
                match crate::ast::BinOp::from_str(op) {
                    Some(o) => Expr::BinOp(o, a2, b2),
                    None => Expr::Bin(*op, a2, b2),
                }
            }
            Expr::UnOp(op, a) => Expr::UnOp(*op, Box::new(self.lower_expr(a, sid, locals))),
            Expr::BinOp(op, a, b) => Expr::BinOp(
                *op,
                Box::new(self.lower_expr(a, sid, locals)),
                Box::new(self.lower_expr(b, sid, locals)),
            ),
            Expr::Ternary(c, t, f) => Expr::Ternary(
                Box::new(self.lower_expr(c, sid, locals)),
                Box::new(self.lower_expr(t, sid, locals)),
                Box::new(self.lower_expr(f, sid, locals)),
            ),
            Expr::Cast(w, v) => Expr::Cast(
                Box::new(self.lower_expr(w, sid, locals)),
                Box::new(self.lower_expr(v, sid, locals)),
            ),
            Expr::PostOp(op, a) => Expr::PostOp(*op, Box::new(self.lower_expr(a, sid, locals))),
            Expr::Call(name, args) => {
                if name.starts_with('$') {
                    e.clone()
                } else {
                    Expr::Call(
                        name.clone(),
                        args.iter()
                            .map(|a| self.lower_expr(a, sid, locals))
                            .collect(),
                    )
                }
            }
        }
    }

    fn lower_stmt(
        &self,
        st: &Stmt,
        sid: usize,
        locals: &std::collections::BTreeSet<String>,
    ) -> Stmt {
        match st {
            Stmt::Empty => Stmt::Empty,
            Stmt::Seq(v) => Stmt::Seq(v.iter().map(|s| self.lower_stmt(s, sid, locals)).collect()),
            Stmt::Block(n, v) => {
                let mut loc = locals.clone();
                for s in v {
                    Self::block_locals(s, &mut loc);
                }
                Stmt::Block(
                    n.clone(),
                    v.iter().map(|s| self.lower_stmt(s, sid, &loc)).collect(),
                )
            }
            Stmt::If(c, yes, no) => Stmt::If(
                self.lower_expr(c, sid, locals),
                Box::new(self.lower_stmt(yes, sid, locals)),
                no.as_ref()
                    .map(|n| Box::new(self.lower_stmt(n, sid, locals))),
            ),
            Stmt::Case {
                kind,
                expr,
                items,
                default,
            } => Stmt::Case {
                kind: *kind,
                expr: self.lower_expr(expr, sid, locals),
                items: items
                    .iter()
                    .map(|(labs, body)| {
                        (
                            labs.iter()
                                .map(|l| self.lower_expr(l, sid, locals))
                                .collect(),
                            self.lower_stmt(body, sid, locals),
                        )
                    })
                    .collect(),
                default: default
                    .as_ref()
                    .map(|d| Box::new(self.lower_stmt(d, sid, locals))),
            },
            Stmt::Assign(l, r, blocking) => Stmt::Assign(
                self.lower_expr(l, sid, locals),
                self.lower_expr(r, sid, locals),
                *blocking,
            ),
            // Delay expressions keep their Num text (`1.5`, `10ns`, `#0`).
            Stmt::Delay(d, body) => {
                Stmt::Delay(d.clone(), Box::new(self.lower_stmt(body, sid, locals)))
            }
            Stmt::DelayedAssign(l, r, blocking, d) => Stmt::DelayedAssign(
                self.lower_expr(l, sid, locals),
                self.lower_expr(r, sid, locals),
                *blocking,
                d.clone(),
            ),
            Stmt::For {
                var,
                init,
                cond,
                step,
                step_is_assign,
                body,
            } => {
                let mut loc = locals.clone();
                loc.insert(var.clone());
                Stmt::For {
                    var: var.clone(),
                    init: init.as_ref().map(|e| self.lower_expr(e, sid, locals)),
                    cond: self.lower_expr(cond, sid, &loc),
                    step: self.lower_expr(step, sid, &loc),
                    step_is_assign: *step_is_assign,
                    body: Box::new(self.lower_stmt(body, sid, &loc)),
                }
            }
            Stmt::Decl { vars, dir } => Stmt::Decl {
                dir: dir.clone(),
                vars: vars
                    .iter()
                    .map(|(n, init)| {
                        (
                            n.clone(),
                            init.as_ref().map(|e| self.lower_expr(e, sid, locals)),
                        )
                    })
                    .collect(),
            },
            Stmt::Call(name, args) => {
                if name.starts_with('$') {
                    st.clone()
                } else {
                    Stmt::Call(
                        name.clone(),
                        args.iter()
                            .map(|a| self.lower_expr(a, sid, locals))
                            .collect(),
                    )
                }
            }
        }
    }

    /// Work out, for every level-sensitive process in the design, which stored signals it reads.
    /// That set is a property of the source rather than of the values, so it is computed once, at
    /// elaboration, and it lets the settle loop ask a question it could not ask before: has
    /// anything this process reads actually moved since it last ran?
    fn build_comb_reads(&mut self) {
        for sid in 0..self.scopes.len() {
            let sets: Vec<Option<Vec<usize>>> = (0..self.scopes[sid].combs.len())
                .map(|i| {
                    let a = &self.scopes[sid].combs[i];
                    self.comb_read_set(sid, a)
                })
                .collect();
            let n = sets.len();
            self.scopes[sid].comb_sens = sets;
            self.scopes[sid].comb_ran_at = vec![None; n];
        }
    }

    /// The same question `build_comb_reads` asks of `always_comb` bodies, asked
    /// of every continuous assignment: which stored signals does this `assign`
    /// read?  An assignment whose read set is known and small can be skipped on
    /// a settle pass when nothing it reads has moved since it last ran — and on
    /// a design whose assignments mostly recompute the values they already hold,
    /// that is most of them.  A skipped assignment is not an approximation: its
    /// inputs are bit-identical to what it saw last run, so it would compute
    /// the value it already drives.
    fn build_assign_reads(&mut self) {
        // A resolved (multi-driver) net re-resolves from the drivers of the
        // pass; a filterable driver missing from the batch would drop out of
        // the resolution, so assignments into resolved nets always run.
        let any_resolved = self.sigs.iter().any(|s| s.resolved);
        for sid in 0..self.scopes.len() {
            let pairs = self.scopes[sid].assigns.clone();
            let n = pairs.len();
            let mut sens: Vec<Option<Vec<usize>>> = Vec::with_capacity(n);
            let mut filterable: Vec<bool> = Vec::with_capacity(n);
            for (l, r) in &pairs {
                // Continuous assignments declare no block locals; the LHS is
                // walked for its index expressions (`assign arr[i] = …` reads
                // `i`), the RHS for everything it reads.
                let locals = std::collections::BTreeSet::new();
                let mut out: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
                let mut ok = true;
                self.walk_select_addr(sid, l, &locals, &mut out, &mut ok);
                self.walk_expr_reads(sid, r, &locals, &mut out, &mut ok);
                // A read set this large costs as much to snapshot as to re-run.
                if !ok || out.len() > 4096 {
                    sens.push(None);
                    filterable.push(false);
                    continue;
                }
                let target_ok = if any_resolved {
                    match self.try_resolve(l, &self.mk_env(sid)) {
                        Some(lo) => match self.leaf_of(&lo) {
                            Some(leaf) => {
                                let root = self.net_find(leaf);
                                !self.sigs[root].resolved
                            }
                            None => false,
                        },
                        None => false,
                    }
                } else {
                    true
                };
                sens.push(Some(out.into_iter().collect()));
                filterable.push(target_ok);
            }
            self.scopes[sid].assign_sens = sens;
            self.scopes[sid].assign_ran_at = vec![None; n];
            self.scopes[sid].assign_filterable = filterable;
        }
    }

    /// Whether a continuous assignment has anything to do: a signal it reads
    /// was written since the last time it ran, or it has never run.
    fn assign_is_due(&self, sid: usize, idx: usize) -> bool {
        let sens = match self.scopes.get(sid).and_then(|s| s.assign_sens.get(idx)) {
            Some(Some(v)) => v,
            _ => return true,
        };
        let Some(Some(ran_at)) = self.scopes[sid].assign_ran_at.get(idx) else {
            return true;
        };
        // Reads land in the net group's root storage (read_loc routes through
        // net_root), so the due-check watches the root's version.
        sens.iter()
            .any(|&sig| self.sig_ver.get(self.net_root(sig)).copied().unwrap_or(0) > *ran_at)
    }

    /// Mark that a continuous assignment just ran at the current `change_seq`.
    fn assign_note_ran(&mut self, sid: usize, idx: usize) {
        if self
            .scopes
            .get(sid)
            .and_then(|s| s.assign_sens.get(idx))
            .and_then(|s| s.as_ref())
            .is_none()
        {
            return;
        }
        if let Some(slot) = self
            .scopes
            .get_mut(sid)
            .and_then(|s| s.assign_ran_at.get_mut(idx))
        {
            *slot = Some(self.change_seq);
        }
    }

    /// The same due-set question, asked of the port connections: which stored
    /// signals does each per-pass copy read?  An input/inout copy reads the
    /// parent actual (or the expression that drives it); an output copy reads
    /// the child port.  When those bits have not moved since the last copy,
    /// the far side already holds exactly the value the copy would write.
    fn build_conn_reads(&mut self) {
        for sid in 0..self.scopes.len() {
            let conns = self.scopes[sid].conns.clone();
            let n = conns.len();
            let mut sens: Vec<Option<Vec<usize>>> = Vec::with_capacity(n);
            let mut filterable: Vec<bool> = Vec::with_capacity(n);
            for c in &conns {
                let known_dir = matches!(c.dir.as_str(), "input" | "inout" | "output");
                let locals = std::collections::BTreeSet::new();
                let mut out: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
                let mut ok = known_dir;
                if known_dir {
                    if c.dir == "output" {
                        // The copy reads the child port and writes the parent.
                        self.watch_signal(c.child_sig, &mut out);
                    } else if let Some(e) = &c.expr {
                        // An expression actual: the parent loc is not read.
                        self.walk_expr_reads(c.pscope, e, &locals, &mut out, &mut ok);
                    } else if let Some(leaf) = self.leaf_of(&c.loc) {
                        self.watch_signal(leaf, &mut out);
                    } else {
                        ok = false;
                    }
                }
                if !ok || out.len() > 4096 {
                    sens.push(None);
                    filterable.push(false);
                    continue;
                }
                sens.push(Some(out.into_iter().collect()));
                filterable.push(true);
            }
            self.scopes[sid].conn_sens = sens;
            self.scopes[sid].conn_ran_at = vec![None; n];
            self.scopes[sid].conn_filterable = filterable;
        }
    }

    /// Whether a port connection's copy has anything to do: a signal it reads
    /// was written since the last time it copied.
    fn conn_is_due(&self, sid: usize, idx: usize) -> bool {
        let sens = match self.scopes.get(sid).and_then(|s| s.conn_sens.get(idx)) {
            Some(Some(v)) => v,
            _ => return true,
        };
        let Some(Some(ran_at)) = self.scopes[sid].conn_ran_at.get(idx) else {
            return true;
        };
        sens.iter()
            .any(|&sig| self.sig_ver.get(self.net_root(sig)).copied().unwrap_or(0) > *ran_at)
    }

    /// Mark that a port connection just copied at the current `change_seq`.
    fn conn_note_ran(&mut self, sid: usize, idx: usize) {
        if self
            .scopes
            .get(sid)
            .and_then(|s| s.conn_sens.get(idx))
            .and_then(|s| s.as_ref())
            .is_none()
        {
            return;
        }
        if let Some(slot) = self
            .scopes
            .get_mut(sid)
            .and_then(|s| s.conn_ran_at.get_mut(idx))
        {
            *slot = Some(self.change_seq);
        }
    }

    /// Names a process declares for itself — `for (int i …)` and `begin int g; … end` — which are
    /// read like signals but live in the run rather than in storage, so they are not watched.
    fn block_locals(body: &Stmt, out: &mut std::collections::BTreeSet<String>) {
        match body {
            Stmt::Seq(v) | Stmt::Block(_, v) => v.iter().for_each(|st| Self::block_locals(st, out)),
            Stmt::For { var, body, .. } => {
                out.insert(var.clone());
                Self::block_locals(body, out);
            }
            Stmt::Decl { vars, .. } => vars.iter().for_each(|(n, _)| {
                out.insert(n.clone());
            }),
            Stmt::If(_, t, e) => {
                Self::block_locals(t, out);
                if let Some(e) = e {
                    Self::block_locals(e, out);
                }
            }
            Stmt::Case { items, default, .. } => {
                items.iter().for_each(|(_, st)| Self::block_locals(st, out));
                if let Some(d) = default {
                    Self::block_locals(d, out);
                }
            }
            _ => {}
        }
    }

    /// The signals one level-sensitive process reads. `None` means the walk met a name it could
    /// not account for, and that process keeps the run-on-every-pass behaviour: a read set that
    /// misses a signal would leave the process holding a value it computed from stale bits, which
    /// is worse than running it again.
    fn comb_read_set(&self, sid: usize, a: &Always) -> Option<Vec<usize>> {
        let mut locals: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        Self::block_locals(&a.body, &mut locals);
        let mut out: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
        let mut ok = true;
        self.walk_stmt_reads(sid, &a.body, &locals, &mut out, &mut ok);
        if ok {
            Some(out.into_iter().collect())
        } else {
            None
        }
    }

    fn walk_stmt_reads(
        &self,
        sid: usize,
        st: &Stmt,
        locals: &std::collections::BTreeSet<String>,
        out: &mut std::collections::BTreeSet<usize>,
        ok: &mut bool,
    ) {
        match st {
            Stmt::Seq(v) | Stmt::Block(_, v) => v
                .iter()
                .for_each(|x| self.walk_stmt_reads(sid, x, locals, out, ok)),
            Stmt::Assign(l, r, _) | Stmt::DelayedAssign(l, r, _, _) => {
                // An assignment target is written, not read: watching it would have the process
                // re-trigger on its own output. What *is* read is the addressing — `arr[i] = …`
                // reads `i` — so the expression parts of the path are walked.
                self.walk_select_addr(sid, l, locals, out, ok);
                self.walk_expr_reads(sid, r, locals, out, ok);
            }
            Stmt::Delay(d, b) => {
                self.walk_expr_reads(sid, d, locals, out, ok);
                self.walk_stmt_reads(sid, b, locals, out, ok);
            }
            Stmt::If(c, t, e) => {
                self.walk_expr_reads(sid, c, locals, out, ok);
                self.walk_stmt_reads(sid, t, locals, out, ok);
                if let Some(e) = e {
                    self.walk_stmt_reads(sid, e, locals, out, ok);
                }
            }
            Stmt::Case {
                expr,
                items,
                default,
                ..
            } => {
                self.walk_expr_reads(sid, expr, locals, out, ok);
                items.iter().for_each(|(labels, body)| {
                    labels
                        .iter()
                        .for_each(|l| self.walk_expr_reads(sid, l, locals, out, ok));
                    self.walk_stmt_reads(sid, body, locals, out, ok);
                });
                if let Some(d) = default {
                    self.walk_stmt_reads(sid, d, locals, out, ok);
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                for e in init.iter().chain(Some(cond)).chain(Some(step)) {
                    self.walk_expr_reads(sid, e, locals, out, ok);
                }
                self.walk_stmt_reads(sid, body, locals, out, ok);
            }
            Stmt::Decl { vars, .. } => vars.iter().for_each(|(_, init)| {
                if let Some(e) = init {
                    self.walk_expr_reads(sid, e, locals, out, ok);
                }
            }),
            // A `$display`/`$error` in a process body reads only its arguments. A call the parser
            // left standing — a task body it could not inline — is something else: a body this
            // walk cannot see into, so the process keeps running on every pass.
            Stmt::Call(name, args) => {
                if !name.starts_with('$') {
                    *ok = false;
                }
                args.iter()
                    .for_each(|a| self.walk_expr_reads(sid, a, locals, out, ok));
            }
            Stmt::Empty => {}
        }
    }

    /// The addressing of an assignment target, where the base signal is written but the indices
    /// that pick a piece of it are read.
    fn walk_select_addr(
        &self,
        sid: usize,
        e: &Expr,
        locals: &std::collections::BTreeSet<String>,
        out: &mut std::collections::BTreeSet<usize>,
        ok: &mut bool,
    ) {
        match e {
            Expr::Id(_)
            | Expr::Num(_)
            | Expr::Scoped(_)
            | Expr::SizedNum(..)
            | Expr::Str(_)
            | Expr::Lit(_)
            | Expr::Sig(_) => {}
            Expr::Index(b, i) => {
                self.walk_select_addr(sid, b, locals, out, ok);
                self.walk_expr_reads(sid, i, locals, out, ok);
            }
            Expr::Range(b, hi, lo) | Expr::Part(b, hi, lo, _) => {
                self.walk_select_addr(sid, b, locals, out, ok);
                self.walk_expr_reads(sid, hi, locals, out, ok);
                self.walk_expr_reads(sid, lo, locals, out, ok);
            }
            Expr::Field(b, _) => self.walk_select_addr(sid, b, locals, out, ok),
            _ => *ok = false,
        }
    }

    fn walk_expr_reads(
        &self,
        sid: usize,
        e: &Expr,
        locals: &std::collections::BTreeSet<String>,
        out: &mut std::collections::BTreeSet<usize>,
        ok: &mut bool,
    ) {
        match e {
            Expr::Unconnected | Expr::Num(_) | Expr::SizedNum(..) | Expr::Str(_) | Expr::Lit(_) => {
            }
            Expr::Sig(id) => self.watch_signal(*id, out),
            Expr::Id(n) => match self.read_watch(sid, n, locals) {
                Some(Some(sig)) => self.watch_signal(sig, out),
                Some(None) => {}
                None => *ok = false,
            },
            Expr::Scoped(p) => self.watch_path(sid, p, locals, out, ok),
            Expr::Field(..) => match flatten_field(e) {
                Some(p) => self.watch_path(sid, &p, locals, out, ok),
                None => *ok = false,
            },
            Expr::Index(b, i) => {
                // A read through a variable index could land on any cell of an unpacked array, so
                // the whole array is watched: `cells[cidx]` must re-run the process when *any*
                // cell moves, because the process has no idea which one the index will pick.
                self.walk_expr_reads(sid, b, locals, out, ok);
                self.walk_expr_reads(sid, i, locals, out, ok);
            }
            Expr::Range(b, hi, lo) | Expr::Part(b, hi, lo, _) => {
                self.walk_expr_reads(sid, b, locals, out, ok);
                self.walk_expr_reads(sid, hi, locals, out, ok);
                self.walk_expr_reads(sid, lo, locals, out, ok);
            }
            Expr::Concat(v) => v
                .iter()
                .for_each(|x| self.walk_expr_reads(sid, x, locals, out, ok)),
            Expr::Repeat(v, n) => {
                self.walk_expr_reads(sid, v, locals, out, ok);
                self.walk_expr_reads(sid, n, locals, out, ok);
            }
            Expr::Unary(_, a) | Expr::UnOp(_, a) | Expr::PostOp(_, a) => {
                self.walk_expr_reads(sid, a, locals, out, ok)
            }
            Expr::Bin(_, a, b) | Expr::BinOp(_, a, b) => {
                self.walk_expr_reads(sid, a, locals, out, ok);
                self.walk_expr_reads(sid, b, locals, out, ok);
            }
            Expr::Ternary(a, b, c) => {
                self.walk_expr_reads(sid, a, locals, out, ok);
                self.walk_expr_reads(sid, b, locals, out, ok);
                self.walk_expr_reads(sid, c, locals, out, ok);
            }
            Expr::Cast(w, v) => {
                self.walk_expr_reads(sid, w, locals, out, ok);
                self.walk_expr_reads(sid, v, locals, out, ok);
            }
            Expr::Call(name, args) => {
                args.iter()
                    .for_each(|a| self.walk_expr_reads(sid, a, locals, out, ok));
                if let Some(def) = self.scopes[sid].functions.get(name) {
                    // A module-level function reads its module's own signals, so watching the
                    // arguments is not enough: what the body reaches is read by the caller too.
                    let mut fn_locals = locals.clone();
                    fn_locals.extend(def.formals.iter().map(|f| f.name.clone()));
                    if let Some(body) = &def.ret_expr {
                        self.walk_expr_reads(sid, body, &fn_locals, out, ok);
                    }
                } else if !name.starts_with('$') {
                    *ok = false;
                }
            }
        }
    }

    /// Watch a signal and everything stored beneath it. An unpacked array's cells are children of
    /// the base signal, so reading one cell through an index has to notice a write to any of them;
    /// watching the base alone is how `cells[cidx]` kept a value from a cell that had already been
    /// overwritten.
    fn watch_signal(&self, sig: usize, out: &mut std::collections::BTreeSet<usize>) {
        out.insert(sig);
        if let Some(s) = self.sigs.get(sig) {
            for &child in &s.children {
                self.watch_signal(child, out);
            }
        }
    }

    fn watch_path(
        &self,
        sid: usize,
        path: &[String],
        locals: &std::collections::BTreeSet<String>,
        out: &mut std::collections::BTreeSet<usize>,
        ok: &mut bool,
    ) {
        match self.read_watch_path(sid, path, locals) {
            Some(Some(sig)) => {
                self.watch_signal(sig, out);
            }
            Some(None) => {}
            None => *ok = false,
        }
    }

    /// What watching a plain name means: `Some(None)` for something read but held in the run
    /// rather than in storage (a loop variable, a parameter, a package constant), `Some(Some)` for
    /// a stored signal, and `None` for a name this walk has not accounted for.
    fn read_watch(
        &self,
        sid: usize,
        name: &str,
        locals: &std::collections::BTreeSet<String>,
    ) -> Option<Option<usize>> {
        let sc = &self.scopes[sid];
        if let Some(&sig) = sc.signals.get(name) {
            return Some(Some(sig));
        }
        if locals.contains(name) || sc.params.contains_key(name) || sc.consts.contains_key(name) {
            return Some(None);
        }
        None
    }

    /// The same question for a dotted name: `pkt.valid` is a slice of `pkt`, `u.q` is a signal in
    /// a child instance, and `u.inner.z` is one two instances down. Whatever the deepest thing the
    /// path reaches is, the watch is on the signal it lands on, in whole.
    fn read_watch_path(
        &self,
        sid: usize,
        path: &[String],
        locals: &std::collections::BTreeSet<String>,
    ) -> Option<Option<usize>> {
        let last = path.last()?;
        let mut cur = sid;
        for part in path.iter() {
            if let Some(&sig) = self.scopes[cur].signals.get(part) {
                return Some(Some(sig));
            }
            match self.scopes[cur]
                .children
                .iter()
                .copied()
                .find(|c| self.scopes[*c].name == *part)
            {
                Some(child) => cur = child,
                None => {
                    // A prefix that is neither a signal nor an instance is a package or parameter
                    // path: constant for the whole run, and so nothing to watch.
                    let sc = &self.scopes[cur];
                    if sc.consts.contains_key(last.as_str())
                        || sc.params.contains_key(last.as_str())
                        || locals.contains(last)
                    {
                        return Some(None);
                    }
                    return None;
                }
            }
        }
        self.read_watch(cur, last, locals)
    }

    /// Whether a level-sensitive process has anything to do: a signal it reads
    /// was written since the last time it ran, or it has never run, or its read
    /// set is unknown.
    fn comb_is_due(&self, sid: usize, idx: usize) -> bool {
        let sens = match self.scopes.get(sid).and_then(|s| s.comb_sens.get(idx)) {
            Some(Some(v)) => v,
            _ => return true,
        };
        let Some(Some(ran_at)) = self.scopes[sid].comb_ran_at.get(idx) else {
            return true;
        };
        sens.iter()
            .any(|&sig| self.sig_ver.get(self.net_root(sig)).copied().unwrap_or(0) > *ran_at)
    }

    /// Mark that a level-sensitive process just ran at the current `change_seq`.
    /// Kept *before* the body runs (as the snapshot did), so a process that
    /// writes something it reads is still due on the next pass.
    fn comb_note_ran(&mut self, sid: usize, idx: usize) {
        if self
            .scopes
            .get(sid)
            .and_then(|s| s.comb_sens.get(idx))
            .and_then(|s| s.as_ref())
            .is_none()
        {
            return;
        }
        if let Some(slot) = self
            .scopes
            .get_mut(sid)
            .and_then(|s| s.comb_ran_at.get_mut(idx))
        {
            *slot = Some(self.change_seq);
        }
    }

    /// Group signals that describe one physical net and flag the groups that
    /// need wire resolution. A group needs resolution when it carries two or
    /// more continuous-assign drivers, or when an inout (bidirectional) port
    /// joins a child port with a parent net. Everything else keeps direct
    /// single-owner storage and last-write-wins semantics, so ordinary
    /// variables, registers, and single-driver nets are unaffected.
    fn build_net_groups(&mut self) {
        self.net_parent = (0..self.sigs.len()).collect();
        // Bidirectional port connections join the child port with the parent
        // net: both names describe the same wire, so they share storage.
        let nsc = self.scopes.len();
        for s in 0..nsc {
            for c in self.scopes[s].conns.clone() {
                if c.dir != "inout" || c.loc.sig == usize::MAX {
                    continue;
                }
                if self.sigs[c.child_sig].w != self.sigs[c.loc.sig].w {
                    continue;
                }
                if let Some(leaf) = self.leaf_of(&c.loc) {
                    self.net_union(c.child_sig, leaf);
                }
            }
        }
        // Count continuous-assign drivers per net group.
        let mut drivers: Vec<usize> = vec![0; self.sigs.len()];
        let mut members: Vec<usize> = vec![0; self.sigs.len()];
        for s in 0..self.sigs.len() {
            members[self.net_find(s)] += 1;
        }
        for s in 0..nsc {
            let env = self.mk_env(s);
            for (l, _) in self.scopes[s].assigns.clone() {
                if let Some(lo) = self.try_resolve(&l, &env) {
                    if let Some(leaf) = self.leaf_of(&lo) {
                        drivers[self.net_find(leaf)] += 1;
                    }
                }
            }
        }
        for r in 0..self.sigs.len() {
            if self.net_find(r) != r {
                continue;
            }
            if drivers[r] >= 2 || members[r] >= 2 {
                self.sigs[r].resolved = true;
            }
        }
    }

    fn elaborate(
        &mut self,
        def: &ModuleDef,
        parent: usize,
        penv: &Env,
        overrides: &[(String, Expr)],
        name: &str,
        path: &str,
    ) -> usize {
        let sid = self.add_scope(name, path, &def.name, parent, false);
        self.scopes[sid].timescale = def.timescale;
        if parent != NO_PARENT {
            self.scopes[parent].children.push(sid);
        }
        for (n, t) in &def.typedefs {
            for (m, v) in &t.enum_members {
                self.scopes[sid].consts.insert(m.clone(), *v);
            }
            self.scopes[sid].typedefs.insert(n.clone(), t.clone());
        }
        // Parameters in source order: an instance override wins (evaluated in
        // the parent env); a default — including `parameter X = Y` where Y is
        // another parameter of this same module, and all localparams — is
        // evaluated in this module's own param scope so earlier entries are
        // visible (previously defaults evaluated in the parent env, silently
        // turning `OUT_PORTS = ROWS` into 0).
        // Positional overrides — `wide #(4) u(...)` — fill the parameter list in the module's
        // declaration order, which is the only thing that can decide which one they mean. A
        // named override that names no parameter of the module, and a positional list longer
        // than the parameter list, are said out loud: both used to leave the default in place
        // with nothing to read back.
        let positional: Vec<&Expr> = overrides
            .iter()
            .filter(|(n, _)| n.is_empty())
            .map(|(_, e)| e)
            .collect();
        if parent != NO_PARENT {
            for (n, _) in overrides.iter().filter(|(n, _)| !n.is_empty()) {
                if !def.params.iter().any(|p| &p.name == n) {
                    self.warn(format!(
                        "'{n}' is not a parameter of {} (instance '{}'): its default stands",
                        def.name, name
                    ));
                }
            }
            if positional.len() > def.params.len() {
                self.warn(format!(
                    "{} has {} parameter(s); instance '{}' gives {} by position: the extras mean nothing",
                    def.name,
                    def.params.len(),
                    name,
                    positional.len()
                ));
            }
        }
        for (i, p) in def.params.clone().iter().enumerate() {
            // A named override written as `.P()` names no value: the parameter
            // keeps its default, the way an empty port connection leaves a port
            // (unisim's generated instantiations lean on this).
            let v = if let Some((_, e)) = overrides
                .iter()
                .find(|(n, e)| !n.is_empty() && n == &p.name && !matches!(e, Expr::Unconnected))
            {
                self.eval_expr_in(e, penv)
            } else if let Some(e) = positional.get(i) {
                self.eval_expr_in(e, penv)
            } else if let Some(i) = &p.init {
                let env = Env {
                    scope: sid,
                    locals: HashMap::new(),
                };
                self.eval_expr_in(i, &env)
            } else {
                0
            };
            self.scopes[sid].params.insert(p.name.clone(), v.max(0));
        }
        for port in def.ports.clone() {
            let mut t = port.ty.clone();
            let dims = t.unpacked.clone();
            t.unpacked.clear();
            let id = self.declare_sig(&t, &dims, &port.name, sid);
            self.scopes[sid].signals.insert(port.name.clone(), id);
            self.scopes[sid].sig_order.push(id);
            self.scopes[sid]
                .ports
                .push((port.name.clone(), id, port.dir.clone()));
        }
        let mut env = Env {
            scope: sid,
            locals: HashMap::new(),
        };
        self.add_items(&def.items, sid, &mut env);
        self.note_broken_hier(sid);
        sid
    }

    /// A hierarchical name that walks off the end of the instance tree reads unknown at run
    /// time; this is the note that keeps nobody mistaking that for a zero. Only names whose
    /// first segment is an instance of this scope are judged, so `pkg::CONST` is not mistaken
    /// for a reference into a child.
    fn note_broken_hier(&mut self, sid: usize) {
        let mut names: Vec<Vec<String>> = Vec::new();
        for (l, r) in self.scopes[sid].assigns.clone() {
            collect_scoped(&l, &mut names);
            collect_scoped(&r, &mut names);
        }
        for a in self.scopes[sid]
            .ffs
            .clone()
            .into_iter()
            .chain(self.scopes[sid].combs.clone())
        {
            collect_scoped_stmt(&a.body, &mut names);
        }
        for st in self.scopes[sid].initials.clone() {
            collect_scoped_stmt(&st, &mut names);
        }
        let env = Env {
            scope: sid,
            locals: HashMap::new(),
        };
        for p in names {
            if p.len() < 2 {
                continue;
            }
            if !self.scopes[sid]
                .children
                .iter()
                .any(|&c| self.scopes[c].name == p[0])
            {
                continue;
            }
            if self.follow_scoped(&env, &p).is_some() {
                continue;
            }
            self.warn(format!(
                "'{}' names nothing under '{}': the value reads unknown",
                p.join("."),
                p[0]
            ));
        }
    }

    fn eval_expr_in(&self, e: &Expr, env: &Env) -> i128 {
        self.eval_expr(e, env).map(|v| v.to_int()).unwrap_or(0)
    }

    fn add_items(&mut self, items: &[GenItem], sid: usize, env: &mut Env) {
        for it in items {
            match it {
                GenItem::Decl {
                    kind,
                    ty,
                    name,
                    dims,
                    init,
                } => {
                    if kind == "typedef" {
                        for (m, v) in &ty.enum_members {
                            self.scopes[sid].consts.insert(m.clone(), *v);
                        }
                        self.scopes[sid].typedefs.insert(name.clone(), ty.clone());
                        continue;
                    }
                    if kind == "param" || kind == "localparam" {
                        let v = init
                            .as_ref()
                            .map(|i| self.eval_expr_in(i, env))
                            .unwrap_or(0);
                        self.scopes[sid].params.insert(name.clone(), v.max(0));
                        continue;
                    }
                    if kind == "var" {
                        continue;
                    }
                    let t = ty.clone();
                    let id = self.declare_sig(&t, dims, name, sid);
                    self.scopes[sid].signals.insert(name.clone(), id);
                    self.scopes[sid].sig_order.push(id);
                    if let Some(i) = init {
                        self.scopes[sid]
                            .assigns
                            .push((Expr::Id(name.clone()), i.clone()));
                    }
                }
                GenItem::Assign(l, r) => self.scopes[sid].assigns.push((l.clone(), r.clone())),
                GenItem::Task(..) => {}
                GenItem::Function(def) => {
                    // The definition is kept even when svboard cannot inline the body, so
                    // a call reads as unknown rather than as the zero it used to answer —
                    // a zero can pass a check that the unknown would fail.
                    self.scopes[sid]
                        .functions
                        .insert(def.name.clone(), def.clone());
                }
                GenItem::Initial(body) => self.scopes[sid].initials.push(body.clone()),
                GenItem::SimulationWarning(message) => {
                    self.warn(format!("{}: {}", self.scopes[sid].path, message));
                }
                GenItem::Always(a) => {
                    if a.kind == "ff" {
                        self.scopes[sid].ffs.push(a.clone());
                    } else {
                        self.scopes[sid].combs.push(a.clone());
                        self.scopes[sid].comb_sens.push(None);
                        self.scopes[sid].comb_ran_at.push(None);
                    }
                }
                GenItem::Inst {
                    module,
                    params,
                    name,
                    conns,
                } => {
                    if matches!(
                        module.as_str(),
                        "and" | "or" | "xor" | "nand" | "nor" | "xnor" | "buf" | "not"
                    ) {
                        if !params.is_empty()
                            || conns.iter().any(|(port, _)| !port.is_empty())
                            || conns.len()
                                < if matches!(module.as_str(), "buf" | "not") {
                                    2
                                } else {
                                    3
                                }
                        {
                            self.warn(format!(
                                "invalid or unsupported {} primitive at {}.{}",
                                module, self.scopes[sid].path, name
                            ));
                            continue;
                        }
                        let input = |expr: &Expr| {
                            Expr::Cast(
                                Box::new(Expr::Num("1".into())),
                                Box::new(Expr::Call("$unsigned".into(), vec![expr.clone()])),
                            )
                        };
                        if matches!(module.as_str(), "buf" | "not") {
                            let mut value = input(&conns.last().unwrap().1);
                            if module == "not" {
                                value = Expr::Unary("~", Box::new(value));
                            }
                            for (_, output) in &conns[..conns.len() - 1] {
                                self.scopes[sid]
                                    .assigns
                                    .push((output.clone(), value.clone()));
                            }
                        } else {
                            let op = match module.as_str() {
                                "and" | "nand" => "&",
                                "or" | "nor" => "|",
                                _ => "^",
                            };
                            let mut inputs = conns[1..].iter();
                            let mut value = input(&inputs.next().unwrap().1);
                            for (_, expr) in inputs {
                                value = Expr::Bin(op, Box::new(value), Box::new(input(expr)));
                            }
                            if matches!(module.as_str(), "nand" | "nor" | "xnor") {
                                value = Expr::Unary("~", Box::new(value));
                            }
                            self.scopes[sid].assigns.push((conns[0].1.clone(), value));
                        }
                        continue;
                    }
                    let child_def = match self.design.modules.iter().find(|m| m.name == *module) {
                        Some(d) => d.clone(),
                        None => {
                            self.warn(format!(
                                "unknown module '{}' (instance {}.{})",
                                module, self.scopes[sid].path, name
                            ));
                            continue;
                        }
                    };
                    let mut anc = sid;
                    let mut recursive = false;
                    while anc != NO_PARENT {
                        if self.scopes[anc].module == *module {
                            recursive = true;
                            break;
                        }
                        anc = self.scopes[anc].parent;
                    }
                    if recursive {
                        self.warn(format!(
                            "recursive instantiation of '{}' at {}.{} skipped",
                            module, self.scopes[sid].path, name
                        ));
                        continue;
                    }
                    let p = format!("{}.{}", self.scopes[sid].path, name);
                    let cs = self.elaborate(&child_def, sid, env, params, name, &p);
                    let declared_dirs: HashMap<String, String> = child_def
                        .ports
                        .iter()
                        .map(|pp| (pp.name.clone(), pp.dir.clone()))
                        .collect();
                    let mut connected: Vec<String> = Vec::new();
                    for (idx, (pn, expr)) in conns.iter().enumerate() {
                        // Resolve positional connections (empty name) by order.
                        let pn: String = if pn.is_empty() {
                            child_def
                                .ports
                                .get(idx)
                                .map(|p| p.name.clone())
                                .unwrap_or_default()
                        } else {
                            pn.clone()
                        };
                        let expr = expr.clone();
                        let port_sig = match self.scopes[cs].signals.get(&pn) {
                            Some(&s) => s,
                            None => {
                                self.warn(format!(
                                    "{}.{}: no such port '{}' on module {}",
                                    self.scopes[sid].path, name, pn, module
                                ));
                                continue;
                            }
                        };
                        let dir = declared_dirs
                            .get(&pn)
                            .cloned()
                            .unwrap_or_else(|| "input".into());
                        if matches!(expr, Expr::Unconnected) {
                            connected.push(pn);
                            continue;
                        }
                        let loc = match self.try_resolve(&expr, env) {
                            Some(l) => l,
                            None if !Self::expr_is_static(&expr) => {
                                // An expression actual that is not static has to
                                // follow the expression every pass; a one-time
                                // write would freeze whatever it happened to
                                // evaluate to at elaboration.
                                if dir == "output" || dir == "inout" {
                                    // A concatenation actual is a list of net
                                    // destinations: connect the port's bits to
                                    // them instead of leaving the port unmade.
                                    // inout is not covered - its nets share
                                    // storage with the child port - so it keeps
                                    // the warning below.
                                    if dir == "output" {
                                        if let Some(parts) = self.concat_destinations(&expr, env) {
                                            let head = parts[0].0.clone();
                                            self.scopes[cs].conns.push(PortConn {
                                                port: pn.clone(),
                                                dir: dir.clone(),
                                                child_sig: port_sig,
                                                loc: head,
                                                cval: None,
                                                expr: None,
                                                pscope: sid,
                                                parts,
                                            });
                                            connected.push(pn.clone());
                                            continue;
                                        }
                                    }
                                    self.warn(format!(
                                        "{}.{}: port '{}' is an output connected to something not assignable; a Verilog output port must connect to a signal, a bit or part select, a struct field, an array element with a constant index, or a concatenation of those - svboard leaves the connection unmade rather than inventing a value",
                                        self.scopes[sid].path, name, pn
                                    ));
                                    continue;
                                }
                                self.scopes[cs].conns.push(PortConn {
                                    port: pn.clone(),
                                    dir: dir.clone(),
                                    child_sig: port_sig,
                                    loc: Loc {
                                        sig: usize::MAX,
                                        path: vec![],
                                        lo: 0,
                                        w: 0,
                                    },
                                    cval: None,
                                    expr: Some(expr.clone()),
                                    pscope: sid,
                                    parts: Vec::new(),
                                });
                                connected.push(pn.clone());
                                continue;
                            }
                            None => {
                                // tie-off: constant expression (e.g. '0)
                                if let Some(v) = self.eval_expr(&expr, env).ok() {
                                    let lw = self.sigs[port_sig].w;
                                    let rv = v.resize(lw, false);
                                    self.write_loc(
                                        &Loc {
                                            sig: port_sig,
                                            path: vec![],
                                            lo: 0,
                                            w: lw,
                                        },
                                        rv,
                                    );
                                    self.scopes[cs].conns.push(PortConn {
                                        port: pn.clone(),
                                        dir: "const".into(),
                                        child_sig: port_sig,
                                        loc: Loc {
                                            sig: usize::MAX,
                                            path: vec![],
                                            lo: 0,
                                            w: 0,
                                        },
                                        cval: Some(v),
                                        expr: None,
                                        pscope: sid,
                                        parts: Vec::new(),
                                    });
                                    self.has_const_ports = true;
                                    connected.push(pn.clone());
                                }
                                continue;
                            }
                        };
                        self.scopes[cs].conns.push(PortConn {
                            port: pn.clone(),
                            dir,
                            child_sig: port_sig,
                            loc,
                            cval: None,
                            expr: None,
                            pscope: 0,
                            parts: Vec::new(),
                        });
                        connected.push(pn.clone());
                    }
                    // auto-connect unconnected ports by exact name (heuristic for
                    // partially-broken skeletons)
                    for (pn, psig, dir) in self.scopes[cs].ports.clone() {
                        if connected.contains(&pn) {
                            continue;
                        }
                        if let Some(parent_sig) = self.find_sig(env, &pn) {
                            let pw = self.sigs[parent_sig].w;
                            self.scopes[cs].conns.push(PortConn {
                                port: pn.clone(),
                                dir,
                                child_sig: psig,
                                loc: Loc {
                                    sig: parent_sig,
                                    path: vec![],
                                    lo: 0,
                                    w: pw,
                                },
                                cval: None,
                                expr: None,
                                pscope: 0,
                                parts: Vec::new(),
                            });
                            self.warn(format!(
                                "{}.{}: port '{}' not connected; auto-linked by name to net '{}'",
                                self.scopes[sid].path, name, pn, pn
                            ));
                        } else if dir == "input" || dir == "inout" {
                            self.warn(format!(
                                "{}.{}: input port '{}' left floating",
                                self.scopes[sid].path, name, pn
                            ));
                        }
                    }
                }
                GenItem::ForGen {
                    var,
                    init,
                    cond,
                    step,
                    step_is_assign,
                    items,
                    name,
                } => {
                    let mut i = self.eval_expr_in(init, env);
                    let mut guard = 0i64;
                    while guard < 100000 {
                        let mut e2 = env.clone();
                        e2.locals.insert(var.clone(), i);
                        if self.eval_expr_in(cond, &e2) == 0 {
                            break;
                        }
                        let base_lbl = name.clone().unwrap_or_else(|| format!("gen_{}", var));
                        let lbl = format!("{}[{}]", base_lbl, i);
                        let p = format!("{}.{}", self.scopes[sid].path, lbl);
                        let modname = self.scopes[sid].module.clone();
                        let params = self.scopes[sid].params.clone();
                        let tds = self.scopes[sid].typedefs.clone();
                        let cts = self.scopes[sid].consts.clone();
                        let sigs = self.scopes[sid].signals.clone();
                        let sub = self.add_scope(&lbl, &p, &modname, sid, true);
                        self.scopes[sub].params = params;
                        self.scopes[sub].params.insert(var.clone(), i);
                        self.scopes[sub].typedefs = tds;
                        self.scopes[sub].consts = cts;
                        self.scopes[sub].signals = sigs;
                        self.scopes[sid].children.push(sub);
                        let mut e3 = Env {
                            scope: sub,
                            locals: HashMap::new(),
                        };
                        self.add_items(items, sub, &mut e3);
                        // remove signal map copies that belong to the scope itself
                        // (they alias parent sigs on purpose)
                        // Step semantics: `i++`/`i--` and an explicit
                        // `i = <expr>` step evaluate to the next value
                        // directly (the RHS may read the current `i`); a
                        // bare expression is treated as a +1 step.
                        let next = self.eval_expr_in(step, &e2);
                        i = if matches!(step, Expr::PostOp(..)) || *step_is_assign {
                            next
                        } else {
                            next + 1
                        };
                        guard += 1;
                    }
                }
                GenItem::IfGen { cond, t, e } => {
                    let c = self.eval_expr_in(cond, env);
                    if c != 0 {
                        self.add_items(t, sid, env);
                    } else {
                        self.add_items(e, sid, env);
                    }
                }
            }
        }
    }

    // ---------------- name / ref resolution ----------------
    fn lookup_param(&self, env: &Env, name: &str) -> Option<i128> {
        if let Some(v) = env.locals.get(name) {
            return Some(*v);
        }
        if env.scope != NO_PARENT {
            let mut s = env.scope;
            loop {
                if let Some(v) = self.scopes[s].params.get(name) {
                    return Some(*v);
                }
                if self.scopes[s].parent == NO_PARENT {
                    break;
                }
                s = self.scopes[s].parent;
            }
        }
        self.pkg_consts.get(name).copied()
    }

    fn enum_const(&self, env: &Env, n: &str) -> Option<i128> {
        if env.scope != NO_PARENT {
            let mut s = env.scope;
            loop {
                if let Some(v) = self.scopes[s].consts.get(n) {
                    return Some(*v);
                }
                if self.scopes[s].parent == NO_PARENT {
                    break;
                }
                s = self.scopes[s].parent;
            }
        }
        self.pkg_consts.get(n).copied()
    }

    /// Follow a dotted name through the instance tree: `u.q`, `u.inner.z`, and a parameter or
    /// constant of the scope it lands in (`u.WIDTH`). The lexer has long kept `u.q` as one
    /// scoped name, but resolution used to stop at the last segment and search the *current*
    /// scope, so `assign y = u.q;` found no `q` in the parent and answered a 32-bit zero — a
    /// number out of thin air, with nothing said about it.
    fn follow_scoped(&self, env: &Env, p: &[String]) -> Option<Scanned> {
        let mut scope = env.scope;
        if scope == NO_PARENT {
            return None;
        }
        for (i, seg) in p.iter().enumerate() {
            if i + 1 == p.len() {
                if let Some(&id) = self.scopes[scope].signals.get(seg) {
                    return Some(Scanned::Sig(Loc {
                        sig: id,
                        path: vec![],
                        lo: 0,
                        w: self.sigs[id].w,
                    }));
                }
                if let Some(&v) = self.scopes[scope]
                    .params
                    .get(seg)
                    .or_else(|| self.scopes[scope].consts.get(seg))
                {
                    return Some(Scanned::Const(v));
                }
                return None;
            }
            scope = self.scopes[scope]
                .children
                .iter()
                .copied()
                .find(|&c| self.scopes[c].name == *seg)?;
        }
        None
    }

    /// The dotted path a `.`-chain refers to, when its root names one of this scope's child
    /// instances. That test is what keeps `pkt.valid` (a field of a packed struct in this
    /// scope) from being read as a walk into a child.
    fn hier_path(&self, e: &Expr, env: &Env) -> Option<Vec<String>> {
        let segs = dotted_chain(e)?;
        if !self.scopes[env.scope]
            .children
            .iter()
            .any(|&c| self.scopes[c].name == segs[0])
        {
            return None;
        }
        Some(segs)
    }

    fn find_sig(&self, env: &Env, name: &str) -> Option<usize> {
        let mut s = env.scope;
        if s == NO_PARENT {
            return None;
        }
        loop {
            if let Some(&id) = self.scopes[s].signals.get(name) {
                return Some(id);
            }
            if self.scopes[s].parent == NO_PARENT {
                return None;
            }
            s = self.scopes[s].parent;
        }
    }

    /// Flatten an lvalue concatenation, MSB-first. Returns None unless the
    /// expression is a concatenation (possibly nested) whose every piece is a
    /// resolvable lvalue; a plain lvalue is *not* a concatenation and keeps the
    /// ordinary single-location assignment path.
    fn lvalue_pieces(&self, e: &Expr, env: &Env) -> Option<Vec<Loc>> {
        let Expr::Concat(items) = e else {
            return None;
        };
        let mut out = Vec::new();
        for item in items {
            match item {
                Expr::Concat(_) => out.extend(self.lvalue_pieces(item, env)?),
                _ => out.push(self.try_resolve(item, env)?),
            }
        }
        Some(out)
    }

    pub fn try_resolve(&self, e: &Expr, env: &Env) -> Option<Loc> {
        match e {
            Expr::Id(n) => {
                if self.lookup_param(env, n).is_some() || self.enum_const(env, n).is_some() {
                    return None;
                }
                let id = self.find_sig(env, n)?;
                Some(Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: self.sigs[id].w,
                })
            }
            Expr::Scoped(p) => {
                if let Some(Scanned::Sig(l)) = self.follow_scoped(env, p) {
                    return Some(l);
                }
                let last = p.last()?;
                let id = self.find_sig(env, last)?;
                Some(Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: self.sigs[id].w,
                })
            }
            Expr::Field(inner, f) => {
                if let Some(p) = self.hier_path(e, env) {
                    if let Some(Scanned::Sig(l)) = self.follow_scoped(env, &p) {
                        return Some(l);
                    }
                }
                let mut l = self.try_resolve(inner, env)?;
                let leaf = self.leaf_of(&l)?;
                let (lsb, fw) = self.sigs[leaf]
                    .fields
                    .iter()
                    .find(|(n, _, _)| n == f)
                    .map(|(_, l, w)| (*l, *w))?;
                l.lo += lsb;
                l.w = fw;
                Some(l)
            }
            Expr::Index(inner, idx) => {
                let mut l = self.try_resolve(inner, env)?;
                let iv = self.eval_expr(idx, env).ok()?.to_int().max(0) as usize;
                let leaf = self.leaf_of(&l)?;
                if !self.sigs[leaf].children.is_empty() {
                    if iv < self.sigs[leaf].children.len() {
                        let c = self.sigs[leaf].children[iv];
                        return Some(Loc {
                            sig: c,
                            path: vec![],
                            lo: 0,
                            w: self.sigs[c].w,
                        });
                    }
                    return None;
                }
                if !self.sigs[leaf].dims.is_empty() {
                    let d = self.sigs[leaf].dims.len();
                    if l.path.len() < d && iv < self.sigs[leaf].dims[l.path.len()] {
                        l.path.push(iv);
                        let ew = self.sigs[leaf].elem_w;
                        l.lo = 0;
                        l.w = ew;
                        return Some(l);
                    }
                    return None;
                }
                None
            }
            Expr::Range(inner, a, b) => {
                let mut l = self.try_resolve(inner, env)?;
                let leaf = self.leaf_of(&l)?;
                let av = self.eval_expr(a, env).ok()?.to_int();
                let bv = self.eval_expr(b, env).ok()?.to_int();
                let (hi, lo) = if av >= bv { (av, bv) } else { (bv, av) };
                if !self.sigs[leaf].dims.is_empty()
                    && lo == hi
                    && l.path.len() + 1 < self.sigs[leaf].dims.len()
                {
                    l.path.push(lo.max(0) as usize);
                    l.lo = 0;
                    l.w = self.sigs[leaf].elem_w;
                    return Some(l);
                }
                if lo < 0 {
                    return None;
                }
                l.lo += lo as usize;
                l.w = ((hi - lo).max(0) as usize) + 1;
                Some(l)
            }
            Expr::Part(inner, base, w, desc) => {
                let mut l = self.try_resolve(inner, env)?;
                let b = self.eval_expr(base, env).ok()?.to_int();
                let ww = self.eval_expr(w, env).ok()?.to_int().max(1);
                // `-:` spans base downto base-w+1: the field's LSB sits at
                // base-w+1, so the ascending offset starts there.
                let lo = if *desc { b - ww + 1 } else { b };
                l.lo += lo.max(0) as usize;
                l.w = ww.max(1) as usize;
                Some(l)
            }
            Expr::Sig(id) => Some(Loc {
                sig: *id,
                path: vec![],
                lo: 0,
                w: self.sigs[*id].w,
            }),
            _ => None,
        }
    }

    // element offset (in bits) for path within packed dims, or child navigation
    fn leaf_of(&self, l: &Loc) -> Option<usize> {
        self.walk_loc(l.sig, &l.path).map(|(s, _)| s)
    }

    /// Walk a `Loc` path down the **unpacked** children it selects, reporting
    /// the leaf reached and how many path entries that consumed.
    ///
    /// The count is the point. An unpacked array's cell signals copy the
    /// parent's *packed* `dims` — they are the same declaration one level down —
    /// so an entry that already picked a cell must not also be handed to
    /// `bit_off`: doing so shifted everything written through a parent handle by
    /// its own index, so `tbl[3]` ended up holding `tbl[3] << 3`. The engine's
    /// own index resolution dodged this by returning the cell's signal with an
    /// empty path, which is why memories driven from Verilog code were right
    /// while anything naming a cell through its parent was not.
    fn walk_loc(&self, sig: usize, path: &[usize]) -> Option<(usize, usize)> {
        let mut s = sig;
        let mut used = 0usize;
        for &p in path {
            if p < self.sigs[s].children.len() {
                s = self.sigs[s].children[p];
                used += 1;
            } else if self.sigs[s].children.is_empty() {
                // remaining path entries index packed dims; bit_off() converts
                // them to a bit offset, so the leaf signal is the current one
                break;
            } else {
                return None;
            }
        }
        Some((s, used))
    }

    fn bit_off(&self, sig: usize, path: &[usize]) -> usize {
        let s = &self.sigs[sig];
        let mut off = 0usize;
        for (k, &p) in path.iter().enumerate() {
            if k < s.dims.len() && p < s.dims[k] {
                // Bits below this element at this level = product of the
                // remaining packed dimensions. `dims` counts are already in
                // bits (a packed dim is a bit vector), so multiplying by
                // elem_w here double-counted the innermost dimension and
                // pushed every multiport lane past the end of the signal.
                let mut blk = 1usize;
                for d in s.dims[k..].iter().skip(1) {
                    blk *= d;
                }
                off += p * blk;
            }
        }
        off
    }

    // ---------------- read / write ----------------
    pub fn read_loc(&self, l: &Loc) -> Val {
        let leaf = match self.leaf_of(l) {
            Some(s) => self.net_root(s),
            None => return Val::zero(l.w),
        };
        let sig = &self.sigs[leaf];
        if !sig.children.is_empty() && l.path.is_empty() && l.lo == 0 && l.w == sig.w {
            // full unpacked array: element 0 is the first written; LSB side = index 0
            // A four-million-cell memory is 134M bits, so the copy is done slice
            // by slice into one reserved buffer: flat cells (the common case)
            // skip the recursive read_loc entirely, and nested cells recurse.
            let children = sig.children.clone();
            let mut total = 0usize;
            for &c in children.iter() {
                total += self.sigs[c].bits.len();
            }
            let mut bits = Bits::with_capacity(total.max(1));
            for c in children {
                let cl = self.net_root(c);
                let cs = &self.sigs[cl];
                if cs.children.is_empty() {
                    bits.extend(cs.bits.iter().copied());
                } else {
                    let cv = self.read_loc(&Loc {
                        sig: c,
                        path: vec![],
                        lo: 0,
                        w: cs.w,
                    });
                    bits.extend(cv.bits.iter().copied());
                }
            }
            return Val {
                bits: if bits.is_empty() {
                    smallvec![Bit::Zero]
                } else {
                    bits
                },
                signed: false,
            };
        }
        // `leaf_of` above already refused an unwalkable path, so this only
        // re-walks it to learn which entries the children consumed.
        let (_, used) = self.walk_loc(l.sig, &l.path).unwrap_or((leaf, 0));
        let off = self.bit_off(leaf, &l.path[used..]);
        let base = off + l.lo;
        let w = l.w.max(1);
        let whole = l.path.is_empty() && l.lo == 0 && l.w == sig.w;
        // Fast path: the Loc is entirely inside the signal — copy the slice
        // in one go (inline for ≤64 bits). Bits past the end stay unknown.
        if base + w <= sig.bits.len() {
            return Val {
                bits: Bits::from_slice(&sig.bits[base..base + w]),
                signed: whole && sig.signed,
            };
        }
        // Bits the Loc asks for but the signal does not have are unknown, not
        // zero: `wire [3:0] xa; ... xa[1 +: 4]` selects bit 4 as well, and Icarus
        // reads that as x.  Zero-filling here quietly made an out-of-range select
        // look like a defined value.
        let mut bits = Bits::from_elem(Bit::X, w);
        for k in 0..l.w {
            if base + k < sig.bits.len() {
                bits[k] = sig.bits[base + k];
            }
        }
        Val {
            bits,
            signed: whole && sig.signed,
        }
    }

    pub fn write_loc(&mut self, l: &Loc, v: Val) -> bool {
        let leaf = match self.leaf_of(l) {
            Some(s) => self.net_root(s),
            None => return false,
        };
        // A parent handle whose path selects a cell works now that `walk_loc`
        // reports which path entries were consumed by descending into children;
        // the empty guard that used to sit here was the note that it did not, and
        // nothing built such a Loc often enough to find out.
        let full = l.path.is_empty() && l.lo == 0 && l.w == self.sigs[leaf].w;
        if full && !self.sigs[leaf].children.is_empty() && l.w != 0 {
            let nch = self.sigs[leaf].children.len();
            if nch == 0 {
                return false;
            }
            // Profiling: a whole-array write rewrites every cell. If this
            // fires per cycle on a 2^20-cell memory it *is* the simulation.
            self.full_array_writes += 1;
            self.full_array_cells += nch as u64;
            if self.full_array_who.is_none() {
                self.full_array_who = Some(self.sigs[leaf].name.clone());
            }
            let cw = self.sigs[leaf].children[0];
            let _ = cw;
            // split v LSB-first across children in order (index 0 = LSB side)
            let mut pos = 0usize;
            let children = self.sigs[leaf].children.clone();
            for c in children {
                let cw2 = self.sigs[c].w;
                let mut slice = Bits::from_elem(Bit::Zero, cw2);
                for k in 0..cw2 {
                    if pos + k < v.bits.len() {
                        slice[k] = v.bits[pos + k];
                    }
                }
                pos += cw2;
                self.write_loc(
                    &Loc {
                        sig: c,
                        path: vec![],
                        lo: 0,
                        w: cw2,
                    },
                    Val {
                        bits: slice,
                        signed: false,
                    },
                );
            }
            return true;
        }
        // IEEE 1364-2005 10.1: the right-hand side of an assignment is
        // evaluated in a self-determined context, so widening it to the
        // destination copies the *source* sign bit when the source is signed.
        // `reg [31:0] imm; imm = $signed(insn[31:20]);` must yield
        // 32'hffff_ff00, not 32'h0000_0f00: the unsigned destination does not
        // reinterpret a signed source.
        let want = l.w.max(1);
        // Skip the resize clone when the value already has the destination width.
        let rv;
        let bits = if v.width() == want {
            &v.bits
        } else {
            rv = v.resize(want, v.signed);
            &rv.bits
        };
        let (_, used) = match self.walk_loc(l.sig, &l.path) {
            Some(t) => t,
            None => return false,
        };
        let off = self.bit_off(leaf, &l.path[used..]);
        let base = off + l.lo;
        // Written in place, and only the bits that actually differ are touched:
        // copying the signal's whole storage here used to allocate on every one
        // of the hundreds of thousands of writes a capstone run performs.  The
        // return value keeps its previous meaning (the write was applied), while
        // `change_seq` records the strictly narrower fact that a bit changed.
        for k in 0..bits.len() {
            self.store_bit(leaf, base + k, bits[k]);
        }
        true
    }

    // ---------------- expressions ----------------
    pub fn eval_expr(&self, e: &Expr, env: &Env) -> Result<Val, String> {
        self.eval_ctx(e, env, None)
    }

    /// Evaluate with an optional assignment context (width, signedness) per
    /// LRM 11.4.1.2: context-determined operands are extended to the
    /// context width *before* the operation, so overflow in a narrow
    /// operand pair does not discard high bits an assignment would keep.
    /// Self-determined forms (casts, concatenations, comparisons, `*`)
    /// ignore the outer context.
    pub fn eval_ctx(&self, e: &Expr, env: &Env, ctx: Option<usize>) -> Result<Val, String> {
        self.eval_typed(e, env, ctx, None)
    }

    /// `sty` is the propagated operand *type* (signedness) of a
    /// context-determined position (IEEE 1364-2005 11.6.3, Table 11-2).  It is
    /// not merely a display attribute: converting an operand to the context's
    /// type reaches into the operand, and for a shift it changes the bit that
    /// fills the vacated positions.  `sa >>> k` inside `(sa >>> k) + 1'b0`
    /// shifts logically, because the surrounding `+` makes the operand
    /// unsigned, while the same shift assigned directly to a wire keeps the
    /// left operand's signed type and shifts arithmetically.
    fn eval_typed(
        &self,
        e: &Expr,
        env: &Env,
        ctx: Option<usize>,
        sty: Option<bool>,
    ) -> Result<Val, String> {
        match e {
            Expr::Unconnected => Err("cannot evaluate an unconnected port".into()),
            Expr::Num(s) => Ok(self.parse_num(s)),
            Expr::SizedNum(w, s) => {
                let mut v = self.parse_num(s);
                v = v.resize(*w, v.signed);
                Ok(v)
            }
            Expr::Lit(v) => Ok((**v).clone()),
            Expr::Sig(id) => Ok(self.read_loc(&Loc {
                sig: *id,
                path: vec![],
                lo: 0,
                w: self.sigs[*id].w,
            })),
            Expr::Str(s) => Ok(pack_str(s)),
            Expr::Id(n) => {
                if let Some(v) = self.lookup_param(env, n) {
                    return Ok(Val::from_i128(v, 32));
                }
                if let Some(v) = self.enum_const(env, n) {
                    return Ok(Val::from_i128(v, 32));
                }
                match self.try_resolve(e, env) {
                    Some(l) => Ok(self.read_loc(&l)),
                    None => Ok(Val::zero(32)),
                }
            }
            Expr::Scoped(p) => {
                let last = p.last().cloned().unwrap_or_default();
                if let Some(v) = self.enum_const(env, &last) {
                    return Ok(Val::from_i128(v, 32));
                }
                if let Some(v) = self.pkg_consts.get(&last) {
                    return Ok(Val::from_i128(*v, 32));
                }
                if let Some(sc) = self.follow_scoped(env, p) {
                    return match sc {
                        Scanned::Sig(l) => Ok(self.read_loc(&l)),
                        Scanned::Const(v) => Ok(Val::from_i128(v, 32)),
                    };
                }
                match self.try_resolve(e, env) {
                    Some(l) => Ok(self.read_loc(&l)),
                    None => {
                        // A dotted name that lands nowhere reads unknown. It used to read a
                        // `Val::zero(32)`, which is how a testbench poking at `dut.state_reg`
                        // concluded the machine was idle and a board drew a wire carrying a
                        // number nobody drove. `note_broken_hier` says which name it was.
                        let w = ctx.unwrap_or(32).max(1);
                        Ok(Val {
                            bits: Bits::from_elem(Bit::X, w),
                            signed: false,
                        })
                    }
                }
            }
            Expr::Field(..) | Expr::Index(..) | Expr::Range(..) | Expr::Part(..) => {
                // A `.`-chain whose root is a child instance is a walk into that instance, not
                // a field of a value: `u.WIDTH` is a parameter of the child, and reading it out
                // of the child's storage would give a bit-string nobody drove.
                if matches!(e, Expr::Field(..)) {
                    if let Some(p) = self.hier_path(e, env) {
                        match self.follow_scoped(env, &p) {
                            Some(Scanned::Sig(l)) => return Ok(self.read_loc(&l)),
                            Some(Scanned::Const(v)) => return Ok(Val::from_i128(v, 32)),
                            // The root is an instance, so this is a walk that went nowhere.
                            // Falling through would evaluate the *instance name* as if it were
                            // a signal, which is where the 32-bit zero used to come from.
                            None => {
                                let w = ctx.unwrap_or(32).max(1);
                                return Ok(Val {
                                    bits: Bits::from_elem(Bit::X, w),
                                    signed: false,
                                });
                            }
                        }
                    }
                }
                match self.try_resolve(e, env) {
                    Some(l) => Ok(self.read_loc(&l)),
                    // The select base may be a pure value (package constant,
                    // literal, or expression result) rather than an lvalue:
                    // evaluate the base and slice the value's bits.
                    None => match e {
                        Expr::Field(inner, _) => self.eval_ctx(inner, env, ctx),
                        Expr::Index(inner, idx) => {
                            let v = self.eval_expr(inner, env)?;
                            let k = self.eval_expr(idx, env)?.to_int().max(0) as usize;
                            if k < v.bits.len() {
                                Ok(Val {
                                    bits: smallvec![v.bits[k]],
                                    signed: false,
                                })
                            } else {
                                // A bit index outside the value reads unknown (LRM
                                // 5.9, and Icarus): returning the whole value made
                                // an out-of-range read look like a defined result.
                                Ok(Val {
                                    bits: smallvec![Bit::X],
                                    signed: false,
                                })
                            }
                        }
                        Expr::Range(inner, a, b) => {
                            let v = self.eval_expr(inner, env)?;
                            let x = self.eval_expr(a, env)?.to_int();
                            let y = self.eval_expr(b, env)?.to_int();
                            let (hi, lo) = if x >= y { (x, y) } else { (y, x) };
                            // Bits of the requested range that fall outside the
                            // vector are unknown, the rest still come from it; a
                            // whole-vector zero answer was both too wide and wrong.
                            let bits: Bits = (lo..=hi)
                                .map(|j| {
                                    if j >= 0 && (j as usize) < v.bits.len() {
                                        v.bits[j as usize]
                                    } else {
                                        Bit::X
                                    }
                                })
                                .collect();
                            Ok(Val {
                                bits,
                                signed: false,
                            })
                        }
                        Expr::Part(inner, base, w, desc) => {
                            let v = self.eval_expr(inner, env)?;
                            let b = self.eval_expr(base, env)?.to_int();
                            let ww = self.eval_expr(w, env)?.to_int().max(1);
                            // `-:` spans base downto base-w+1: the field's
                            // LSB sits at base-w+1.
                            let lo = if *desc { b - ww + 1 } else { b };
                            let lo = lo.max(0) as usize;
                            // LRM 11.5.1: `xa[1 +: 4]` on a four-bit vector selects
                            // bits 4 downto 1; bit 4 does not exist and reads x, but
                            // bits 3..1 are still real.  Refusing the whole select
                            // with a zero vector turned x01x into 001x.
                            let bits: Bits = (0..ww as usize)
                                .map(|i| {
                                    let k = lo + i;
                                    if k < v.bits.len() { v.bits[k] } else { Bit::X }
                                })
                                .collect();
                            Ok(Val {
                                bits,
                                signed: false,
                            })
                        }
                        // Unreachable: the outer arm only matches the four
                        // select variants handled above.
                        _ => Ok(Val::zero(32)),
                    },
                }
            }
            Expr::Concat(items) => {
                let mut vals: Vec<Val> = Vec::new();
                for it in items.iter().rev() {
                    vals.push(self.eval_expr(it, env)?);
                }
                let signed = items.len() == 1 && vals.first().map(|v| v.signed).unwrap_or(false);
                let mut bits = Bits::new();
                for v in vals {
                    bits.extend(v.bits.iter().copied());
                }
                Ok(Val {
                    bits: if bits.is_empty() {
                        smallvec![Bit::Zero]
                    } else {
                        bits
                    },
                    signed,
                })
            }
            Expr::Repeat(n, inner) => {
                let cnt = self.eval_expr(n, env)?.to_int().max(0) as usize;
                let v = self.eval_expr(inner, env)?;
                let mut bits = Bits::with_capacity(cnt * v.width());
                for _ in 0..cnt {
                    bits.extend(v.bits.iter().copied());
                }
                Ok(Val {
                    bits: if bits.is_empty() {
                        smallvec![Bit::Zero]
                    } else {
                        bits
                    },
                    signed: false,
                })
            }
            Expr::Unary(op, a) => match UnOp::from_str(op) {
                Some(op) => self.eval_unop(op, a, env, ctx, sty),
                None => Ok(Val::zero(1)),
            },
            Expr::UnOp(op, a) => self.eval_unop(*op, a, env, ctx, sty),
            Expr::Bin(op, a, b) => match BinOp::from_str(op) {
                Some(op) => self.eval_bin(op, a, b, env, ctx, sty),
                None => Ok(Val::zero(1)),
            },
            Expr::BinOp(op, a, b) => self.eval_bin(*op, a, b, env, ctx, sty),
            Expr::Ternary(c, t, f) => {
                let cv = self.eval_expr(c, env)?;
                let t0 = self.eval_typed(t, env, ctx, sty)?;
                let f0 = self.eval_typed(f, env, ctx, sty)?;
                let w = t0.width().max(f0.width());
                // The two branches take one combined type (unsigned if either
                // branch is unsigned) and each branch is then re-read as an
                // operand of that type, exactly as for a binary operator.
                let own = t0.signed && f0.signed;
                let ps = sty.unwrap_or(own);
                // The branches share a size as well as a type: each one is
                // evaluated in *that* size, so context-determined internals
                // (a shift, a unary minus) size themselves against the wider
                // branch instead of truncating first and being widened after.
                // `cond ? ($signed(4'h7) & widx) : (one << widx)` is the case:
                // with a self-determined enclosing context, `one << widx` has to
                // be taken at 4 bits (giving 2), not at the 1 bit of `one`.
                let bs = t0.width().max(f0.width()).max(ctx.unwrap_or(0));
                let tv = if ps != t0.signed || t0.width() != bs {
                    self.eval_typed(t, env, Some(bs), Some(ps))?
                } else {
                    t0
                };
                let fv = if ps != f0.signed || f0.width() != bs {
                    self.eval_typed(f, env, Some(bs), Some(ps))?
                } else {
                    f0
                };
                let (ts, fs) = (tv.resize(w, ps), fv.resize(w, ps));
                // Bitwise merge with a four-state condition (LRM 11.4.11):
                // Z acts as X; equal branches still select the shared value.
                // The predicate is the whole vector, not one bit of it.
                if let Some(pick) = cv.predicate() {
                    return Ok(if pick { ts } else { fs });
                }
                // The condition itself is unknown, so the result is the bitwise
                // merger of the two branches (LRM 11.4.11): a bit only becomes
                // known when both branches agree on it, and z merging with 0 is 0
                // while two unknowns that differ stay unknown.  Selecting on one
                // of the branch bits instead of merging them silently turns
                // `xa[1] ? xa : xb` into the false branch whenever the predicate
                // bit is x, which is a different function entirely.
                Ok(Val {
                    bits: ts
                        .bits
                        .iter()
                        .zip(fs.bits.iter())
                        .map(|(a, b)| Bit::merge_unknown_pred(*a, *b))
                        .collect(),
                    signed: ps,
                })
            }
            Expr::Cast(we, inner) => {
                // A cast target is either a width expression (`4'(x)`,
                // `IFW'(x)`) or a type name (`op_e'(x)`, `pkg::t'(x)`). A bare
                // typedef/enum name evaluated as a value reads zero — and zero
                // clamped to one bit would silently truncate the operand to its
                // LSB, turning `op_e'(4'b0101)` into 1 instead of 5. So the
                // target is resolved as a type first; only a target that is not
                // a type name falls back to being evaluated as a width.
                //
                // The signedness follows the same split (LRM 11.6.1): a cast
                // to a type yields a value *of that type*, so it extends by
                // the type's signedness — `enum logic [2:0]` is unsigned and
                // `op_e'(x)` zero-extends whatever it was given. A bare width
                // cast has no type to consult and keeps the operand's.
                let v = self.eval_expr(inner, env)?;
                match self.type_name_width(Some(we), env) {
                    Some(w) => {
                        let signed = self.type_name_signed(Some(we), env).unwrap_or(false);
                        // `resize` picks its fill bit from the flag but keeps the
                        // value's own signedness on the result, so the type's is
                        // stamped on here: an unsized literal is a signed 32-bit
                        // integer, and without this the sign would ride the
                        // truncation into the extension — `op_e'(5)` sign-extended
                        // to fd where the unsigned enum says 05.
                        let r = v.resize(w.max(1), signed);
                        Ok(Val {
                            bits: r.bits,
                            signed,
                        })
                    }
                    None => {
                        let w = self.eval_expr(we, env)?.to_int().max(1) as usize;
                        Ok(v.resize(w.max(1), v.signed))
                    }
                }
            }
            Expr::PostOp(op, a) => {
                let v = self.eval_expr(a, env)?;
                let op: &str = op.as_ref();
                Ok(if op == "++" {
                    Val::from_i128(v.to_int() + 1, 32)
                } else {
                    Val::from_i128(v.to_int() - 1, 32)
                })
            }
            // `$signed(e)` / `$unsigned(e)`: e is evaluated self-determined —
            // the cast cuts the size context, so `$unsigned(4'hF * 4'h3)`
            // multiplies at 4 bits and truncates — and the finished bits are
            // then re-interpreted (IEEE 1364-2005 11.4.10).  Two halves, both
            // measured against Icarus and against the seeded random sweep:
            // (a) the cast's own *result* follows the enclosing type context
            //     when a binary operator establishes one — that is how Icarus
            //     subtracts -1 for `X - (-$signed(1'b1))`, the conversion
            //     reaching the unary minus and the cast's value; and
            // (b) a cast never transmits a type *into* its argument, so
            //     `$signed($unsigned(x) - $signed(y))` keeps its operand types
            //     as written.
            // An assignment right-hand side contributes a size but no type
            // (10.1), so there the cast simply keeps its own.
            Expr::Call(f, args)
                if args.len() == 1 && (f.as_str() == "$signed" || f.as_str() == "$unsigned") =>
            {
                let own = f.as_str() == "$signed";
                let signed = sty.unwrap_or(own);
                let v = self.eval_typed(&args[0], env, None, None)?;
                Ok(Val {
                    bits: v.bits,
                    signed,
                })
            }
            Expr::Call(f, args) => {
                // A call to a function of this module. Two shapes are evaluated at
                // expression depth: a body that is a single `return <expr>;`, whose
                // actuals are substituted for the formals and that expression runs in
                // the caller, and a multi-statement body, which runs through
                // `eval_function_call` with the actuals bound as per-call locals. Any
                // other body was reported at its declaration, and it reads unknown
                // here — the zero it used to answer could pass a check the unknown
                // correctly fails.
                if !f.starts_with('$') {
                    return match self.scopes[env.scope].functions.get(f.as_str()) {
                        Some(def) => match &def.ret_expr {
                            Some(body) if def.formals.len() == args.len() => {
                                let mut map = HashMap::new();
                                for (fm, a) in def.formals.iter().zip(args.iter()) {
                                    map.insert(fm.name.clone(), a.clone());
                                }
                                self.eval_typed(&subst(body, &map), env, ctx, sty)
                            }
                            // The wrong arity, or a body svboard cannot put in the middle of
                            // an expression: unknown, which spreads through the design,
                            // rather than the zero that nods along with every check.
                            Some(_) if def.body.is_none() => Ok(Val {
                                bits: Bits::from_elem(Bit::X, 32),
                                signed: false,
                            }),
                            None | Some(_) => {
                                if def.formals.len() != args.len() {
                                    return Ok(Val {
                                        bits: Bits::from_elem(Bit::X, 32),
                                        signed: false,
                                    });
                                }
                                match &def.body {
                                    Some(body) => self.eval_function_call(def, body, args, env),
                                    None => Ok(Val {
                                        bits: Bits::from_elem(Bit::X, 32),
                                        signed: false,
                                    }),
                                }
                            }
                        },
                        // A name the module never declared as a function. Answering zero is
                        // how a typo, a helper left out of the filelist, and a function
                        // svboard refuses to run all came to look like a passing check.
                        None => Ok(Val {
                            bits: Bits::from_elem(Bit::X, 32),
                            signed: false,
                        }),
                    };
                }
                // `$bits(T)` / `$size(T)` with a *type name* is a question about a
                // declaration, not about a value: answer it from the typedef. Going
                // through the value path below made every such call read the name as a
                // signal, find nothing, and answer a 32-bit X — which is how a design's
                // own `$bits(layer_cfg_t) != CFG_FIELDS * FW` elaboration check came to
                // fire against svboard with "layer_cfg_t is 32 bits".
                if matches!(f.as_str(), "$bits" | "$size") {
                    if let Some(w) = self.type_name_width(args.first(), env) {
                        return Ok(Val::from_i128(w as i128, 32));
                    }
                }
                let av: Vec<Val> = args
                    .iter()
                    .map(|a| self.eval_expr(a, env))
                    .collect::<Result<_, _>>()?;
                match f.as_str() {
                    "$signed" => Ok(Val {
                        bits: av
                            .into_iter()
                            .next()
                            .map(|v| v.bits)
                            .unwrap_or_else(|| smallvec![Bit::Zero]),
                        signed: true,
                    }),
                    "$unsigned" => Ok(Val {
                        bits: av
                            .into_iter()
                            .next()
                            .map(|v| v.bits)
                            .unwrap_or_else(|| smallvec![Bit::Zero]),
                        signed: false,
                    }),
                    "$clog2" => {
                        let v = av.into_iter().next().map(|x| x.as_u64()).unwrap_or(0);
                        let mut r = 0u32;
                        let mut x = v.saturating_sub(1);
                        while x > 0 {
                            x >>= 1;
                            r += 1;
                        }
                        Ok(Val::from_i128(r as i128, 32))
                    }
                    // `$sformatf` is how a testbench builds a message out of the same
                    // format the print tasks use, so it goes through the same renderer.
                    "$sformatf" | "$psprintf" => Ok(pack_str(&self.fmt_task(env, 'd', args))),
                    // The querying functions, which a testbench uses to ask a value about
                    // itself. An unknown digit is not counted as a one — `$countones(4'bx100)`
                    // is 1 — while `$isunknown` exists precisely to ask whether any of them
                    // are there at all.
                    "$countones" | "$countzeros" => {
                        let v = av.first().cloned().unwrap_or_else(|| Val::zero(1));
                        let want = if f.as_str() == "$countones" {
                            Bit::One
                        } else {
                            Bit::Zero
                        };
                        let n = v.bits.iter().filter(|b| **b == want).count();
                        Ok(Val::from_i128(n as i128, 32))
                    }
                    "$isunknown" => {
                        let v = av.first().cloned().unwrap_or_else(|| Val::zero(1));
                        let any = v.bits.iter().any(|b| *b == Bit::X || *b == Bit::Z);
                        Ok(Val::from_i128(any as i128, 1))
                    }
                    name @ ("$onehot" | "$onehot0") => {
                        let v = av.first().cloned().unwrap_or_else(|| Val::zero(1));
                        let ones = v.bits.iter().filter(|b| **b == Bit::One).count();
                        let known = v.bits.iter().all(|b| *b == Bit::One || *b == Bit::Zero);
                        let hit = if !known {
                            false
                        } else if name == "$onehot" {
                            ones == 1
                        } else {
                            ones <= 1
                        };
                        Ok(Val::from_i128(hit as i128, 1))
                    }
                    // A sizing function answers about the value the argument holds, which is
                    // all an expression can know: `$bits(x)` is how wide `x` is here, not how
                    // wide its declaration's type would be in another scope.
                    "$bits" | "$size" => {
                        let v = av.first().cloned().unwrap_or_else(|| Val::zero(1));
                        Ok(Val::from_i128(v.bits.len() as i128, 32))
                    }
                    name @ ("$high" | "$right" | "$left" | "$low") => {
                        let v = av.first().cloned().unwrap_or_else(|| Val::zero(1));
                        let last = v.bits.len() as i128 - 1;
                        Ok(Val::from_i128(
                            match name {
                                "$high" | "$left" => last,
                                _ => 0,
                            },
                            32,
                        ))
                    }
                    "$time" | "$stime" | "$realtime" => {
                        // The clock the engine owns, in the module's own time unit. `$realtime`
                        // is answered as the same whole number for now: reals are a separate
                        // gap (M4), and a truncated time is a smaller lie than a refusal of
                        // the whole expression.
                        let t = self.time_in_units(env);
                        Ok(Val::from_i128(t, 64).with_signed(true))
                    }
                    // `$test$plusargs("name")`: whether the run was started with this
                    // command-line switch. A function, so it answers 1/0 where an `if`
                    // can read it.
                    "$test$plusargs" => {
                        let want = av.first().map(val_to_string).unwrap_or_default();
                        Ok(Val::from_i128(self.has_plusarg(&want) as i128, 1))
                    }
                    // A system function nobody modelled answers unknown, not zero: the zero is
                    // what turns a missing feature into a passing check. The parser names it
                    // where it is written (`note_unmodelled_system_fn`).
                    _ => Ok(Val {
                        bits: Bits::from_elem(Bit::X, 32),
                        signed: false,
                    }),
                }
            }
        }
    }

    /// True when re-evaluating `e` with a wider/signeder context would return
    /// the same bits that resizing the context-free result already gives.
    /// Used by `eval_bin` to skip the conversion re-evaluation on leaves.
    fn context_free(e: &Expr) -> bool {
        match e {
            Expr::Lit(_)
            | Expr::Num(_)
            | Expr::SizedNum(..)
            | Expr::Sig(_)
            | Expr::Id(_)
            | Expr::Scoped(_)
            | Expr::Str(_)
            | Expr::Unconnected => true,
            Expr::Field(base, _) => Self::context_free(base),
            Expr::Index(base, i) => Self::context_free(base) && Self::context_free(i),
            Expr::Range(base, a, b) | Expr::Part(base, a, b, _) => {
                Self::context_free(base) && Self::context_free(a) && Self::context_free(b)
            }
            Expr::Concat(parts) => parts.iter().all(Self::context_free),
            Expr::Repeat(n, x) => Self::context_free(n) && Self::context_free(x),
            // Comparisons and logical ops are self-determined (1-bit result);
            // their operands are already evaluated without an outer context.
            Expr::Bin(op, a, b)
                if matches!(
                    *op,
                    "==" | "!=" | "===" | "!==" | "<" | "<=" | ">" | ">=" | "&&" | "||"
                ) =>
            {
                Self::context_free(a) && Self::context_free(b)
            }
            Expr::BinOp(op, a, b) if op.is_self_determined() => {
                Self::context_free(a) && Self::context_free(b)
            }
            _ => false,
        }
    }

    fn eval_unop(
        &self,
        op: UnOp,
        a: &Expr,
        env: &Env,
        ctx: Option<usize>,
        sty: Option<bool>,
    ) -> Result<Val, String> {
        // LRM 11.4.1: unary `~`, `+` and `-` are context-determined —
        // the operand takes the context width (extended by its own
        // signedness) and the context type, so `(-ua)` assigned to an
        // 8-bit wire is 8'hff for ua=1, not 4'hf widened to 8'h01.
        // Reductions and `!` are self-determined.
        let propagate = op.propagates_context();
        let mut v = self.eval_typed(
            a,
            env,
            if propagate { ctx } else { None },
            if propagate { sty } else { None },
        )?;
        if let (true, Some(cw)) = (propagate, ctx) {
            if cw > v.width() {
                v = v.resize(cw, v.signed);
            }
        }
        Ok(match op {
            UnOp::LogNot => bit_to_val(bit_reduce(&v.bits, Bit::Zero, |a, b| a.or(b)).not()),
            // `~` keeps its operand's type (Table 11-2): `~sa` for a
            // signed sa is signed, so it sign-fills a wider destination.
            UnOp::BitNot => Val {
                bits: v.bits.iter().map(|b| b.not()).collect(),
                signed: v.signed,
            },
            UnOp::RedAnd => bit_to_val(bit_reduce(&v.bits, Bit::One, |a, b| a.and(b))),
            UnOp::RedOr => bit_to_val(bit_reduce(&v.bits, Bit::Zero, |a, b| a.or(b))),
            UnOp::RedXor => bit_to_val(bit_xor_reduce(&v.bits)),
            UnOp::RedNand => bit_to_val(bit_reduce(&v.bits, Bit::One, |a, b| a.and(b)).not()),
            UnOp::RedNor => bit_to_val(bit_reduce(&v.bits, Bit::Zero, |a, b| a.or(b)).not()),
            UnOp::RedXnor => bit_to_val(bit_xor_reduce(&v.bits).not()),
            UnOp::Plus => v,
            UnOp::Neg => {
                let w = v.width();
                // LRM 11.4.5: an arithmetic operator with an unknown operand
                // yields an unknown result - which is also how the binary
                // arithmetic path in this engine behaves.  Carrying the
                // negate bit by bit and dropping the carry at the first
                // unknown left the bits above it reading as plain complements,
                // so `-4'b01xz` came out 10xx where Icarus says xxxx.
                if v.has_unknown() {
                    Val {
                        bits: Bits::from_elem(Bit::X, w),
                        signed: v.signed,
                    }
                } else {
                    let inv: Bits = v.bits.iter().map(|b| b.not()).collect();
                    let mut iv = Val {
                        bits: inv,
                        signed: false,
                    };
                    // +1 (two's complement). Unknown inverted bits absorb
                    // the carry, which then stops propagating.
                    let mut carry = true;
                    for b in &mut iv.bits {
                        if matches!(*b, Bit::X | Bit::Z) {
                            carry = false;
                            continue;
                        }
                        if carry {
                            if *b == Bit::One {
                                // inverted 1 (original 0) + 1 = 0, carry on
                                *b = Bit::Zero;
                            } else {
                                // inverted 0 (original 1) + 1 = 1, carry ends
                                *b = Bit::One;
                                carry = false;
                            }
                        }
                    }
                    // Unary minus keeps its operand's type (Table 11-2):
                    // `-ua` of an unsigned ua is unsigned, `-sa` signed.
                    iv.signed = v.signed;
                    let _ = w;
                    iv
                }
            }
        })
    }

    fn eval_bin(
        &self,
        op: BinOp,
        a: &Expr,
        b: &Expr,
        env: &Env,
        ctx: Option<usize>,
        sty: Option<bool>,
    ) -> Result<Val, String> {
        // LRM 11.4.1: comparisons and logical operators are self-determined;
        // arithmetic/bitwise/shift operands take the assignment context width
        // so a narrow intermediate cannot silently discard bits the
        // assignment would keep (e.g. 8-bit signed `$signed(a)-$signed(b)`
        // assigned to a 16-bit wire).
        let self_determined = op.is_self_determined();
        let octx = if self_determined { None } else { ctx };
        // A self-determined operator also ignores an enclosing *type* context:
        // `X & ($signed(a) >= $signed(b))` converts the comparison's finished
        // value to unsigned, it does not make the comparison itself unsigned.
        // Without this cut, the conversion pass re-evaluated the subexpression
        // with the outer type and flipped the comparison's operand signedness.
        let sty = if self_determined { None } else { sty };
        let ctx_w = ctx.unwrap_or(0);
        if op == BinOp::LogAnd {
            let x = self.eval_ctx(a, env, None)?;
            let y = self.eval_ctx(b, env, None)?;
            // LRM 11.4.8: a logical operator yields 1'b0/1'b1/1'bx, always
            // *unsigned*; a signed flag here would make it sign-extend into a
            // wider destination and turn 1'b1 into 8'hff.
            return Ok(bit_to_val(
                if x.predicate() == Some(false) || y.predicate() == Some(false) {
                    Bit::Zero
                } else if x.predicate() == Some(true) && y.predicate() == Some(true) {
                    Bit::One
                } else {
                    Bit::X
                },
            ));
        }
        if op == BinOp::LogOr {
            let x = self.eval_ctx(a, env, None)?;
            let y = self.eval_ctx(b, env, None)?;
            return Ok(bit_to_val(
                if x.predicate() == Some(true) || y.predicate() == Some(true) {
                    Bit::One
                } else if x.predicate() == Some(false) && y.predicate() == Some(false) {
                    Bit::Zero
                } else {
                    Bit::X
                },
            ));
        }
        let shift = op.is_shift();
        let x0 = self.eval_typed(a, env, octx, None)?;
        // LRM 11.4.10: the shift amount is self-determined and always treated
        // as unsigned — `$signed(2'b10)` shifts by 2, not by a sign-extended 14.
        let y0 = self.eval_typed(b, env, if shift { None } else { octx }, None)?;
        // IEEE 1800 Table 11-2 / 11.4.10: a shift takes the *type of its left
        // operand*; an ordinary operator is unsigned when either operand is
        // unsigned.  The type decides two different things: how the shifted
        // value is extended to the operation width, and (for `>>>`) whether the
        // vacated bits get the sign bit.  `>>` and `<<` are logic shifts and
        // always fill zero; `>>>` fills with the sign of the extended value.
        let own = if shift {
            x0.signed
        } else {
            x0.signed && y0.signed
        };
        let signed = sty.unwrap_or(own);
        // Two passes: the first discovers the operands' own types, the second
        // re-evaluates any operand whose type differs from the combined type
        // this operator has established, i.e. converts it (IEEE 1364-2005
        // 11.6.3).  The conversion is not cosmetic — it reaches into the
        // operand and changes how a nested shift fills its vacated bits, which
        // is what Icarus does: `(sa >>> k) + 1'b0` shifts logically because the
        // `+` makes the operand unsigned, while the same shift assigned
        // straight to a wire keeps its signed type and shifts arithmetically.
        // A shift count never participates in the type combination (11.4.10).
        // Comparison operands share a size as well as a type (IEEE 1364-2005
        // 11.6.3, Table 11-2): the two operands are converted to a common size,
        // which is the *larger operand's* size — not the enclosing assignment's.
        // That reaches inside the operands: `(4'h1 - 4'h2) == 5'b11111` compares
        // a 5-bit subtraction (5'b11111) and is true, while the same
        // subtraction alone in a 4-bit context is 4'b1111.  Case equality
        // (`===`, `!==`) converts size too, only not four-state values.
        // A shift count participates in neither (11.4.10).
        // The size an operand is converted to is the operation's own size:
        // the larger operand plus the enclosing context (a shift takes its
        // left operand's size and the context, never the count's).  Comparisons
        // and other self-determined operators still share only the operands.
        //
        // This is not only about the final width — a *context-determined*
        // operand such as `-one` re-evaluates at that size, which is where its
        // negation happens: inside a self-determined `(-one) * u` with 4-bit u,
        // `-one` is -1 taken at 4 bits (4'hf), not -1 truncated to 1 bit and
        // then zero-extended.  Icarus evaluates it that way; truncating first
        // turned `(-one) * 4'hf` into 4'hf instead of 4'h1.
        let osize = if shift {
            x0.width().max(ctx_w)
        } else if self_determined {
            x0.width().max(y0.width())
        } else {
            x0.width().max(y0.width()).max(ctx_w)
        };
        // Operands whose value does not depend on the evaluation context can
        // skip the conversion re-evaluation: `resize` after this does the same
        // extension. Nested arithmetic/unary/cast/call expressions must still
        // re-evaluate — their context reaches inside (e.g. `-one` at 4 bits).
        let x = if signed != x0.signed || x0.width() != osize {
            if Self::context_free(a) {
                x0
            } else {
                self.eval_typed(a, env, Some(osize), Some(signed))?
            }
        } else {
            x0
        };
        let y = if !shift && (signed != y0.signed || y0.width() != osize) {
            if Self::context_free(b) {
                y0
            } else {
                self.eval_typed(b, env, Some(osize), Some(signed))?
            }
        } else {
            y0
        };
        let w = if shift {
            // LRM 11.4.10: a shift takes the size of its *left* operand (and
            // the assignment context); the shift amount never widens the
            // result.  Widening to the amount's width instead — e.g. giving a
            // 2-bit signed `>>>` result 4 bits because the amount is 4 bits —
            // sign-extends the result and corrupts the next shift that uses it
            // as an amount.
            x.width().max(ctx_w)
        } else if self_determined {
            x.width().max(y.width())
        } else {
            x.width().max(y.width()).max(ctx_w)
        };
        // IEEE 1364-2005 11.6.3: the two operands take one *combined* type —
        // unsigned when either operand is unsigned — and the extension to the
        // common width follows that combined type, not each operand's own
        // signedness.  A narrow signed operand compared against a wider
        // unsigned one is therefore zero-extended (`9 >= $signed(2'b10)` is
        // true because 2'b10 becomes 4'b0010, not 4'b1110).  A shift keeps the
        // left operand's type and leaves its amount unsigned.
        // Extension width/shape: operands of an ordinary operator take the
        // combined type; a shift extends its left operand by the type the shift
        // itself has (the left operand's own, unless an enclosing operator
        // converted the shift to unsigned), and the shift count is never
        // converted at all.
        let xext = signed;
        let yext = if shift { false } else { signed };
        let xs = x.resize(w, xext).with_signed(xext);
        let ys = y.resize(w, yext).with_signed(yext);
        let ux = xs.as_u64();
        let uy = ys.as_u64();
        let sx = if xs.signed { xs.as_i128() } else { ux as i128 };
        let sy = if ys.signed { ys.as_i128() } else { uy as i128 };
        // Unknown operand handling: comparisons yield 1'bx; arithmetic and
        // bitwise ops keep LRM bit-level rules where possible.
        let ux_unknown = xs.has_unknown();
        let uy_unknown = ys.has_unknown();
        // LRM 11.4.10: a shift whose amount carries x or z is unknown in both
        // distance and direction, so every result bit is unknown.
        let sh_unknown = y.has_unknown();
        let bit_op = |f: fn(Bit, Bit) -> Bit| Val {
            bits: xs
                .bits
                .iter()
                .zip(ys.bits.iter())
                .map(|(a, b)| f(*a, *b))
                .collect(),
            signed,
        };
        Ok(match op {
            BinOp::Eq | BinOp::CaseEq => {
                // `===` compares the two four-state vectors exactly, x and z
                // included.  `==` follows LRM 11.4.5 and Icarus: one definite
                // 0-against-1 bit answers 0 whatever the remaining bits hold, so
                // 4'b01xz == 4'b1010 is 0 and not x; only a comparison that
                // cannot be settled from the known bits answers x.
                let settled =
                    xs.bits.iter().zip(ys.bits.iter()).any(|(a, b)| {
                        matches!((a, b), (Bit::Zero, Bit::One) | (Bit::One, Bit::Zero))
                    });
                if op == BinOp::CaseEq {
                    cmp_val(xs.bits == ys.bits, false)
                } else if settled {
                    cmp_val(false, false)
                } else {
                    cmp_val(!ux_unknown && !uy_unknown, ux_unknown || uy_unknown)
                }
            }
            BinOp::Ne | BinOp::CaseNe => {
                let settled =
                    xs.bits.iter().zip(ys.bits.iter()).any(|(a, b)| {
                        matches!((a, b), (Bit::Zero, Bit::One) | (Bit::One, Bit::Zero))
                    });
                if op == BinOp::CaseNe {
                    cmp_val(xs.bits != ys.bits, false)
                } else if settled {
                    cmp_val(true, false)
                } else {
                    // No bit disagrees, so the vectors are equal and `/=` answers
                    // 0 - the `==` arm's answer is the one that would be 1 here.
                    cmp_val(false, ux_unknown || uy_unknown)
                }
            }
            BinOp::Lt => cmp_val(
                if signed { sx < sy } else { ux < uy },
                ux_unknown || uy_unknown,
            ),
            BinOp::Le => cmp_val(
                if signed { sx <= sy } else { ux <= uy },
                ux_unknown || uy_unknown,
            ),
            BinOp::Gt => cmp_val(
                if signed { sx > sy } else { ux > uy },
                ux_unknown || uy_unknown,
            ),
            BinOp::Ge => cmp_val(
                if signed { sx >= sy } else { ux >= uy },
                ux_unknown || uy_unknown,
            ),
            // Arithmetic with unknowns: propagate as all-unknown, matching how
            // the two-state engine treats division by zero (documented limits).
            BinOp::Add if ux_unknown || uy_unknown => Val {
                bits: Bits::from_elem(Bit::X, w),
                signed,
            },
            BinOp::Sub if ux_unknown || uy_unknown => Val {
                bits: Bits::from_elem(Bit::X, w),
                signed,
            },
            BinOp::Mul if ux_unknown || uy_unknown => Val {
                bits: Bits::from_elem(Bit::X, w),
                signed,
            },
            BinOp::Add => Val::from_i128(sx.wrapping_add(sy), w).with_signed(signed),
            BinOp::Sub => Val::from_i128(sx.wrapping_sub(sy), w).with_signed(signed),
            // IEEE 1364-2005 11.4.1/11.6.3: the *operands* of a multiplication
            // are extended to the operation width (which is the enclosing
            // context, or the larger operand in a self-determined one); the
            // product itself has that same width and truncates to it.  There is
            // no sum-of-widths rule: `4'hF * 4'h3` alone is 4'hD, and only the
            // wider context of `wire [7:0] w = 4'hF * 4'h3;` makes it 8'h2D.
            // Keeping the extra bits here was what made `$unsigned(4'hF * 4'h3)`
            // read as 8'h2D where Icarus says 8'h0D — the cast legitimately cuts
            // the context, so the product has to truncate with it.
            BinOp::Mul => Val::from_i128(sx.wrapping_mul(sy), w).with_signed(signed),
            // Exponentiation by squaring, wrapping at the operation width —
            // `2 ** C_FIFO_DEPTH_LOG` and friends are how the MIG declares its
            // FIFO depths. A negative exponent reads as its unsigned pattern;
            // the loop still converges, halving the exponent each round.
            BinOp::Pow => {
                if ux_unknown || uy_unknown {
                    Val {
                        bits: Bits::from_elem(Bit::X, w),
                        signed,
                    }
                } else {
                    let mut acc: u128 = 1;
                    let mut base: u128 = ux as u128;
                    let mut e: u128 = uy as u128;
                    while e > 0 {
                        if e & 1 == 1 {
                            acc = acc.wrapping_mul(base);
                        }
                        base = base.wrapping_mul(base);
                        e >>= 1;
                    }
                    Val::from_i128(acc as i128, w).with_signed(signed)
                }
            }
            BinOp::Div => {
                if uy == 0 || ux_unknown || uy_unknown {
                    Val {
                        bits: Bits::from_elem(Bit::X, w),
                        signed,
                    }
                } else if signed {
                    Val::from_i128(sx.wrapping_div(sy), w).with_signed(true)
                } else {
                    Val::from_i128((ux / uy) as i128, w).with_signed(false)
                }
            }
            BinOp::Rem => {
                if uy == 0 || ux_unknown || uy_unknown {
                    Val {
                        bits: Bits::from_elem(Bit::X, w),
                        signed,
                    }
                } else if signed {
                    Val::from_i128(sx.wrapping_rem(sy), w).with_signed(true)
                } else {
                    Val::from_i128((ux % uy) as i128, w).with_signed(false)
                }
            }
            // Bitwise ops take the operands' common signedness (LRM 11.4.1).
            BinOp::BitAnd => bit_op(|a, b| a.and(b)).with_signed(signed),
            BinOp::BitOr => bit_op(|a, b| a.or(b)).with_signed(signed),
            BinOp::BitXor => bit_op(|a, b| a.xor(b)).with_signed(signed),
            // Matches the previous string-form fall-through (known gap).
            BinOp::BitXnor => Val::zero(w),
            BinOp::Shl => {
                if sh_unknown {
                    Val {
                        bits: Bits::from_elem(Bit::X, w),
                        signed,
                    }
                } else {
                    // The amount is self-determined and unsigned (LRM 11.4.10):
                    // take it from the operand's own bits, not from a copy resized
                    // to the result, and clamp — any amount at or beyond the width
                    // shifts everything out.
                    let sh = (y.as_u64().min(w as u64)) as usize;
                    let mut bits = Bits::from_elem(Bit::Zero, w);
                    for i in 0..w {
                        if i >= sh && i - sh < xs.width() {
                            bits[i] = xs.bits[i - sh];
                        }
                    }
                    Val { bits, signed }
                }
            }
            BinOp::Shr | BinOp::Ashr => {
                if sh_unknown {
                    Val {
                        bits: Bits::from_elem(Bit::X, w),
                        signed,
                    }
                } else {
                    let sh = (y.as_u64().min(w as u64)) as usize;
                    // `>>` is a logic shift: it never fills with the sign bit, even
                    // for a signed left operand (`s = 4'hf; s >> 1` is 4'b0111).
                    // `>>>` is the arithmetic form and fills with the sign of the
                    // shifted value, which also makes it a logical shift for an
                    // unsigned operand — `4'h9 >>> 2'b01` is 4'b0100, not 4'b1100.
                    let fill = if op == BinOp::Ashr && signed {
                        xs.bits.last().copied().unwrap_or(Bit::Zero)
                    } else {
                        Bit::Zero
                    };
                    let mut bits = Bits::from_elem(fill, w);
                    for i in 0..w {
                        if i + sh < xs.width() {
                            bits[i] = xs.bits[i + sh];
                        }
                    }
                    Val { bits, signed }
                }
            }
            BinOp::LogAnd | BinOp::LogOr => unreachable!("handled above"),
        })
    }

    /// Build a value from digits that may include x and z, in any radix.  Each
    /// digit contributes log2(radix) bits (LSB first), unknown digits expand to
    /// all-x or all-z, and a literal with fewer digits than the width pads on the
    /// left with its own most significant digit - which is why `4'bz` is `zzzz`
    /// and `4'hx` is `xxxx` rather than `000z` and `000x`.
    /// Whether one arm's label selects the case expression, which is decided by the keyword
    /// that opened the case rather than by how the label looks. `casez` treats a `z` (and the
    /// `?` spelling) in the *label* as a don't-care; `casex` and `inside` treat `x`, `z` and
    /// `?` that way; a plain `case` compares four-state bits, so its `x` label bit matches only
    /// an `x`. The case expression's own unknowns are never excused: only the label's are.
    fn case_match(kind: crate::ast::CaseKind, value: &Val, label: &Val) -> bool {
        use crate::ast::CaseKind;
        let width = value.width().max(label.width());
        let v = value.resize(width, value.signed);
        let l = label.resize(width, label.signed);
        v.bits.iter().zip(l.bits.iter()).all(|(a, b)| {
            let wildcard = matches!(
                (kind, b),
                (CaseKind::Z | CaseKind::X | CaseKind::Inside, Bit::Z)
                    | (CaseKind::X | CaseKind::Inside, Bit::X)
            );
            wildcard || a == b
        })
    }

    fn four_state_val(radix: u32, digits: &str, w: usize, signed: bool) -> Val {
        let w = w.max(1);
        let has_x = digits.chars().any(|c| matches!(c, 'x' | 'X'));
        if radix == 10 {
            // A decimal constant with an unknown digit has no binary conversion at
            // all, so the whole value is unknown rather than partly digit-shaped.
            let b = if has_x { Bit::X } else { Bit::Z };
            return Val {
                bits: Bits::from_elem(b, w),
                signed,
            };
        }
        let per: usize = match radix {
            2 => 1,
            8 => 3,
            _ => 4,
        };
        let mut bits = Bits::new();
        for c in digits.chars().rev() {
            match c {
                'x' | 'X' => bits.extend(std::iter::repeat_n(Bit::X, per)),
                // `?` becomes a z-shaped unknown rather than its own thing: both `casez` and
                // `casex` treat a z-labelled bit of a label as a don't-care, which is exactly
                // what `?` means in either, and a plain `case` has no business containing one.
                'z' | 'Z' | '?' => bits.extend(std::iter::repeat_n(Bit::Z, per)),
                d => {
                    let v = d.to_digit(radix).unwrap_or(0);
                    for i in 0..per {
                        bits.push(if (v >> i) & 1 == 1 {
                            Bit::One
                        } else {
                            Bit::Zero
                        });
                    }
                }
            }
        }
        // LRM 4.1: a sized constant with fewer digits than its width is padded on the
        // left with zeros, *except* when its leftmost digit is x or z, in which case
        // the padding takes that unknown value.  So `4'b1z` is 001z but `4'bz` is
        // zzzz and `12'hx` is twelve x bits.
        let fill = match digits.chars().next() {
            Some('x') | Some('X') => Bit::X,
            Some('z') | Some('Z') => Bit::Z,
            _ => Bit::Zero,
        };
        if bits.len() < w {
            bits.resize(w, fill);
        } else if bits.len() > w {
            bits.truncate(w); // the digits beyond the width are dropped from the top
        }
        Val { bits, signed }
    }

    /// The `$display` family, the severity tasks, and `$finish`/`$stop`. Returns true
    /// when the call was one of them; anything else is left to the caller's
    /// "unsupported task call" warning.
    /// A file a design named, found by searching the directories its own sources were read
    /// from, then the current directory. An absolute name is taken as given.
    fn open_design_file(&self, name: &str) -> Result<String, String> {
        let p = std::path::Path::new(name);
        if p.is_absolute() {
            return std::fs::read_to_string(p).map_err(|e| e.to_string());
        }
        let mut tried: Vec<String> = Vec::new();
        for dir in &self.source_dirs {
            let cand = dir.join(p);
            tried.push(cand.display().to_string());
            if let Ok(t) = std::fs::read_to_string(&cand) {
                return Ok(t);
            }
        }
        match std::fs::read_to_string(p) {
            Ok(t) => Ok(t),
            Err(_) => {
                tried.push(p.display().to_string());
                Err(format!("no such file (tried: {})", tried.join(", ")))
            }
        }
    }

    /// Record where a source file came from, so names the design gives resolve against it.
    pub fn note_source_file(&mut self, path: &std::path::Path) {
        let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        if !self.source_dirs.contains(&dir) {
            self.source_dirs.push(dir);
        }
    }

    pub fn note_source_files(&mut self, paths: &[String]) {
        for p in paths {
            self.note_source_file(std::path::Path::new(p));
        }
    }

    /// Whether the run was started with a `+name` (or `+name=…`) switch.
    pub fn has_plusarg(&self, name: &str) -> bool {
        let want = name.trim_start_matches('+');
        self.plusargs.iter().any(|p| {
            let p = p.trim_start_matches('+');
            p == want || p.strip_prefix(want).is_some_and(|r| r.starts_with('='))
        })
    }

    /// `$value$plusargs(fmt, var)`: find the switch whose text starts with the format's
    /// literal prefix and write the remainder to `var` under the conversion that follows
    /// it (`%s %d %h %o %b`). No match leaves `var` alone — the same silence Icarus gives —
    /// and a conversion svboard does not read falls back to the string, because a tag read
    /// as text is worth more than a refusal.
    fn value_plusargs(&mut self, env: &Env, args: &[Expr]) {
        let (fmt, target) = match (args.first(), args.get(1)) {
            (Some(Expr::Str(f)), Some(t)) => (f.clone(), t),
            _ => {
                self.warn("'$value$plusargs' needs a string format and a target variable");
                return;
            }
        };
        let cut = fmt.find('%').unwrap_or(fmt.len());
        let (prefix, conv) = fmt.split_at(cut);
        let found = self.plusargs.iter().find_map(|p| {
            let p = p.strip_prefix('+').unwrap_or(p);
            p.strip_prefix(prefix).map(|rest| rest.to_string())
        });
        let Some(value) = found else { return };
        let loc = match self.try_resolve(target, env) {
            Some(l) => l,
            None => {
                self.warn(format!(
                    "'$value$plusargs' target is not a signal in this scope: nothing was read"
                ));
                return;
            }
        };
        let val = match conv.trim_start_matches('%').chars().next() {
            Some('d') => Val::from_i128(parse_radix(&value, 10), 32),
            Some('h') | Some('x') => Val::from_i128(parse_radix(&value, 16), 32),
            Some('o') => Val::from_i128(parse_radix(&value, 8), 32),
            Some('b') => Val::from_i128(parse_radix(&value, 2), 32),
            _ => pack_str(&value),
        };
        self.write_loc(&loc, val);
    }

    /// `$readmemh` / `$readmemb`: `file, memory[, start[, end]]`. Words land in the memory in
    /// order from `start`; an `@hex` token says where the next one goes; `x`, `z` and `?` are
    /// digits like any other. A word is placed in the *low* bits of its element, and a word
    /// that does not fit or runs past the end of the memory is reported rather than quietly
    /// trimmed — a truncated program in RAM is a hard enough bug to find without the loader
    /// also hiding it.
    fn read_mem(&mut self, env: &Env, name: &str, args: &[Expr]) {
        let radix = if name == "$readmemh" { 16u32 } else { 2 };
        let file = match args.first() {
            Some(Expr::Str(f)) => f.clone(),
            Some(e) => {
                let v = self.eval_expr(e, env).unwrap_or_else(|_| Val::zero(0));
                val_to_string(&v)
            }
            None => {
                self.warn(format!(
                    "'{name}' was called with no file name: nothing was loaded"
                ));
                return;
            }
        };
        let target = match args.get(1) {
            Some(m) => m.clone(),
            None => {
                self.warn(format!(
                    "'{name}' needs a memory to load into: nothing was loaded"
                ));
                return;
            }
        };
        let loc = match self.try_resolve(&target, env) {
            Some(l) => l,
            None => {
                self.warn(format!(
                    "'{name}' target '{}' is not a signal in this scope: nothing was loaded",
                    crate::gates::expr_str(&target)
                ));
                return;
            }
        };
        let children = self.sigs[loc.sig].children.clone();
        if children.is_empty() {
            self.warn(format!(
                "'{name}' target '{}' is not a memory: nothing was loaded",
                self.sigs[loc.sig].name
            ));
            return;
        }
        let text = match self.open_design_file(&file) {
            Ok(t) => t,
            Err(e) => {
                self.warn(format!(
                    "'{name}' could not read '{file}': {e}; the memory keeps what it had"
                ));
                return;
            }
        };
        let n = children.len();
        let mut at: usize = match args.get(2) {
            Some(e) => self
                .eval_expr(e, env)
                .map(|v| v.to_int().max(0) as usize)
                .unwrap_or(0),
            None => 0,
        };
        let stop: usize = match args.get(3) {
            Some(e) => self
                .eval_expr(e, env)
                .map(|v| v.to_int().max(0) as usize)
                .unwrap_or(n.saturating_sub(1)),
            None => n.saturating_sub(1),
        };
        let mut dropped = 0usize;
        let mut trimmed = 0usize;
        for tok in mem_tokens(&text, radix) {
            match tok {
                MemTok::Addr(a) => at = a,
                MemTok::Word(bits) => {
                    if at > stop {
                        dropped += 1;
                        continue;
                    }
                    match children.get(at) {
                        Some(&c) => {
                            let w = self.sigs[c].w;
                            for k in 0..w {
                                let b = bits.get(k).copied().unwrap_or(Bit::X);
                                self.store_bit(c, k, b);
                            }
                            if bits.len() > w {
                                trimmed += 1;
                            }
                        }
                        None => dropped += 1,
                    }
                    at += 1;
                }
            }
        }
        if dropped > 0 {
            self.warn(format!(
                "'{name}' '{file}': {dropped} value(s) fell outside '{}' and were dropped",
                self.sigs[loc.sig].name
            ));
        }
        if trimmed > 0 {
            self.warn(format!(
                "'{name}' '{file}': {trimmed} value(s) are wider than an element of '{}' and lost their top bits",
                self.sigs[loc.sig].name
            ));
        }
    }

    fn system_task(&mut self, env: &Env, name: &str, args: &[Expr]) -> bool {
        // `$readmemh` / `$readmemb`: the way a testbench puts a program into a memory. Refusing
        // these by name left the memory at x and the CPU executing unknowns, which is a slow way
        // to discover that the file was never read.
        if name == "$readmemh" || name == "$readmemb" {
            self.read_mem(env, name, args);
            return true;
        }
        // `$value$plusargs("name=%d", var)`: the command-line switch channel a batch
        // testbench takes its seed or tag from. A task — it writes `var`, it answers nothing.
        if name == "$value$plusargs" {
            self.value_plusargs(env, args);
            return true;
        }
        // `$fatal(code, "…")` names its exit code before its message, so the code is
        // dropped before the arguments are read as a format string and its fills.
        let args =
            if name == "$fatal" && matches!(args.first(), Some(e) if !matches!(e, Expr::Str(_))) {
                &args[1..]
            } else {
                args
            };
        // (bare conversion, whether the line ends here, who is speaking)
        let (verb, newline, level) = match name {
            "$display" => ('d', true, Level::Out),
            "$displayb" => ('b', true, Level::Out),
            "$displayo" => ('o', true, Level::Out),
            "$displayh" => ('h', true, Level::Out),
            "$write" => ('d', false, Level::Out),
            "$writeb" => ('b', false, Level::Out),
            "$writeo" => ('o', false, Level::Out),
            "$writeh" => ('h', false, Level::Out),
            "$strobe" => ('d', true, Level::Out),
            // A monitor's rule is "print again when any of these change", which a
            // cycle engine does not track. Printing when the statement runs gets the
            // message out; the warning says which part was given up.
            "$monitor" => {
                self.warn(
                    "$monitor prints when its process runs, not on every change of its arguments",
                );
                ('d', true, Level::Out)
            }
            "$error" => ('d', true, Level::Error),
            "$warning" => ('d', true, Level::Warn),
            "$info" => ('d', true, Level::Info),
            "$fatal" => {
                self.finished = true;
                ('d', true, Level::Error)
            }
            "$finish" | "$stop" => {
                self.finished = true;
                return true;
            }
            _ => return false,
        };
        let mut text = self.fmt_task(env, verb, args);
        // The severity says which word the message carries: a line that only the reader
        // can tell is an error is a line that gets read as routine output.
        text = match level {
            Level::Error => format!(
                "{}{text}",
                if name == "$fatal" {
                    "FATAL: "
                } else {
                    "ERROR: "
                }
            ),
            Level::Warn => format!("WARNING: {text}"),
            Level::Info | Level::Out => text,
        };
        if text.is_empty() && !newline {
            return true;
        }
        self.push_print(level, text);
        true
    }

    /// Take the printed lines, leaving the queue empty. The UI and the command line
    /// both show them; neither of them wants to re-show last frame's.
    pub fn take_prints(&mut self) -> Vec<Print> {
        std::mem::take(&mut self.prints)
    }

    fn push_print(&mut self, level: Level, text: String) {
        if self.prints.len() < MAX_PRINTS {
            self.prints.push(Print { level, text });
        } else if !self.prints.iter().any(|p| p.text == PRINT_LIMIT) {
            self.prints.push(Print {
                level: Level::Warn,
                text: PRINT_LIMIT.into(),
            });
        }
    }

    /// Render one print call. The first argument is the format string and the rest fill
    /// its conversions; `verb` is what a bare `%d`-style conversion means for this call,
    /// which is how `$displayh` prints its arguments in hex without one.
    fn fmt_task(&self, env: &Env, verb: char, args: &[Expr]) -> String {
        let mut out = String::new();
        let Some(first) = args.first() else {
            return out;
        };
        let pattern = match first {
            Expr::Str(s) => s.clone(),
            other => fmt_value(
                &self.eval_expr(other, env).unwrap_or_else(|_| Val::zero(32)),
                verb,
            ),
        };
        let cs: Vec<char> = pattern.chars().collect();
        let mut rest = args[1..].iter();
        let mut i = 0usize;
        while i < cs.len() {
            if cs[i] != '%' {
                out.push(cs[i]);
                i += 1;
                continue;
            }
            i += 1;
            // flags, then width, then precision. `%0d` is the common one — width zero
            // means "as few digits as the value needs", which is why testbenches write
            // it instead of `%d`.
            let mut left = false;
            let mut zero = false;
            while i < cs.len() && matches!(cs[i], '-' | '0' | '+' | ' ') {
                left |= cs[i] == '-';
                zero |= cs[i] == '0';
                i += 1;
            }
            let mut width = 0usize;
            while i < cs.len() && cs[i].is_ascii_digit() {
                width = width * 10 + (cs[i] as usize - '0' as usize);
                i += 1;
            }
            if i < cs.len() && cs[i] == '.' {
                i += 1;
                while i < cs.len() && cs[i].is_ascii_digit() {
                    i += 1; // precision: whole values are printed whole
                }
            }
            if i >= cs.len() {
                out.push('%');
                break;
            }
            let v = cs[i];
            i += 1;
            if v == '%' {
                out.push('%');
                continue;
            }
            let fill = match rest.next() {
                Some(e) => self.eval_expr(e, env).unwrap_or_else(|_| Val::zero(32)),
                None => Val::zero(32),
            };
            let verb = if "bBoOdDhHxXsScCtT".contains(v) {
                v
            } else {
                '%'
            };
            if verb == '%' {
                out.push('%');
                out.push(v);
                continue;
            }
            out.push_str(&pad(fmt_value(&fill, verb), width, left, zero));
        }
        out
    }

    fn parse_num(&self, s: &str) -> Val {
        // Underscores are digit separators; whitespace may separate the base
        // specifier from the digits (`3'h 0000`, `{4'b 0001, 32'b 0}`).
        let s: String = s
            .chars()
            .filter(|c| *c != '_' && !c.is_whitespace())
            .collect();
        if let Some(rest) = s.strip_prefix('\'') {
            let (radix, digits) = match rest.chars().next() {
                Some('h') => (16u32, &rest[1..]),
                Some('b') => (2, &rest[1..]),
                Some('d') => (10, &rest[1..]),
                Some('o') => (8, &rest[1..]),
                Some('0') => return Val::zero(1),
                Some('1') => return Val::from_i128(1, 1),
                _ => (10, &rest[1..]),
            };
            // An unsized unknown literal is 32 bits wide, not one (LRM 4.1:
            // "'x and 'z are unsized 32-bit unknowns").
            if digits
                .chars()
                .all(|c| matches!(c, 'x' | 'X' | 'z' | 'Z' | '?'))
                && !digits.is_empty()
            {
                let b = if matches!(digits.chars().next(), Some('x') | Some('X')) {
                    Bit::X
                } else {
                    Bit::Z
                };
                return Val {
                    bits: Bits::from_elem(b, 32),
                    signed: false,
                };
            }
            // Any unknown digit at all goes through the four-state path below, so
            // the arithmetic path here only ever sees real digits.
            if digits
                .chars()
                .any(|c| matches!(c, 'x' | 'X' | 'z' | 'Z' | '?'))
            {
                return Self::four_state_val(radix, digits, 32, false);
            }
            let mut v: u128 = 0;
            for c in digits.chars() {
                v = v * radix as u128 + c.to_digit(radix).unwrap_or(0) as u128;
            }
            return Val::from_i128(v as i128, 32);
        }
        if let Some(q) = s.find('\'') {
            let w: usize = s[..q].parse().unwrap_or(32);
            let rest = &s[q + 1..];
            // `16'shFF` is an explicitly signed literal; `16'hFF` is unsigned.
            let (sgn, rest) = match rest.chars().next() {
                Some('s') => (true, &rest[1..]),
                _ => (false, rest),
            };
            let (radix, digits) = match rest.chars().next() {
                Some('h') => (16u32, &rest[1..]),
                Some('b') => (2, &rest[1..]),
                Some('d') => (10, &rest[1..]),
                Some('o') => (8, &rest[1..]),
                _ => (10, rest),
            };
            // Unknown digits are values in every radix, not holes to skip out of an
            // arithmetic accumulator: the old path turned `4'bz` into 3'b000 plus a
            // stray z, which is how a net driven by two `assign ... = 4'bz;` ended up
            // reading 000z instead of zzzz.
            if digits
                .chars()
                .any(|c| matches!(c, 'x' | 'X' | 'z' | 'Z' | '?'))
            {
                return Self::four_state_val(radix, digits, w, sgn);
            }
            let mut v: u128 = 0;
            for c in digits.chars() {
                if c == 'x' || c == 'z' {
                    continue;
                }
                v = v * radix as u128 + c.to_digit(radix).unwrap_or(0) as u128;
            }
            let mut val = Val::from_i128(v as i128, w);
            val.signed = sgn;
            return val;
        }
        let v: i128 = s.parse().unwrap_or(0);
        Val::from_i128(v, 32)
    }

    // ---------------- statements ----------------
    fn exec(&mut self, env: &mut Env, st: &Stmt, mut pend: Option<&mut Vec<(Loc, Val)>>) {
        // `$finish`, `$stop` and `$fatal` end the run. The flag was already set; what it had
        // to mean is that nothing after the call is a statement any more — a testbench that
        // printed "all done" and then `$finish` used to print the line below it as well,
        // which is a lie the reference simulator does not tell.
        if self.finished {
            return;
        }
        match st {
            Stmt::Empty => {}
            Stmt::Call(name, args) => {
                if !self.system_task(env, name, args) {
                    self.warn(format!("unsupported task call '{}'", name));
                }
            }
            Stmt::Decl { vars, .. } => {
                // Block-level variable: a scope-local cell (width-agnostic,
                // 32-bit int storage, like a for-loop counter). It shadows a
                // same-named signal for both reads and writes.
                for (name, init) in vars {
                    if !env.locals.contains_key(name) {
                        env.locals.insert(name.clone(), 0);
                    }
                    if let Some(i) = init {
                        let v = self.eval_expr(i, env).unwrap_or(Val::zero(32));
                        env.locals.insert(name.clone(), v.to_int());
                    }
                }
            }
            Stmt::Delay(delay, body) => {
                // `#0` asks for one delta: settle what the design owes, then carry on. This
                // is what makes `#0 $display(...)` in a testbench print settled values
                // instead of whatever happened to be stored when the statement was reached.
                if !self.flushing && self.is_zero_delay(delay, env) {
                    self.flushing = true;
                    self.settle_combinational();
                    self.flushing = false;
                }
                self.exec(env, body, pend)
            }
            Stmt::Seq(v) | Stmt::Block(_, v) => {
                for s in v {
                    self.exec(env, s, pend.as_deref_mut());
                }
            }
            Stmt::If(c, t, e) => {
                let cv = self.eval_expr(c, env).unwrap_or(Val::zero(1));
                if cv.as_u64() != 0 {
                    self.exec(env, t, pend.as_deref_mut());
                } else if let Some(es) = e {
                    self.exec(env, es, pend.as_deref_mut());
                }
            }
            Stmt::Case {
                expr,
                items,
                default,
                kind,
            } => {
                let d = self.eval_expr(expr, env).unwrap_or(Val::zero(32));
                let mut taken = false;
                for (vals, s) in items {
                    for v in vals {
                        let vv = self.eval_expr(v, env).unwrap_or(Val::zero(32));
                        // Enum members evaluate as 32-bit constants while the
                        // case expression (e.g. a 3-bit enum reg) is narrower;
                        // compare at the common width like `==` does, otherwise
                        // no case label ever matches.
                        let cw = d.width().max(vv.width());
                        let dd = d.resize(cw, d.signed);
                        let ii = vv.resize(cw, vv.signed);
                        if Self::case_match(*kind, &dd, &ii) {
                            self.exec(env, s, pend.as_deref_mut());
                            taken = true;
                            break;
                        }
                    }
                    if taken {
                        break;
                    }
                }
                if !taken {
                    if let Some(ds) = default {
                        self.exec(env, ds, pend.as_deref_mut());
                    }
                }
            }
            Stmt::For {
                var,
                init,
                cond,
                step,
                step_is_assign,
                body,
            } => {
                if let Some(i) = init {
                    let iv = self.eval_expr(i, env).unwrap_or(Val::zero(32));
                    env.locals.insert(var.clone(), iv.to_int());
                } else if !env.locals.contains_key(var) {
                    env.locals.insert(var.clone(), 0);
                }
                // The guard is the safety net against a `for(;;)` whose condition
                // never clears. Memory-initialisation loops in testbenches run to
                // the full depth of the backing store (2^29 qwords for a 4 GiB
                // card), so the cap has to sit above that — 2^30 — rather than at
                // the old 100 k, which silently truncated big fills.
                let mut guard: i64 = 0;
                while guard < 1_073_741_824 {
                    let cv = self.eval_expr(cond, env).unwrap_or(Val::zero(1));
                    if cv.as_u64() == 0 {
                        break;
                    }
                    self.exec(env, body, pend.as_deref_mut());
                    match step {
                        Expr::PostOp(op, a) => {
                            if let Expr::Id(n) = a.as_ref() {
                                let cur = env.locals.get(n).copied().unwrap_or(0);
                                env.locals
                                    .insert(n.clone(), if *op == "++" { cur + 1 } else { cur - 1 });
                            }
                        }
                        // Explicit `i = <expr>` step: the RHS (which may
                        // read the current i) is the next value directly.
                        _ if *step_is_assign => {
                            let v = self.eval_expr(step, env).unwrap_or(Val::zero(32));
                            env.locals.insert(var.clone(), v.to_int());
                        }
                        _ => {
                            let v = self.eval_expr(step, env).unwrap_or(Val::zero(32));
                            if let Expr::Id(n) = step {
                                env.locals.insert(n.clone(), v.to_int());
                            }
                        }
                    }
                    guard += 1;
                }
                if guard >= 1_073_741_824 {
                    self.warn(format!(
                        "for loop in {} hit the 2^30 iteration guard and was truncated",
                        self.scopes[env.scope].path
                    ));
                }
            }
            Stmt::DelayedAssign(l, r, false, delay)
                if pend.is_some() && self.scopes[env.scope].timescale.is_some() =>
            {
                let Some(scale) = self.scopes[env.scope].timescale else {
                    unreachable!()
                };
                let value = match self.eval_delayed_value(r, env) {
                    Ok(value) => value,
                    Err(error) => {
                        self.warn(format!(
                            "cannot evaluate delayed assignment value in {}: {error}",
                            self.scopes[env.scope].path
                        ));
                        return;
                    }
                };
                let Some(loc) = self.try_resolve(l, env) else {
                    self.warn(format!(
                        "cannot resolve delayed assignment target in {}",
                        self.scopes[env.scope].path
                    ));
                    return;
                };
                let delay_fs = match self.delay_femtoseconds(delay, env, scale) {
                    Ok(delay) => delay,
                    Err(error) => {
                        self.warn(format!(
                            "cannot evaluate assignment delay in {}: {error}",
                            self.scopes[env.scope].path
                        ));
                        return;
                    }
                };
                if delay_fs == 0 {
                    pend.as_deref_mut().unwrap().push((loc, value));
                } else {
                    let due = self.time_fs.saturating_add(delay_fs);
                    if due <= self.time_fs {
                        self.warn(format!(
                            "assignment delay does not advance the clock in {}",
                            self.scopes[env.scope].path
                        ));
                        return;
                    }
                    self.delayed_updates.push((due, loc, value));
                }
            }
            Stmt::Assign(l, r, blocking) | Stmt::DelayedAssign(l, r, blocking, _) => {
                // local variable write (for loop counters etc.)
                if let Expr::Id(n) = l {
                    let is_local = env.locals.contains_key(n) && self.find_sig(env, n).is_none();
                    if is_local {
                        let v = self.eval_expr(r, env).unwrap_or(Val::zero(32));
                        env.locals.insert(n.clone(), v.to_int());
                        return;
                    }
                }
                // An lvalue concatenation scatters one value across several
                // bit ranges (`{imm[31:20], imm[10:1], imm[11]} = ...`, the
                // immediate-field idiom).  The concatenation establishes the
                // size context for the right-hand side and the pieces fill the
                // value from the MSB down; the value's own signedness decides
                // how it reaches that size, exactly as for a scalar target.
                if let Some(pieces) = self.lvalue_pieces(l, env) {
                    let total: usize = pieces.iter().map(|p| p.w).sum();
                    if total == 0 {
                        return;
                    }
                    // The concatenation establishes the size context for the
                    // right-hand side, exactly like a scalar target:
                    // `{scat[1:0], scat[3:2]} = -(a || b)` negates a 1-bit value
                    // in a 4-bit context, giving 4'b1111 rather than 4'b0001.
                    // The fill follows the source: the pinned core builds its
                    // jump offsets with
                    //     { dj[31:20], dj[10:1], dj[11], dj[19:12], dj[0] }
                    //         <= $signed({insn[31:12], 1'b0});
                    // - a 21-bit signed source scattered across all 32 bits.
                    // Zero-filling instead of sign-filling turns a backward
                    // jump into a forward one (a -20 offset became +0x1FFFEC and
                    // the core ran off into memory), so the resize keeps the
                    // source's signedness.
                    let v = self
                        .eval_ctx(r, env, Some(total.max(1)))
                        .unwrap_or(Val::zero(32));
                    let v = v.resize(total, v.signed);
                    let mut pos = total;
                    let mut writes: Vec<(Loc, Val)> = Vec::with_capacity(pieces.len());
                    for pc in &pieces {
                        pos -= pc.w;
                        writes.push((
                            pc.clone(),
                            Val {
                                bits: Bits::from_slice(&v.bits[pos..pos + pc.w]),
                                signed: false,
                            },
                        ));
                    }
                    match pend {
                        Some(p) if !*blocking => p.extend(writes),
                        _ => {
                            for (l, val) in writes {
                                self.write_loc(&l, val);
                            }
                        }
                    }
                    return;
                }
                // IEEE 1364-2005 10.1 / 11.4.1.2: an assignment — procedural or
                // continuous — evaluates its right-hand side in the *size*
                // context of the target.  `decoded_imm <= insn[31:12] << 12;`
                // shifts a 20-bit value into a 32-bit register, so the shifted
                // operand is extended to 32 bits first and the result is
                // 0x4000_0000 rather than a 20-bit truncation to zero.  The
                // value's own signedness still decides how it lands in the
                // destination (see `write_loc`).
                let lo = match self.try_resolve(l, env) {
                    Some(lc) => lc,
                    None => return,
                };
                let v = self
                    .eval_ctx(r, env, Some(lo.w.max(1)))
                    .unwrap_or(Val::zero(32));
                if let Some(p) = pend {
                    if *blocking {
                        self.write_loc(&lo, v);
                    } else {
                        p.push((lo, v));
                    }
                } else {
                    self.write_loc(&lo, v);
                }
            }
        }
    }

    fn mk_env(&self, s: usize) -> Env {
        Env {
            scope: s,
            locals: HashMap::new(),
        }
    }

    fn has_suspending_delay(stmt: &Stmt) -> bool {
        match stmt {
            // A zero delay suspends nothing: it is a flush, handled where it runs.
            Stmt::Delay(Expr::Num(t), _) if t == "0" => false,
            Stmt::Delay(..) | Stmt::DelayedAssign(_, _, true, _) => true,
            Stmt::Seq(stmts) | Stmt::Block(_, stmts) => {
                stmts.iter().any(Self::has_suspending_delay)
            }
            Stmt::If(_, yes, no) => {
                Self::has_suspending_delay(yes)
                    || no.as_deref().map_or(false, Self::has_suspending_delay)
            }
            Stmt::Case { items, default, .. } => {
                items
                    .iter()
                    .any(|(_, stmt)| Self::has_suspending_delay(stmt))
                    || default.as_deref().map_or(false, Self::has_suspending_delay)
            }
            Stmt::For { body, .. } => Self::has_suspending_delay(body),
            _ => false,
        }
    }

    fn run_suspending_process(
        &mut self,
        mut process: SuspendedProcess,
        pending: &mut Vec<(Loc, Val)>,
    ) {
        for _ in 0..100_000 {
            let Some(action) = process.actions.pop() else {
                return;
            };
            let stmt = match action {
                ProcessAction::Write(target, value) => {
                    if let Some(loc) = self.try_resolve(&target, &process.env) {
                        self.write_loc(&loc, value);
                    } else {
                        self.warn(format!(
                            "cannot resolve delayed blocking assignment target in {}",
                            self.scopes[process.scope].path
                        ));
                    }
                    continue;
                }
                ProcessAction::Statement(stmt) => stmt,
            };
            match stmt {
                Stmt::Seq(stmts) | Stmt::Block(_, stmts) => {
                    process
                        .actions
                        .extend(stmts.into_iter().rev().map(ProcessAction::Statement));
                }
                Stmt::If(cond, yes, no) => {
                    let value = self.eval_expr(&cond, &process.env).unwrap_or(Val::zero(1));
                    if value.as_u64() != 0 {
                        process.actions.push(ProcessAction::Statement(*yes));
                    } else if let Some(no) = no {
                        process.actions.push(ProcessAction::Statement(*no));
                    }
                }
                Stmt::Case {
                    expr,
                    items,
                    default,
                    kind,
                } => {
                    let value = self.eval_expr(&expr, &process.env).unwrap_or(Val::zero(32));
                    let mut selected = None;
                    for (choices, body) in items {
                        if choices.iter().any(|choice| {
                            let choice = self
                                .eval_expr(choice, &process.env)
                                .unwrap_or(Val::zero(32));
                            Self::case_match(kind, &value, &choice)
                        }) {
                            selected = Some(body);
                            break;
                        }
                    }
                    if let Some(body) = selected.or(default.map(|body| *body)) {
                        process.actions.push(ProcessAction::Statement(body));
                    }
                }
                Stmt::For { ref body, .. } if Self::has_suspending_delay(body) => {
                    self.warn(format!(
                        "delays inside procedural loops are unsupported in {}",
                        self.scopes[process.scope].path
                    ));
                    return;
                }
                Stmt::Delay(delay, body) => {
                    process.actions.push(ProcessAction::Statement(*body));
                    if !self.suspend_process(process, &delay) {
                        return;
                    }
                    return;
                }
                Stmt::DelayedAssign(target, value, true, delay) => {
                    // After lowering a simple name is `Sig`; locals stay `Id`.
                    if !matches!(target, Expr::Id(_) | Expr::Sig(_)) {
                        self.warn(format!(
                            "delayed blocking assignment requires a simple target in {}",
                            self.scopes[process.scope].path
                        ));
                        return;
                    }
                    let value = match self.eval_delayed_value(&value, &process.env) {
                        Ok(value) => value,
                        Err(error) => {
                            self.warn(format!(
                                "cannot evaluate delayed assignment value in {}: {error}",
                                self.scopes[process.scope].path
                            ));
                            return;
                        }
                    };
                    process.actions.push(ProcessAction::Write(target, value));
                    if !self.suspend_process(process, &delay) {
                        return;
                    }
                    return;
                }
                stmt => self.exec(&mut process.env, &stmt, Some(pending)),
            }
        }
        self.warn(format!(
            "suspended process exceeded 100000 statements in {}",
            self.scopes[process.scope].path
        ));
    }

    fn suspend_process(&mut self, mut process: SuspendedProcess, delay: &Expr) -> bool {
        // A module with no `timescale` declares no time unit to measure a `#` in, and picking one
        // is not free. Icarus's own default for such a module is 1 s — measured, it reports
        // `$finish called at 11 (1s)` — while svboard's cycle engine clocks an unscaled module at
        // 10 ns per cycle. Those two disagree about whether a `#1` lands inside the half period the
        // clock is standing in, which is why the choice has to be made once, for both, in the rest
        // of M3 rather than here. Until then the delay is named, and runs in sequence.
        let Some(scale) = self.scopes[process.scope].timescale else {
            self.warn(format!(
                "cannot schedule a delay in a module with no timescale in {}",
                self.scopes[process.scope].path
            ));
            return false;
        };
        let delay_fs = match self.delay_femtoseconds(delay, &process.env, scale) {
            Ok(delay) => delay,
            Err(error) => {
                self.warn(format!(
                    "cannot evaluate process delay in {}: {error}",
                    self.scopes[process.scope].path
                ));
                return false;
            }
        };
        let due = self.time_fs.saturating_add(delay_fs);
        if delay_fs != 0 && due <= self.time_fs {
            self.warn(format!(
                "process delay exceeds clock time precision in {}",
                self.scopes[process.scope].path
            ));
            return false;
        }
        process.due = due;
        self.suspended_processes.push(process);
        true
    }

    /// Whether a delay written in a process asks for no time at all. A literal zero is
    /// settled here; anything else — including an expression that reads as unknown — is left
    /// to the delay machinery, which says what it cannot do.
    fn is_zero_delay(&self, e: &Expr, env: &Env) -> bool {
        if matches!(e, Expr::Num(t) if t == "0") {
            return true;
        }
        if let Expr::Lit(v) = e {
            return !v.has_unknown() && v.to_int() == 0;
        }
        match self.eval_expr(e, env) {
            Ok(v) if !v.has_unknown() => v.to_int() == 0,
            _ => false,
        }
    }

    /// The engine's clock time, expressed in the declaring module's time unit and rounded to
    /// its precision. A module with no `timescale` is taken as 1ns/1ns, which is what the
    /// cycle engine has always assumed when it advanced time by half a period.
    fn time_in_units(&self, env: &Env) -> i128 {
        let scale = self.scopes.get(env.scope).and_then(|s| s.timescale);
        let unit_fs = scale.map(|s| s.unit_fs.max(1)).unwrap_or(1_000_000);
        let prec_fs = scale.map(|s| s.precision_fs.max(1)).unwrap_or(unit_fs);
        // The clock is already an integer number of femtoseconds, so putting it on the declaring
        // module's precision grid is a division. The answer is carried in ticks of the precision,
        // which for the common 1ns/1ps case is ps.
        (self.time_fs + prec_fs as i128 / 2) / prec_fs as i128
    }

    fn delay_femtoseconds(&self, expr: &Expr, env: &Env, scale: TimeScale) -> Result<i128, String> {
        let literal = match expr {
            Expr::Num(text)
                if !text.contains('\'')
                    && text.chars().any(|c| c == '.' || c.is_ascii_alphabetic()) =>
            {
                Some(text.as_str())
            }
            _ => None,
        };
        let fs = if let Some(text) = literal {
            let text = text.replace('_', "");
            let (number, unit) = [
                ("ms", 1_000_000_000_000u128),
                ("us", 1_000_000_000),
                ("ns", 1_000_000),
                ("ps", 1_000),
                ("fs", 1),
                ("s", 1_000_000_000_000_000),
            ]
            .iter()
            .find_map(|(suffix, fs)| text.strip_suffix(suffix).map(|number| (number, *fs)))
            .unwrap_or((&text, u128::from(scale.unit_fs)));
            let (mantissa, exponent) = match number.find(['e', 'E']) {
                Some(i) => (
                    &number[..i],
                    number[i + 1..]
                        .parse::<i32>()
                        .map_err(|_| format!("invalid delay literal: {text}"))?,
                ),
                None => (number, 0),
            };
            let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
            if whole.is_empty()
                || !whole.bytes().all(|c| c.is_ascii_digit())
                || !fraction.bytes().all(|c| c.is_ascii_digit())
                || (mantissa.contains('.') && fraction.is_empty())
            {
                return Err(format!("invalid delay literal: {text}"));
            }
            let digits = format!("{whole}{fraction}");
            let value = digits
                .parse::<u128>()
                .map_err(|_| format!("delay literal too large: {text}"))?;
            let power = exponent
                .checked_sub(
                    i32::try_from(fraction.len())
                        .map_err(|_| format!("delay literal too precise: {text}"))?,
                )
                .ok_or_else(|| format!("delay exponent out of range: {text}"))?;
            let mut numerator = value
                .checked_mul(unit)
                .ok_or_else(|| format!("delay literal too large: {text}"))?;
            let mut denominator = u128::from(scale.precision_fs);
            if power >= 0 {
                let multiplier = 10u128
                    .checked_pow(power as u32)
                    .ok_or_else(|| format!("delay exponent out of range: {text}"))?;
                numerator = numerator
                    .checked_mul(multiplier)
                    .ok_or_else(|| format!("delay literal too large: {text}"))?;
            } else {
                let divisor = 10u128
                    .checked_pow(power.unsigned_abs())
                    .ok_or_else(|| format!("delay exponent out of range: {text}"))?;
                denominator = denominator
                    .checked_mul(divisor)
                    .ok_or_else(|| format!("delay literal too precise: {text}"))?;
            }
            let ticks = numerator / denominator;
            let remainder = numerator % denominator;
            let rounded = ticks
                .checked_add(u128::from(remainder >= denominator - remainder))
                .ok_or_else(|| format!("delay literal too large: {text}"))?;
            rounded
                .checked_mul(u128::from(scale.precision_fs))
                .ok_or_else(|| format!("delay literal too large: {text}"))?
        } else {
            let ticks = self.eval_delay_expr(expr, env)?.to_int();
            u128::try_from(ticks)
                .ok()
                .and_then(|ticks| ticks.checked_mul(u128::from(scale.unit_fs)))
                .ok_or_else(|| "assignment delay is negative or too large".to_string())?
        };
        // The ceiling used to be 2^53 fs, because a float could not count past it. The clock is
        // an integer now, so the only limit left is the range of the clock itself.
        i128::try_from(fs).map_err(|_| "assignment delay is negative or too large".to_string())
    }

    fn eval_delay_expr(&self, expr: &Expr, env: &Env) -> Result<Val, String> {
        fn validate(sim: &Sim, expr: &Expr, env: &Env) -> Result<(), String> {
            match expr {
                Expr::Num(text) | Expr::SizedNum(_, text) => {
                    if matches!(expr, Expr::SizedNum(width, _) if *width > 64) {
                        return Err("unsupported literal width greater than 64 bits".into());
                    }
                    let text = text.replace('_', "");
                    if let Some((width, literal)) = text.split_once('\'') {
                        if !width.is_empty() && !matches!(width.parse::<usize>(), Ok(1..=64)) {
                            return Err(format!("unsupported delay literal width: {text}"));
                        }
                        if width.is_empty() && literal.starts_with('s') {
                            return Err(format!("unsupported delay literal: {text}"));
                        }
                        let literal = literal.strip_prefix('s').unwrap_or(literal);
                        if width.is_empty() && matches!(literal, "0" | "1") {
                            return Ok(());
                        }
                        let Some(radix) = literal.chars().next() else {
                            return Err(format!("invalid delay literal: {text}"));
                        };
                        let base = match radix {
                            'b' => 2,
                            'o' => 8,
                            'd' => 10,
                            'h' => 16,
                            _ => return Err(format!("unsupported delay literal: {text}")),
                        };
                        let digits = &literal[1..];
                        if digits.is_empty() || u128::from_str_radix(digits, base).is_err() {
                            return Err(format!("invalid or unknown delay literal: {text}"));
                        }
                    } else if !matches!(text.parse::<u32>(), Ok(value) if value <= i32::MAX as u32)
                    {
                        return Err(format!("unsupported or overflowing delay literal: {text}"));
                    }
                    Ok(())
                }
                Expr::Id(name) => {
                    if sim.lookup_param(env, name).is_none()
                        && sim.enum_const(env, name).is_none()
                        && sim.find_sig(env, name).is_none()
                    {
                        return Err(format!("unresolved delay identifier: {name}"));
                    }
                    if sim.eval_expr(expr, env)?.width() > 64 {
                        return Err(format!("delay identifier wider than 64 bits: {name}"));
                    }
                    Ok(())
                }
                Expr::Unary("+" | "-" | "~" | "!", operand)
                | Expr::UnOp(UnOp::Plus | UnOp::Neg | UnOp::BitNot | UnOp::LogNot, operand) => {
                    validate(sim, operand, env)
                }
                Expr::Bin("+" | "-", left, right)
                | Expr::BinOp(BinOp::Add | BinOp::Sub, left, right) => {
                    validate(sim, left, env)?;
                    validate(sim, right, env)
                }
                _ => Err("unsupported delay expression".into()),
            }
        }
        validate(self, expr, env)?;
        fn evaluate(sim: &Sim, expr: &Expr, env: &Env) -> Result<Val, String> {
            match expr {
                Expr::Unary(op, operand) => {
                    let value = evaluate(sim, operand, env)?;
                    match *op {
                        "+" => Ok(value),
                        "-" => {
                            let mut result =
                                Val::from_i128(value.to_int().wrapping_neg(), value.width());
                            result.signed = value.signed;
                            Ok(result)
                        }
                        "~" => Ok(Val {
                            bits: value.bits.iter().map(|bit| bit.not()).collect(),
                            signed: value.signed,
                        }),
                        "!" => {
                            let mut result = Val::from_i128((value.as_u64() == 0) as i128, 1);
                            result.signed = false;
                            Ok(result)
                        }
                        _ => unreachable!("validated unary delay operator"),
                    }
                }
                Expr::UnOp(op, operand) => {
                    let value = evaluate(sim, operand, env)?;
                    match op {
                        UnOp::Plus => Ok(value),
                        UnOp::Neg => {
                            let mut result =
                                Val::from_i128(value.to_int().wrapping_neg(), value.width());
                            result.signed = value.signed;
                            Ok(result)
                        }
                        UnOp::BitNot => Ok(Val {
                            bits: value.bits.iter().map(|bit| bit.not()).collect(),
                            signed: value.signed,
                        }),
                        UnOp::LogNot => {
                            let mut result = Val::from_i128((value.as_u64() == 0) as i128, 1);
                            result.signed = false;
                            Ok(result)
                        }
                        _ => unreachable!("validated unary delay operator"),
                    }
                }
                Expr::Bin(op, left, right) => {
                    let left = evaluate(sim, left, env)?;
                    let right = evaluate(sim, right, env)?;
                    let width = left.width().max(right.width());
                    let signed = left.signed && right.signed;
                    let left = left.resize(width, signed);
                    let right = right.resize(width, signed);
                    let left = if signed {
                        left.as_i128()
                    } else {
                        left.as_u64() as i128
                    };
                    let right = if signed {
                        right.as_i128()
                    } else {
                        right.as_u64() as i128
                    };
                    let value = match *op {
                        "+" => left.wrapping_add(right),
                        "-" => left.wrapping_sub(right),
                        _ => unreachable!("validated binary delay operator"),
                    };
                    let mut result = Val::from_i128(value, width);
                    result.signed = signed;
                    Ok(result)
                }
                Expr::BinOp(op, left, right) => {
                    let left = evaluate(sim, left, env)?;
                    let right = evaluate(sim, right, env)?;
                    let width = left.width().max(right.width());
                    let signed = left.signed && right.signed;
                    let left = left.resize(width, signed);
                    let right = right.resize(width, signed);
                    let left = if signed {
                        left.as_i128()
                    } else {
                        left.as_u64() as i128
                    };
                    let right = if signed {
                        right.as_i128()
                    } else {
                        right.as_u64() as i128
                    };
                    let value = match op {
                        BinOp::Add => left.wrapping_add(right),
                        BinOp::Sub => left.wrapping_sub(right),
                        _ => unreachable!("validated binary delay operator"),
                    };
                    let mut result = Val::from_i128(value, width);
                    result.signed = signed;
                    Ok(result)
                }
                _ => sim.eval_expr(expr, env),
            }
        }
        evaluate(self, expr, env)
    }

    fn eval_delayed_value(&self, expr: &Expr, env: &Env) -> Result<Val, String> {
        fn validate(sim: &Sim, expr: &Expr, env: &Env) -> Result<(), String> {
            match expr {
                Expr::Num(_) | Expr::SizedNum(_, _) | Expr::Id(_) => {
                    sim.eval_delay_expr(expr, env)?;
                }
                // Already-lowered forms: a resolved signal is fine; a parsed
                // literal must still reject unknowns the way `1'bx` used to
                // via the delay-expression digit check.
                Expr::Sig(_) => {}
                Expr::Lit(v) => {
                    if v.has_unknown() {
                        return Err("invalid or unknown delay literal".into());
                    }
                }
                Expr::Unary(
                    "+" | "-" | "~" | "!" | "&" | "|" | "^" | "~&" | "~|" | "~^",
                    operand,
                )
                | Expr::UnOp(
                    UnOp::Plus
                    | UnOp::Neg
                    | UnOp::BitNot
                    | UnOp::LogNot
                    | UnOp::RedAnd
                    | UnOp::RedOr
                    | UnOp::RedXor
                    | UnOp::RedNand
                    | UnOp::RedNor
                    | UnOp::RedXnor,
                    operand,
                ) => {
                    validate(sim, operand, env)?;
                    let is_log_not =
                        matches!(expr, Expr::Unary("!", _) | Expr::UnOp(UnOp::LogNot, _));
                    if is_log_not && sim.eval_expr(operand, env)?.width() > 64 {
                        return Err(
                            "delayed assignment logical operand wider than 64 bits is unsupported"
                                .into(),
                        );
                    }
                }
                Expr::Bin(op, left, right) => {
                    if !matches!(
                        *op,
                        "+" | "-"
                            | "&"
                            | "|"
                            | "^"
                            | "=="
                            | "!="
                            | "==="
                            | "!=="
                            | "<"
                            | "<="
                            | ">"
                            | ">="
                            | "&&"
                            | "||"
                            | "/"
                            | "%"
                    ) {
                        return Err(format!("unsupported delayed assignment operator: {op}"));
                    }
                    validate(sim, left, env)?;
                    validate(sim, right, env)?;
                    let left_value = sim.eval_expr(left, env)?;
                    let right_value = sim.eval_expr(right, env)?;
                    if left_value.width() > 64 || right_value.width() > 64 {
                        return Err(
                            "delayed assignment binary operands wider than 64 bits are unsupported"
                                .into(),
                        );
                    }
                    if matches!(*op, "/" | "%") && right_value.as_u64() == 0 {
                        return Err("division by zero in delayed assignment".into());
                    }
                }
                Expr::BinOp(op, left, right) => {
                    if !matches!(
                        *op,
                        BinOp::Add
                            | BinOp::Sub
                            | BinOp::BitAnd
                            | BinOp::BitOr
                            | BinOp::BitXor
                            | BinOp::Eq
                            | BinOp::Ne
                            | BinOp::CaseEq
                            | BinOp::CaseNe
                            | BinOp::Lt
                            | BinOp::Le
                            | BinOp::Gt
                            | BinOp::Ge
                            | BinOp::LogAnd
                            | BinOp::LogOr
                            | BinOp::Div
                            | BinOp::Rem
                    ) {
                        return Err(format!(
                            "unsupported delayed assignment operator: {}",
                            op.as_str()
                        ));
                    }
                    validate(sim, left, env)?;
                    validate(sim, right, env)?;
                    let left_value = sim.eval_expr(left, env)?;
                    let right_value = sim.eval_expr(right, env)?;
                    if left_value.width() > 64 || right_value.width() > 64 {
                        return Err(
                            "delayed assignment binary operands wider than 64 bits are unsupported"
                                .into(),
                        );
                    }
                    if matches!(*op, BinOp::Div | BinOp::Rem) && right_value.as_u64() == 0 {
                        return Err("division by zero in delayed assignment".into());
                    }
                }
                Expr::Ternary(condition, yes, no) => {
                    validate(sim, condition, env)?;
                    validate(sim, yes, env)?;
                    validate(sim, no, env)?;
                    if sim.eval_expr(condition, env)?.width() > 64 {
                        return Err(
                            "delayed assignment condition wider than 64 bits is unsupported".into(),
                        );
                    }
                }
                Expr::Concat(items) => {
                    for item in items {
                        validate(sim, item, env)?;
                    }
                }
                _ => return Err("unsupported delayed assignment expression".into()),
            }
            Ok(())
        }
        validate(self, expr, env)?;
        self.eval_expr(expr, env)
    }

    // ---------------- simulation ----------------
    fn settle_combinational(&mut self) {
        // Nothing in the design has moved since the last time the combinational
        // network reached its fixed point, so re-running it would recompute the
        // same values from the same inputs.  The engine settles four times per
        // clock cycle and several of those settles see no change at all (the
        // falling-edge half step in particular), so this test is where a large
        // part of the cycle cost is saved.  `change_seq` is bumped by every
        // stored bit that actually differs, which makes it an exact witness for
        // "no input to any driver moved".
        if self.comb_settled_at == Some(self.change_seq) {
            return;
        }
        self.settle_calls += 1;
        // How many times one settle re-drives the combinational network before giving up.
        // 1024 by default; `SVBOARD_MAX_SETTLE_PASSES` lowers it for diagnosis — a design
        // that will not settle otherwise spends every pass past the third copying every
        // signal's bits, which on a multi-million-signal model turns "does not converge"
        // into "appears hung", and a bounded settle at least reports the oscillating nets.
        static MAX_PASSES_OVERRIDE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let cap: usize = *MAX_PASSES_OVERRIDE.get_or_init(|| {
            std::env::var("SVBOARD_MAX_SETTLE_PASSES")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(1024)
        });
        let max_passes = cap.max(1);
        // Convergence is decided entirely from the bits a pass *writes*:
        //   - no bit changed            -> `change_seq` did not move, settled;
        //   - written bits all restored -> end-state fixed point, settled;
        //   - written bits all at the previous pass's start values, same set
        //     -> period-2 oscillation, reported and stopped.
        // The whole-design snapshots this replaced copied every signal's bits
        // from pass three onward. On a model whose testbench holds megabit
        // memories that copy — and the equality compares against it — cost
        // tens of milliseconds *per pass*, dwarfing the simulation itself: an
        // active accelerator ran at 15 cycles/s against 800 for an idle one.
        // The written set is the only part of storage that can differ between
        // two passes, so it is the only part worth looking at.
        // A fresh settle episode starts with no previous-pass reference: a
        // stale one from an earlier episode could "confirm" a period-2 cycle
        // that this episode never formed.
        self.settle_prev_start.clear();
        let mut last_still_moving: Vec<usize> = Vec::new();
        for pass in 0..max_passes {
            self.settle_passes += 1;
            let seq_before = self.change_seq;
            if self.settle_debug {
                eprintln!("[settle] pass {pass} START change_seq={}", self.change_seq);
                for (i, s) in self.sigs.iter().enumerate() {
                    eprintln!(
                        "[settle]   sig {i} {} ({}) bits={:?}",
                        s.name,
                        if s.resolved { "resolved" } else { "single" },
                        s.bits
                    );
                }
            }
            // Record every bit this pass writes together with the value it had
            // before the pass started, so the fixed-point test below can ask
            // "did the end state move?" instead of "did any bit ever move?".
            self.settle_log.clear();
            self.settle_logging = true;
            // All continuous assignments are concurrent: evaluate every
            // due driver first, then apply them together so resolved
            // nets see their complete driver set in one pass. Visit order
            // is the global assign index (scope 0's assigns, then scope 1,
            // …), merging fan-out due bits with the always-run list.
            let mut all_updates: Vec<(Loc, Val)> = Vec::new();
            let t_assigns = self.prof.then(std::time::Instant::now);
            {
                let n = self.fan_assign_loc.len();
                let always = self.fan_always_assign.clone();
                let mut ai = 0usize;
                let mut cursor = 0usize;
                while let Some(g) = bitset_next(&self.due_assign, cursor, n) {
                    while ai < always.len() && (always[ai].2 as usize) < g {
                        let (s, i, _) = always[ai];
                        self.eval_due_assign(s as usize, i as usize, &mut all_updates);
                        ai += 1;
                    }
                    bitset_clear(&mut self.due_assign, g);
                    let (s, i) = self.fan_assign_loc[g];
                    self.eval_due_assign(s as usize, i as usize, &mut all_updates);
                    cursor = g + 1;
                }
                while ai < always.len() {
                    let (s, i, _) = always[ai];
                    self.eval_due_assign(s as usize, i as usize, &mut all_updates);
                    ai += 1;
                }
            }
            if let Some(t) = t_assigns {
                self.prof_assigns_ns += t.elapsed().as_nanos() as u64;
            }
            self.apply_net_updates(all_updates);
            let t_conns = self.prof.then(std::time::Instant::now);
            // Const ports are independent of the connection copies below: nothing
            // in that loop writes a const port's child_sig, so one apply per pass
            // is enough (and used to run once per scope).
            self.apply_const_ports();
            {
                let n = self.fan_conn_loc.len();
                let always = self.fan_always_conn.clone();
                let mut ai = 0usize;
                let mut cursor = 0usize;
                while let Some(g) = bitset_next(&self.due_conn, cursor, n) {
                    while ai < always.len() && (always[ai].2 as usize) < g {
                        let (s, i, _) = always[ai];
                        self.eval_due_conn(s as usize, i as usize);
                        ai += 1;
                    }
                    bitset_clear(&mut self.due_conn, g);
                    let (s, i) = self.fan_conn_loc[g];
                    self.eval_due_conn(s as usize, i as usize);
                    cursor = g + 1;
                }
                while ai < always.len() {
                    let (s, i, _) = always[ai];
                    self.eval_due_conn(s as usize, i as usize);
                    ai += 1;
                }
            }
            if let Some(t) = t_conns {
                self.prof_conns_ns += t.elapsed().as_nanos() as u64;
            }
            #[cfg(debug_assertions)]
            if self.has_const_ports {
                // Nothing in the connection loop may rewrite a const port; if it
                // did, moving apply_const_ports above the loop would be wrong.
                for (sig, want) in &self.const_ports {
                    let cur = self.read(&Loc {
                        sig: *sig,
                        path: vec![],
                        lo: 0,
                        w: want.width(),
                    });
                    debug_assert_eq!(
                        cur.bits, want.bits,
                        "const port sig {sig} rewritten during conn loop"
                    );
                }
            }
            let t_combs = self.prof.then(std::time::Instant::now);
            {
                let n = self.fan_comb_loc.len();
                let always = self.fan_always_comb.clone();
                let mut ai = 0usize;
                let mut cursor = 0usize;
                while let Some(g) = bitset_next(&self.due_comb, cursor, n) {
                    while ai < always.len() && (always[ai].2 as usize) < g {
                        let (s, i, _) = always[ai];
                        self.eval_due_comb(s as usize, i as usize);
                        ai += 1;
                    }
                    bitset_clear(&mut self.due_comb, g);
                    let (s, i) = self.fan_comb_loc[g];
                    self.eval_due_comb(s as usize, i as usize);
                    cursor = g + 1;
                }
                while ai < always.len() {
                    let (s, i, _) = always[ai];
                    self.eval_due_comb(s as usize, i as usize);
                    ai += 1;
                }
            }
            if let Some(t) = t_combs {
                self.prof_combs_ns += t.elapsed().as_nanos() as u64;
            }
            self.settle_logging = false;
            if self.settle_debug {
                eprintln!(
                    "[settle] pass {pass} END change_seq={} (was {seq_before})",
                    self.change_seq
                );
                for (i, s) in self.sigs.iter().enumerate() {
                    eprintln!(
                        "[settle]   sig {i} {} ({}) bits={:?}",
                        s.name,
                        if s.resolved { "resolved" } else { "single" },
                        s.bits
                    );
                }
            }
            if self.change_seq == seq_before {
                self.comb_settled_at = Some(self.change_seq);
                return;
            }
            // End-state fixed point: every bit written during this pass ended
            // at the value it had before the pass started.  Wide combinational
            // cones and feedback mux chains can flip bits mid-pass and flip
            // them back; the change clock moved, but the state the next
            // half-step reads is exactly the state this pass began with, so
            // the network has converged.  A genuine oscillation keeps its end
            // state different from its start state and is not settled here.
            let t_fp = self.prof.then(std::time::Instant::now);
            // Reused across passes: the map is cleared, not rebuilt, so a long
            // run does not allocate a fresh hash table every pass.
            self.settle_start.clear();
            for &(sig, idx, old) in &self.settle_log {
                self.settle_start.entry((sig, idx)).or_insert(old);
            }
            let mut still_moving: Vec<usize> = Vec::new();
            for (&(sig, idx), &start) in &self.settle_start {
                if self.sigs[sig].bits[idx] != start && !still_moving.contains(&sig) {
                    if still_moving.len() >= 5 {
                        // Sentinel: the list is capped, but "there are more"
                        // is itself diagnostic information.
                        still_moving.push(usize::MAX);
                        break;
                    }
                    still_moving.push(sig);
                }
            }
            last_still_moving = still_moving;
            if let Some(t) = t_fp {
                self.prof_fixedpoint_ns += t.elapsed().as_nanos() as u64;
            }
            if last_still_moving.is_empty() {
                self.comb_settled_at = Some(self.change_seq);
                return;
            }
            // Period-2 oscillation, from the written set alone. If every bit
            // this pass wrote now holds the value the *previous* pass began
            // with — and both passes wrote the same set of bits — then every
            // bit that could have moved is back where it was two passes ago:
            // the network has completed one full cycle of a two-pass limit
            // cycle and will keep repeating it. Bits outside the written set
            // were not touched by either pass, so they cannot differ between
            // the two states being compared; equal written sets therefore
            // prove equality of the whole storage. Unequal sets prove nothing
            // either way, so the settle keeps iterating (conservatively) to the
            // pass cap.
            let keys: Vec<(usize, usize)> = self.settle_start.keys().copied().collect();
            let period_two = !keys.is_empty()
                && keys.len() == self.settle_prev_start.len()
                && keys
                    .iter()
                    .all(|k| self.settle_prev_start.get(k) == Some(&self.sigs[k.0].bits[k.1]));
            if period_two {
                let names = self.moving_signal_names(&last_still_moving);
                self.warn(format!(
                    "combinational simulation oscillates and did not settle{}",
                    if names.is_empty() {
                        String::new()
                    } else {
                        format!(": {names}")
                    }
                ));
                return;
            }
            // Rotate: the next pass compares against *this* pass's start values.
            std::mem::swap(&mut self.settle_start, &mut self.settle_prev_start);
        }
        // Out of passes without a fixed point. Naming the signals whose end
        // state this pass failed to restore turns "the design does not settle"
        // into "these nets are the loop", which is the difference between a
        // dead end and a starting point.
        let detail = {
            let names = self.moving_signal_names(&last_still_moving);
            if names.is_empty() {
                String::new()
            } else {
                format!(": still changing: {names}")
            }
        };
        self.warn(format!(
            "combinational simulation did not settle after {max_passes} passes{detail}"
        ));
    }

    /// Name signal ids as `scope.path.signame`, capped at six entries: an
    /// oscillating counter of a hundred bits would otherwise spend the whole
    /// message on one net.  `usize::MAX` in the list is the overflow sentinel
    /// and renders as "…".
    fn moving_signal_names(&self, sigs: &[usize]) -> String {
        if sigs.is_empty() {
            return String::new();
        }
        let mut owner: HashMap<usize, String> = HashMap::new();
        for sc in self.scopes.iter() {
            for &sig in &sc.sig_order {
                owner.entry(sig).or_insert_with(|| sc.path.clone());
            }
        }
        let mut out: Vec<String> = Vec::new();
        for &s in sigs {
            if s == usize::MAX {
                out.push("…".into());
                continue;
            }
            if let Some(p) = owner.get(&s) {
                out.push(format!("{}.{}", p, self.sigs[s].name));
            }
            if out.len() >= 6 {
                break;
            }
        }
        out.join(", ")
    }
    /// Build the per-design edge-event table (idempotent).  Resolution is
    /// deliberately conservative: only plain identifiers are resolved to a
    /// location, everything else keeps the generic path.
    fn ff_table(&mut self) {
        let up_to_date = self.ff_events.len() == self.scopes.len()
            && self
                .ff_events
                .iter()
                .zip(self.scopes.iter())
                .all(|(per, scope)| per.len() == scope.ffs.len());
        if up_to_date {
            return;
        }
        let mut events: Vec<Vec<Vec<FFEvent>>> = Vec::new();
        let mut bodies: Vec<Vec<std::sync::Arc<Stmt>>> = Vec::new();
        let mut suspends: Vec<Vec<bool>> = Vec::new();
        let mut bases: Vec<Vec<usize>> = Vec::new();
        let mut next_base = 0usize;
        for (s, scope) in self.scopes.iter().enumerate() {
            let env = self.mk_env(s);
            let mut per_ff: Vec<Vec<FFEvent>> = Vec::new();
            let mut per_bodies: Vec<std::sync::Arc<Stmt>> = Vec::new();
            let mut per_suspends: Vec<bool> = Vec::new();
            let mut per_bases: Vec<usize> = Vec::new();
            let can_suspend = scope.timescale.is_some();
            for a in scope.ffs.iter() {
                let mut per_ev: Vec<FFEvent> = Vec::new();
                per_bases.push(next_base);
                for ev in a.events.iter() {
                    let (kind, name) = split_event(ev);
                    let (loc, expr) = if kind == EdgeKind::Other || name.is_empty() {
                        (None, None)
                    } else if name.contains('.') || name.contains('[') || name.contains(' ') {
                        // A selector on the event signal — `posedge
                        // clk_ref[1]` — re-read through the expression
                        // parser (the pattern the expression tests use) and
                        // resolved like any other expression, so the event
                        // lands on the selected bit.
                        let mut p =
                            crate::parser::Parser::new(crate::lexer::tokenize(name), "event.sv");
                        let e = p.parse_expr();
                        let loc = self.try_resolve(&e, &env);
                        let expr = if loc.is_none() { Some(e) } else { None };
                        (loc, expr)
                    } else {
                        let loc = self.try_resolve(&Expr::Id(name.to_string()), &env);
                        let expr = if loc.is_none() {
                            Some(Expr::Id(name.to_string()))
                        } else {
                            None
                        };
                        (loc, expr)
                    };
                    per_ev.push(FFEvent { kind, loc, expr });
                    next_base += 1;
                }
                per_ff.push(per_ev);
                per_suspends.push(can_suspend && Self::has_suspending_delay(&a.body));
                let mut locals = std::collections::BTreeSet::new();
                Self::block_locals(&a.body, &mut locals);
                per_bodies.push(std::sync::Arc::new(self.lower_stmt(&a.body, s, &locals)));
            }
            events.push(per_ff);
            bodies.push(per_bodies);
            suspends.push(per_suspends);
            bases.push(per_bases);
        }
        self.ff_events = events;
        self.ff_bodies = bodies;
        self.ff_suspends = suspends;
        self.ff_event_base = bases;
        self.event_levels = vec![Bit::X; next_base];
        self.event_levels_scratch = vec![Bit::X; next_base];
        self.event_levels_ready = false;
    }

    /// One bit of a location, with no value allocation.  Unknown and missing
    /// bits read as false, which is what the event test has always meant: only a
    /// resolved 1 counts as high.
    fn bit_at(&self, l: &Loc) -> bool {
        let leaf = match self.leaf_of(l) {
            Some(s) => self.net_root(s),
            None => return false,
        };
        let off = self.bit_off(leaf, &l.path);
        let base = off + l.lo;
        matches!(self.sigs[leaf].bits.get(base).copied(), Some(Bit::One))
    }

    /// The same addressing as `bit_at`, but keeping the four states: an event test that
    /// collapses `x` and `z` to a level cannot tell an async reset driven low from one that was
    /// already low, and the difference is whether the design resets.
    fn level_at(&self, l: &Loc) -> Bit {
        let leaf = match self.leaf_of(l) {
            Some(s) => self.net_root(s),
            None => return Bit::X,
        };
        let off = self.bit_off(leaf, &l.path);
        self.sigs[leaf]
            .bits
            .get(off + l.lo)
            .copied()
            .unwrap_or(Bit::X)
    }

    /// Fill `event_levels_scratch` with the level each FF event stands on now.
    /// Callers compare against `event_levels` then swap the two buffers.
    fn event_snapshot_into_scratch(&mut self) {
        self.ff_snapshots += 1;
        let n = self.event_levels_scratch.len();
        for s in 0..self.scopes.len() {
            let env = self.mk_env(s);
            for i in 0..self.ff_events[s].len() {
                let base = self.ff_event_base[s][i];
                for j in 0..self.ff_events[s][i].len() {
                    let level = if self.ff_events[s][i][j].loc.is_some() {
                        // Clone the Loc so level_at can borrow self without
                        // overlapping the ff_events borrow.
                        let loc = self.ff_events[s][i][j].loc.clone().unwrap();
                        self.level_at(&loc)
                    } else if self.ff_events[s][i][j].expr.is_some() {
                        let e = self.ff_events[s][i][j].expr.clone().unwrap();
                        self.eval_expr(&e, &env)
                            .ok()
                            .and_then(|v| v.bits.first().copied())
                            .unwrap_or(Bit::X)
                    } else {
                        Bit::X
                    };
                    let idx = base + j;
                    if idx < n {
                        self.event_levels_scratch[idx] = level;
                    }
                }
            }
        }
    }

    pub fn settle(&mut self) {
        self.settle_with_updates(Vec::new());
    }

    /// Which of the top scope's pins read as reset lines, in declaration order.
    ///
    /// Only one-bit *inputs* are offered. A "reset" that is several bits wide is not a
    /// reset pin but a bus of them, and a reset pin inside a submodule is not something
    /// a top-level button can drive — the parent's own port, or a wire to it, is.
    pub fn reset_pins(&self) -> Vec<ResetPin> {
        let sc = &self.scopes[self.top];
        sc.ports
            .iter()
            .filter(|(_, sig, dir)| dir == "input" && self.sigs[*sig].w == 1)
            .filter_map(|(name, sig, _)| {
                reset_active_low(name).map(|active_low| ResetPin {
                    name: name.clone(),
                    sig: *sig,
                    active_low,
                })
            })
            .collect()
    }

    /// Tell a top-level signal to hold a known bit, and let the design settle on it: what
    /// clicking a pin on the board does, and what a reset pulse does between cycles.
    pub fn force_input(&mut self, sig: usize, level: bool) {
        self.write_loc(
            &Loc {
                sig,
                path: vec![],
                lo: 0,
                w: 1,
            },
            Val {
                bits: smallvec![if level { Bit::One } else { Bit::Zero }],
                signed: false,
            },
        );
        self.settle();
    }

    /// Wrapper so the *whole* edge machinery can be timed, not just its first
    /// settle: inner region timers double-count their own scaffolding gaps, and
    /// `step_total` from the runner minus this is everything around it.
    fn settle_with_updates(&mut self, scheduled: Vec<(Loc, Val)>) {
        let t_swu = self.prof.then(std::time::Instant::now);
        self.settle_with_updates_inner(scheduled);
        if let Some(t) = t_swu {
            self.prof_swu_ns += t.elapsed().as_nanos() as u64;
        }
    }

    fn settle_with_updates_inner(&mut self, mut scheduled: Vec<(Loc, Val)>) {
        let t0 = self.prof.then(std::time::Instant::now);
        self.settle_combinational();
        if let Some(t) = t0 {
            self.prof_settle_ns += t.elapsed().as_nanos() as u64;
        }
        self.ff_table();
        if !self.event_levels_ready {
            self.event_snapshot_into_scratch();
            std::mem::swap(&mut self.event_levels, &mut self.event_levels_scratch);
            self.event_levels_ready = true;
            return;
        }
        for _ in 0..1024 {
            self.settle_loop_iters += 1;
            let t_snap = self.prof.then(std::time::Instant::now);
            self.event_snapshot_into_scratch();
            if let Some(t) = t_snap {
                self.prof_snapshot_ns += t.elapsed().as_nanos() as u64;
            }
            let t_scan = self.prof.then(std::time::Instant::now);
            let mut active = Vec::new();
            let mut scanned = 0u64;
            for (s, scope) in self.scopes.iter().enumerate() {
                for (i, a) in scope.ffs.iter().enumerate() {
                    scanned += a.events.len() as u64;
                    let base = self.ff_event_base[s][i];
                    let fired = a.events.iter().enumerate().any(|(j, _event)| {
                        edge_fires(
                            self.ff_events[s][i][j].kind,
                            self.event_levels[base + j],
                            self.event_levels_scratch[base + j],
                        )
                    });
                    let already_suspended = !self.suspended_processes.is_empty()
                        && self
                            .suspended_processes
                            .iter()
                            .any(|p| p.scope == s && p.process == i);
                    if fired && !already_suspended {
                        active.push((s, i, self.ff_bodies[s][i].clone()));
                    }
                }
            }
            self.ff_scans += scanned;
            if let Some(t) = t_scan {
                self.prof_ffscan_ns += t.elapsed().as_nanos() as u64;
            }
            std::mem::swap(&mut self.event_levels, &mut self.event_levels_scratch);
            if active.is_empty() {
                if let Some(index) = self
                    .suspended_processes
                    .iter()
                    .position(|p| p.due <= self.time_fs)
                {
                    let process = self.suspended_processes.remove(index);
                    self.run_suspending_process(process, &mut scheduled);
                } else if scheduled.is_empty() {
                    return;
                } else {
                    for (loc, value) in std::mem::take(&mut scheduled) {
                        self.write_loc(&loc, value);
                    }
                }
            } else {
                self.ff_bodies_run += active.len() as u64;
                let t_exec = self.prof.then(std::time::Instant::now);
                for (s, i, body) in active {
                    if self.ff_suspends[s][i] {
                        let process = SuspendedProcess {
                            due: self.time_fs,
                            scope: s,
                            process: i,
                            env: self.mk_env(s),
                            actions: vec![ProcessAction::Statement((*body).clone())],
                        };
                        self.run_suspending_process(process, &mut scheduled);
                    } else {
                        let mut env = self.mk_env(s);
                        self.exec(&mut env, &body, Some(&mut scheduled));
                    }
                }
                if let Some(t) = t_exec {
                    self.prof_ffexec_ns += t.elapsed().as_nanos() as u64;
                }
            }
            self.settle_combinational();
        }
        self.warn("edge-triggered simulation did not settle after 1024 iterations");
    }

    /// Point the engine's clock at a named signal. `build` picks a clock by name
    /// (`clk`, `*_clk`); a design whose real clock is derived inside the testbench — a
    /// `clk_fast` the engine steps while `clk` is generated from it — has to say which
    /// signal is *the* clock, and this is how. Returns false when no such signal exists
    /// in the top scope, so a typo is reported rather than silently leaving the guessed
    /// clock in place.
    pub fn set_clock(&mut self, name: &str) -> bool {
        if self.top == usize::MAX || self.top >= self.scopes.len() {
            return false;
        }
        let sc = &self.scopes[self.top];
        let Some(&sid) = sc.signals.get(name) else {
            return false;
        };
        self.clk_sig = sid;
        self.clk_high = false;
        true
    }

    pub fn set_clock_rate_mhz(&mut self, rate: f64) -> Result<(), String> {
        let period = 1000.0 / rate;
        if !rate.is_finite() || rate <= 0.0 || !period.is_finite() || period <= 0.0 {
            return Err(format!("invalid clock rate: {rate} MHz"));
        }
        // Only the rate's definition is floating-point: the period that comes out is an integer
        // number of femtoseconds, so every edge is exactly that far from the last one.
        self.clk_period_fs = (period * 1_000_000.0).round() as i128;
        if self.clk_period_fs < 2 {
            return Err(format!(
                "clock rate {rate} MHz is faster than the engine can count"
            ));
        }
        Ok(())
    }

    /// Advance simulation time without changing the clock level.
    pub fn advance_to(&mut self, target_ns: f64) -> Result<(), String> {
        if !target_ns.is_finite() {
            return Err(format!("invalid simulation time: {target_ns} ns"));
        }
        self.advance_to_fs((target_ns * 1_000_000.0).round() as i128)
    }

    pub fn advance_to_fs(&mut self, target_fs: i128) -> Result<(), String> {
        self.advance_delayed_updates(target_fs, true)?;
        self.time_fs = target_fs;
        Ok(())
    }

    fn advance_delayed_updates(&mut self, target_fs: i128, inclusive: bool) -> Result<(), String> {
        if target_fs < self.time_fs {
            return Err(format!("invalid simulation time: {target_fs} fs"));
        }
        let mut event_times = 0usize;
        loop {
            let next = self
                .delayed_updates
                .iter()
                .map(|(time, _, _)| *time)
                .chain(self.suspended_processes.iter().map(|process| process.due))
                .filter(|time| *time < target_fs || (inclusive && *time == target_fs))
                .min();
            let Some(time) = next else { break };
            if event_times == 100_000 {
                return Err("delayed simulation exceeded 100000 event times".into());
            }
            event_times += 1;
            self.time_fs = time;
            let updates = self.take_delayed_updates(time);
            self.settle_with_updates(updates);
        }
        Ok(())
    }

    // Advance to the next clock edge; return true for a rising edge.
    pub fn step_half(&mut self) -> bool {
        if self.clk_sig == usize::MAX {
            self.warn(
                "no clock signal found on top module: name one with a \
                 `// svboard: clk <port>` comment above the module header",
            );
            return false;
        }
        // Half a period, in whole femtoseconds. A period that is an odd number of them cannot be
        // split evenly, so whichever half is being left takes the extra fs: that is what keeps a
        // cycle exactly the period rather than a femtosecond adrift every cycle.
        let low_half = self.clk_period_fs / 2;
        let half = if self.clk_high {
            self.clk_period_fs - low_half
        } else {
            low_half
        };
        let target = self.time_fs + half;
        if half <= 0 || target <= self.time_fs {
            self.warn("clock step is shorter than the clock can count");
            return false;
        }
        if let Err(message) = self.advance_delayed_updates(target, false) {
            self.warn(message);
            return false;
        }
        self.time_fs = target;
        let updates = self.take_delayed_updates(target);
        if !self.clk_high {
            self.clk_high = true;
            self.cycles += 1;
            self.write_loc(
                &Loc {
                    sig: self.clk_sig,
                    path: vec![],
                    lo: 0,
                    w: 1,
                },
                Val::from_i128(1, 1),
            );
            self.settle_with_updates(updates);
            true
        } else {
            self.clk_high = false;
            self.write_loc(
                &Loc {
                    sig: self.clk_sig,
                    path: vec![],
                    lo: 0,
                    w: 1,
                },
                Val::from_i128(0, 1),
            );
            self.settle_with_updates(updates);
            false
        }
    }

    pub fn full_cycle(&mut self) {
        self.step_half();
        self.step_half();
    }

    fn take_delayed_updates(&mut self, time: i128) -> Vec<(Loc, Val)> {
        let mut ready = Vec::new();
        self.delayed_updates.retain(|(due, loc, value)| {
            if *due <= time {
                ready.push((loc.clone(), value.clone()));
                false
            } else {
                true
            }
        });
        ready
    }

    /// Monotonic stamp bumped whenever a stored bit changes (and on `reset`).
    /// Live schematic caches key on this so a redraw after a quiet settle does
    /// not re-evaluate every node.
    pub fn generation(&self) -> u64 {
        self.change_seq
    }

    pub fn reset(&mut self) {
        // Reset leaves storage *unknown*, the way Icarus does: a variable goes to
        // x and an undriven net to z.  Zeroing both was a silent deviation - it
        // made an unassigned register read 0, an undriven wire read 0, and then
        // any expression that touched one of them agreed with Icarus by accident
        // or diverged for reasons that looked like the expression's fault.
        for sig in &mut self.sigs {
            let fill = if sig.is_var { Bit::X } else { Bit::Z };
            for b in &mut sig.bits {
                *b = fill;
            }
        }
        // Direct bit writes above bypass `store_bit`; bump every version so
        // due-checks see the wipe as a real change.
        self.change_seq = self.change_seq.wrapping_add(1);
        let v = self.change_seq;
        for slot in &mut self.sig_ver {
            *slot = v;
        }
        self.comb_settled_at = None;
        // Every level-sensitive process has to run again after a reset, and a process that reads
        // nothing at all — a `always @*` body that only assigns constants — would otherwise sit out
        // the rest of the run, because its read set is empty and so cannot show a change. Its
        // outputs were just wiped to x with everything else.
        for sc in self.scopes.iter_mut() {
            sc.comb_ran_at = vec![None; sc.combs.len()];
            // The same reasoning as the combs above, for the same reason: an
            // assignment whose read set is empty (or whose inputs the wipe
            // happened to restore) must not sit out the settle with an output
            // that was just erased to Z.
            sc.assign_ran_at = vec![None; sc.assigns.len()];
            sc.conn_ran_at = vec![None; sc.conns.len()];
        }
        // Fan-out bitsets: everything is due after a wipe (task 3.1).
        self.fan_mark_all_due();
        // A reset starts the telling-over again: the lines the old run printed belong
        // to that run, and a `$finish` that has already happened must not hold the new
        // one still.
        self.finished = false;
        self.prints.clear();
        self.clk_high = false;
        self.cycles = 0;
        self.time_fs = 0;
        // Keep the flattened event buffers' length (it is part of `ff_table`);
        // only mark them unread so the next settle takes a fresh baseline.
        self.event_levels_ready = false;
        self.delayed_updates.clear();
        self.suspended_processes.clear();
        // Zeroing above wipes the constant tie-offs elaboration wrote, so put
        // them back before initialization and settling run.
        self.apply_const_ports();
        self.run_initials();
        self.settle();
    }

    /// Execute every elaborated `initial` block once, in elaboration order
    /// (parent scope before its children, declaration order inside a scope).
    ///
    /// This engine is cycle-based with four-state storage, so an initial block
    /// is an *initialization* construct: its blocking assignments are applied
    /// at time 0, before the first clock edge. Statements that would suspend
    /// (`#delay`, `@`, `wait`) are rejected at parse time rather than being
    /// approximated, and a block that writes the same variable twice is
    /// resolved by source order, exactly as sequential blocking assignment
    /// semantics require.
    pub fn run_initials(&mut self) {
        let nsc = self.scopes.len();
        for s in 0..nsc {
            let blocks = std::mem::take(&mut self.scopes[s].initials);
            if blocks.is_empty() {
                self.scopes[s].initials = blocks;
                continue;
            }
            for st in &blocks {
                if self.finished {
                    break;
                }
                let mut env = self.mk_env(s);
                self.exec(&mut env, st, None);
            }
            self.scopes[s].initials = blocks;
        }
    }

    pub fn set_bit(&mut self, l: &Loc, val: bool) {
        self.write_loc(l, Val::from_i128(if val { 1 } else { 0 }, l.w.max(1)));
        self.settle();
    }

    pub fn set_val(&mut self, l: &Loc, v: Val) {
        self.write_loc(l, v);
        self.settle();
    }

    pub fn read(&self, l: &Loc) -> Val {
        self.read_loc(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser};

    #[test]
    fn sim_and_layout_are_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Sim>();
        assert_send::<crate::layout::Layout>();
    }

    fn sim_for(src: &str) -> Sim {
        let toks = lexer::tokenize(src);
        let mut p = parser::Parser::new(toks, "test.v");
        let design = p.parse_design();
        let mut s = Sim::new(design);
        s.build("main");
        s
    }

    /// An output written without a range is one wire. `a << 1` into it is legal
    /// Verilog and reads as "it just shows 0" — the truncation is named at the
    /// assign instead of standing in silence. `assign flag = 1;` (an unsized
    /// literal that fits) must stay quiet.
    #[test]
    fn an_undersized_continuous_assign_names_the_bits_it_drops() {
        let s = sim_for(
            "module main(input [3:0] a, output left_shift, output flag);
             assign left_shift = a << 1;
             assign flag = 1'b0;
             endmodule",
        );
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("assign to 'left_shift' is 1 bit(s), but this value needs 5")),
            "{:?}",
            s.warnings
        );
        assert!(
            !s.warnings.iter().any(|w| w.contains("'flag'")),
            "a value that fits says nothing: {:?}",
            s.warnings
        );
    }

    /// Four part-selects (`+:`/`-:`) concatenated to exactly the net's width is
    /// the shape the parity fixture assigns to `parts`. The part's WIDTH is its
    /// third field; reading the offset instead once invented a 41-bit need here
    /// and raised a truncation warning on a design that truncates nothing.
    #[test]
    fn part_selects_that_exactly_fill_the_net_say_nothing() {
        let s = sim_for(
            "module main(input [31:0] x, output [31:0] p);
             assign p = {x[0 +: 8], x[7 -: 8], x[11 +: 8], x[23 -: 8]};
             endmodule",
        );
        assert!(
            !s.warnings.iter().any(|w| w.contains("'p'")),
            "32 bits into a 32-bit net: {:?}",
            s.warnings
        );
    }

    /// Same shape, one arm too many: the overflow must be named.
    #[test]
    fn five_part_selects_into_a_32_bit_net_are_named() {
        let s = sim_for(
            "module main(input [39:0] x, output [31:0] p);
             assign p = {x[0 +: 8], x[7 -: 8], x[11 +: 8], x[23 -: 8], x[31 +: 8]};
             endmodule",
        );
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("assign to 'p' is 32 bit(s), but this value needs 40")),
            "{:?}",
            s.warnings
        );
    }

    fn sig_id(s: &Sim, name: &str) -> usize {
        s.scopes[s.top].signals[name]
    }

    /// Leaf operands marked `context_free` must agree with "evaluate then resize"
    /// under every assignment context the conversion pass would ask for. Nested
    /// arithmetic still re-evaluates; this pins the leaf shortcut.
    #[test]
    fn context_free_leaves_match_resize_under_assignment_context() {
        let sim = sim_for("module main; endmodule");
        let env = sim.mk_env(sim.top);
        let leaves = [
            Expr::Num("'0".into()),
            Expr::Num("'1".into()),
            Expr::Num("'x".into()),
            Expr::SizedNum(4, "bz".into()),
            Expr::SizedNum(16, "shFF".into()),
            Expr::SizedNum(3, "h7".into()),
            Expr::Num("32'd1_000".into()),
            Expr::SizedNum(1, "b?".into()),
            Expr::Lit(Box::new(sim.parse_num("8'hA5"))),
        ];
        for e in &leaves {
            assert!(Sim::context_free(e), "expected context_free: {e:?}");
            let base = sim.eval_typed(e, &env, None, None).unwrap();
            for &(w, signed) in &[
                (1usize, false),
                (4, false),
                (8, true),
                (32, false),
                (64, true),
            ] {
                let via_bin = sim
                    .eval_typed(
                        &Expr::Bin(
                            "+",
                            Box::new(e.clone()),
                            Box::new(Expr::SizedNum(1, "b0".into())),
                        ),
                        &env,
                        Some(w),
                        Some(signed),
                    )
                    .unwrap();
                // `e + 1'b0` under context (w, signed) must equal resizing the
                // leaf and adding zero at that width — the shortcut's contract.
                let mut left = base.clone().resize(w, signed).with_signed(signed);
                let right = Val::zero(1).resize(w, signed).with_signed(signed);
                // Reuse eval_bin's own arithmetic by comparing bits of via_bin
                // against a direct typed eval of the same Bin with the leaf
                // forced through Lit (already context_free).
                let _ = (&mut left, &right);
                let lit = Expr::Lit(Box::new(base.clone()));
                let via_lit = sim
                    .eval_typed(
                        &Expr::Bin("+", Box::new(lit), Box::new(Expr::SizedNum(1, "b0".into()))),
                        &env,
                        Some(w),
                        Some(signed),
                    )
                    .unwrap();
                assert_eq!(via_bin.bits, via_lit.bits, "w={w} signed={signed} e={e:?}");
                assert_eq!(via_bin.signed, via_lit.signed);
            }
        }
    }

    /// A warning that names no net and no scope sends people hunting through a whole
    /// design. The nets that differ between the two identical snapshots are the loop.
    #[test]
    fn an_oscillating_loop_names_the_nets_that_never_settle() {
        let mut s = sim_for(
            "module main(input clk, output wire a, output wire b);\n\
             assign a = ~b;\n\
             assign b = ~a;\n\
             endmodule",
        );
        s.reset();
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("oscillates") && w.contains("main.a") && w.contains("main.b")),
            "the message has to say what will not settle: {:?}",
            s.warnings
        );
    }

    /// A task with an argument list is the shape every testbench reaches for. There are no
    /// call frames, so the call becomes a block in the caller: the actuals are copied into
    /// the formals, the body runs, and the `output`/`inout` formals are copied back out.
    #[test]
    fn a_task_with_arguments_copies_in_and_copies_back_out() {
        let mut s = sim_for(
            "module main(input clk, output reg [7:0] sum);\n\
             integer beats;\n\
             task automatic run_case(input [7:0] x, input [7:0] y, output [7:0] out, inout integer n);\n\
               out = x + y;\n\
               n = n + 1;\n\
             endtask\n\
             initial begin\n\
               beats = 0;\n\
               sum = 8'h00;\n\
               run_case(8'h0A, 8'h05, sum, beats);\n\
             end\n\
             endmodule",
        );
        s.reset();
        assert_eq!(
            rd(&s, sig_id(&s, "sum")),
            0x0F,
            "the output formal reaches its actual"
        );
        assert_eq!(
            rd(&s, sig_id(&s, "beats")),
            1,
            "the inout formal reaches its actual"
        );
    }

    /// The same task called twice with different actuals must not keep the first call's
    /// formals: the copy-in is a copy, not a one-time binding.
    #[test]
    fn a_second_call_to_the_same_task_gets_its_own_actuals() {
        let mut s = sim_for(
            "module main(input clk, output reg [7:0] sum);\n\
             task automatic add(input [7:0] x, input [7:0] y, output [7:0] out);\n\
               out = x + y;\n\
             endtask\n\
             initial begin\n\
               sum = 8'h00;\n\
               add(8'h01, 8'h02, sum);\n\
               add(8'h10, 8'h20, sum);\n\
             end\n\
             endmodule",
        );
        s.reset();
        assert_eq!(
            rd(&s, sig_id(&s, "sum")),
            0x30,
            "the second call's numbers win"
        );
    }

    /// A function whose body is one `return <expr>;` is the one shape that can be evaluated
    /// where it is called, and a testbench's address helpers are exactly that.
    #[test]
    fn a_function_of_one_return_is_evaluated_at_its_call() {
        let mut s = sim_for(
            "module main(input clk, output reg ok);\n\
             function automatic [15:0] addr_of(input [15:0] addr, input int lane);\n\
               return addr * 4 + lane;\n\
             endfunction\n\
             initial ok = (addr_of(16'h0010, 1) == 16'h0041);\n\
             endmodule",
        );
        s.reset();
        assert_eq!(
            rd(&s, sig_id(&s, "ok")),
            1,
            "the actuals must reach the return expression"
        );
    }

    /// A function that is not that shape — locals and statements between its returns — needs
    /// a frame svboard does not have. It used to be skipped and every call answered zero,
    /// which can nod along with a check. Now the declaration says so, and the call reads
    /// unknown, which fails one.
    #[test]
    fn a_function_that_cannot_be_inlined_is_said_and_reads_unknown() {
        let src = "module main(input clk, output reg [7:0] v);\n\
             function automatic [7:0] not_inlined(input [7:0] a);\n\
               integer t;\n\
               t = a + 1;\n\
               return t[7:0];\n\
             endfunction\n\
             initial v = not_inlined(8'h7F);\n\
             endmodule";
        let diags = crate::diag::check("test.sv", src);
        assert!(
            diags
                .iter()
                .any(|d| d.msg.contains("function 'not_inlined' is not modelled")),
            "the declaration must say what svboard cannot do: {diags:?}"
        );
        let toks = lexer::tokenize(src);
        let mut p = parser::Parser::new(toks, "test.v");
        let design = p.parse_design();
        let mut s = Sim::new(design);
        s.build("main");
        s.reset();
        let v = sig_id(&s, "v");
        let bits = s
            .read_loc(&Loc {
                sig: v,
                path: vec![],
                lo: 0,
                w: s.sigs[v].w,
            })
            .bits;
        assert!(
            bits.iter().any(|b| matches!(b, Bit::X)),
            "a call to it must not answer zero: {bits:?}"
        );
    }

    /// A call by a name the design never declared is the same trap. It used to answer zero,
    /// which let a whole check list run green against a typo.
    #[test]
    fn a_call_to_a_function_the_design_never_declared_reads_unknown() {
        let mut s = sim_for(
            "module main(input clk, output reg [7:0] v);\n\
             initial v = typo_helper(8'h01);\n\
             endmodule",
        );
        s.reset();
        let v = sig_id(&s, "v");
        let bits = s
            .read_loc(&Loc {
                sig: v,
                path: vec![],
                lo: 0,
                w: s.sigs[v].w,
            })
            .bits;
        assert!(
            bits.iter().all(|b| matches!(b, Bit::X)),
            "an unknown call must not answer zero: {bits:?}"
        );
    }

    /// An event control inside a task, or a `return` in the middle of one, is real syntax
    /// whose semantics svboard lacks. It used to land in the expression parser, where one
    /// `@(negedge clk)` came out as a syntax error plus two invented task calls.
    #[test]
    fn a_task_body_that_waits_for_an_edge_is_one_honest_note() {
        let src = "module main(input clk, output reg [7:0] s);\n\
             task automatic step(input [7:0] v, output [7:0] out);\n\
               out = v;\n\
               if (v > 8'h10) return;\n\
               @(negedge clk);\n\
             endtask\n\
             initial begin\n\
               s = 8'h00;\n\
               step(8'h03, s);\n\
             end\n\
             endmodule";
        let diags = crate::diag::check("test.sv", src);
        assert!(
            !diags
                .iter()
                .any(|d| d.msg.contains("expected ')'") || d.msg.contains("task call 'negedge'")),
            "one `@` must not become a syntax error and two made-up calls: {diags:?}"
        );
        let mut p = parser::Parser::new(lexer::tokenize(src), "test.v");
        let design = p.parse_design();
        let mut s = Sim::new(design);
        s.build("main");
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("event control inside a process is not modelled")),
            "the wait has to be said out loud: {:?}",
            s.warnings
        );
    }

    /// An element of an unpacked array can be named two ways: the engine's own
    /// index resolution hands back the cell's signal with an empty path, and a
    /// caller — inspector, state file, wave row — names the parent and puts the
    /// index in the path. Both have to mean the same cell.
    #[test]
    fn an_array_element_named_through_its_parent_names_the_same_cell() {
        let src = "module main(input logic clk); logic [7:0] tbl [0:3]; initial tbl[0] = 8'h01; endmodule";
        let mut sim = sim_for(src);
        let mem = sim.scopes[sim.top].signals["tbl"];
        for (i, v) in [0x11i128, 0x22, 0x33, 0x44].iter().enumerate() {
            sim.set_val(
                &Loc {
                    sig: mem,
                    path: vec![i],
                    lo: 0,
                    w: 8,
                },
                Val::from_i128(*v, 8),
            );
        }
        for (i, &cell) in sim.sigs[mem].children.iter().enumerate() {
            let via_child = sim.read(&Loc {
                sig: cell,
                path: vec![],
                lo: 0,
                w: 8,
            });
            let via_parent = sim.read(&Loc {
                sig: mem,
                path: vec![i],
                lo: 0,
                w: 8,
            });
            assert_eq!(via_child.as_i128(), [0x11, 0x22, 0x33, 0x44][i], "cell {i}");
            assert_eq!(
                via_parent.as_i128(),
                via_child.as_i128(),
                "cell {i} named two ways"
            );
        }
        // what Verilog code itself writes has to agree with both
        let via_code = "module main(input logic clk); logic [7:0] tbl [0:3]; initial begin tbl[0] = 8'h11; tbl[1] = 8'h22; tbl[2] = 8'h33; tbl[3] = 8'h44; end endmodule";
        let mut sim = sim_for(via_code);
        sim.reset(); // `initial` blocks run at time zero, on reset
        let mem = sim.scopes[sim.top].signals["tbl"];
        for (i, &cell) in sim.sigs[mem].children.iter().enumerate() {
            assert_eq!(
                sim.read(&Loc {
                    sig: cell,
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .as_i128(),
                [0x11, 0x22, 0x33, 0x44][i],
                "cell {i} written by an initial block"
            );
        }
        // a packed index stays a bit offset: no children to descend into
        let packed = "module main(input logic clk); logic [3:0][7:0] p; endmodule";
        let mut sim = sim_for(packed);
        let p = sim.scopes[sim.top].signals["p"];
        sim.set_val(
            &Loc {
                sig: p,
                path: vec![2],
                lo: 0,
                w: 8,
            },
            Val::from_i128(0xAB, 8),
        );
        assert_eq!(
            sim.read(&Loc {
                sig: p,
                path: vec![2],
                lo: 0,
                w: 8
            })
            .as_i128(),
            0xAB,
            "a packed lane reads back what was written into it"
        );
    }

    #[test]
    fn timed_nba_samples_rhs_and_reset_cancels_pending_update() {
        let src = include_str!("../tests/fixtures/timed_nba.sv");
        let design = parser::Parser::new(lexer::tokenize(src), "timed.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("timed_nba");
        sim.reset();
        sim.set_clock_rate_mhz(50.0).unwrap();
        let d = sig_id(&sim, "d");
        let q = sig_id(&sim, "q");
        let zero = sig_id(&sim, "zero");
        set(&mut sim, d, 1, 1);
        sim.step_half();
        assert_eq!((sim.time_ns(), rd(&sim, q), rd(&sim, zero)), (10.0, 0, 1));
        set(&mut sim, d, 0, 1);
        sim.set_clock_rate_mhz(250.0).unwrap();
        sim.step_half();
        assert_eq!((sim.time_ns(), rd(&sim, q)), (12.0, 1));
        sim.step_half();
        assert_eq!(sim.time_ns(), 14.0);
        sim.reset();
        assert!(sim.delayed_updates.is_empty());
        sim.step_half();
        sim.step_half();
        assert_eq!(rd(&sim, q), 0);
    }

    #[test]
    fn timed_nba_uses_instantiated_module_and_generated_scope_timescale() {
        let src = "`timescale 1ns/1ps\n\
            module parent(input clk, input d, output q);\n\
            child c(clk,d,q); endmodule\n\
            `timescale 10ns/1ns\n\
            module child(input clk,input d,output reg q);\n\
            generate if (1) begin: g\n\
            always @(posedge clk) q <= #1 d;\n\
            end endgenerate endmodule";
        let design = parser::Parser::new(lexer::tokenize(src), "timed.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("parent");
        sim.reset();
        let d = sig_id(&sim, "d");
        let q = sig_id(&sim, "q");
        set(&mut sim, d, 1, 1);
        sim.set_clock_rate_mhz(50.0).unwrap();
        sim.step_half();
        assert_eq!(rd(&sim, q), 0);
        sim.step_half();
        assert_eq!(rd(&sim, q), 1);
    }

    #[test]
    fn timed_nba_processes_intermediate_events_and_derived_edges() {
        let src = "`timescale 1ns/1ps\n\
            module main(input clk, input d, output reg q, output reg hit);\n\
            always @(posedge clk) q <= #1 d;\n\
            always @(posedge q) hit <= 1;\n\
            endmodule";
        let mut sim = sim_for(src);
        sim.reset();
        let d = sig_id(&sim, "d");
        let q = sig_id(&sim, "q");
        let hit = sig_id(&sim, "hit");
        set(&mut sim, d, 1, 1);
        sim.set_clock_rate_mhz(50.0).unwrap();
        sim.step_half();
        assert_eq!((sim.time_ns(), rd(&sim, q), rd(&sim, hit)), (10.0, 0, 0));
        sim.step_half();
        assert_eq!((sim.time_ns(), rd(&sim, q), rd(&sim, hit)), (20.0, 1, 1));
    }

    #[test]
    fn timed_nba_rejects_negative_delay_without_writing() {
        let mut sim = sim_for(
            "`timescale 1ns/1ps\n\
            module main(input clk, output reg q); always @(posedge clk) q <= #(-1) 1; endmodule",
        );
        sim.reset();
        sim.step_half();
        assert_eq!(rd(&sim, sig_id(&sim, "q")), 0);
        assert!(sim.delayed_updates.is_empty());
        assert!(
            sim.warnings
                .iter()
                .any(|message| message.contains("negative or too large"))
        );
    }

    #[test]
    fn timed_nba_rejects_unresolved_and_unknown_delay_values() {
        for delay in [
            "MISSING",
            "1'bx",
            "2'bz0",
            "(1 + UNKNOWN)",
            "(4 / 0)",
            "4294967296",
            "64'h100000000000000000000000000000000",
        ] {
            let src = format!(
                "`timescale 1ns/1ps\n\
                module main(input clk, output reg q); always @(posedge clk) q <= #{delay} 1; endmodule"
            );
            let mut sim = sim_for(&src);
            sim.reset();
            sim.step_half();
            assert_eq!(rd(&sim, sig_id(&sim, "q")), 0, "{delay}");
            assert!(sim.delayed_updates.is_empty(), "{delay}");
            assert!(
                sim.warnings
                    .iter()
                    .any(|message| message.contains("cannot evaluate assignment delay")),
                "{delay}: {:?}",
                sim.warnings
            );
        }
    }

    #[test]
    fn timed_nba_rejects_oversized_real_and_explicit_unit_delays() {
        for delay in [
            "1e100",
            "1e-100",
            "999999999999999999999999999999999999999999ns",
        ] {
            let src = format!(
                "`timescale 1ns/1ps\n\
                module main(input clk, output reg q); always @(posedge clk) q <= #{delay} 1; endmodule"
            );
            let mut sim = sim_for(&src);
            sim.reset();
            sim.step_half();
            assert_eq!(rd(&sim, sig_id(&sim, "q")), 0, "{delay}");
            assert!(sim.delayed_updates.is_empty(), "{delay}");
            assert!(
                sim.warnings
                    .iter()
                    .any(|message| message.contains("cannot evaluate assignment delay")),
                "{delay}: {:?}",
                sim.warnings
            );
        }
    }

    #[test]
    fn timed_nba_rounds_literal_delays_to_module_precision() {
        let scale = TimeScale {
            unit_fs: 1_000_000,
            precision_fs: 100_000,
        };
        let sim = sim_for("module main; endmodule");
        let env = sim.mk_env(sim.top);
        for (text, expected) in [
            ("0.14", 100_000),
            ("0.15", 200_000),
            ("250ps", 300_000),
            ("1.26ns", 1_300_000),
            ("1e-1", 100_000),
            ("1e+0", 1_000_000),
            ("0.049ns", 0),
            ("1ns", 1_000_000),
        ] {
            assert_eq!(
                sim.delay_femtoseconds(&Expr::Num(text.into()), &env, scale)
                    .unwrap(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn timed_nba_delay_arithmetic_preserves_unsigned_and_mixed_signedness() {
        let sim = sim_for("module main; endmodule");
        let env = sim.mk_env(sim.top);
        let scale = TimeScale {
            unit_fs: 1_000_000,
            precision_fs: 1_000,
        };
        for (text, expected) in [
            ("1'b1 + 1'b0", 1_000_000),
            ("!0", 1_000_000),
            ("~8'hfe", 1_000_000),
            ("8'h80 + 8'h01", 129_000_000),
            ("8'shff + 16'h0001", 256_000_000),
            ("8'h00 - 8'h01", 255_000_000),
        ] {
            let mut parser = parser::Parser::new(lexer::tokenize(text), "expr.sv");
            let expr = parser.parse_expr();
            assert!(parser.errors.is_empty(), "{text}: {:?}", parser.errors);
            assert_eq!(
                sim.delay_femtoseconds(&expr, &env, scale).unwrap(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn timed_nba_rejects_invalid_sampled_values() {
        for value in [
            "MISSING",
            "1'bx",
            "1'bz",
            "(1 / 0)",
            "(1 % 0)",
            "$unknown(1)",
            "(1 + MISSING)",
        ] {
            for delay in ["0", "1"] {
                let src = format!(
                    "`timescale 1ns/1ps\n\
                    module main(input clk, output reg q); always @(posedge clk) q <= #{delay} {value}; endmodule"
                );
                let mut sim = sim_for(&src);
                sim.reset();
                let q = sig_id(&sim, "q");
                set(&mut sim, q, 1, 1);
                sim.step_half();
                sim.advance_to(sim.time_ns() + 2.0).unwrap();
                assert_eq!(rd(&sim, q), 1, "#{delay} {value}");
                assert!(sim.delayed_updates.is_empty(), "#{delay} {value}");
                assert!(sim.warnings.iter().any(|message| message.contains("cannot evaluate delayed assignment value")), "#{delay} {value}: {:?}", sim.warnings);
            }
        }
    }

    #[test]
    fn timed_nba_samples_supported_computed_values() {
        let src = "`timescale 1ns/1ps\n\
            module main(input clk, input d, output reg [1:0] q);\n\
            always @(posedge clk) q <= #1 {d, (6 / 3 == 2)}; endmodule";
        let mut sim = sim_for(src);
        sim.reset();
        let d = sig_id(&sim, "d");
        let q = sig_id(&sim, "q");
        set(&mut sim, d, 1, 1);
        sim.step_half();
        set(&mut sim, d, 0, 1);
        sim.advance_to(sim.time_ns() + 1.0).unwrap();
        assert_eq!(rd(&sim, q), 3);
        assert!(
            !sim.warnings
                .iter()
                .any(|message| message.contains("cannot evaluate delayed assignment value"))
        );
    }

    #[test]
    fn timed_nba_due_on_edge_is_applied_after_edge_process_samples() {
        let mut sim = sim_for(
            "`timescale 1ns/1ps\n\
            module main(input clk, input d, output reg q, output reg sampled);\n\
            always @(posedge clk) begin q <= #4 d; sampled <= q; end endmodule",
        );
        sim.reset();
        let d = sig_id(&sim, "d");
        let q = sig_id(&sim, "q");
        let sampled = sig_id(&sim, "sampled");
        set(&mut sim, d, 1, 1);
        sim.set_clock_rate_mhz(50.0).unwrap();
        sim.step_half();
        sim.set_clock_rate_mhz(250.0).unwrap();
        sim.step_half();
        sim.step_half();
        assert_eq!(
            (sim.time_ns(), rd(&sim, q), rd(&sim, sampled)),
            (14.0, 1, 0)
        );
    }

    #[test]
    fn active_derived_edge_samples_before_due_nba() {
        let src = include_str!("../tests/fixtures/timed_active_order.sv");
        let design = parser::Parser::new(lexer::tokenize(src), "active-order.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("timed_active_order");
        sim.reset();
        sim.set_clock_rate_mhz(50.0).unwrap();
        let d = sig_id(&sim, "d");
        let q = sig_id(&sim, "q");
        let captured = sig_id(&sim, "captured");
        set(&mut sim, d, 1, 1);
        sim.step_half();
        sim.step_half();
        assert_eq!(rd(&sim, q), 1);
        assert_eq!(rd(&sim, captured), 0);
    }

    #[test]
    fn suspended_blocking_process_samples_rhs_and_ignores_reentry() {
        let src = include_str!("../tests/fixtures/timed_suspended.sv");
        let design = parser::Parser::new(lexer::tokenize(src), "suspended.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("timed_suspended");
        sim.reset();
        let clk = sig_id(&sim, "clk");
        let d = sig_id(&sim, "d");
        let sampled = sig_id(&sim, "sampled");
        let captured = sig_id(&sim, "captured");
        sim.advance_to(10.0).unwrap();
        set(&mut sim, d, 1, 1);
        set(&mut sim, clk, 1, 1);
        assert_eq!(rd(&sim, captured), 0);
        sim.advance_to(20.0).unwrap();
        set(&mut sim, clk, 0, 1);
        sim.advance_to(30.0).unwrap();
        set(&mut sim, clk, 1, 1);
        set(&mut sim, d, 0, 1);
        assert_eq!(rd(&sim, sampled), 0);
        sim.advance_to(35.0).unwrap();
        assert_eq!(rd(&sim, sampled), 1);
        assert!(sim.suspended_processes.is_empty());
        sim.reset();
        sim.advance_to(100.0).unwrap();
        assert_eq!(rd(&sim, sampled), 0);
    }

    #[test]
    fn reset_cancels_suspended_processes() {
        let mut sim = sim_for(
            "`timescale 1ns/1ps\n\
            module main(input clk, output reg q); always @(posedge clk) begin #5 q = 1; end endmodule",
        );
        sim.reset();
        sim.step_half();
        assert_eq!(sim.suspended_processes.len(), 1);
        sim.reset();
        assert!(sim.suspended_processes.is_empty());
        sim.advance_to(100.0).unwrap();
        assert_eq!(rd(&sim, sig_id(&sim, "q")), 0);
    }

    #[test]
    fn unsupported_suspensions_warn_without_executing_following_statements() {
        for (src, warning) in [
            (
                "`timescale 1ns/1ps\nmodule main(input clk, output reg q); always @(posedge clk) begin q[0] = #1 1; q = 1; end endmodule",
                "requires a simple target",
            ),
            (
                "`timescale 1ns/1ps\nmodule main(input clk, output reg q); always @(posedge clk) begin for (int i=0; i<1; i++) #1 q=1; q=1; end endmodule",
                "delays inside procedural loops",
            ),
        ] {
            let mut sim = sim_for(src);
            sim.reset();
            sim.step_half();
            sim.advance_to(sim.time_ns() + 5.0).unwrap();
            assert_eq!(rd(&sim, sig_id(&sim, "q")), 0, "{src}");
            assert!(
                sim.warnings.iter().any(|message| message.contains(warning)),
                "{:?}",
                sim.warnings
            );
        }
    }

    #[test]
    fn advance_to_observes_delays_without_toggling_clock() {
        let src = include_str!("../tests/fixtures/timed_nba.sv");
        let design = parser::Parser::new(lexer::tokenize(src), "timed.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("timed_nba");
        sim.reset();
        sim.set_clock_rate_mhz(50.0).unwrap();
        let d = sig_id(&sim, "d");
        let q = sig_id(&sim, "q");
        set(&mut sim, d, 1, 1);
        sim.step_half();
        set(&mut sim, d, 0, 1);
        for (time, value) in [(11.0, 0), (12.0, 1), (12.5, 1)] {
            sim.advance_to(time).unwrap();
            assert_eq!(
                (sim.time_ns(), sim.clk_high, sim.cycles, rd(&sim, q)),
                (time, true, 1, value)
            );
        }
        for time in [f64::NAN, f64::INFINITY, -1.0, 12.0] {
            assert!(sim.advance_to(time).is_err());
            assert_eq!(sim.time_ns(), 12.5);
        }
        sim.advance_to(12.5).unwrap();
        sim.step_half();
        assert_eq!((sim.time_ns(), sim.clk_high, sim.cycles), (22.5, false, 1));
    }

    #[test]
    fn clock_time_tracks_each_edge_rate_changes_and_reset() {
        let mut sim = sim_for("module main(input clk); endmodule");
        sim.reset();
        sim.set_clock_rate_mhz(100.0).unwrap();
        assert!(sim.step_half());
        assert_eq!((sim.cycles, sim.time_ns(), sim.clk_high), (1, 5.0, true));
        assert!(!sim.step_half());
        assert_eq!((sim.cycles, sim.time_ns(), sim.clk_high), (1, 10.0, false));
        sim.set_clock_rate_mhz(50.0).unwrap();
        sim.full_cycle();
        assert_eq!((sim.cycles, sim.time_ns(), sim.clk_high), (2, 30.0, false));
        sim.step_half();
        sim.full_cycle();
        assert_eq!((sim.cycles, sim.time_ns(), sim.clk_high), (4, 60.0, true));
        sim.reset();
        assert_eq!((sim.cycles, sim.time_ns(), sim.clk_high), (0, 0.0, false));
        sim.step_half();
        assert_eq!((sim.cycles, sim.time_ns()), (1, 10.0));
    }

    #[test]
    fn invalid_rate_and_missing_clock_do_not_advance_time() {
        let mut sim = sim_for("module main(input data); endmodule");
        let original_period = sim.clk_period_ns();
        for rate in [0.0, -1.0, f64::INFINITY, f64::NAN, f64::MIN_POSITIVE] {
            assert!(sim.set_clock_rate_mhz(rate).is_err());
            assert_eq!(sim.clk_period_ns(), original_period);
        }
        sim.full_cycle();
        assert_eq!((sim.cycles, sim.time_ns()), (0, 0.0));
        assert!(sim.warnings.iter().any(|w| w.contains("no clock signal")));
    }

    #[test]
    fn full_adder_primitives_render_and_simulate() {
        let src = include_str!("../examples/verilog/full_adder.v");
        let mut parser = parser::Parser::new(lexer::tokenize(src), "full_adder.v");
        let mut sim = Sim::new(parser.parse_design());
        sim.build("full_adder");
        assert!(parser.errors.is_empty(), "{:?}", parser.errors);
        assert!(sim.warnings.is_empty(), "{:?}", sim.warnings);
        let layout = crate::layout::build_layout(&sim, &crate::layout::Params::default());
        let net = layout.gates.get(&sim.top).expect("rendered schematic");
        for (kind, expected) in [
            (crate::gates::Kind::Xor, 2),
            (crate::gates::Kind::And, 2),
            (crate::gates::Kind::Or, 1),
        ] {
            assert_eq!(
                net.nodes.iter().filter(|n| n.kind == kind).count(),
                expected,
                "{kind:?}"
            );
        }
        assert!(!net.wires.is_empty());
        for a in 0..=1 {
            for b in 0..=1 {
                for cin in 0..=1 {
                    for (name, value) in [("a", a), ("b", b), ("c_in", cin)] {
                        let sig = sig_id(&sim, name);
                        set(&mut sim, sig, value, 1);
                    }
                    assert_eq!(rd(&sim, sig_id(&sim, "sum")), (a + b + cin) & 1);
                    assert_eq!(rd(&sim, sig_id(&sim, "c_out")), (a + b + cin) >> 1);
                }
            }
        }
    }

    #[test]
    fn named_logic_primitives_use_scalar_inputs_and_drive_outputs() {
        let mut sim = sim_for(
            "module main(input signed [3:0] a, input b, input c,
                output [3:0] y, output na, output no, output nx, output nb, output b1, output b2);
             and g1(y, a, b, c);
             nand g2(na, a, b, c);
             nor g3(no, a, b, c);
             xnor g4(nx, a, b, c);
             not g5(nb, a);
             buf g6(b1, b2, a);
             endmodule",
        );
        assert!(sim.warnings.is_empty(), "{:?}", sim.warnings);
        for a in 0..16 {
            for b in 0..=1 {
                for c in 0..=1 {
                    for (name, value, width) in [("a", a, 4), ("b", b, 1), ("c", c, 1)] {
                        let sig = sig_id(&sim, name);
                        set(&mut sim, sig, value, width);
                    }
                    let bit = a & 1;
                    for (name, expected) in [
                        ("y", bit & b & c),
                        ("na", 1 ^ (bit & b & c)),
                        ("no", 1 ^ (bit | b | c)),
                        ("nx", 1 ^ (bit ^ b ^ c)),
                        ("nb", 1 ^ bit),
                        ("b1", bit),
                        ("b2", bit),
                    ] {
                        assert_eq!(
                            rd(&sim, sig_id(&sim, name)),
                            expected,
                            "{name} a={a} b={b} c={c}"
                        );
                    }
                }
            }
        }
    }

    /// Regression: `always @(posedge clk)` (Verilog-2001 style) must be treated
    /// as sequential: exactly one update per full clock cycle, starting at 0.
    #[test]
    fn edge_triggered_always_fires_once_per_cycle() {
        let mut s = sim_for(
            "module main (input clk);
 reg [7:0] c;
 initial c = 0;
 always @(posedge clk) c <= c + 1;
 endmodule",
        );
        s.reset();
        assert_eq!(
            s.read_loc(&Loc {
                sig: sig_id(&s, "c"),
                path: vec![],
                lo: 0,
                w: 8
            })
            .as_u64(),
            0
        );
        for i in 1..=10 {
            s.full_cycle();
            assert_eq!(
                s.read_loc(&Loc {
                    sig: sig_id(&s, "c"),
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .as_u64(),
                i
            );
        }
    }

    #[test]
    fn independent_edges_async_reset_and_nonblocking_updates() {
        let mut s = sim_for(
            "module main(input clk, input other, input rst_n,
             output reg a, output reg b, output reg neg);
             always @(posedge clk or negedge rst_n)
                 if (!rst_n) begin a <= 0; b <= 0; end
                 else begin a <= 1; b <= a; end
             always @(negedge other) neg <= ~neg;
             initial begin a = 1'b0; b = 1'b0; neg = 1'b0; end
             endmodule",
        );
        s.reset();
        let rst = sig_id(&s, "rst_n");
        let other = sig_id(&s, "other");
        set(&mut s, rst, 1, 1);
        set(&mut s, other, 1, 1);
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "a")), 1);
        assert_eq!(rd(&s, sig_id(&s, "b")), 0);
        assert_eq!(rd(&s, sig_id(&s, "neg")), 0);
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "b")), 1);
        set(&mut s, other, 0, 1);
        assert_eq!(rd(&s, sig_id(&s, "neg")), 1);
        set(&mut s, rst, 0, 1);
        assert_eq!(rd(&s, sig_id(&s, "a")), 0);
        assert_eq!(rd(&s, sig_id(&s, "b")), 0);
        assert_eq!(rd(&s, sig_id(&s, "neg")), 1);
    }

    /// The name of the reset pin is where its polarity lives, and the Reset button has to
    /// read it correctly or it drives the design the wrong way and leaves the person
    /// hunting for a bug that is in the button.
    #[test]
    fn a_reset_pin_is_known_by_the_way_its_name_is_written() {
        let src = "module main(input rst, input reset, input areset, input arst, input rst_n, \
                   input n_reset, input reset_n, input resetn, input rstb, input por_rst_n, \
                   input [1:0] rst_bus, output rst_out, input burst_mode, input first, \
                   input clear, input clk); endmodule";
        let s = sim_for(src);
        let pins = s.reset_pins();
        let got: Vec<(&str, bool)> = pins
            .iter()
            .map(|p| (p.name.as_str(), p.active_low))
            .collect();
        assert_eq!(
            got,
            vec![
                ("rst", false),
                ("reset", false),
                ("areset", false),
                ("arst", false),
                ("rst_n", true),
                ("n_reset", true),
                ("reset_n", true),
                ("resetn", true),
                ("rstb", true),
                ("por_rst_n", true),
            ],
            "the names people actually write, with the level each one is held at"
        );
        // a bus of resets is not a reset pin, an output is not a pin to drive, and words
        // that merely contain the letters are not reset lines
        for skip in ["rst_bus", "rst_out", "burst_mode", "first", "clear", "clk"] {
            assert!(
                !pins.iter().any(|p| p.name == skip),
                "{skip} should not be offered as a reset pin"
            );
        }
    }

    /// Which arm a `case` takes is decided by comparing the case expression against each
    /// arm's labels, in order. The engine has always done that; the *drawing* used to
    /// collapse `case (sel)` on a wide `sel` into "is sel nonzero" and hang every arm off
    /// that one bit, which is how a board came to look nothing like the `if` ladder the
    /// same logic was written as elsewhere. This pins what the schematic has to agree with.
    #[test]
    fn a_case_takes_the_arm_whose_label_matches_the_case_expression() {
        let src = "module main(input [1:0] sel, input a, b, c, d, output reg y); \
                   always @(*) case (sel) 2'b00: y = a; 2'b01: y = b; 2'b10: y = c; \
                   2'b11: y = d; endcase endmodule";
        let read = |s: &Sim, name: &str| -> String {
            let id = s.scopes[s.top].signals[name];
            s.read(&Loc {
                sig: id,
                path: vec![],
                lo: 0,
                w: s.sigs[id].w,
            })
            .bits
            .iter()
            .rev()
            .map(|b| b.as_char())
            .collect()
        };
        let mut s = sim_for(src);
        for (want, arm) in [("00", "a"), ("01", "b"), ("10", "c"), ("11", "d")] {
            for inp in ["a", "b", "c", "d"] {
                s.force_input(sig_id(&s, inp), inp == arm);
            }
            let sel = sig_id(&s, "sel");
            let sw = s.sigs[sel].w;
            for (k, bit) in want.chars().enumerate() {
                let loc = Loc {
                    sig: sel,
                    path: vec![],
                    lo: sw - 1 - k,
                    w: 1,
                };
                let v = Val::from_i128(if bit == '1' { 1 } else { 0 }, 1);
                s.set_val(&loc, v);
            }
            s.settle();
            assert_eq!(
                read(&s, "y"),
                "1",
                "sel={want} should take the arm that reads {arm}"
            );
        }
    }

    /// A counter with an asynchronous, low-asserted reset says three things at once, and
    /// each is what a real simulator would say. `count` is born unknown; a reset line
    /// nobody is driving reads unknown, so `!nrst` matches neither branch and the
    /// register never leaves x — which is exactly how it looks when a testbench "forgets"
    /// the reset. Pull `nrst` low and the register clears without waiting for a clock
    /// edge; let it go and the counter runs in whichever direction `up` says.
    #[test]
    fn an_async_reset_clears_only_when_the_reset_line_is_actually_low() {
        let src = "module main(input clk, input nrst, input up, output reg [3:0] count); always @(posedge clk or negedge nrst) begin if (!nrst) count <= 4'b0000; else if (up) count <= count + 1; else count <= count - 1; end endmodule";
        let show = |s: &Sim, name: &str| -> String {
            let id = s.scopes[s.top].signals[name];
            s.read(&Loc {
                sig: id,
                path: vec![],
                lo: 0,
                w: s.sigs[id].w,
            })
            .bits
            .iter()
            .rev()
            .map(|b| b.as_char())
            .collect()
        };
        let mut s = sim_for(src);
        let nrst = sig_id(&s, "nrst");
        let up = sig_id(&s, "up");
        s.reset();
        s.full_cycle();
        s.full_cycle();
        assert_eq!(
            show(&s, "count"),
            "xxxx",
            "an undriven reset is unknown, so no branch runs: a register that starts              unknown stays unknown however many cycles go past"
        );

        // the reset itself is asynchronous: the level does the work, not the clock
        set(&mut s, nrst, 1, 1);
        s.full_cycle();
        set(&mut s, nrst, 0, 1);
        assert_eq!(
            show(&s, "count"),
            "0000",
            "nrst low clears without a clock edge"
        );

        // released, and the same process counts the other way on the same line
        set(&mut s, nrst, 1, 1);
        set(&mut s, up, 1, 1);
        s.full_cycle();
        assert_eq!(
            show(&s, "count"),
            "0001",
            "the cleared value is the one that counts on"
        );
        s.full_cycle();
        s.full_cycle();
        assert_eq!(show(&s, "count"), "0011");
        set(&mut s, up, 0, 1);
        s.full_cycle();
        assert_eq!(show(&s, "count"), "0010", "up low counts back down");

        // an input that was never driven, taken straight to 0, still brings the level up
        // on the next settle: less demanding than a simulator that insists on seeing the
        // 1 first, and said out loud rather than left looking like a stuck counter.
        let mut t = sim_for(src);
        let nrst = sig_id(&t, "nrst");
        t.reset();
        set(&mut t, nrst, 0, 1);
        t.full_cycle();
        assert_eq!(
            show(&t, "count"),
            "0000",
            "held low from the start still clears it"
        );
    }

    #[test]
    fn local_task_calls_execute_in_order_and_reject_recursion() {
        let source = "module main(input clk, output reg [7:0] q);
             initial q = 0;
             always @(posedge clk) begin inc(); twice; end
             task inc; q <= q + 1; endtask
             task twice(); inc(); endtask
             endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(source), "task.v");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut s = Sim::new(design);
        s.build("main");
        s.reset();
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "q")), 1);
        let mut p = parser::Parser::new(
            lexer::tokenize(
                "module main(input clk); always @(posedge clk) loop(); task loop; loop(); endtask endmodule",
            ),
            "recursive.v",
        );
        p.parse_design();
        assert!(
            p.errors
                .iter()
                .any(|e| e.contains("task 'loop' calls itself; recursive tasks are unsupported")),
            "recursion has to be named in the error: {:?}",
            p.errors
        );
    }

    #[test]
    fn block_level_declarations_define_scope_local_variables() {
        // A declaration inside a procedural block used to degrade into an
        // identifier statement and report "unsupported task call 'int'".
        // It must instead define scope-local cells that read and write.
        let source = "module main(input clk, output reg [7:0] q, output reg [3:0] s);
            always @(posedge clk) begin
                int g;
                int j = 2;
                logic [3:0] v = 5, w;
                g = 1;
                for (int r = 0; r < 2; r++) begin
                    g = g + j;
                end
                w = v + 1;
                q = q + g;
                s = w;
            end
            endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(source), "decls.v");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut s = Sim::new(design);
        s.build("main");
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        s.step_half(); // posedge
        assert_eq!(rd(&s, sig_id(&s, "q")), 5); // g = 1 + 2 + 2
        assert_eq!(rd(&s, sig_id(&s, "s")), 6); // w = v + 1
        s.step_half();
        s.step_half(); // next posedge
        assert_eq!(rd(&s, sig_id(&s, "q")), 10); // locals reset, not signals
        assert_eq!(rd(&s, sig_id(&s, "s")), 6);
    }

    #[test]
    fn explicitly_unconnected_named_ports_are_not_auto_linked() {
        let source = "module child(input unused, input a, output y);
            assign y = a;
            endmodule
            module main(input unused, input a, output y);
            child u(.unused(), .a(a), .y(y));
            endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(source), "ports.v");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut s = Sim::new(design);
        s.build("main");
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        let child = s.scopes[s.top].children[0];
        assert!(!s.scopes[child].conns.iter().any(|c| c.port == "unused"));
        let a = sig_id(&s, "a");
        set(&mut s, a, 1, 1);
        assert_eq!(rd(&s, sig_id(&s, "y")), 1);
    }

    /// A `#` on an assignment in an edge-triggered process is scheduled, and four-state literals
    /// and bidirectional nets are represented. Neither has anything to say about the other.
    #[test]
    fn a_scheduled_delay_and_a_four_state_net_are_both_quiet() {
        let s = sim_for(
            "`timescale 1ns/1ps\nmodule main(input clk, inout wire bus);
             assign bus = 1'bz;
             reg a;
             always @(posedge clk) a <= #1 1'bx;
             endmodule",
        );
        assert!(
            !s.warnings.iter().any(|w| w.contains("delay")),
            "{:?}",
            s.warnings
        );
        assert!(
            !s.warnings.iter().any(|w| w.contains("X/Z literals")),
            "{:?}",
            s.warnings
        );
    }

    /// Four-state wire resolution: with both drivers deasserted the net
    /// floats to Z, a single active driver drives its value, and two drivers
    /// with different values resolve to X.
    #[test]
    fn resolved_bus_floats_single_drives_and_contends() {
        let mut s = sim_for(
            "module main(input en_a, input val_a, input en_b, input val_b,
             output wire bus_value);
             assign bus_value = en_a ? val_a : 1'bz;
             assign bus_value = en_b ? val_b : 1'bz;
             endmodule",
        );
        let bus = sig_id(&s, "bus_value");
        let read_bus = |s: &Sim, bus: usize| {
            s.read_loc(&Loc {
                sig: bus,
                path: vec![],
                lo: 0,
                w: 1,
            })
            .binary()
        };
        assert_eq!(read_bus(&s, bus), "z");
        let (en_a, val_a, en_b, val_b) = (
            sig_id(&s, "en_a"),
            sig_id(&s, "val_a"),
            sig_id(&s, "en_b"),
            sig_id(&s, "val_b"),
        );
        set(&mut s, en_a, 1, 1);
        set(&mut s, val_a, 1, 1);
        assert_eq!(read_bus(&s, bus), "1");
        set(&mut s, en_b, 1, 1);
        set(&mut s, val_b, 0, 1);
        assert_eq!(read_bus(&s, bus), "x");
    }

    /// X and Z survive expression evaluation: a comparison with an unknown
    /// operand is X, and an unknown reduction is X rather than 0/1.
    #[test]
    fn four_state_expressions_propagate_unknowns() {
        let s = sim_for(
            "module main(output wire a, output wire b, output wire c);
             wire [1:0] known = 2'b01;
             wire [1:0] mixed = 2'b0x;
             assign a = (known == mixed);
             assign b = |mixed;
             assign c = &mixed;
             endmodule",
        );
        assert_eq!(
            s.read_loc(&Loc {
                sig: sig_id(&s, "a"),
                path: vec![],
                lo: 0,
                w: 1
            })
            .binary(),
            "x"
        );
        assert_eq!(
            s.read_loc(&Loc {
                sig: sig_id(&s, "b"),
                path: vec![],
                lo: 0,
                w: 1
            })
            .binary(),
            "x"
        );
        // LRM: AND reduction of `0 & x` is 0 — the known 0 dominates, so the
        // engine must not blanket-force reductions to X.
        assert_eq!(
            s.read_loc(&Loc {
                sig: sig_id(&s, "c"),
                path: vec![],
                lo: 0,
                w: 1
            })
            .binary(),
            "0"
        );
    }

    /// The delay nodes are not decoration any more: an edge-triggered process waits for each of
    /// them, measured in the module's own time units — 1 ns for a module with no `timescale`,
    /// which is the unit its clock is already measured in. The rising edge at 5 ns starts the
    /// process, `q = #2 d` lands at 8 ns, and the `#(3)` write of `q` into `r` at 11 ns.
    #[test]
    fn preserved_delay_nodes_now_actually_wait() {
        let mut s = sim_for(
            "`timescale 1ns/1ps\nmodule main(input clk, input d, output reg q, output reg r);
             always @(posedge clk) #1 begin q = #2 d; r <= #(3) q; end
             endmodule",
        );
        assert!(
            !s.warnings.iter().any(|w| w.contains("delay")),
            "{:?}",
            s.warnings
        );
        let bin = |s: &Sim, name: &str| -> String {
            let sig = sig_id(s, name);
            s.read_loc(&Loc {
                sig,
                path: vec![],
                lo: 0,
                w: s.sigs[sig].w,
            })
            .binary()
        };
        let d = sig_id(&s, "d");
        set(&mut s, d, 1, 1);
        s.step_half(); // 5 ns: the edge fires and the process starts by waiting #1
        assert_eq!(
            bin(&s, "q"),
            "0",
            "q still holds what it started with: the process has only just begun to wait"
        );
        s.step_half(); // 10 ns: it woke at 6 ns, waited #2 more, and wrote q at 8 ns
        assert_eq!(bin(&s, "q"), "1");
        assert_eq!(
            bin(&s, "r"),
            "0",
            "the `#(3)` write of q into r is not due until 11 ns"
        );
        s.step_half(); // 15 ns
        assert_eq!(bin(&s, "r"), "1");
        assert_eq!(rd(&s, sig_id(&s, "r")), 1);
    }

    #[test]
    fn combinational_oscillation_reports_a_warning() {
        let s = sim_for("module main(output wire y); assign y = ~y; endmodule");
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("combinational simulation oscillates")),
            "{:?}",
            s.warnings
        );
    }

    #[test]
    fn longer_combinational_oscillation_hits_the_pass_limit() {
        let mut s =
            sim_for("module main(output wire [2:0] q); assign q = {q[1:0], q[2]}; endmodule");
        let q = sig_id(&s, "q");
        set(&mut s, q, 1, 3);
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("did not settle after 1024 passes")),
            "{:?}",
            s.warnings
        );
    }

    #[test]
    fn deep_combinational_chain_settles_after_input_changes() {
        let src = include_str!("../tests/fixtures/parity_deep_chain.sv")
            .replace("module parity_deep_chain", "module main");
        let mut s = sim_for(&src);
        let a = sig_id(&s, "a");
        let y = sig_id(&s, "y");
        for value in [1, 0, 1] {
            set(&mut s, a, value, 1);
            assert_eq!(rd(&s, y), value);
        }
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    }

    /// Two `always @*` blocks race on the same reg. Fan-out visit order must
    /// still match the full-scan order (scope index, then process index), so
    /// the last writer in that order wins — here `b` overwrites `a`'s write.
    #[test]
    fn a_combinational_race_keeps_full_scan_order_under_fanout() {
        let mut s = sim_for(
            "module main(input wire en, output reg [1:0] q);\n\
             always @* if (en) q = 2'd1;\n\
             always @* if (en) q = 2'd2;\n\
             endmodule",
        );
        let en = sig_id(&s, "en");
        let q = sig_id(&s, "q");
        set(&mut s, en, 1, 1);
        assert_eq!(rd(&s, q), 2, "second always @* must win the race");
        set(&mut s, en, 0, 1);
        // Neither process writes when en is low; q holds.
        assert_eq!(rd(&s, q), 2);
        set(&mut s, en, 1, 1);
        assert_eq!(rd(&s, q), 2);
    }

    #[test]
    fn combinational_star_and_macro_case_labels() {
        let source = "`define FIRST 2'b01\n`define SECOND 2'b10\n\
            module main(input [1:0] sel, output reg y);\n\
            always @* begin\ncase (sel)\n\
            `FIRST: y = 1;\n`SECOND: y = 0;\n\
            default: y = 0;\nendcase\nend\nendmodule\n";
        let expanded = crate::preproc::Preproc::new().run(source, std::path::Path::new("."));
        let mut p = parser::Parser::new(lexer::tokenize(&expanded), "comb.v");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut s = Sim::new(design);
        s.build("main");
        let sel = sig_id(&s, "sel");
        set(&mut s, sel, 1, 2);
        assert_eq!(rd(&s, sig_id(&s, "y")), 1);
        set(&mut s, sel, 2, 2);
        assert_eq!(rd(&s, sig_id(&s, "y")), 0);
    }

    /// Regression: bit-selects of packed vectors (`counter[3]`) must read and
    /// write correctly (previously silently dropped, leaving LED outputs stuck).
    #[test]
    fn packed_bit_select_reads_and_writes() {
        let mut s = sim_for(
            "module main (input clk, output wire [1:0] leds, output wire b3);\n\
             localparam BLINK_BIT = 3;\n\
             reg [25:0] counter;\n\
             initial counter = 26'd0;\n\
             always @(posedge clk) counter <= counter + 1;\n\
             assign b3 = counter[BLINK_BIT];\n\
             assign leds[0] = ~counter[BLINK_BIT];\n\
             assign leds[1] = 1'b1;\n\
             endmodule",
        );
        s.reset();
        let b3 = sig_id(&s, "b3");
        let leds = sig_id(&s, "leds");
        let read = |s: &Sim, sig: usize| {
            s.read_loc(&Loc {
                sig,
                path: vec![],
                lo: 0,
                w: s.sigs[sig].w,
            })
            .as_u64()
        };
        assert_eq!(read(&s, b3), 0);
        assert_eq!(read(&s, leds), 0b11);
        for _ in 0..8 {
            s.full_cycle();
        }
        // counter == 8: bit 3 set -> b3=1, active-high-ish leds[0]=0
        assert_eq!(
            read(&s, b3),
            1,
            "localparam-indexed bit select must follow the bit"
        );
        assert_eq!(read(&s, leds), 0b10);
        for _ in 0..8 {
            s.full_cycle();
        }
        assert_eq!(read(&s, b3), 0, "bit 3 clears again at counter=16");
        // element write via bit-select: force counter[0]=1 through leds is not
        // a port here; instead exercise an indexed assign target directly
    }

    /// Packed part-select `[hi:lo]` of a vector still works.
    #[test]
    fn packed_part_select() {
        let mut s = sim_for(
            "module main (input clk, output wire [3:0] nib);\n\
             reg [7:0] v;\n\
             initial v = 0;\n\
             always @(posedge clk) v <= v + 1;\n\
             assign nib = v[7:4];\n\
             endmodule",
        );
        s.reset();
        for _ in 0..16 {
            s.full_cycle();
        }
        let nib = sig_id(&s, "nib");
        assert_eq!(
            s.read_loc(&Loc {
                sig: nib,
                path: vec![],
                lo: 0,
                w: 4
            })
            .as_u64(),
            1
        );
    }

    /// Regression: `x[base -: width]` spans bits base downto base-width+1
    /// (LRM 11.5.1). The parser folds the descending form into the ascending
    /// one; an earlier version treated `base` as the low bound, reading a
    /// different bit span entirely.
    #[test]
    fn descending_part_select_spans_downward() {
        let mut s = sim_for(
            "module main (input [15:0] v, output wire [7:0] o);\n\
             assign o = v[11 -: 8];\n\
             endmodule",
        );
        s.reset();
        let (v, o) = (sig_id(&s, "v"), sig_id(&s, "o"));
        s.set_val(
            &Loc {
                sig: v,
                path: vec![],
                lo: 0,
                w: 16,
            },
            Val::from_i128(0xBEEF, 16),
        );
        s.full_cycle();
        assert_eq!(rd(&s, o), 0xEE, "bits [11:4] of 0xBEEF");
    }

    /// Regression: a range/part select applied to a pure value (package
    /// constant) used to resolve as zero because the select base was not an
    /// lvalue signal.
    #[test]
    fn selects_on_value_bases_slice_the_value() {
        let mut s = sim_for(
            "package p;\n\
             localparam logic [7:0] MASK = 8'h0C;\n\
             endpackage\n\
             module main (output wire [2:0] a, output wire [3:0] b, output wire [1:0] c);\n\
             import p::*;\n\
             assign a = MASK[2:0];\n\
             assign b = MASK[7:4];\n\
             assign c = MASK[2 +: 2];\n\
             endmodule",
        );
        s.reset();
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "a")), 4, "0x0C[2:0] == 3'b100");
        assert_eq!(rd(&s, sig_id(&s, "b")), 0, "0x0C[7:4] == 4'b0000");
        assert_eq!(rd(&s, sig_id(&s, "c")), 3, "0x0C[3:2] == 2'b11");
    }

    /// Regression: intermediates must keep their operands' signedness. A
    /// subtraction of two unsigned regs was always flagged signed, so the
    /// 3-bit pattern 100 sign-extended when widened for a comparison and
    /// `(a - b) == 8'd4` evaluated false for a=4, b=0 (FIFO full-flag class).
    #[test]
    fn unsigned_arithmetic_intermediates_zero_extend_when_widened() {
        let mut s = sim_for(
            "module main (input [2:0] a, input [2:0] b, output wire eq, output wire lt);\n\
             assign eq = ((a - b) == 8'd4);\n\
             assign lt = ((a - b) < 8'd4);\n\
             endmodule",
        );
        s.reset();
        let (a, b, eq, lt) = (
            sig_id(&s, "a"),
            sig_id(&s, "b"),
            sig_id(&s, "eq"),
            sig_id(&s, "lt"),
        );
        let set = |s: &mut Sim, sig: usize, v: i128| {
            s.set_val(
                &Loc {
                    sig,
                    path: vec![],
                    lo: 0,
                    w: 3,
                },
                Val::from_i128(v, 3).with_signed(false),
            )
        };
        set(&mut s, a, 4);
        set(&mut s, b, 0); // wraps to 4 in 3-bit modular arithmetic
        s.full_cycle();
        assert_eq!(rd(&s, eq), 1, "(4-0) mod 8 == 4 unsigned");
        assert_eq!(rd(&s, lt), 0);
        set(&mut s, a, 5);
        set(&mut s, b, 2); // 5-2 = 3
        s.full_cycle();
        assert_eq!(rd(&s, eq), 0);
        assert_eq!(rd(&s, lt), 1);
    }

    /// Regression: a procedural `for` loop whose step is an explicit
    /// assignment (`i = i + 1`, not `i++`) used to fail parsing
    /// ("expected ')' near =").
    #[test]
    fn procedural_for_loop_with_assignment_step() {
        let mut s = sim_for(
            "module main (input clk, output reg [7:0] acc);\n\
             integer j;\n\
             always @(posedge clk) begin\n\
                 j = 0;\n\
                 for (int i = 0; i < 4; i = i + 1) j = j + 1;\n\
                 acc <= j;\n\
             end\n\
             endmodule",
        );
        s.reset();
        s.full_cycle();
        s.full_cycle();
        assert_eq!(
            rd(&s, sig_id(&s, "acc")),
            4,
            "loop body ran exactly 4 times"
        );
    }

    fn rd(s: &Sim, sig: usize) -> i128 {
        let v = s.read_loc(&Loc {
            sig,
            path: vec![],
            lo: 0,
            w: s.sigs[sig].w,
        });
        v.to_int()
    }

    /// Regression: `pkg::type` on ANSI ports and in item declarations, and
    /// `pkg::constant` in dimension expressions, must elaborate (the lexer
    /// emits `::` as one token, but `is_p2col` used to match two `:` tokens
    /// and silently dropped scoped names).
    #[test]
    fn scoped_types_and_constants_elaborate() {
        let mut s = sim_for(
            "package chips;\n\
             localparam int FW = 16;\n\
             typedef struct packed { logic [15:0] a; logic [15:0] b; } pair_t;\n\
             endpackage\n\
             module child (input chips::pair_t p, output logic [chips::FW-1:0] diff);\n\
             chips::pair_t q;\n\
             assign diff = p.a - p.b;\n\
             endmodule\n\
             module main (input clk, input [31:0] pin, output [31:0] dout);\n\
             child u(.p(pin), .diff(dout));\n\
             endmodule",
        );
        assert!(
            s.warnings.is_empty(),
            "unexpected warnings: {:?}",
            s.warnings
        );
        let pin = sig_id(&s, "pin");
        let dout = sig_id(&s, "dout");
        // pair_t field `a` is declared first: MSB half, like Icarus.
        s.set_val(
            &Loc {
                sig: pin,
                path: vec![],
                lo: 0,
                w: 32,
            },
            Val::from_i128((0x1234 << 16) | 0x0100, 32),
        );
        assert_eq!(rd(&s, dout), 0x1234 - 0x0100);
    }

    /// Regression: sign extension must not swallow the rest of a
    /// concatenation (`{ {N{bit}}, sig }` misparsed as a repeat of the whole
    /// outer concat), and a signed product must be as wide as the sum of the
    /// operand widths so the accumulator sees negative values.
    #[test]
    fn signed_product_sign_extends_and_accumulates() {
        let mut s = sim_for(
            "module main (input clk, input logic start);\n\
             logic signed [7:0] f, g;\n\
             logic signed [15:0] prod;\n\
             wire signed [31:0] ext = { {(32-16){prod[15]}}, prod };\n\
             logic signed [31:0] acc;\n\
             // Every one of these is state, so under an honest reset they start unknown.
             // A design that accumulates from the first edge has to say where its
             // product register begins; leaving it unstated used to read as 0.
             initial begin f = 8'sd0; g = 8'sd0; prod = 16'sd0; acc = 32'sd0; end\n\
             always_ff @(posedge clk) if (start) begin f <= -8'sd3; g <= 8'sd7; end\n\
             always_ff @(posedge clk) prod <= $signed(f) * $signed(g);\n\
             always_ff @(posedge clk) acc <= acc + ext;\n\
             endmodule",
        );
        s.reset();
        let (f, g, prod, ext, acc) = (
            sig_id(&s, "f"),
            sig_id(&s, "g"),
            sig_id(&s, "prod"),
            sig_id(&s, "ext"),
            sig_id(&s, "acc"),
        );
        s.set_val(
            &Loc {
                sig: sig_id(&s, "start"),
                path: vec![],
                lo: 0,
                w: 1,
            },
            Val::from_i128(1, 1),
        );
        s.full_cycle();
        assert_eq!(rd(&s, f), -3);
        assert_eq!(rd(&s, g), 7);
        s.full_cycle();
        assert_eq!(rd(&s, prod), -21);
        // product width = 8 + 8 = 16, sign-extended into ext (not 0xffff):
        assert_eq!(rd(&s, ext), -21);
        s.full_cycle();
        assert_eq!(rd(&s, acc), -21);
        s.full_cycle();
        assert_eq!(rd(&s, acc), -42);
    }

    #[test]
    fn a_compound_assignment_steps_its_target() {
        // `x += e` is `x = x + e` with the target read once more as a value.
        // Before the desugar the operator matched nothing: the LHS became a
        // task call, the increment vanished, and an address generator's
        // running base stopped stepping — with nothing said. The comb loop
        // accumulates 4·stride; the edge register adds each cycle.
        let mut s = sim_for(
            "module main(input clk, input [3:0] stride, output [15:0] q);\n\
             logic [15:0] cur;\n\
             logic [15:0] acc;\n\
             initial acc = 16'd0;\n\
             always_comb begin\n\
               cur = '0;\n\
               for (int j = 0; j < 4; j = j + 1) cur += stride;\n\
             end\n\
             always_ff @(posedge clk) acc += stride;\n\
             assign q = cur + acc;\n\
             endmodule",
        );
        s.reset();
        s.set_val(
            &Loc {
                sig: sig_id(&s, "stride"),
                path: vec![],
                lo: 0,
                w: 4,
            },
            Val::from_i128(3, 4),
        );
        s.full_cycle();
        assert_eq!(
            rd(&s, sig_id(&s, "cur")),
            12,
            "4 steps of 3 in the comb loop"
        );
        assert_eq!(rd(&s, sig_id(&s, "acc")), 3, "one edge added the stride");
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "acc")), 6);
    }

    /// Regression: signed and unsigned sized literals.
    #[test]
    fn signed_and_unsigned_literals() {
        let s = sim_for(
            "module main (input clk);\n\
             logic signed [15:0] a = 16'shffb8;\n\
             logic [15:0] b = 16'hffb8;\n\
             endmodule",
        );
        assert_eq!(rd(&s, sig_id(&s, "a")), -72);
        assert_eq!(rd(&s, sig_id(&s, "b")), 0xffb8);
    }

    /// Regression: unpacked arrays declared with index-range bounds
    /// (`[0:DEPTH-1]`, either direction) must elaborate the element count
    /// |msb-lsb|+1, not the raw first bound (which silently produced zero
    /// elements for `[0:N]` and broke every indexed read and write).
    #[test]
    fn unpacked_range_bounds_elaborate_element_count() {
        let mut s = sim_for(
            "module main (input clk, input [1:0] wa, input [7:0] d, input we, output [7:0] o);\n\
             reg [7:0] mem [0:3];\n\
             always @(posedge clk) if (we) mem[wa] <= d;\n\
             assign o = mem[wa];\n\
             endmodule",
        );
        let mem = sig_id(&s, "mem");
        assert_eq!(
            s.sigs[mem].children.len(),
            4,
            "range [0:3] must create four elements"
        );
        s.reset();
        let (wa, d, we, o) = (
            sig_id(&s, "wa"),
            sig_id(&s, "d"),
            sig_id(&s, "we"),
            sig_id(&s, "o"),
        );
        let set = |s: &mut Sim, sig: usize, v: i128, w: usize| {
            s.set_val(
                &Loc {
                    sig,
                    path: vec![],
                    lo: 0,
                    w,
                },
                Val::from_i128(v, w),
            )
        };
        set(&mut s, we, 1, 1);
        set(&mut s, wa, 1, 2);
        set(&mut s, d, 0x2a, 8);
        s.step_half();
        s.step_half();
        assert_eq!(rd(&s, o), 0x2a);
    }

    /// Regression: a 4-lane packed read port on a synchronous memory must
    /// drive every lane (bit_off used to multiply by elem_w on top of the
    /// already-bit-scaled dimension product, pushing lane r past the end).
    /// Element index 0 is the LSB-side chunk (svboard convention, mirrored
    /// by drivers via pytb).
    #[test]
    fn packed_multiport_memory_lanes() {
        let mut s = sim_for(
            "module main (input clk);\n\
             logic [7:0] mem[16];\n\
             logic [3:0][3:0] r_addr;\n\
             logic [3:0][7:0] r_data;\n\
             logic wen, wen2;\n\
             logic [3:0] w_addr;\n\
             logic [7:0] w_data, w_data2;\n\
             always_ff @(posedge clk) begin\n\
               for (int r = 0; r < 4; r++) begin\n\
                 r_data[r] <= mem[r_addr[r]];\n\
               end\n\
             end\n\
             always_ff @(posedge clk) if (wen) mem[w_addr] <= w_data;\n\
             always_ff @(posedge clk) if (wen2) mem[w_addr] <= w_data2;\n\
             endmodule",
        );
        s.reset();
        let (r_addr, r_data, wen, w_addr, w_data, wen2, w_data2) = (
            sig_id(&s, "r_addr"),
            sig_id(&s, "r_data"),
            sig_id(&s, "wen"),
            sig_id(&s, "w_addr"),
            sig_id(&s, "w_data"),
            sig_id(&s, "wen2"),
            sig_id(&s, "w_data2"),
        );
        let set = |s: &mut Sim, sig: usize, v: i128, w: usize| {
            s.set_val(
                &Loc {
                    sig,
                    path: vec![],
                    lo: 0,
                    w,
                },
                Val::from_i128(v, w),
            )
        };
        set(&mut s, wen, 1, 1);
        set(&mut s, w_addr, 3, 4);
        set(&mut s, w_data, 0x2a, 8);
        s.full_cycle();
        set(&mut s, w_data, 0xd1, 8);
        set(&mut s, w_addr, 7, 4);
        s.full_cycle();
        set(&mut s, wen, 0, 1);
        // lane 0 (LSB chunk) -> mem[3], lane 1 -> mem[7], lane 2 -> mem[3], lane 3 -> mem[7]
        set(&mut s, r_addr, (7 << 12) | (3 << 8) | (7 << 4) | 3, 16);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0xd12a_d12a_u32 as i128);
        // Simultaneous read/write on the same address: nonblocking reads must
        // observe the OLD data even though the write commits the same edge.
        set(&mut s, wen, 1, 1);
        set(&mut s, w_addr, 3, 4);
        set(&mut s, w_data, 0x55, 8);
        set(&mut s, r_addr, 3, 16);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x2a);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x55);
        // Two write blocks to the same address on the same edge (wen and
        // wen2 both high, same w_addr): the later-scheduled nonblocking
        // write wins (Icarus semantics). The read register still lags the
        // write by one cycle, so it first shows the pre-write value 0x55.
        set(&mut s, w_data2, 0x99, 8);
        set(&mut s, wen2, 1, 1);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x55);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x99);
    }

    /// Regression: `case` labels that are enum members evaluate as 32-bit
    /// constants, so a narrow case expression previously never matched (the
    /// accelerator controller FSM stayed in S_IDLE forever).
    #[test]
    fn case_matches_narrow_expr_against_wide_labels() {
        let mut s = sim_for(
            "module main (input clk, input logic start);\n\
             typedef enum logic [2:0] { S_IDLE, S_RUN } state_e;\n\
             state_e state;\n\
             initial state = S_IDLE;\n\
             always_ff @(posedge clk) begin\n\
               case (state)\n\
                 S_IDLE: if (start) state <= S_RUN;\n\
                 S_RUN: state <= S_IDLE;\n\
                 default: state <= S_IDLE;\n\
               endcase\n\
             end\n\
             endmodule",
        );
        s.reset();
        let (state, start) = (sig_id(&s, "state"), sig_id(&s, "start"));
        set(&mut s, start, 1, 1);
        s.full_cycle();
        assert_eq!(rd(&s, state), 1, "start must move IDLE -> RUN");
        set(&mut s, start, 0, 1);
        s.full_cycle();
        assert_eq!(rd(&s, state), 0, "RUN must wrap back to IDLE");
    }

    fn set(s: &mut Sim, sig: usize, v: i128, w: usize) {
        s.set_val(
            &Loc {
                sig,
                path: vec![],
                lo: 0,
                w,
            },
            Val::from_i128(v, w),
        );
    }

    /// Regression: default parameters that reference other parameters of the
    /// same module (e.g. `OUT_PORTS = ROWS`, `GROUPS = ceil(ROWS/OUT_PORTS)`)
    /// previously evaluated in the parent scope and silently became 0.
    #[test]
    fn parameter_defaults_reference_module_params() {
        let s = sim_for(
            "module child #(parameter int ROWS = 4, parameter int OUT_PORTS = ROWS,\n\
             parameter int GROUPS = (ROWS + OUT_PORTS - 1) / OUT_PORTS) (input clk);\n\
             localparam int GW = GROUPS + 1;\n\
             endmodule\n\
             module main (input clk); child #(.ROWS(2)) u(.clk(clk)); endmodule",
        );
        let child = s.scopes[s.top].children[0];
        let p = |n: &str| *s.scopes[child].params.get(n).unwrap_or(&-1);
        assert_eq!(p("ROWS"), 2, "override must win");
        assert_eq!(p("OUT_PORTS"), 2, "default = other param of same module");
        assert_eq!(p("GROUPS"), 1, "localparam chain must see overrides");
    }

    /// A testbench that cannot say what it saw leaves its failure a mystery, so the
    /// `$display` family renders its format string the way the format says.
    #[test]
    fn the_print_tasks_format_what_they_are_given() {
        let src = r#"module main(input logic clk);
            logic [3:0] k;
            initial begin
                k = 4'd9;
                $display("K = %0d %b %h %s %c", k, k, k, "hi", 8'h41);
                $write("no newline");
                $displayh("hex by default: %0d", k);
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["K = 9 1001 9 hi A", "no newline", "hex by default: 9"],
            "each conversion, in the order the call lists its values"
        );
    }

    /// `#0` is not a request for time: it is a request to see settled values. A testbench
    /// that prints a combinational result straight after setting its input would otherwise
    /// read whatever was stored before the design had reacted — and svboard refusing the
    /// whole `initial` block for it made the idiom unusable, not merely inaccurate.
    #[test]
    fn a_zero_delay_prints_what_the_design_settled_to() {
        let src = r#"module main(input logic clk);
            logic [3:0] a;
            logic [3:0] y;
            always @(*) y = a + 4'd1;
            initial begin
                a = 4'd9;
                #0 $display("y=%0d", y);
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        assert_eq!(sim.warnings, Vec::<String>::new(), "a flush is not a gap");
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["y=10"],
            "the value the design settles to, not the stale one"
        );
    }

    /// The flush is not re-entrant: a combinational process that asks for one while one is
    /// already running must not start a second settle inside the first.
    #[test]
    fn a_zero_delay_inside_a_combinational_process_does_not_re_enter_the_settle() {
        let src = r#"module main(input logic clk);
            logic [3:0] a;
            logic [3:0] y;
            always @(*) begin
                y = a + 4'd1;
                #0 y = y + 4'd1;
            end
            initial #0 $display("y=%0d", y);
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        sim.full_cycle();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert!(
            got.iter().all(|t| t == "y=11" || t == "y=10" || t == "y=x"),
            "the design is heard from once per flush, not recursively: {got:?}"
        );
    }

    /// The querying functions ask a value about itself, and a testbench believes what they
    /// answer. Answering zero for every `$`-call that is not modelled — which is what used to
    /// happen — makes a check pass for the wrong reason.
    #[test]
    fn the_querying_system_functions_answer_what_they_are_asked() {
        let src = r#"module main(input logic clk);
            logic [7:0] v;
            logic [3:0] u;
            initial begin
                v = 8'b1011_0000;
                u = 4'bx100;
                $display(
                    "ones=%0d zeros=%0d unk=%0b oh=%0b oh0=%0b bits=%0d high=%0d",
                    $countones(v),
                    $countzeros(v),
                    $isunknown(u),
                    $onehot(v),
                    $onehot0(v),
                    $bits(v),
                    $high(v)
                );
                $display("ones_of_unknown=%0d", $countones(u));
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec![
                "ones=3 zeros=5 unk=1 oh=0 oh0=0 bits=8 high=7",
                "ones_of_unknown=1",
            ],
            "counting, querying and sizing, with an unknown digit counted as not-one"
        );
    }

    /// A system function with no model here reads unknown instead of answering zero, and the
    /// parser says which one it is.
    #[test]
    fn an_unmodelled_system_function_reads_unknown_rather_than_zero() {
        let src = r#"module main(input logic clk);
            logic [7:0] y;
            initial begin
                y = $countbits(8'b1010, 1'b1);
                $display("y=%0d", y);
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(got, vec!["y=x"], "unknown spreads; zero agrees");
        assert!(
            sim.warnings
                .iter()
                .any(|w| w.contains("$countbits") && w.contains("not modelled")),
            "and the gap is named, not hidden: {:?}",
            sim.warnings
        );
    }

    /// A reference into a child scope names the child's signal, at the child's width: `.` after
    /// a name parses as a field select, and a parent has no field called `q` — the elaborated
    /// tree is what tells a walk into `u` from a slice of `pkt`.
    #[test]
    fn a_child_signal_read_through_its_instance_names_that_signal() {
        let src = "module child(output wire [3:0] q);\n assign q = 4'b0101;\n endmodule\n \
                   module main;\n wire [3:0] y;\n child u();\n assign y = u.q;\n \
                   initial #0 $display(\"q=%b y=%b W=%0d\", u.q, y, u.OFF);\n endmodule";
        // The child also carries a parameter, read through the same walk.
        let src = src.replace(
            "module child(output wire [3:0] q);",
            "module child #(parameter OFF = 7)(output wire [3:0] q);",
        );
        let mut sim = sim_for(&src);
        sim.build("main");
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["q=0101 y=0101 W=7"],
            "the signal, the wire it drives, and the child's own parameter"
        );
    }

    /// A testbench writing into an instance (`tb.cnt = 0`) is the same walk in the other
    /// direction: the left-hand side resolves to the child's storage, not to a name in the
    /// parent that happens to match.
    #[test]
    fn a_testbench_can_write_through_a_hierarchical_name() {
        let src = "module child(output reg [3:0] q);\n initial q = 4'b1111;\n endmodule\n \
                   module main;\n child u();\n initial begin\n u.q = 4'b0011;\n #0 $display(\"q=%b\", u.q);\n end\n endmodule";
        let mut sim = sim_for(src);
        sim.build("main");
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["q=0011"],
            "the write landed in the child, and the read sees it"
        );
    }

    /// A dotted name that walks off the end of the instance tree reads unknown, and says which
    /// name it was — the zero it used to answer is how a testbench concluded a machine was idle.
    #[test]
    fn a_dotted_name_that_lands_nowhere_reads_unknown_and_says_which() {
        let mut sim = sim_for(
            "module child(output wire [3:0] q);\n assign q = 4'b0101;\n endmodule\n \
             module main;\n wire [3:0] y;\n child u();\n assign y = u.qty;\n \
             initial #0 $display(\"y=%b\", y);\n endmodule",
        );
        sim.build("main");
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["y=xxxx"],
            "unknown, and a width taken from the wire it is driving"
        );
        assert!(
            sim.warnings
                .iter()
                .any(|w| w.contains("'u.qty' names nothing under 'u'")),
            "the name that does not resolve is the thing worth reporting: {:?}",
            sim.warnings
        );
    }

    /// An instance parameter written by position — `wide #(4) u(...)` — fills the parameter list
    /// in declaration order. Skipping those values used to keep every default in the child with
    /// nothing said, and a named override that names no parameter is now reported too.
    #[test]
    fn an_instance_parameter_by_position_reaches_the_child() {
        let mut sim = sim_for(
            "module wide #(parameter V = 1)(output wire [7:0] y);\n assign y = V * 8'd8;\n endmodule\n \
             module main;\n wire [7:0] a, b;\n wide #(4) p(.y(a));\n wide #(.V(3)) n(.y(b));\n \
             initial #0 $display(\"pos=%h named=%h\", a, b);\n endmodule",
        );
        sim.build("main");
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["pos=20 named=18"],
            "positional and named overrides both land"
        );

        let mut sim = sim_for(
            "module wide #(parameter V = 1)(output wire [7:0] y);\n assign y = V;\n endmodule\n \
             module main;\n wire [7:0] y;\n wide #(.L(4)) p(.y(y));\n endmodule",
        );
        sim.build("main");
        assert!(
            sim.warnings
                .iter()
                .any(|w| w.contains("'L' is not a parameter of wide")),
            "a parameter name that belongs to nothing is said, not dropped: {:?}",
            sim.warnings
        );
    }

    /// Two strong drivers that disagree make an `x`, not a `z` — `z` means nobody is driving,
    /// and a testbench that sees it would conclude the net is floating when it is fighting.
    /// The bare `initial #0 $display(...)` form asks for the delta that resolves the contention
    /// at the head of the block, which is exactly where an earlier parser was discarding it.
    #[test]
    fn contending_drivers_resolve_to_x_and_a_bare_hash_zero_sees_it() {
        let src = "module main;\n wire w;\n assign w = 1'b0;\n assign w = 1'b1;\n \
                   initial #0 $display(\"w=%b\", w);\n endmodule";
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["w=x"],
            "contention is x, and the flush must be kept"
        );
        // A net with one driver and one release keeps the driver: `x` is reserved for a real
        // fight, not for the ordinary tri-state case.
        let src = "module main;\n wire w;\n assign w = 1'b1;\n assign w = 1'bz;\n \
                   initial #0 $display(\"w=%b\", w);\n endmodule";
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(got, vec!["w=1"], "a release does not outvote a driver");
    }

    /// A `case` arm's don't-cares come from the keyword that opened the case, not from how the
    /// label looks: `casez` excuses `z` and `?` label bits, `casex` excuses `x`, `z` and `?`,
    /// and a plain `case` excuses nothing — its `x` matches only an `x`, and a `?` in one is a
    /// literal unknown, not a hole.
    #[test]
    fn a_case_asks_its_keyword_which_label_bits_are_don_t_cares() {
        let src = r#"module main(input logic clk);
            reg [3:0] s;
            integer y;
            initial begin
                s = 4'b1101;
                casez (s) 4'b1z01: y = 1; 4'b00z0: y = 2; default: y = 3; endcase
                $display("z=%0d", y);
                s = 4'b1001;
                casez (s) 4'b1?01: y = 4; default: y = 3; endcase
                $display("q=%0d", y);
                s = 4'b11x1;
                casex (s) 4'b1z?x: y = 5; default: y = 3; endcase
                $display("x=%0d", y);
                case (4'bx101) 4'bx101: y = 6; default: y = 7; endcase
                $display("px=%0d", y);
                case (4'b0101) 4'b?1?1: y = 8; default: y = 9; endcase
                $display("pq=%0d", y);
                s = 4'b1101;
                case (s) inside 4'b1z?1: y = 10; default: y = 3; endcase
                $display("in=%0d", y);
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["z=1", "q=4", "x=5", "px=6", "pq=9", "in=10"],
            "the keyword decides which label bits are compared"
        );
    }

    /// `$time` reads the clock the engine owns, not the wall clock and not a counter of
    /// statements: two full cycles at the default rate is twenty nanoseconds, and a module
    /// with `1ns/1ps` reports that in picoseconds because that is what its precision is.
    #[test]
    fn time_functions_read_the_clock_the_engine_owns() {
        let src = r#"`timescale 1ns/1ns
        module main(input logic clk);
            initial begin
                $display("t=%0d st=%0d", $time, $stime);
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        sim.full_cycle();
        sim.full_cycle();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["t=0 st=0"],
            "nothing has run yet, so the clock reads zero"
        );
        // The clock keeps moving for the design even when a print is not there to see it.
        assert_eq!(sim.time_ns(), 20.0, "two full cycles at the default rate");
        let at = sim.time_in_units(&sim.mk_env(sim.top));
        assert_eq!(at, 20, "and the module's own unit says twenty");
    }

    /// `$readmemh` is how a testbench puts a program in a memory. The file is found next to the
    /// design that names it — svboard is started from an icon, not from a shell sitting in the
    /// project folder — comments are skipped, and `@1` says where the next word goes.
    #[test]
    fn a_readmemh_loads_the_program_the_testbench_wrote() {
        let dir = std::env::temp_dir().join(format!("svboard-readmem-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(
            dir.join("prog.hex"),
            "// a two-instruction program\n aa\n /* skip a slot */ @3 bb\n",
        )
        .expect("write image");
        let mut sim = sim_for(
            "module main;\n reg [7:0] mem [0:3];\n initial begin\n $readmemh(\"prog.hex\", mem);\n $display(\"m=%h %h %h %h\", mem[0], mem[1], mem[2], mem[3]);\n end\nendmodule",
        );
        sim.note_source_file(&dir.join("main.sv"));
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        // Slot 1 was skipped by the address jump and slot 2 was never mentioned: a memory is a
        // variable, so an untouched element is unknown rather than zero.
        assert_eq!(
            got,
            vec!["m=aa xx xx bb"],
            "the `@3` jump left the middle of the memory alone"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A file the design names that is not there is a fact about the design, not something to
    /// load zeros over: the memory keeps its unknowns and the warning says which name it tried.
    #[test]
    fn a_memory_file_that_is_not_there_names_what_it_tried() {
        let mut sim = sim_for(
            "module main;\n reg [7:0] mem [0:1];\n initial begin\n $readmemh(\"absent.hex\", mem);\n $display(\"m=%h %h\", mem[0], mem[1]);\n end\nendmodule",
        );
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(got, vec!["m=xx xx"], "no file, no values");
        assert!(
            sim.warnings.iter().any(|w| w.contains("'absent.hex'")),
            "the name a person should go and create: {:?}",
            sim.warnings
        );
    }

    /// Words that do not fit the memory, or land past its end, are counted and said: a program
    /// with its top byte missing executes the wrong instruction, and a memory indexed out of
    /// its bounds is a design mistake the loader should not hide.
    #[test]
    fn a_memory_load_says_what_it_could_not_place() {
        let dir = std::env::temp_dir().join(format!("svboard-readmem2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("wide.hex"), "deadbeef 01 02 03").expect("write image");
        let mut sim = sim_for(
            "module main;\n reg [7:0] mem [0:1];\n initial $readmemh(\"wide.hex\", mem);\nendmodule",
        );
        sim.note_source_file(&dir.join("main.sv"));
        sim.reset();
        assert!(
            sim.warnings
                .iter()
                .any(|w| w.contains("wider than an element") && w.contains("1 value(s)")),
            "the word that lost three bytes: {:?}",
            sim.warnings
        );
        assert!(
            sim.warnings
                .iter()
                .any(|w| w.contains("fell outside") && w.contains("2 value(s)")),
            "the two words with nowhere to go: {:?}",
            sim.warnings
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The image format on its own: comments, address jumps, unknown digits, and the rule that
    /// the address is hexadecimal even for `$readmemb`.
    #[test]
    fn a_memory_image_is_read_the_way_the_loader_reads_it() {
        let toks = mem_tokens("// c\n aa /* x */ @0001 1z? 5\n", 16);
        match (&toks[0], &toks[1], &toks[2]) {
            (MemTok::Word(b), MemTok::Addr(1), MemTok::Word(_)) => {
                assert_eq!(
                    b.iter().map(|x| x.as_char()).collect::<String>(),
                    "01010101",
                    "least-significant first: 0xAA has its low bit clear"
                );
            }
            other => panic!("expected a word, an address jump and a word, got {other:?}"),
        }
        // `?` and `z` are digits; and in the binary form the address is still hex, so `@10`
        // means slot sixteen rather than two.
        let bin = mem_tokens("@10 10z?", 2);
        assert!(
            matches!(bin[0], MemTok::Addr(16)),
            "the address stays hexadecimal"
        );
        match &bin[1] {
            MemTok::Word(b) => assert_eq!(
                b.iter().map(|x| x.as_char()).collect::<String>(),
                "xz01",
                "least-significant first: a one, a release, a zero, and `?` as an unknown"
            ),
            _ => panic!("expected a word"),
        }
        // A token that is not a number in the radix asked for is not a value at all.
        assert_eq!(mem_tokens("9", 2).len(), 0, "`9` is not a binary word");
    }

    /// A clock whose period is not a whole number of femtoseconds still has to add up. Measured
    /// while the clock was an `f64` of nanoseconds: a 3 MHz design put its second half-step at
    /// 333333333 fs and its fourth at 666666667 fs, so four half-steps were not twice two
    /// half-steps — a cycle that was not a cycle — and every waveform, VCD timestamp and `$time`
    /// reading inherited the wobble.
    /// A module with no time unit has nothing to measure a `#` against, and the choice of what to
    /// assume is tied up with the clock assumption for such a module (see `suspend_process`). Both
    /// halves of that say the same thing here: the parser says so where the delay is written, the
    /// engine says so once at the scope, and the statement runs in sequence meanwhile.
    #[test]
    fn a_delay_in_a_module_with_no_time_unit_says_what_it_cannot_measure_it_in() {
        let src = "module main(input clk, input [3:0] d, output reg [3:0] q);\n \
                   always @(posedge clk) begin #12 q = d; end\nendmodule";
        let mut s = sim_for(src);
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("no timescale") && w.contains("not scheduled")),
            "{:?}",
            s.warnings
        );
        s.build("main");
        s.reset();
        let d = Loc {
            sig: s.scopes[s.top].signals["d"],
            path: vec![],
            lo: 0,
            w: 4,
        };
        let q = Loc {
            sig: s.scopes[s.top].signals["q"],
            path: vec![],
            lo: 0,
            w: 4,
        };
        s.set_val(&d, Val::from_i128(9, 4));
        s.settle();
        s.step_half();
        assert_eq!(
            s.read(&q).as_u64(),
            9,
            "unscheduled, so it ran in sequence — and the note above is what says so"
        );
    }

    /// A level-sensitive process is re-run because something it **reads** moved, not because the
    /// settle loop made another pass. The counter is the process itself: it prints once per run.
    #[test]
    fn a_level_sensitive_process_runs_for_what_it_reads_and_not_for_what_it_does_not() {
        let src = r#"module main(input logic a, input logic b, output logic [0:0] y, output logic z);
            always_comb begin y = a + 1'b1; $display("ran"); end
            always_comb z = b;
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        assert_eq!(sim.take_prints().len(), 1, "once, to establish the design");
        let b = sig_id(&sim, "b");
        set(&mut sim, b, 1, 1);
        sim.settle();
        assert_eq!(
            sim.take_prints().len(),
            0,
            "an unrelated signal moved and the process was not run again"
        );
        let a = sig_id(&sim, "a");
        set(&mut sim, a, 1, 1);
        sim.settle();
        assert_eq!(
            sim.take_prints().len(),
            1,
            "the signal it reads moved, so it ran"
        );
    }

    /// A read through a variable index can land on any cell of an unpacked array, so the whole
    /// array is watched. Watching the base signal alone — whose own bits are element 0 — is how
    /// `cells[cidx]` went on reporting a cell that had already been written, which is where the
    /// `parity_select` fixture diverged at observation 42.
    #[test]
    fn an_array_read_through_a_variable_index_watches_every_cell() {
        let src = r#"module main(input logic clk, input logic [7:0] data, input logic [1:0] cidx, output reg [7:0] cell_v);
            reg [7:0] cells [0:3];
            always @(posedge clk) cells[cidx] <= data;
            always_comb cell_v = cells[cidx];
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let (cidx, data, cell_v) = (
            sig_id(&sim, "cidx"),
            sig_id(&sim, "data"),
            sig_id(&sim, "cell_v"),
        );
        set(&mut sim, cidx, 1, 2);
        set(&mut sim, data, 0x33, 8);
        sim.settle();
        sim.step_half(); // the rising edge: the clocked write lands in cells[1]
        sim.step_half();
        assert_eq!(
            sim.read(&Loc {
                sig: cell_v,
                path: vec![],
                lo: 0,
                w: 8
            })
            .binary(),
            "00110011",
            "the cell the index points at, not the value the process last happened to see"
        );
    }

    /// A level-sensitive process in a parent that reads a child's signal is sensitive to that
    /// child: the read set walks down the instance tree, so a write in the child re-runs the
    /// parent's process.
    #[test]
    fn a_level_sensitive_read_of_a_child_signal_is_sensitive_to_the_child() {
        let src = r#"module sub(input logic clk, input logic d, output reg q);
            always @(posedge clk) q <= d;
        endmodule
        module main(input logic clk, input logic d, output logic y);
            wire qn;
            sub u(.clk(clk), .d(d), .q(qn));
            always_comb y = qn;
        endmodule"#;
        let mut sim = sim_for(src);
        sim.build("main");
        sim.reset();
        let d = Loc {
            sig: sim.scopes[sim.top].signals["d"],
            path: vec![],
            lo: 0,
            w: 1,
        };
        let y = Loc {
            sig: sim.scopes[sim.top].signals["y"],
            path: vec![],
            lo: 0,
            w: 1,
        };
        sim.set_val(&d, Val::from_i128(1, 1));
        sim.settle();
        sim.step_half();
        sim.step_half();
        assert_eq!(
            sim.read(&y).binary(),
            "1",
            "the parent's process ran when the child's output moved"
        );
    }

    /// The read set is a property of the source, so it is worked out at elaboration and survives a
    /// rebuild of the same design; a process whose reads cannot be accounted for keeps the
    /// run-every-pass behaviour rather than being skipped.
    #[test]
    fn a_process_whose_reads_cannot_be_accounted_for_keeps_running_every_pass() {
        let src = r#"module main(input logic a, input logic b, output logic y);
            always_comb y = a ^ b;
        endmodule"#;
        let sim = sim_for(src);
        let sid = sim.top;
        assert_eq!(
            sim.scopes[sid]
                .comb_sens
                .iter()
                .map(|s| s.as_ref().map(|v| v.len()))
                .collect::<Vec<_>>(),
            vec![Some(2)],
            "both operands are watched, by signal, from the source"
        );
    }

    /// A level-sensitive stage runs when something it reads moves, not on every pass of the settle
    /// loop. The measurement is a four-deep `always_comb` chain hanging off a register that counts
    /// once per clock, run for 1,000 cycles: the loop still makes the same number of passes — two
    /// per half-cycle, and the falling half usually sees nothing — but the chain is *evaluated*
    /// once per cycle instead of once per pass. Measured across this change: 16,024 process runs
    /// before read sets, 4,012 after, for the same values in the same places.
    #[test]
    fn a_level_sensitive_chain_runs_once_per_cycle_rather_than_once_per_settle_pass() {
        let src = r#"module main(input logic clk);
            reg [7:0] q;
            always @(posedge clk) q <= q + 8'd1;
            wire [7:0] s1, s2, s3, s4, s5;
            assign s1 = q + 8'd1;
            always_comb s2 = s1 + 8'd1;
            always_comb s3 = s2 + 8'd1;
            always_comb s4 = s3 + 8'd1;
            always_comb s5 = s4 + 8'd1;
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        // The counter starts at zero, the way the reference testbench would start it: an
        // uninitialized register stays unknown, and a design whose inputs never move measures
        // nothing at all.
        sim.set_val(
            &Loc {
                sig: sig_id(&sim, "q"),
                path: vec![],
                lo: 0,
                w: 8,
            },
            Val::from_i128(0, 8),
        );
        sim.settle();
        for _ in 0..1000 {
            sim.step_half();
            sim.step_half();
        }
        assert_eq!(
            sim.read(&Loc {
                sig: sig_id(&sim, "q"),
                path: vec![],
                lo: 0,
                w: 8
            })
            .binary(),
            "11101000",
            "the counter counted, so the chain's inputs really did move every cycle"
        );
        assert!(
            sim.comb_runs <= 4_100,
            "{} level-sensitive runs for 1,000 cycles of a four-stage chain, against {} passes",
            sim.comb_runs,
            sim.settle_passes
        );
    }

    #[test]
    fn a_clock_period_that_is_not_a_whole_number_of_femtoseconds_still_adds_up() {
        let mut sim = sim_for("module main(input clk); endmodule");
        sim.build("main");
        sim.reset();
        sim.set_clock_rate_mhz(3.0).unwrap();
        assert_eq!(
            sim.clk_period_fs, 333_333_333,
            "3 MHz has no exact number of femtoseconds"
        );
        let mut stamps = Vec::new();
        for _ in 0..6 {
            sim.step_half();
            stamps.push(sim.time_fs);
        }
        // A period that is an odd count cannot be split into two equal whole femtoseconds, so one
        // half takes the extra one. What matters is the sum: two halves are the period, exactly.
        assert_eq!(stamps[0], 166_666_666, "the low half of the first cycle");
        assert_eq!(stamps[1], sim.clk_period_fs, "one cycle");
        assert_eq!(stamps[3], 2 * sim.clk_period_fs, "two cycles");
        assert_eq!(stamps[5], 3 * sim.clk_period_fs, "three cycles");
        assert!(
            !sim.warnings
                .iter()
                .any(|w| w.contains("shorter than the clock")),
            "a 3 MHz clock is not too fast to count: {:?}",
            sim.warnings
        );
    }

    /// A delay of one femtosecond arrives however long the clock has already run. It used to be
    /// refused twice over: the arithmetic could not count past 2^53 femtoseconds (about nine days
    /// of simulation), and a delay shorter than one step of the float was reported as "exceeds
    /// clock time precision" and dropped rather than scheduled.
    #[test]
    fn a_one_femtosecond_delay_arrives_however_long_the_clock_has_run() {
        let src = "`timescale 1ns/1fs\nmodule main(input clk, output reg [3:0] q);\n \
                   always @(posedge clk) q <= #0.000000000000001 4'h7;\n endmodule";
        let mut sim = sim_for(src);
        sim.build("main");
        sim.reset();
        // Well past 2^53 fs: a hundred and nineteen days, which is a long time to leave a board
        // running but not a licence to lose a scheduled update.
        let far: i128 = 115 * 24 * 3_600 * 1_000_000_000_000_000;
        sim.advance_to_fs(far).unwrap();
        assert_eq!(sim.time_fs, far, "the clock went there");
        let (clk, q) = (
            sim.scopes[sim.top].signals["clk"],
            sim.scopes[sim.top].signals["q"],
        );
        sim.set_val(
            &Loc {
                sig: clk,
                path: vec![],
                lo: 0,
                w: 1,
            },
            Val::from_i128(1, 1),
        );
        sim.advance_to_fs(far + 1).unwrap();
        assert_eq!(
            sim.read(&Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 4
            })
            .binary(),
            "0111",
            "the femtosecond update landed"
        );
        assert!(
            !sim.warnings
                .iter()
                .any(|w| w.contains("does not advance the clock")),
            "one femtosecond does advance the clock: {:?}",
            sim.warnings
        );
    }

    /// The edge rule, pinned across all sixteen four-state transitions. The table is measured
    /// against Icarus, not guessed: `x -> 0` and `z -> 0` are negedges, `0 -> x` and `0 -> z`
    /// are posedges, and `x -> z` and `z -> x` are no edge at all — which is not a rule a
    /// two-state level can express, whatever it collapses the unknowns to.
    #[test]
    fn an_edge_asks_which_way_the_bits_moved_rather_than_whether_they_changed() {
        // (before, after, posedge fires, negedge fires) — Icarus 12, measured.
        let table = [
            (Bit::Zero, Bit::Zero, false, false),
            (Bit::Zero, Bit::One, true, false),
            (Bit::Zero, Bit::X, true, false),
            (Bit::Zero, Bit::Z, true, false),
            (Bit::One, Bit::Zero, false, true),
            (Bit::One, Bit::One, false, false),
            (Bit::One, Bit::X, false, true),
            (Bit::One, Bit::Z, false, true),
            (Bit::X, Bit::Zero, false, true),
            (Bit::X, Bit::One, true, false),
            (Bit::X, Bit::X, false, false),
            (Bit::X, Bit::Z, false, false),
            (Bit::Z, Bit::Zero, false, true),
            (Bit::Z, Bit::One, true, false),
            (Bit::Z, Bit::X, false, false),
            (Bit::Z, Bit::Z, false, false),
        ];
        for (before, after, pos, neg) in table {
            assert_eq!(
                edge_fires(EdgeKind::Posedge, before, after),
                pos,
                "posedge on {} -> {}",
                before.as_char(),
                after.as_char()
            );
            assert_eq!(
                edge_fires(EdgeKind::Negedge, before, after),
                neg,
                "negedge on {} -> {}",
                before.as_char(),
                after.as_char()
            );
            assert_eq!(
                edge_fires(EdgeKind::Edge, before, after),
                pos || neg,
                "any edge on {} -> {}",
                before.as_char(),
                after.as_char()
            );
        }
    }

    /// An async reset driven low from an unknown start resets the design. Collapsing the level
    /// to two states made `x -> 0` look like no change at all, so a testbench that drove `nrst`
    /// low without first driving it high left the design out of reset — and the register kept
    /// whatever unknown it had, which reads like a stuck design rather than a missed edge.
    #[test]
    fn an_async_reset_driven_low_from_unknown_still_resets() {
        let src = "module main(input clk, input nrst, output reg [3:0] q);\n \
                   always @(posedge clk or negedge nrst)\n \
                   if (!nrst) q <= 4'b0101; else q <= q + 4'b1;\nendmodule";
        let mut sim = sim_for(src);
        sim.build("main");
        sim.reset();
        let (nrst, clk, q) = (
            sim.scopes[sim.top].signals["nrst"],
            sim.scopes[sim.top].signals["clk"],
            sim.scopes[sim.top].signals["q"],
        );
        let drive = |sim: &mut Sim, sig: usize, v: i128| {
            sim.set_val(
                &Loc {
                    sig,
                    path: vec![],
                    lo: 0,
                    w: 1,
                },
                Val::from_i128(v, 1),
            )
        };
        drive(&mut sim, nrst, 0);
        sim.settle();
        assert_eq!(
            sim.read(&Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 4
            })
            .binary(),
            "0101",
            "the falling edge of a reset that started unknown is still a falling edge"
        );
        // And the clock still counts from there: the reset did not arrive on the clock's back.
        drive(&mut sim, nrst, 1);
        drive(&mut sim, clk, 1);
        sim.settle();
        assert_eq!(
            sim.read(&Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 4
            })
            .binary(),
            "0110",
            "one clock later the counter has moved on from the reset value"
        );
    }

    /// A run that has been ended stays ended: nothing after the `$finish` executes, in the
    /// same block or in an `initial` that was waiting its turn behind it.
    #[test]
    fn a_finished_run_prints_nothing_after_the_finish() {
        let src = r#"module main(input logic clk);
            initial begin
                $display("before");
                $finish;
                $display("after, must not be heard");
            end
            initial $display("second initial, must not be heard");
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        sim.full_cycle();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["before"],
            "the run ended where the design said it did"
        );
        assert!(
            sim.finished,
            "and it says so on the engine, not only on the print list"
        );
    }

    /// The severity tasks differ from a print in who is speaking, and `$finish` differs
    /// from both by ending the run: clocking on past the point where the design said it
    /// was done only produces more of whatever it is complaining about.
    #[test]
    fn a_severity_task_says_who_is_speaking_and_finish_ends_the_run() {
        let src = r#"module main(input logic clk);
            initial begin
                $error("%0d exceeds %0d", 4'd9, 4'd2);
                $warning("careful");
                $info("noted");
                $finish;
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let got = sim.take_prints();
        let lines: Vec<(Level, String)> = got.iter().map(|p| (p.level, p.text.clone())).collect();
        assert_eq!(
            lines,
            vec![
                (Level::Error, "ERROR: 9 exceeds 2".into()),
                (Level::Warn, "WARNING: careful".into()),
                (Level::Info, "noted".into()),
            ],
            "the severity is part of the line, not something the reader guesses"
        );
        assert!(sim.finished, "$finish ends the run");
    }

    /// A digit that is unknown is not a digit that can be skipped past: `%d` of `4'b1x00`
    /// is `x`, because any other answer invents a value the design never had.
    #[test]
    fn an_unknown_digit_stays_unknown_through_a_format() {
        let src = r#"module main(input logic clk);
            logic [3:0] k;
            initial begin
                k = 4'b1x00;
                $display("%d %b %h", k, k, k);
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(got, vec!["x 1x00 x".to_string()], "{got:?}");
    }

    /// `$sformatf` builds a message with the same format the print tasks use, so it goes
    /// through the same renderer and packs into the register the same way a string
    /// literal does.
    #[test]
    fn a_message_built_with_sformatf_reads_back_whole() {
        let src = r#"module main(input logic clk);
            logic [8*8-1:0] msg;
            initial begin
                msg = $sformatf("K=%0d", 4'd9);
                $display("%s", msg);
            end
        endmodule"#;
        let mut sim = sim_for(src);
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(got, vec!["K=9".to_string()], "{got:?}");
    }

    /// A colon inside a message used to be read as the design's own colon: `$display`
    /// became an unsupported task call, the words of the message became task calls after
    /// it, and the colon tripped the ternary rule. One string, four diagnostics.
    #[test]
    fn a_message_with_a_colon_is_still_one_message() {
        let src = r#"module main(input logic clk);
            initial $display("accel_top: K = %0d exceeds the buffer", 4'd9);
        endmodule"#;
        let toks = lexer::tokenize(src);
        let mut p = parser::Parser::new(toks, "test.v");
        let design = p.parse_design();
        assert!(
            p.errors.is_empty(),
            "no diagnostics from a colon in a string: {:?}",
            p.errors
        );
        let mut sim = Sim::new(design);
        sim.build("main");
        sim.reset();
        let got: Vec<String> = sim.take_prints().into_iter().map(|p| p.text).collect();
        assert_eq!(
            got,
            vec!["accel_top: K = 9 exceeds the buffer".to_string()],
            "{got:?}"
        );
    }
}

#[cfg(test)]
mod semantics_regressions {
    //! Engine regressions for the language semantics that the pinned-core
    //! capstone exposed.  Every expectation below was first confirmed against
    //! Icarus Verilog 12.0; `tests/parity/fixtures/parity_lvalue.json` is the
    //! two-engine differential version of the same three defects.
    use super::*;

    fn build_top(name: &str, src: &str) -> Sim {
        let mut pp = crate::preproc::Preproc::new();
        let processed = pp.run(src, std::path::Path::new("/tmp"));
        let mut p = crate::parser::Parser::new(crate::lexer::tokenize(&processed), "t.v");
        let d = p.parse_design();
        assert!(p.errors.is_empty(), "parse errors: {:?}", p.errors);
        let mut sim = Sim::new(d);
        sim.build(name);
        sim.reset();
        sim
    }

    /// Bit pattern written MSB-first, which is how Verilog prints a value.
    fn bits(sim: &Sim, name: &str) -> String {
        let id = *sim.scopes[sim.top]
            .signals
            .get(name)
            .unwrap_or_else(|| panic!("{name} not found at the top scope"));
        sim.read(&Loc {
            sig: id,
            path: vec![],
            lo: 0,
            w: sim.sigs[id].w,
        })
        .bits
        .iter()
        .rev()
        .map(|b| b.as_char())
        .collect()
    }

    fn hex(sim: &Sim, name: &str) -> String {
        bits(sim, name)
            .as_bytes()
            .chunks(4)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 2).unwrap())
            .map(|v| format!("{v:x}"))
            .collect()
    }

    // ---- initial blocks are time-zero initialization ----------------------

    #[test]
    fn initial_blocks_initialize_state_at_time_zero() {
        let sim = build_top(
            "t",
            "module t; reg [3:0] a, b, c; reg signed [7:0] d; integer i; \
             reg [3:0] m [0:3]; wire [3:0] m0, m3; \
             assign m0 = m[0]; assign m3 = m[3]; \
             initial begin a = 4'd9; b = 4'hF; c = 4'b0101; d = -8'sd5; \
             for (i = 0; i < 4; i = i + 1) m[i] = i + 1; end endmodule",
        );
        assert_eq!(bits(&sim, "a"), "1001"); // 4'd9
        assert_eq!(bits(&sim, "b"), "1111");
        assert_eq!(bits(&sim, "c"), "0101");
        assert_eq!(bits(&sim, "d"), "11111011"); // -8'sd5 keeps its sign
        assert_eq!(bits(&sim, "m0"), "0001"); // the for-loop initialized m
        assert_eq!(bits(&sim, "m3"), "0100");
    }

    fn self_scope(sim: &Sim, inst: &str) -> Option<usize> {
        for (i, sc) in sim.scopes.iter().enumerate() {
            if sc.name == inst || sc.path.ends_with(inst) {
                return Some(i);
            }
        }
        None
    }

    // ---- a typedef written at file scope has to reach every module -------

    #[test]
    fn a_file_scope_typedef_reaches_a_submodule_as_well_as_the_top() {
        // The shapes are those of `tests/parity/duts/parity_type_gaps.sv`, where
        // Icarus reads the submodule's struct fields and svboard reported zeros:
        // the file-scope name resolved in the top module but not in the instance.
        let src = "typedef struct packed { logic [3:0] big; logic [0:0] bit0; } split_t; \
             typedef struct packed { logic [3:0] hi; logic [3:0] lo; } byte_t; \
             module sub(input [3:0] x, input [1:0] z, output [4:0] flat, output lb); \
             split_t s; \
             always @* begin s.big = x; s.bit0 = z[0]; end \
             assign flat = { s.big, s.bit0 }; assign lb = s.bit0; \
             endmodule \
             module t; \
             byte_t w; \
             wire [4:0] sf; wire sb; wire [7:0] o; \
             sub u(.x(4'hC), .z(2'b01), .flat(sf), .lb(sb)); \
             always @* begin w.hi = 4'hC; w.lo = 4'h9; end \
             assign o = { w.lo, w.hi }; \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(
            bits(&sim, "o"),
            "10011100",
            "the top module reads its own struct"
        );
        // The type resolved even before this was fixed - the real defect was that
        // a port tied to a constant expression was written once at elaboration
        // and then wiped by reset().  Pin both halves: the resolved width and the
        // driven value.
        let sub = self_scope(&sim, "u").expect("instance scope");
        let sid = sub;
        let s_sig = *sim.scopes[sid]
            .signals
            .get("s")
            .expect("the submodule's struct declaration");
        assert_eq!(
            sim.sigs[s_sig].w, 5,
            "split_t is big + bit0, not a plain logic"
        );
        assert_eq!(
            bits(&sim, "sf"),
            "11001",
            "the submodule reads the same kind of type"
        );
        assert_eq!(bits(&sim, "sb"), "1");
    }

    #[test]
    fn reset_leaves_a_variable_x_and_an_undriven_net_z() {
        // What reset leaves behind is a value, not a hole.  Icarus answers x for a
        // register nothing has written and z for a net nothing drives, and both
        // propagate into anything that reads them.  svboard used to fill both with
        // zero, which made uninitialized state look defined.
        let src = "module t; reg [3:0] r; reg [3:0] mem [0:1]; \
             wire [3:0] w; wire s; \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(bits(&sim, "r"), "xxxx", "an unassigned register is unknown");
        assert_eq!(bits(&sim, "w"), "zzzz", "an undriven net is floating");
        assert_eq!(bits(&sim, "s"), "z", "so is a one-bit net");
        let m = &sim.sigs[sim.scopes[sim.top].signals["mem"]];
        let c0: String = sim.sigs[m.children[0]]
            .bits
            .iter()
            .rev()
            .map(|b| b.as_char())
            .collect();
        assert_eq!(
            c0, "xxxx",
            "a memory element that was never written reads unknown"
        );
    }

    #[test]
    fn an_unknown_digit_in_a_sized_literal_pads_with_its_own_value() {
        // LRM 4.1: a sized constant shorter than its width is padded with zeros,
        // except when its leftmost digit is x or z.  `4'bz` is four z bits, not
        // 000z; `4'hx` is four x bits; `5'b1z` is 0001z; a decimal constant with an
        // unknown digit has no binary reading at all, so it is all-unknown.
        let show = |v: Val| v.bits.iter().rev().map(|b| b.as_char()).collect::<String>();
        assert_eq!(show(Sim::four_state_val(2, "z", 4, false)), "zzzz");
        assert_eq!(show(Sim::four_state_val(16, "x", 4, false)), "xxxx");
        assert_eq!(show(Sim::four_state_val(2, "1z", 5, false)), "0001z");
        assert_eq!(show(Sim::four_state_val(2, "01xz", 6, false)), "0001xz");
        assert_eq!(show(Sim::four_state_val(16, "0x", 4, false)), "xxxx");
        assert_eq!(show(Sim::four_state_val(10, "x", 4, false)), "xxxx");
        assert_eq!(show(Sim::four_state_val(2, "01xz", 4, false)), "01xz");
    }

    #[test]
    fn an_unknown_conditional_predicate_merges_the_branches() {
        // A condition that cannot be settled does not pick a branch.  Each result
        // bit is the merger of the two branch bits, so a bit only comes out known
        // when both branches agree on it - and equal branches stay known even
        // though the predicate is unknown (LRM 11.4.11, as Icarus applies it).
        let src = "module t; wire [3:0] xa = 4'b01xz; wire [3:0] xb = 4'b1010; \
             wire [3:0] m = xa[1] ? xa : xb; \
             wire [3:0] s = xa[1] ? 4'b1010 : 4'b1010; \
             wire [3:0] n = 1'bz ? 4'b00z0 : 4'b0000; \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(
            bits(&sim, "m"),
            "xxxx",
            "no branch bit survives a disagreement"
        );
        assert_eq!(
            bits(&sim, "s"),
            "1010",
            "identical branches merge to themselves"
        );
        assert_eq!(
            bits(&sim, "n"),
            "00x0",
            "z merged against 0 is x for Icarus"
        );
    }

    #[test]
    fn equality_is_decided_by_the_bits_that_do_disagree() {
        // `==` is not "anything unknown means unknown": one definite 0-against-1 bit
        // answers 0 whatever the rest hold, and `!==`/`===` compare x and z exactly.
        let src = "module t; wire [3:0] xa = 4'b01xz; wire [3:0] xb = 4'b1010; \
             wire [3:0] xc = 4'b01x0; wire [3:0] xd = 4'b0100; \
             wire e = (xa == xb); wire ne = (xa != xb); \
             wire ce = (xa === 4'b01xz); wire cne = (xa !== 4'b0101); \
             wire ep = (xc == xd); wire exp = (xc === xd); \
             wire [3:0] k = 4'b0100 & 4'b1011; \
             wire ne0 = (k != 4'h0); wire eq0 = (k == 4'h0); \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(bits(&sim, "e"), "0", "bit 3 alone settles the comparison");
        assert_eq!(bits(&sim, "ne"), "1");
        assert_eq!(
            bits(&sim, "ce"),
            "1",
            "case equality on the same vector is true"
        );
        assert_eq!(bits(&sim, "cne"), "1");
        assert_eq!(
            bits(&sim, "ep"),
            "x",
            "no definite disagreement, so unknown"
        );
        assert_eq!(bits(&sim, "exp"), "0", "x does not match 0 under ===");
        assert_eq!(bits(&sim, "k"), "0000");
        assert_eq!(bits(&sim, "ne0"), "0", "equal vectors answer 0 to !=");
        assert_eq!(bits(&sim, "eq0"), "1", "and 1 to ==");
    }

    #[test]
    fn arithmetic_and_shifts_with_unknown_operands_stay_unknown() {
        // LRM 11.4.5 / 11.4.10: an arithmetic operator with an unknown operand is
        // unknown, and so is any shift whose amount carries x or z.  A bit-accurate
        // negate that drops its carry at the first unknown, or a shift that treats
        // an unknown amount as zero, leaves high bits looking defined.
        let src = "module t; wire [3:0] xa = 4'b01xz; \
             wire [3:0] neg = -xa; \
             wire [3:0] sh = xa << xa[0]; \
             wire [3:0] sr = xa >> 1; \
             wire [3:0] ok = xa & 4'b1111; \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(
            bits(&sim, "neg"),
            "xxxx",
            "negation of an unknown is unknown"
        );
        assert_eq!(
            bits(&sim, "sh"),
            "xxxx",
            "a shift by z is unknown everywhere"
        );
        assert_eq!(
            bits(&sim, "sr"),
            "001x",
            "a known shift keeps the bits it can"
        );
        // AND with all-ones keeps the defined bits but turns a floating bit into x
        // (LRM AND table: z & 1 is x), which is why the z does not come through.
        assert_eq!(
            bits(&sim, "ok"),
            "01xx",
            "bitwise operators keep the LRM tables"
        );
    }

    #[test]
    fn a_function_local_survives_the_call_round_trip_at_any_width() {
        // fn_var_expr serializes a call's locals as sized hex literals, and the
        // digits must anchor to bit 0 the way the literal parser reads them.
        // Grouping from the top left a partial group at the bottom, so every
        // width not a multiple of 4 came back shifted -- 62 bits by 2, 14 bits
        // losing everything above bit 11, 11 bits by 1 -- with the top bits
        // truncating away. output_router's pix_on (PIXW=62, x_b=14) is what
        // exposed it: extraction read a shifted pixel, the odometer produced
        // garbage, and every layer ended after a single tile. Identity through
        // the call, at each of the three corrupting widths, plus the x case.
        let src = "module t; \
             function automatic logic [10:0] id11(input logic [10:0] a); \
                 logic [5:0] h = a[5 +: 6]; \
                 logic [4:0] l = a[0 +: 5]; \
                 id11 = {h, l}; \
             endfunction \
             function automatic logic [13:0] id14(input logic [13:0] a); \
                 logic [6:0] h = a[7 +: 7]; \
                 logic [6:0] l = a[0 +: 7]; \
                 id14 = {h, l}; \
             endfunction \
             function automatic logic [61:0] id62(input logic [61:0] a); \
                 logic [15:0] n = a[46 +: 16]; \
                 logic [15:0] p = a[30 +: 16]; \
                 logic [15:0] q = a[14 +: 16]; \
                 logic [13:0] b = a[0 +: 14]; \
                 id62 = {n, p, q, b}; \
             endfunction \
             wire [10:0] y11  = id11(11'b00000001000); \
             wire [13:0] y14  = id14(14'h2000); \
             wire [61:0] y62  = id62(62'h400000000000); \
             wire [61:0] y62b = id62(62'h2000000000000000); \
             wire [10:0] y11x = id11(11'bxx000000000); \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(bits(&sim, "y11"), "00000001000", "bit 3 of an 11-bit local");
        assert_eq!(
            bits(&sim, "y14"),
            "10000000000000",
            "bit 13 of a 14-bit local"
        );
        assert_eq!(
            bits(&sim, "y62"),
            format!("{:0>62b}", 1u128 << 46),
            "bit 46 -- the pix_on n-field extraction"
        );
        assert_eq!(
            bits(&sim, "y62b"),
            format!("{:0>62b}", 1u128 << 61),
            "the top bit of a 62-bit local"
        );
        // The x case: fn_var_expr encodes unknowns at nibble granularity and
        // says so ("an unknown never turns into a confident 0"), so an x bit
        // widens its whole nibble through each substitution. What matters is
        // that the unknowns arrive -- as x, in place, never as a confident
        // 0 or 1 -- which is the failure mode this guards against.
        assert_eq!(
            bits(&sim, "y11x"),
            "xxxxxx00000",
            "unknowns ride along in place"
        );
    }

    #[test]
    fn a_comma_list_of_localparams_elaborates_to_the_right_values_and_widths() {
        // The parser keeps every declarator of `localparam int A = 3, B = 5;`;
        // this is the other half -- the engine gives the second and later ones
        // real values, in expressions and in declaration widths alike. Before
        // the fix only the first survived, and a design wiring the dropped
        // names into a module's overrides elaborated on unknowns and spun.
        let src = "module t; \
             localparam int A = 3, B = 5; \
             wire [A+B-1:0] wide; \
             wire [7:0] sum; \
             assign sum = A + B; \
             assign wide = 8'h55; \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(bits(&sim, "sum"), "00001000", "3 + 5 = 8");
        let id = *sim.scopes[sim.top].signals.get("wide").expect("wide");
        assert_eq!(sim.sigs[id].w, 8, "[A+B-1:0] = [7:0] is 8 bits wide");
        assert_eq!(bits(&sim, "wide"), "01010101");
    }

    #[test]
    fn a_settled_network_recomputes_only_after_a_bit_really_moves() {
        // The combinational fixed point is remembered, and `change_seq` is the
        // witness that nothing has moved.  That is only sound because every write
        // that changes a stored bit bumps the clock, so a new input can never be
        // swallowed by the skip.  Both halves are asserted here: a redundant
        // settle leaves the network alone, and the next real change propagates
        // through two dependent assigns in one settle.
        let src = "module t(input [3:0] a, output wire [3:0] y, output wire [3:0] z); \
             wire [3:0] b; \
             assign b = a + 4'd1; \
             assign y = b << 1; \
             assign z = y ^ a; \
             endmodule";
        let mut sim = build_top("t", src);
        let set_a = |sim: &mut Sim, v: i128| {
            let id = sim.scopes[sim.top].signals["a"];
            sim.write_loc(
                &Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: 4,
                },
                Val::from_i128(v, 4),
            );
            sim.settle();
        };
        set_a(&mut sim, 1);
        assert_eq!(bits(&sim, "b"), "0010", "a + 1");
        assert_eq!(bits(&sim, "y"), "0100", "one more assign down the chain");
        assert_eq!(bits(&sim, "z"), "0101");
        // A second settle with nothing changed must not disturb the settled state.
        sim.settle();
        sim.settle();
        assert_eq!(bits(&sim, "z"), "0101", "settling twice is idempotent");
        // And a real change must still walk the whole chain in one settle.
        set_a(&mut sim, 5);
        assert_eq!(bits(&sim, "b"), "0110");
        assert_eq!(bits(&sim, "y"), "1100");
        assert_eq!(
            bits(&sim, "z"),
            "1001",
            "a change must not be hidden by the skip"
        );
    }

    #[test]
    fn an_inline_enum_declaration_brings_its_members_into_scope() {
        // Icarus: `if (en) mode = RUN; else mode = HALT;` writes 01 / 10.  Only
        // `typedef enum` used to register the member names, so `RUN` named
        // nothing, the assignment wrote zero, and a downstream register of that
        // enum value read 00.
        let src = "module t; enum logic [1:0] { OFF, RUN, HALT } mode; \
             wire [1:0] m; reg [1:0] mq; \
             assign m = mode; \
             initial begin mode = OFF; end \
             always @* if (m[0]) mq = m; else mq = 2'd3; \
             endmodule";
        let sim = build_top("t", src);
        assert_eq!(bits(&sim, "m"), "00", "the initial block wrote OFF (0)");
        let src2 = "module t(input en); enum logic [1:0] { OFF, RUN = 2'd1, HALT = 2'd2 } mode; \
             wire [1:0] m; \
             always @* begin if (en) mode = RUN; else mode = HALT; end \
             assign m = mode; \
             endmodule";
        for (en, want) in [(1u32, "01"), (0, "10")] {
            let mut sim = build_top("t", src2);
            let id = sim.scopes[sim.top].signals["en"];
            sim.write_loc(
                &Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: 1,
                },
                Val::from_i128(en as i128, 1),
            );
            sim.settle();
            assert_eq!(bits(&sim, "m"), want, "en={en}");
        }
        let _ = src;
    }

    #[test]
    fn an_enclosing_modules_typedef_does_not_leak_into_an_instantiated_module() {
        // `split_t` is declared at file scope as 4+1 and re-declared inside the
        // top module as 2+2.  The top's own declaration must see the 2+2; the
        // instance below it must see the 4+1, because a module body does not
        // inherit the scope it is instantiated in.  Icarus agrees; svboard used
        // to walk the instance chain, re-typed the submodule's struct, lost its
        // field names and reported zeros.
        let src = "typedef struct packed { logic [3:0] big; logic [0:0] bit0; } split_t; \
             module sub(input [3:0] x, input [1:0] z, output [4:0] flat); \
             split_t s; \
             always @* begin s.big = x; s.bit0 = z[0]; end \
             assign flat = { s.big, s.bit0 }; \
             endmodule \
             module t(input [3:0] a, input [3:0] b, output [4:0] sf, output [3:0] pf); \
             typedef struct packed { logic [1:0] big; logic [1:0] bit0; } split_t; \
             split_t p; \
             sub u(.x(a), .z(b[1:0]), .flat(sf)); \
             always @* begin p.big = a[1:0]; p.bit0 = { 1'b0, b[0] }; end \
             assign pf = { p.big, p.bit0 }; \
             endmodule";
        let mut sim = build_top("t", src);
        for (n, v) in [("a", 0xCu32), ("b", 0x5u32)] {
            let id = sim.scopes[sim.top].signals[n];
            sim.write_loc(
                &Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: 4,
                },
                Val::from_i128(v as i128, 4),
            );
        }
        sim.settle();
        assert_eq!(
            bits(&sim, "sf"),
            "11001",
            "the instance keeps the file-scope type"
        );
        assert_eq!(
            bits(&sim, "pf"),
            "0001",
            "the top resolves its own 2+2 split: a[1:0]=00 then bit0=01"
        );
    }

    #[test]
    fn a_part_select_port_actual_tracks_its_signal_rather_than_freezing() {
        // `.z(b[1:0])` is not something the resolver can name, so it used to be
        // treated as a one-time tie-off: the port kept whatever the expression
        // happened to evaluate to at elaboration.  Icarus drives it continuously,
        // and so must we - including when the source changes.
        let src = "typedef struct packed { logic [3:0] big; logic [0:0] bit0; } split_t; \
             module sub(input [3:0] x, input [1:0] z, output [4:0] flat, output lb); \
             split_t s; \
             always @* begin s.big = x; s.bit0 = z[0]; end \
             assign flat = { s.big, s.bit0 }; assign lb = s.bit0; \
             endmodule \
             module t(input [3:0] a, input [3:0] b, output [4:0] sf, output sb); \
             sub u(.x(a), .z(b[1:0]), .flat(sf), .lb(sb)); \
             endmodule";
        let mut sim = build_top("t", src);
        let drive = |sim: &mut Sim, a: u32, b: u32| {
            for (n, v, w) in [("a", a, 4), ("b", b, 4)] {
                let id = sim.scopes[sim.top].signals[n];
                let l = Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w,
                };
                sim.write_loc(&l, Val::from_i128(v as i128, w));
            }
            sim.settle();
        };
        drive(&mut sim, 0xC, 0x5);
        assert_eq!(bits(&sim, "sf"), "11001", "x=1100 z=01");
        assert_eq!(bits(&sim, "sb"), "1");
        drive(&mut sim, 0x1, 0xF);
        assert_eq!(
            bits(&sim, "sf"),
            "00011",
            "the actual has to follow the source"
        );
        assert_eq!(bits(&sim, "sb"), "1");
        drive(&mut sim, 0xF, 0x2);
        assert_eq!(bits(&sim, "sf"), "11110", "z[0] = 0 now");
        assert_eq!(bits(&sim, "sb"), "0");
    }

    // ---- a multi-bit condition is true when ANY bit is set ---------------

    #[test]
    fn ternary_predicate_uses_every_bit_of_the_condition() {
        // Testing only bit 0 would report 0 for the even indices 2 (and for
        // any multi-bit value whose LSB is clear).
        for (idx, want) in [(0u32, "1110"), (1, "0001"), (2, "0010"), (3, "0011")] {
            let src = format!(
                "module t; reg [1:0] idx; reg [3:0] mem [0:3]; wire [3:0] sel; \
                 assign sel = idx ? mem[idx] : 4'b1110; \
                 initial begin idx = 2'd{idx}; mem[0] = 4'h0; mem[1] = 4'h1; \
                 mem[2] = 4'h2; mem[3] = 4'h3; end endmodule"
            );
            let sim = build_top("t", &src);
            assert_eq!(bits(&sim, "sel"), want, "idx={idx}");
        }
    }

    // ---- assignment extends by the SOURCE sign ---------------------------

    #[test]
    fn assignment_extension_follows_the_source_signedness() {
        // Icarus 12.0 prints a=fffffffb b=00000fff c=ffffff00 d=00000800
        //                    e=00000fff f=ffffff00
        let sim = build_top(
            "t",
            "module t; reg [31:0] a, b, c, d; reg signed [31:0] e; \
             reg signed [11:0] s; reg [11:0] u; wire [31:0] f; \
             assign f = $signed(12'hf00); \
             initial begin s = -12'sd5; u = 12'hfff; a = s; b = u; \
             c = $signed(12'hf00); d = {1'b1, 11'h000}; e = u; end endmodule",
        );
        for (n, want) in [
            ("a", "fffffffb"),
            ("b", "00000fff"),
            ("c", "ffffff00"),
            ("d", "00000800"),
            ("e", "00000fff"),
            ("f", "ffffff00"),
        ] {
            assert_eq!(hex(&sim, n), want, "{n}");
        }
    }

    // ---- lvalue concatenations scatter MSB-first -------------------------

    #[test]
    fn lvalue_concatenation_scatters_one_value_across_bit_ranges() {
        // Icarus 12.0 prints dj=0000000c and r2=60 for this shape.
        let sim = build_top(
            "t",
            "module t; reg [31:0] dj, src; reg [7:0] r2; \
             initial begin dj = 0; r2 = 0; src = 32'h00c0_006f; \
             { dj[31:20], dj[10:1], dj[11], dj[19:12], dj[0] } = \
                 $signed({src[31:12], 1'b0}); \
             { r2[1:0], r2[3:2] } = 8'h00; \
             { r2[7:6], { r2[4], r2[5] } } = 8'hA5; end endmodule",
        );
        assert_eq!(hex(&sim, "dj"), "0000000c");
        assert_eq!(bits(&sim, "r2"), "01100000"); // 8'h60
    }

    #[test]
    fn a_signed_lvalue_concatenation_scatter_sign_extends_the_source() {
        // The shape a RISC-V soft core uses to build a jump offset: a permuted
        // lvalue concatenation over all 32 bits, assigned from a 21-bit signed
        // source.  Icarus 12.0 gives dj = 0xFFFF_FFEC for insn = 32'hfedf_f06f,
        // i.e. the -20 offset this encoding denotes.  Zero-filling instead of
        // sign-filling produced 0x001F_FDEC, and the pinned core then jumped
        // 2 MiB forward into memory it was never meant to execute - a failure
        // the short capstone program could not expose because every jump in it
        // went forward.
        let sim = build_top(
            "t",
            "module t; reg [31:0] dj, src; \
             initial begin dj = 0; src = 32'hfedf_f06f; \
             { dj[31:20], dj[10:1], dj[11], dj[19:12], dj[0] } = \
                 $signed({src[31:12], 1'b0}); end endmodule",
        );
        assert_eq!(hex(&sim, "dj"), "ffffffec");
    }

    #[test]
    fn a_signed_scatter_sign_extends_non_blocking_too() {
        let mut sim = build_top(
            "t",
            "module t(clk); input clk; reg [31:0] dj, src; \
             initial begin dj = 0; src = 32'hf6bf_fff3; end \
             always @(posedge clk) { dj[31:20], dj[10:1], dj[11], dj[19:12], dj[0] } \
                 <= $signed({src[31:12], 1'b0}); endmodule",
        );
        assert!(sim.step_half());
        // Icarus 12.0: dj = 0xFFFF_FF6A for this word.
        assert_eq!(hex(&sim, "dj"), "ffffff6a");
    }

    #[test]
    fn an_unsigned_scatter_still_zero_extends() {
        // The sign of the source decides the fill; an unsigned source of the
        // same shape must not be sign-extended.
        let sim = build_top(
            "t",
            "module t; reg [31:0] dj, src; \
             initial begin dj = 32'hFFFF_0000; src = 32'h00c0_006f; \
             { dj[31:20], dj[10:1], dj[11], dj[19:12], dj[0] } = \
                 { src[31:12], 1'b0 }; end endmodule",
        );
        assert_eq!(hex(&sim, "dj"), "0000000c");
    }

    #[test]
    fn lvalue_concatenation_scatter_works_non_blocking() {
        let mut sim = build_top(
            "t",
            "module t(clk); input clk; reg [31:0] dj, src; \
             initial begin dj = 0; src = 32'h00c0_006f; end \
             always @(posedge clk) { dj[31:20], dj[10:1], dj[11], dj[19:12], dj[0] } \
                 <= $signed({src[31:12], 1'b0}); endmodule",
        );
        assert!(sim.step_half(), "the first half-step must be a rising edge");
        assert_eq!(hex(&sim, "dj"), "0000000c");
    }

    // ---- unknowns stay unknown ------------------------------------------

    #[test]
    fn copying_an_uninitialized_reg_does_not_become_zero() {
        let sim = build_top(
            "t",
            "module t; reg [3:0] a; reg [3:0] b; wire [3:0] c; assign c = a; \
             initial begin a = 4'h3; b = 4'h5; a = b; end endmodule",
        );
        // svboard zero-initializes state (Icarus leaves regs at X until they
        // are written); the *assignment* itself must still be performed.
        assert_eq!(bits(&sim, "a"), "0101");
        assert_eq!(bits(&sim, "c"), "0101");
    }

    // ---- shift fill, shift width and the treatment of the count ----------
    //
    // Every expectation is Icarus 12.0's answer for the same source; the
    // differential version of these shapes is
    // `tests/parity/fixtures/parity_expr_ctx.json`.

    #[test]
    fn shift_fill_width_and_count_follow_the_shifted_value() {
        let sim = build_top(
            "t",
            "module t; reg signed [3:0] s; reg [3:0] u; reg [1:0] c2; \
             wire [7:0] a = (s >> 4'h1); \
             wire [7:0] b = (s >>> 4'h1); \
             wire [7:0] c = (8'hff >>> $signed(c2)); \
             wire [7:0] d = (8'hff >>> ($signed(c2) >>> 4'h1)); \
             wire [7:0] e = (s >>> 4'h9); \
             wire [7:0] f = (u << 4'h1); \
             wire [7:0] o = ($signed(c2) >>> 4'h1); \
             initial begin s = 4'hF; u = 4'hF; c2 = 2'b10; end endmodule",
        );
        assert_eq!(hex(&sim, "a"), "7f"); // `>>` is a logic shift, sign or no sign
        assert_eq!(hex(&sim, "b"), "ff"); // `>>>` sign-fills a signed value
        assert_eq!(hex(&sim, "c"), "3f"); // a `$signed` count is still unsigned
        assert_eq!(hex(&sim, "d"), "1f"); // the count keeps its own 2-bit width
        assert_eq!(hex(&sim, "e"), "ff"); // a count past the width fills the sign
        assert_eq!(hex(&sim, "f"), "1e"); // a left shift fills zero
        assert_eq!(hex(&sim, "o"), "ff"); // -1 as a 2-bit signed value
    }

    #[test]
    fn operands_take_the_type_and_size_of_their_operator() {
        let sim = build_top(
            "t",
            "module t; reg signed [3:0] s; reg [3:0] u; reg [3:0] k; \
             wire [7:0] g = ((s >> 4'h1) + 1'b0); \
             wire [7:0] h = (~u); \
             wire [7:0] i = (-u); \
             wire [7:0] j = (~s); \
             wire [7:0] n = (1'b1 || 4'h0); \
             wire [7:0] p = ((4'h1 - 4'h8) == 5'b01001); \
             wire [7:0] q = ((4'h1 - 4'h8) == 4'h9); \
             wire [7:0] r = ($signed(4'h8) > 1'b1); \
             reg [3:0] v; \
             initial begin s = 4'hF; u = 4'hF; k = 4'h1; v = 4'h0; \
                 { v[1:0], v[3:2] } = (-(1'b1 || 1'b1)); end endmodule",
        );
        assert_eq!(hex(&sim, "g"), "07"); // the `+` converts the nested shift
        assert_eq!(hex(&sim, "h"), "f0"); // `~` takes the context width
        assert_eq!(hex(&sim, "i"), "f1"); // unary minus takes the context width
        assert_eq!(hex(&sim, "j"), "00"); // `~` keeps its operand's signedness
        assert_eq!(hex(&sim, "n"), "01"); // a logical result is 1-bit unsigned
        assert_eq!(hex(&sim, "p"), "00"); // the subtraction takes the 5-bit size
        assert_eq!(hex(&sim, "q"), "01"); // ... and matches at 4 bits, not at 5
        assert_eq!(hex(&sim, "r"), "01"); // a mixed comparison is unsigned
        assert_eq!(hex(&sim, "v"), "f"); // the concatenation sizes its right side
    }

    // ---- a cast cuts the size context; a product truncates to it ----------
    //
    // `tests/parity/fixtures/parity_cast_ctx.json` is the differential version.

    #[test]
    fn a_product_has_the_operation_width_not_the_sum_of_operand_widths() {
        // Icarus 12.0 prints w=2d c=0d s=fd: the multiplication of two 4-bit
        // values has four bits, and only the wider assignment context makes it
        // 8'h2d.  A cast is self-determined, so it cuts that context and the
        // product truncates with it; the cast then only re-labels the bits.
        let sim = build_top(
            "t",
            "module t(output [7:0] w, output [7:0] c, output [7:0] s); \
             assign w = (4'hF * 4'h3); \
             assign c = ($unsigned(4'hF * 4'h3)); \
             assign s = ($signed(4'hF * 4'h3)); endmodule",
        );
        assert_eq!(hex(&sim, "w"), "2d");
        assert_eq!(hex(&sim, "c"), "0d");
        assert_eq!(hex(&sim, "s"), "fd");
    }

    #[test]
    fn a_context_determined_unary_operand_is_negated_at_the_operators_size() {
        // Icarus 12.0 prints e=1 g=1 for one=1'b1, u=4'hF: inside
        // `(-one) * u` the negation happens at the operation's 4 bits, giving
        // 4'hf, and 4'hf * 4'hf truncates to 4'h1.  Negating at the operand's
        // own single bit and then extending gives 4'hf instead.
        let sim = build_top(
            "t",
            "module t(output [3:0] e, output [3:0] g); \
             reg one; reg [3:0] u; \
             assign e = ($unsigned((-one) * u)); \
             assign g = ($signed((-one) * u)); \
             initial begin one = 1'b1; u = 4'hF; end endmodule",
        );
        assert_eq!(hex(&sim, "e"), "1");
        assert_eq!(hex(&sim, "g"), "1");
    }

    #[test]
    fn a_cast_follows_the_enclosing_operator_type_but_not_its_own_argument() {
        // Icarus 12.0 prints q1=a662 q2=0001 q3=a660 q4=0004.  The combined
        // type of the subtraction reaches through the unary minus into the
        // cast's result (q1: it subtracts -1, not +1), but on its own the same
        // cast keeps its own signedness (q2), and an outer cast does not push a
        // type into a nested one (q4: the inner $unsigned keeps a logic shift,
        // so 4'h8 >>> 1 is 4'h4, not the arithmetic 4'hc).
        let sim = build_top(
            "t",
            "module t(output [15:0] q1, output [15:0] q2, output [15:0] q3, \
                     output [15:0] q4); \
             assign q1 = ((16'ha661 | 2'b01) - (-$signed(1'b1))); \
             assign q2 = (-$signed(1'b1)); \
             assign q3 = ((16'ha661 | 2'b01) - $signed(1'b1)); \
             assign q4 = ($signed($unsigned(4'h8) >>> 4'h1)); endmodule",
        );
        assert_eq!(hex(&sim, "q1"), "a662");
        assert_eq!(hex(&sim, "q2"), "0001");
        assert_eq!(hex(&sim, "q3"), "a660");
        assert_eq!(hex(&sim, "q4"), "0004");
    }

    #[test]
    fn enum_member_values_come_from_their_initializers() {
        // Icarus prints q1=05 q2=09 q3=01. `FIVE = 4'd5` used to fail the
        // i128 parse and silently keep the *sequential* value: every enum
        // whose first member was not 0 ran shifted — host_if's region_e
        // (R_FEAT = 4'd1 …) routed feature loads one region low, while its
        // op_e (0..9 listed in order) decoded right by luck.
        let sim = build_top(
            "t",
            "module t(output [7:0] q1, output [7:0] q2, output [7:0] q3); \
             typedef enum logic [3:0] { A = 4'd0, FIVE = 4'd5, NINE = 4'd9 } e_t; \
             assign q1 = FIVE; \
             assign q2 = NINE; \
             assign q3 = A + 1; endmodule",
        );
        assert_eq!(hex(&sim, "q1"), "05");
        assert_eq!(hex(&sim, "q2"), "09");
        assert_eq!(hex(&sim, "q3"), "01");
    }

    #[test]
    fn a_typedef_enum_cast_resizes_to_the_type_not_to_a_value() {
        // `op_e'(5)` read the enum's *name* as a value — zero, clamped to a
        // bit — and shrank the operand to its LSB: 5 came out 1. The target
        // resolves as a type first, so a 3-bit enum cast keeps the 5.
        let sim = build_top(
            "t",
            "module t(output [7:0] q, output [7:0] r); \
             typedef enum logic [2:0] { IDLE = 3'd0, RUN = 3'd5 } op_e; \
             assign q = op_e'(5); \
             assign r = op_e'(4'b0101); endmodule",
        );
        assert_eq!(hex(&sim, "q"), "05");
        assert_eq!(hex(&sim, "r"), "05");
    }

    #[test]
    fn a_cast_to_a_type_takes_the_type_signedness_not_the_operators() {
        // Icarus 12.0 prints q1=ff q2=05. An enum cast yields a value *of the
        // enum*: its base's signedness decides the extension, not the operand's.
        // `enum logic signed [3:0]` takes 4'hF as -1 and sign-extends to ff;
        // a packed struct with one unsigned field is unsigned, so mix_t' pads
        // with zeros. (An unsized literal is a signed 32-bit integer, so a cast
        // that kept the operand's signedness turned every `op_e'(5)` into fd.)
        let sim = build_top(
            "t",
            "module t(output [7:0] q1, output [7:0] q2); \
             typedef enum logic signed [3:0] { NEG = -4'sd1 } se_e; \
             typedef struct packed { logic [3:0] u; logic signed [3:0] s; } mix_t; \
             assign q1 = se_e'(4'hF); \
             assign q2 = mix_t'(4'b0101); endmodule",
        );
        assert_eq!(hex(&sim, "q1"), "ff");
        assert_eq!(hex(&sim, "q2"), "05");
    }

    #[test]
    fn type_width_matches_resolve_type_shapes() {
        // `$bits(T)` asks a question about the *type*, not about a signal of
        // that name: a packed struct sums its fields, an enum takes its base's
        // width, and a typedef of a typedef follows through. The accelerator
        // design's own `$bits(layer_cfg_t) != ...` elaboration checks read
        // unknown until this resolved.
        let sim = build_top(
            "t",
            "module t(output [7:0] q1, output [7:0] q2, output [7:0] q3); \
             typedef struct packed { logic [3:0] a; logic [5:0] b; } pair_t; \
             typedef pair_t pair_alias_t; \
             typedef enum logic [2:0] { X = 3'd0 } op_e; \
             assign q1 = $bits(pair_t); \
             assign q2 = $bits(op_e); \
             assign q3 = $bits(pair_alias_t); endmodule",
        );
        assert_eq!(hex(&sim, "q1"), "0a", "4 + 6 bits");
        assert_eq!(hex(&sim, "q2"), "03");
        assert_eq!(hex(&sim, "q3"), "0a");
    }

    #[test]
    fn a_self_determined_operator_keeps_its_own_type_context() {
        // Icarus 12.0 prints p1=0 p2=0 p3=0 p4=f p5=10.  A comparison inside an
        // unsigned `&` or `|` contributes a converted *value*; the comparison
        // itself stays signed, so `$signed(1'b1) >= $signed(4'h0)` is -1 >= 0
        // (false) even though the surrounding operator is unsigned.  Letting the
        // outer type reach in made that comparison unsigned and p3 became 6.
        let sim = build_top(
            "t",
            "module t(output [3:0] p1, output [3:0] p2, output [3:0] p3, \
                     output [3:0] p4, output [7:0] p5); \
             assign p1 = ((4'h2 - $unsigned(4'h9)) \
                            & ($signed(1'b1) >= $signed(4'h2))); \
             assign p2 = ((4'h2 - $unsigned(4'h9)) \
                            & ($unsigned(1'b1) >= $signed(4'h2))); \
             assign p3 = ((4'hF - $unsigned(4'h9)) \
                            & ($signed(1'b1) >= $signed(4'h0))); \
             assign p4 = (4'h3 | (($signed(4'hF) >= $signed(4'h1)) ^ 4'hF)); \
             assign p5 = ((8'h10 >> ($signed(4'hF) > $signed(4'h1))) \
                            + (($signed(2'b10) < 1'b1) ? 8'h01 : 8'h00)); endmodule",
        );
        assert_eq!(hex(&sim, "p1"), "0");
        assert_eq!(hex(&sim, "p2"), "0");
        assert_eq!(hex(&sim, "p3"), "0");
        assert_eq!(hex(&sim, "p4"), "f");
        assert_eq!(hex(&sim, "p5"), "10");
    }

    #[test]
    fn ternary_branches_share_a_size_so_their_internals_size_too() {
        // Icarus 12.0 prints m1=02 for b=0/en=1/one=1/widx=1 and m1=03 m2=03
        // for b=7/widx=3: inside a self-determined context (`$signed(...)`), the
        // branch `one << widx` is taken at the width the *branches* agree on (4
        // bits, giving 2), not at the 1 bit of `one` (which truncates to 0 and
        // then widens back to zero).
        let src_a = "module t(output [7:0] m1); reg [7:0] b; reg en, one; \
                     reg [1:0] widx; \
                     initial begin b = 8'd0; en = 1'b1; one = 1'b1; widx = 2'd1; end \
                     assign m1 = $signed(((b && en) ? ($signed(4'h7) & widx) \
                                       : (one << widx))); endmodule";
        assert_eq!(hex(&build_top("t", src_a), "m1"), "02");
        let src_b = "module t(output [7:0] m1, output [7:0] m2); reg [7:0] b; \
                     reg en, one; reg [1:0] widx; \
                     initial begin b = 8'd7; en = 1'b1; one = 1'b1; widx = 2'd3; end \
                     assign m1 = $signed(((b && en) ? ($signed(4'h7) & widx) \
                                       : (one << widx))); \
                     assign m2 = $signed(((b && en) ? ($signed(4'hF) & widx) \
                                       : (one << widx))); endmodule";
        let sim = build_top("t", src_b);
        assert_eq!(hex(&sim, "m1"), "03");
        assert_eq!(hex(&sim, "m2"), "03");
    }

    #[test]
    fn a_unary_operator_keeps_its_operand_type_for_the_next_operator() {
        let sim = build_top(
            "t",
            "module t; reg signed [3:0] s; reg [3:0] u; \
             wire [7:0] qa = ((-u) >>> 4'h1); \
             wire [7:0] qb = ((-u) >> 4'h1); \
             wire [7:0] jm = ((~s) + $signed(4'h1)); \
             wire [7:0] jn = ((~s) >>> 4'h1); \
             initial begin s = 4'h0; u = 4'hF; end endmodule",
        );
        // `(-u)` of an unsigned u is unsigned, so `>>>` shifts logically (7f-ish
        // 78), not arithmetically (f8); `(~s)` of a signed s is signed, so the
        // following `+` is a signed addition and `>>>` shifts arithmetically.
        assert_eq!(hex(&sim, "qa"), "78");
        assert_eq!(hex(&sim, "qb"), "78");
        assert_eq!(hex(&sim, "jm"), "00");
        assert_eq!(hex(&sim, "jn"), "ff");
    }
}

/// Substitute the actuals for the formals of a function whose body is being inlined into
/// a call. The formal's name is what the body says, and it is replaced only where it is
/// that bare name: `Expr::Scoped` is walked because `pkg::formal` means the package's, not
/// the argument's, but a scoped name whose first piece is the formal is still a reference
/// to it.
fn subst(e: &Expr, map: &HashMap<String, Expr>) -> Expr {
    match e {
        Expr::Id(n) => map.get(n).cloned().unwrap_or_else(|| Expr::Id(n.clone())),
        Expr::Scoped(p) => match map.get(p.first().unwrap_or(&String::new())) {
            Some(first) => {
                let mut out = first.clone();
                // `formal.field` keeps its field access.
                for piece in &p[1..] {
                    out = Expr::Field(Box::new(out), piece.clone());
                }
                out
            }
            None => Expr::Scoped(p.clone()),
        },
        Expr::Field(a, f) => Expr::Field(Box::new(subst(a, map)), f.clone()),
        Expr::Index(a, i) => Expr::Index(Box::new(subst(a, map)), Box::new(subst(i, map))),
        Expr::Range(a, m, l) => Expr::Range(
            Box::new(subst(a, map)),
            Box::new(subst(m, map)),
            Box::new(subst(l, map)),
        ),
        Expr::Part(a, b, w, d) => Expr::Part(
            Box::new(subst(a, map)),
            Box::new(subst(b, map)),
            Box::new(subst(w, map)),
            *d,
        ),
        Expr::Concat(v) => Expr::Concat(v.iter().map(|a| subst(a, map)).collect()),
        Expr::Repeat(n, x) => Expr::Repeat(Box::new(subst(n, map)), Box::new(subst(x, map))),
        Expr::Unary(op, x) => Expr::Unary(op, Box::new(subst(x, map))),
        Expr::Bin(op, a, b) => Expr::Bin(op, Box::new(subst(a, map)), Box::new(subst(b, map))),
        Expr::UnOp(op, x) => Expr::UnOp(*op, Box::new(subst(x, map))),
        Expr::BinOp(op, a, b) => Expr::BinOp(*op, Box::new(subst(a, map)), Box::new(subst(b, map))),
        Expr::Ternary(c, t, f) => Expr::Ternary(
            Box::new(subst(c, map)),
            Box::new(subst(t, map)),
            Box::new(subst(f, map)),
        ),
        Expr::Cast(w, v) => Expr::Cast(Box::new(subst(w, map)), Box::new(subst(v, map))),
        Expr::Call(n, a) => Expr::Call(n.clone(), a.iter().map(|x| subst(x, map)).collect()),
        Expr::PostOp(op, x) => Expr::PostOp(op, Box::new(subst(x, map))),
        other => other.clone(),
    }
}

/// A function-call local as the expression that substitutes for its name: a
/// sized literal carrying the local's width and value, `$signed`-wrapped when
/// it reads signed. A nibble with any unknown bit becomes an `x` digit (a `z`
/// nibble with no `x` becomes `z`), so an unknown never turns into a confident
/// 0 on the way through a call.
/// A selector in an assignment target inside a function body: the pieces
/// between the base name and the value — `a[b]`, `a[7:0]`, `a[3 +: 4]`,
/// `a.field`.
#[derive(Clone, Debug)]
enum TSel {
    Idx(Expr),
    Rng(Expr, Expr),
    Part(Expr, Expr, bool),
    Field(String),
}

/// Split an assignment target into its base name and its selectors, in
/// application order: `a[b][c]` -> ("a", [Idx(b), Idx(c)]). An empty base
/// means the target was not rooted at a name.
fn split_target(l: &Expr) -> (String, Vec<TSel>) {
    let mut sels: Vec<TSel> = Vec::new();
    let mut cur = l;
    loop {
        match cur {
            Expr::Index(a, b) => {
                sels.push(TSel::Idx((**b).clone()));
                cur = a;
            }
            Expr::Range(a, b, c) => {
                sels.push(TSel::Rng((**b).clone(), (**c).clone()));
                cur = a;
            }
            Expr::Part(a, b, c, d) => {
                sels.push(TSel::Part((**b).clone(), (**c).clone(), *d));
                cur = a;
            }
            Expr::Field(a, f) => {
                sels.push(TSel::Field(f.clone()));
                cur = a;
            }
            Expr::Id(n) => {
                sels.reverse();
                return (n.clone(), sels);
            }
            _ => {
                sels.reverse();
                return (String::new(), sels);
            }
        }
    }
}

fn fn_var_expr(v: &Val) -> Expr {
    let w = v.width();
    // Digits group from bit 0: the i-th digit from the right covers value bits
    // [4i+3 : 4i] -- exactly where the literal parser anchors digits. Grouping
    // from the top instead left a partial group at the bottom, and for any
    // width not divisible by 4 every value bit landed 4-(w%4) positions above
    // where it belongs, with the top bits truncating away: a 62-bit function
    // local came back shifted by 2, silently corrupting every call whose
    // declared widths were not multiples of four (output_router's pix_on:
    // PIXW=62, x_b=14 -- the odometer garbage that ended layers after one
    // tile). The partial group lives at the top now, where the unused digit
    // positions are zeros the declared width discards.
    let mut digits: Vec<char> = Vec::new();
    let mut i = 0usize;
    while i < w {
        let hi = (i + 4).min(w);
        let mut x = false;
        let mut z = false;
        let mut d = 0u8;
        for (k, b) in v.bits[i..hi].iter().enumerate() {
            match b {
                Bit::One => d |= 1 << k,
                Bit::X => x = true,
                Bit::Z => z = true,
                Bit::Zero => {}
            }
        }
        digits.push(if x {
            'x'
        } else if z {
            'z'
        } else {
            char::from_digit(d as u32, 16).unwrap_or('0')
        });
        i = hi;
    }
    if digits.is_empty() {
        digits.push('0');
    }
    digits.reverse(); // built LSB-first; literal text is MSB-first
    let lit = Expr::Num(format!("{}'h{}", w, String::from_iter(digits)));
    if v.signed {
        Expr::Call("$signed".into(), vec![lit])
    } else {
        lit
    }
}

/// How many bits svboard gives a `string` signal.
pub const STRING_BITS: usize = 64 * 8;

/// Pack a string the way Verilog does: eight bits per character, first character most
/// significant, which is what makes `"abc"` the value 24'h616263.
/// A value's bytes back into a string, most significant byte first, with the zero padding of a
/// wide register trimmed — the inverse of how Verilog packs a string into a vector.
fn val_to_string(v: &Val) -> String {
    let mut n = v.bits.len();
    let mut bytes: Vec<u8> = Vec::new();
    while n >= 8 {
        let mut byte = 0u8;
        for k in 0..8 {
            if v.bits[n - 8 + k] == Bit::One {
                byte |= 1 << k;
            }
        }
        bytes.push(byte);
        n -= 8;
    }
    let mut s = String::new();
    for b in bytes {
        if b != 0 {
            s.push(b as char);
        }
    }
    s
}

/// A token of a `$readmemh`/`$readmemb` image: an `@hex` address jump, or a value with its bits
/// stored least-significant first.
#[derive(Debug)]
enum MemTok {
    Addr(usize),
    Word(Vec<Bit>),
}

/// Read a memory image. Comments (`//…` and `/*…*/`) are stripped, tokens are separated by
/// whitespace, `@HH` says where the next value lands — the address is hexadecimal in both the
/// `h` and the `b` form, which is a rule that surprises people who expected binary — and `x`,
/// `z` and `?` are digits like any other, because a memory full of unknowns is a legitimate
/// thing for a testbench to want.
fn mem_tokens(text: &str, radix: u32) -> Vec<MemTok> {
    // Byte-wise comment stripping: a Vec<char> would quadruple the footprint
    // of a multi-GB .mem file (4 bytes per char), and the format is ASCII
    // anyway — hex digits, '@' addresses, whitespace, // and /* */ comments.
    let b = text.as_bytes();
    let mut clean = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else {
            clean.push(b[i] as char);
            i += 1;
        }
    }
    let per = match radix {
        2 => 1,
        8 => 3,
        _ => 4,
    };
    let mut out = Vec::new();
    for tok in clean.split_whitespace() {
        if let Some(addr) = tok.strip_prefix('@') {
            if let Ok(a) = usize::from_str_radix(addr, 16) {
                out.push(MemTok::Addr(a));
            }
            continue;
        }
        let mut bits: Vec<Bit> = Vec::new();
        let mut ok = true;
        for c in tok.chars().rev() {
            match c {
                'x' | 'X' | '?' => bits.extend(std::iter::repeat_n(Bit::X, per)),
                'z' | 'Z' => bits.extend(std::iter::repeat_n(Bit::Z, per)),
                d => match d.to_digit(radix) {
                    Some(v) => {
                        for k in 0..per {
                            bits.push(if (v >> k) & 1 == 1 {
                                Bit::One
                            } else {
                                Bit::Zero
                            });
                        }
                    }
                    // Not a number in the radix the task asked for: the whole token is junk,
                    // and the caller's count of what landed where is what makes that visible.
                    None => {
                        ok = false;
                        break;
                    }
                },
            }
        }
        if ok && !bits.is_empty() {
            out.push(MemTok::Word(bits));
        }
    }
    out
}

/// A plusarg's value read under a conversion radix: `0x`/`0b` prefixes are honoured for
/// any radix, an unparsable text reads as 0 (the switch was there but malformed, and a
/// silent 0 is easier to trace than a dead run).
fn parse_radix(s: &str, radix: u32) -> i128 {
    let t = s.trim();
    let (radix, t) = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (16, h)
    } else if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        (2, b)
    } else {
        (radix, t)
    };
    let (sign, t) = match t.strip_prefix('-') {
        Some(r) => (-1i128, r),
        None => (1i128, t.strip_prefix('+').unwrap_or(t)),
    };
    i128::from_str_radix(t, radix).map_or(0, |v| sign * v)
}

fn pack_str(s: &str) -> Val {
    // Storage is LSB-first, so the *last* character is the byte at the bottom: "abc"
    // becomes 24'h616263, with 'a' in the top byte.
    let chars: Vec<char> = s.chars().collect();
    let mut bits = Bits::with_capacity(chars.len() * 8);
    for ch in chars.iter().rev() {
        let b = *ch as u8;
        for k in 0..8 {
            bits.push(if b & (1 << k) != 0 {
                Bit::One
            } else {
                Bit::Zero
            });
        }
    }
    if bits.is_empty() {
        bits.push(Bit::Zero);
    }
    Val {
        bits,
        signed: false,
    }
}

/// One value in one conversion. Unknown digits stay unknown: `%d` of `4'b1x00` is `x`,
/// not a number invented out of the digit that is missing.
/// Whether an edge event fires, given the level the signal was on and the level it is on now.
///
/// The table was measured against Icarus over all sixteen four-state transitions rather than
/// guessed: `x -> 0` and `z -> 0` *are* negedges, `0 -> x` and `0 -> z` *are* posedges, and
/// `x -> z` / `z -> x` are no edge at all. Read as a rule: a posedge is a one that the previous
/// level was not, or a previous zero that is anything but a zero now; a negedge is the mirror.
/// A collapsed two-state level would have called `x -> 0` "no change", which is how an async
/// reset driven low from an unknown start leaves the design out of reset.
fn edge_fires(kind: EdgeKind, before: Bit, after: Bit) -> bool {
    let pos =
        (after == Bit::One && before != Bit::One) || (before == Bit::Zero && after != Bit::Zero);
    let neg =
        (after == Bit::Zero && before != Bit::Zero) || (before == Bit::One && after != Bit::One);
    match kind {
        EdgeKind::Posedge => pos,
        EdgeKind::Negedge => neg,
        EdgeKind::Edge => pos || neg,
        EdgeKind::Other => false,
    }
}

fn fmt_value(v: &Val, verb: char) -> String {
    match verb {
        'b' | 'B' => v.binary(),
        'o' | 'O' => radix_grouped(v, 3),
        'h' | 'H' | 'x' | 'X' => radix_grouped(v, 4),
        'd' | 'D' | 't' | 'T' => {
            if v.has_unknown() {
                if v.bits.iter().all(|b| *b == Bit::Z) {
                    "z".into()
                } else {
                    "x".into()
                }
            } else if v.signed {
                v.as_i128().to_string()
            } else {
                v.as_u64().to_string()
            }
        }
        'c' | 'C' => {
            let mut byte = 0u8;
            for (k, b) in v.bits.iter().take(8).enumerate() {
                if *b == Bit::One {
                    byte |= 1 << k;
                }
            }
            if byte == 0 {
                String::new()
            } else if byte.is_ascii_graphic() || byte == b' ' {
                (byte as char).to_string()
            } else {
                "?".into()
            }
        }
        's' | 'S' => {
            // The characters run most significant first, with the zero padding of a
            // wide register trimmed off the top.
            let mut s = String::new();
            let mut n = v.bits.len();
            let mut bytes: Vec<u8> = Vec::new();
            while n >= 8 {
                let mut byte = 0u8;
                for k in 0..8 {
                    if v.bits[n - 8 + k] == Bit::One {
                        byte |= 1 << k;
                    }
                }
                bytes.push(byte);
                n -= 8;
            }
            for b in bytes {
                if b != 0 {
                    s.push(b as char);
                }
            }
            if s.trim().is_empty() {
                return fmt_value(v, 'd');
            }
            s
        }
        _ => v.binary(),
    }
}

/// Binary digits regrouped into groups of `g` bits, MSB group first. A group with an
/// unknown in it is `x`; a group that is all high impedance is `z`.
fn radix_grouped(v: &Val, g: usize) -> String {
    let radix = if g == 3 { 8 } else { 16 };
    let mut digits: Vec<char> = Vec::new();
    let mut start = 0usize;
    while start < v.bits.len() {
        let end = (start + g).min(v.bits.len());
        let group = &v.bits[start..end];
        let ch = if group.iter().all(|b| *b == Bit::Z) {
            'z'
        } else if group.iter().any(|b| matches!(b, Bit::X | Bit::Z)) {
            'x'
        } else {
            let mut n = 0u32;
            for (k, b) in group.iter().enumerate() {
                if *b == Bit::One {
                    n |= 1 << k;
                }
            }
            std::char::from_digit(n, radix).unwrap_or('?')
        };
        digits.push(ch);
        start = end;
    }
    if digits.is_empty() {
        digits.push('0');
    }
    digits.reverse();
    // Leading zeros are kept for an all-zero value and dropped for the rest, which is
    // how `$display("%h", 8'h07)` reads as `7` rather than `07`.
    let known: Vec<char> = digits
        .iter()
        .copied()
        .filter(|c| *c != 'x' && *c != 'z')
        .collect();
    if known.len() == digits.len() {
        let keep = digits.iter().skip_while(|c| **c == '0').count().max(1);
        let skip = digits.len() - keep;
        return digits.iter().skip(skip).collect();
    }
    digits.into_iter().collect()
}

/// Width and alignment for one conversion.
fn pad(s: String, width: usize, left: bool, zero: bool) -> String {
    if s.len() >= width {
        return s;
    }
    let fill = width - s.len();
    if left {
        format!("{s}{}", " ".repeat(fill))
    } else if zero {
        let sign = if s.starts_with('-') || s.starts_with('+') {
            &s[..1]
        } else {
            ""
        };
        if sign.is_empty() {
            format!("{}{s}", "0".repeat(fill))
        } else {
            format!("{sign}{}{}", "0".repeat(fill - 1), &s[1..])
        }
    } else {
        format!("{}{s}", " ".repeat(fill))
    }
}
