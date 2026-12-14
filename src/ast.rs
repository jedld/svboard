// SystemVerilog AST for the synthesizable subset.
#![allow(dead_code)]

#[derive(Clone, Debug)]
pub struct PType {
    pub signed: bool,
    pub is_int: bool,
    pub is_logic: bool,
    pub is_string: bool,
    pub is_real: bool,
    pub dims: Vec<(Expr, Expr)>, // packed dims, msb-first as written
    pub unpacked: Vec<Expr>,     // unpacked array sizes (as msb-ish index bound exprs)
    pub pkg_path: Vec<String>,   // e.g. accel_pkg :: layer_cfg_t
    pub enum_base: Option<Box<PType>>,
    pub struct_fields: Vec<(String, PType)>, // packed struct fields, first = MSB side
    pub enum_members: Vec<(String, i128)>,
    /// Which keyword introduced this type, because it decides what an
    /// *uninitialized* instance of it holds: 0 = unspecified (an implicit net is a
    /// net), 1 = net (wire/tri/...), 2 = variable (reg/logic/bit/int/struct/enum).
    /// Icarus leaves a net at z and a variable at x; a simulator that zeroes both
    /// turns every uninitialized cell into a false 0.
    pub stor: u8,
}

impl PType {
    pub fn new_logic() -> Self {
        PType {
            signed: false,
            is_int: false,
            is_logic: true,
            is_string: false,
            is_real: false,
            stor: 2, // `logic` is a variable
            dims: Vec::new(),
            unpacked: Vec::new(),
            pkg_path: Vec::new(),
            enum_base: None,
            struct_fields: Vec::new(),
            enum_members: Vec::new(),
        }
    }
}

/// Binary operators as an enum. The parse tree keeps `Expr::Bin` with the
/// spelling; the simulator's lowering pass rewrites those to `Expr::BinOp`
/// so evaluation matches on a discriminant instead of comparing `&str`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    LogAnd,
    LogOr,
    Eq,
    CaseEq,
    Ne,
    CaseNe,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Pow,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    /// `~^` / `^~`. Kept as its own variant so lowering is total; the
    /// evaluator currently returns the same zero it used to for the string
    /// fall-through (a known gap, not introduced here).
    BitXnor,
    Shl,
    Shr,
    Ashr,
}

impl BinOp {
    pub fn from_str(op: &str) -> Option<Self> {
        Some(match op {
            "&&" => Self::LogAnd,
            "||" => Self::LogOr,
            "==" => Self::Eq,
            "===" => Self::CaseEq,
            "!=" => Self::Ne,
            "!==" => Self::CaseNe,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            "+" => Self::Add,
            "-" => Self::Sub,
            "*" => Self::Mul,
            "**" => Self::Pow,
            "/" => Self::Div,
            "%" => Self::Rem,
            "&" => Self::BitAnd,
            "|" => Self::BitOr,
            "^" => Self::BitXor,
            "~^" | "^~" => Self::BitXnor,
            "<<" => Self::Shl,
            ">>" => Self::Shr,
            ">>>" => Self::Ashr,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LogAnd => "&&",
            Self::LogOr => "||",
            Self::Eq => "==",
            Self::CaseEq => "===",
            Self::Ne => "!=",
            Self::CaseNe => "!==",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Pow => "**",
            Self::Div => "/",
            Self::Rem => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::BitXnor => "~^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Ashr => ">>>",
        }
    }

    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Eq
                | Self::CaseEq
                | Self::Ne
                | Self::CaseNe
                | Self::Lt
                | Self::Le
                | Self::Gt
                | Self::Ge
        )
    }

    pub fn is_logical(self) -> bool {
        matches!(self, Self::LogAnd | Self::LogOr)
    }

    pub fn is_self_determined(self) -> bool {
        self.is_comparison() || self.is_logical()
    }

    pub fn is_shift(self) -> bool {
        matches!(self, Self::Shl | Self::Shr | Self::Ashr)
    }
}

/// Unary operators as an enum. Same contract as `BinOp`: parse tree keeps
/// the string form; lowering rewrites it for the evaluator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    LogNot,
    BitNot,
    RedAnd,
    RedOr,
    RedXor,
    RedNand,
    RedNor,
    RedXnor,
    Plus,
    Neg,
}

impl UnOp {
    pub fn from_str(op: &str) -> Option<Self> {
        Some(match op {
            "!" => Self::LogNot,
            "~" => Self::BitNot,
            "&" => Self::RedAnd,
            "|" => Self::RedOr,
            "^" => Self::RedXor,
            "~&" => Self::RedNand,
            "~|" => Self::RedNor,
            "~^" | "^~" => Self::RedXnor,
            "+" => Self::Plus,
            "-" => Self::Neg,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LogNot => "!",
            Self::BitNot => "~",
            Self::RedAnd => "&",
            Self::RedOr => "|",
            Self::RedXor => "^",
            Self::RedNand => "~&",
            Self::RedNor => "~|",
            Self::RedXnor => "~^",
            Self::Plus => "+",
            Self::Neg => "-",
        }
    }

    /// Unary `+`, `-` and `~` propagate the assignment context (LRM 11.4.1).
    pub fn propagates_context(self) -> bool {
        matches!(self, Self::Plus | Self::Neg | Self::BitNot)
    }
}

#[derive(Clone, Debug)]
pub enum Expr {
    Unconnected,
    Num(String),
    Id(String),
    Scoped(Vec<String>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Range(Box<Expr>, Box<Expr>, Box<Expr>), // [msb:lsb]
    /// [base +: width] — the bool marks the descending `-:` form. The base
    /// stays exactly as written; the span arithmetic (base-w+1 .. base) is
    /// done on the evaluated value, so a narrow base such as `~bit_cnt`
    /// keeps its own width instead of being re-evaluated at the width of
    /// the width literal.
    Part(Box<Expr>, Box<Expr>, Box<Expr>, bool),
    Concat(Vec<Expr>),
    Repeat(Box<Expr>, Box<Expr>), // { N{ x } }
    Unary(&'static str, Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
    /// Lowered form of `Unary` — see `UnOp`.
    UnOp(UnOp, Box<Expr>),
    /// Lowered form of `Bin` — see `BinOp`.
    BinOp(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Cast(Box<Expr>, Box<Expr>), // SIZE'(expr): width-expr, value
    Call(String, Vec<Expr>),
    PostOp(&'static str, Box<Expr>), // i++ / i-- (step position)
    SizedNum(usize, String),         // width, digits-string (radix decoded at eval)
    /// A string literal. As a value it packs its characters ASCII-first, which is what
    /// Verilog does, and it is what the `$display`/`$error` family formats.
    Str(String),
    /// A literal already parsed into a value. Produced only by the simulator's
    /// lowering pass on runtime body copies — the parse tree keeps `Num` /
    /// `SizedNum` so schematic drawing and delay text still see the spelling.
    Lit(Box<crate::sim::Val>),
    /// A whole-signal reference already resolved to a signal id. Same contract
    /// as `Lit`: runtime copies only.
    Sig(usize),
}

/// One formal of a task or function: its name, its direction, and the type as written.
#[derive(Clone, Debug)]
pub struct Formal {
    pub name: String,
    /// `input`, `output` or `inout`.
    pub dir: String,
    pub ty: Option<PType>,
}

/// A `function` declaration. `ret_expr` is the single `return` expression when the body
/// is exactly that one statement and does not name the function itself; `None` means
/// svboard cannot inline it. `body` keeps a multi-statement body the interpreter can
/// run (blocking assignments to locals and the function's own name, `if`/`case`/`for`,
/// declarations with initialisers — no delays, no event control, no writes to design
/// state), which is evaluated per call with the actuals bound as locals. A body that
/// is neither shape is refused at its declaration, and calls read unknown.
#[derive(Clone, Debug)]
pub struct FuncDef {
    pub name: String,
    pub formals: Vec<Formal>,
    pub ret: Option<PType>,
    pub ret_expr: Option<Expr>,
    pub body: Option<Stmt>,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub is_local: bool,
    pub ty: Option<PType>,
    pub init: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct Port {
    pub dir: String, // input/output/inout/pending
    pub ty: PType,
    pub name: String,
    // true when declared inline in the ANSI header; non-ANSI ports are
    // declared (with type) in the module body and patched onto this entry.
    pub inline: bool,
}

/// How a `case` decides that an arm's label matches the case expression. The keyword carries
/// the rule; the labels themselves look the same either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseKind {
    /// `case`: four-state equality, so an `x` in a label only matches an `x`.
    Plain,
    /// `casez`: a `z` (or `?`) in the label is a don't-care.
    Z,
    /// `casex`: an `x`, `z` or `?` in the label is a don't-care.
    X,
    /// `case … inside`: membership, with the same don't-cares as `casex`. Range items
    /// (`{[3:5]}`) are a separate piece of syntax and are not modelled.
    Inside,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Seq(Vec<Stmt>),
    Assign(Expr, Expr, bool),              // lhs, rhs, blocking
    DelayedAssign(Expr, Expr, bool, Expr), // lhs, rhs, blocking, intra-assignment delay
    Delay(Expr, Box<Stmt>),                // statement delay
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    Case {
        expr: Expr,
        items: Vec<(Vec<Expr>, Stmt)>,
        default: Option<Box<Stmt>>,
        /// Which keyword opened the case. The spelling is not decoration: `casez` makes a `z`
        /// in an arm's label a don't-care, `casex` makes `x`, `z` and `?` don't-cares, and
        /// `inside` matches like `casex`. Reading all of them as `case` is how a wildcard arm
        /// came to be compared digit-for-digit.
        kind: CaseKind,
    },
    For {
        var: String,
        init: Option<Expr>,
        cond: Expr,
        step: Expr,
        /// True for an explicit-assignment step (`i = i + 1`): `step` holds
        /// the next value rather than an increment amount.
        step_is_assign: bool,
        body: Box<Stmt>,
    },
    Block(String, Vec<Stmt>),
    /// Block-level variable declaration (`begin int g; logic [3:0] v = 1; ...`
    /// end). Executed as a local-variable definition in the enclosing scope.
    /// `dir` carries a non-ANSI port or function/task formal direction
    /// (`input [39:0] data;` declared inside a function body): "input",
    /// "output" or "inout"; `None` for a plain block local.
    Decl {
        vars: Vec<(String, Option<Expr>)>,
        dir: Option<String>,
    },
    Call(String, Vec<Expr>),
    Empty,
}

#[derive(Clone, Debug)]
pub struct Always {
    pub kind: String, // ff / comb / latch / other
    pub events: Vec<String>,
    pub body: Stmt,
    pub name: Option<String>,
}

#[derive(Clone, Debug)]
pub enum GenItem {
    Assign(Expr, Expr),
    Always(Always),
    /// A module-level `task`, with its argument list kept so a call can bind its
    /// actuals. The parser expands the body into the caller — actuals in, the body,
    /// outputs back out — because svboard has no call frames.
    Task(String, Stmt, Vec<Formal>),
    /// A module-level `function`. The one shape svboard can evaluate in the middle of an
    /// expression is a body that is a single `return <expr>;`; anything else keeps its
    /// definition so a call can say so instead of answering zero.
    Function(FuncDef),
    /// Module-level `initial` block: initialization statements executed once
    /// at time 0 (see `Sim::run_initials`).
    Initial(Stmt),
    SimulationWarning(String),
    Inst {
        module: String,
        params: Vec<(String, Expr)>,
        name: String,
        // (port_name_or_empty, expr). Empty name = positional connection.
        conns: Vec<(String, Expr)>,
    },
    IfGen {
        cond: Expr,
        t: Vec<GenItem>,
        e: Vec<GenItem>,
    },
    ForGen {
        var: String,
        init: Expr,
        cond: Expr,
        step: Expr,
        /// True when the generate step was an explicit assignment
        /// (`i = i + 1`): `step` is the next value itself rather than an
        /// increment amount.
        step_is_assign: bool,
        items: Vec<GenItem>,
        name: Option<String>,
    },
    Decl {
        kind: String, // logic / var / param / localparam
        ty: PType,
        name: String,
        dims: Vec<Expr>,
        init: Option<Expr>,
    },
}

#[derive(Clone, Debug)]
pub struct ModuleDef {
    pub name: String,
    pub timescale: Option<TimeScale>,
    pub params: Vec<Param>,
    pub ports: Vec<Port>,
    pub items: Vec<GenItem>,
    pub typedefs: Vec<(String, PType)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeScale {
    pub unit_fs: u64,
    pub precision_fs: u64,
}

#[derive(Clone, Debug)]
pub struct PkgDef {
    pub name: String,
    pub items: Vec<GenItem>,
    pub typedefs: Vec<(String, PType)>,
}

#[derive(Clone, Debug)]
pub struct Design {
    pub modules: Vec<ModuleDef>,
    pub packages: Vec<PkgDef>,
    /// `typedef` at file scope, i.e. outside any module or package.  These name
    /// a type for every module in the compilation unit; a module or package that
    /// declares the same name shadows them.
    pub typedefs: Vec<(String, PType)>,
}
