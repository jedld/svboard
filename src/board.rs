//! Board support: board definition files, discovery and port matching.
//!
//! A *board* is a JSON description of an FPGA dev board: its part, on-board
//! resources (clock, LEDs, buttons, UART, GPIO headers …) with FPGA package
//! pins, and the toolchain commands used to build and program it. Boards are
//! data, not code — adding one means dropping a JSON file into a boards
//! directory:
//!
//! * bundled:        shipped inside the binary (see `boards/` in the repo)
//! * user:           `~/.config/svboard/boards/*.json`
//! * workspace:      `<project root>/boards/*.json`
//!
//! The workspace scope can override a bundled board simply by using the same
//! `"id"`. A toolchain entry picks the one-click compile/deploy commands: the
//! built-in `"apio"`, `"openfpga"` and `"vivado"` flows map to known command
//! lines, while `"custom"` runs literal `steps` / `upload` command arrays.
//!
//! The same definitions drive the *board simulator panel*: each resource
//! (LED, button, clock, …) becomes a widget that drives or reads the matching
//! top-level port, matched by the port name and each resource's `aliases`.

use crate::sim::Sim;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Board definitions shipped with the binary, in priority order.
pub const BUNDLED: &[(&str, &str)] = &[(
    "microphase-a7-lite",
    include_str!("../boards/microphase-a7-lite.json"),
)];

/// Per-board toolchain: how to compile and deploy a design.
#[derive(Clone, Debug, PartialEq)]
pub struct Toolchain {
    /// Flow name: "apio", "openfpga", "vivado", "custom", or any unknown name (= generic make).
    pub name: String,
    /// Environment name/path of the apio venv to auto-activate (apio-flow only).
    pub venv: Option<String>,
    /// Literal build command arrays (custom flow; also usable as overrides).
    pub steps: Vec<Vec<String>>,
    /// Literal deploy command array (custom flow).
    pub upload: Option<Vec<String>>,
    /// Literal one-time *setup* command arrays that install/repair the
    /// toolchain (venv creation, package download …). Board-specific, so a new
    /// board can ship its own toolchain bootstrap in JSON; when omitted the
    /// built-in flows supply sensible defaults (apio auto-installs itself).
    pub setup: Vec<Vec<String>>,
    /// Extra CLI args appended to the build command.
    pub extra_build_args: Vec<String>,
    /// Extra CLI args appended to the deploy command.
    pub extra_upload_args: Vec<String>,
}

fn str_array(v: Option<&Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

impl Toolchain {
    fn from_json(v: &Value) -> Toolchain {
        let name = v
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("apio")
            .to_string();
        Toolchain {
            name,
            venv: v
                .get("venv")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            steps: v
                .get("steps")
                .and_then(|x| x.as_array())
                .map(|a| a.iter().map(|s| str_array(Some(s))).collect())
                .unwrap_or_default(),
            upload: v
                .get("upload")
                .and_then(|x| Some(str_array(Some(x))))
                .filter(|a| !a.is_empty()),
            setup: v
                .get("setup")
                .and_then(|x| x.as_array())
                .map(|a| a.iter().map(|s| str_array(Some(s))).collect())
                .unwrap_or_default(),
            extra_build_args: str_array(v.get("buildArgs")),
            extra_upload_args: str_array(v.get("uploadArgs")),
        }
    }

    /// One-time setup/install commands for `project_dir`. If the board JSON
    /// defines `setup`, those literal steps are used (so any board can declare
    /// how its toolchain is bootstrapped). Otherwise built-in flows provide
    /// defaults: **apio** auto-installs itself into a project-local `.venv` and
    /// downloads its tool packages (idempotent; safe to re-run). **Vivado**
    /// cannot be auto-installed (proprietary installer); missing `vivado` is
    /// reported via `needs_setup` with no setup steps. Flows with no known
    /// bootstrap (openFPGA, custom, generic make) return `[]`.
    pub fn setup_cmds(&self, project_dir: &Path) -> Vec<Vec<String>> {
        if !self.setup.is_empty() {
            return self.setup.clone();
        }
        match self.name.as_str() {
            "apio" => {
                // Already found (project/ancestor venv or system install): just
                // make sure the tool packages are present (no-op if they are).
                if apio_ready(project_dir, self.venv.as_deref()) {
                    let bin = apio_binary(project_dir, self.venv.as_deref());
                    return vec![vec![bin, "packages".into(), "install".into()]];
                }
                // Nothing usable found: bootstrap a project-local `.venv`
                // (FlowRun runs steps in `project_dir`, so `.venv` is a
                // relative path), pip-install apio into it, then let apio
                // download its tool packages. Idempotent and safe to re-run.
                vec![
                    vec![
                        python_launcher(),
                        "-m".into(),
                        "venv".into(),
                        ".venv".into(),
                    ],
                    vec![
                        ".venv/bin/python".into(),
                        "-m".into(),
                        "pip".into(),
                        "install".into(),
                        "--upgrade".into(),
                        "apio".into(),
                    ],
                    vec![".venv/bin/apio".into(), "packages".into(), "install".into()],
                ]
            }
            // Vivado is a multi-gigabyte proprietary install — there is no
            // sensible one-click bootstrap. The Board panel shows "not found"
            // and points the user at PATH / XILINX_VIVADO instead.
            "vivado" => Vec::new(),
            _ => Vec::new(),
        }
    }

    /// True when a build for this flow would likely fail because the toolchain
    /// binary is not installed (so the UI can auto-run or offer `setup_cmds`).
    pub fn needs_setup(&self, project_dir: &Path) -> bool {
        match self.name.as_str() {
            "apio" => !apio_ready(project_dir, self.venv.as_deref()),
            "vivado" => !vivado_ready(),
            _ => false,
        }
    }

    /// Build (compile) commands for `project_dir`. `[]` = nothing runnable found.
    pub fn build_cmds(&self, project_dir: &Path) -> Vec<Vec<String>> {
        if !self.steps.is_empty() {
            return self.steps.clone();
        }
        match self.name.as_str() {
            "apio" => {
                let bin = apio_binary(project_dir, self.venv.as_deref());
                let mut cmd = vec![bin, "build".into()];
                cmd.extend(self.extra_build_args.iter().cloned());
                vec![cmd]
            }
            "openfpga" => {
                let mut cmd = vec!["openFPGAPro".into(), "-run".into(), "ALL".into()];
                cmd.extend(self.extra_build_args.iter().cloned());
                vec![cmd]
            }
            "vivado" => {
                let bin = vivado_binary();
                let mut cmd = vec![
                    bin,
                    "-mode".into(),
                    "batch".into(),
                    "-nojournal".into(),
                    "-nolog".into(),
                    "-source".into(),
                    VIVADO_BUILD_TCL.into(),
                ];
                cmd.extend(self.extra_build_args.iter().cloned());
                vec![cmd]
            }
            _ => {
                let mut cmd = vec!["make".into()];
                cmd.extend(self.extra_build_args.iter().cloned());
                vec![cmd]
            }
        }
    }

    /// Deploy (program) command for `project_dir`; `None` = flow has none.
    pub fn upload_cmd(&self, project_dir: &Path) -> Option<Vec<String>> {
        if let Some(u) = &self.upload {
            return Some(u.clone());
        }
        match self.name.as_str() {
            "apio" => {
                let bin = apio_binary(project_dir, self.venv.as_deref());
                let mut cmd = vec![bin, "upload".into()];
                cmd.extend(self.extra_upload_args.iter().cloned());
                Some(cmd)
            }
            "openfpga" => {
                let mut cmd = vec![
                    "openFPGAPro".into(),
                    "-run".into(),
                    "BITSTREAM".into(),
                    "-mode".into(),
                    "prog_flash".into(),
                ];
                cmd.extend(self.extra_upload_args.iter().cloned());
                Some(cmd)
            }
            "vivado" => {
                let bin = vivado_binary();
                let mut cmd = vec![
                    bin,
                    "-mode".into(),
                    "batch".into(),
                    "-nojournal".into(),
                    "-nolog".into(),
                    "-source".into(),
                    VIVADO_PROG_TCL.into(),
                ];
                cmd.extend(self.extra_upload_args.iter().cloned());
                Some(cmd)
            }
            _ => {
                let mut cmd = vec!["make".into(), "program".into()];
                cmd.extend(self.extra_upload_args.iter().cloned());
                Some(cmd)
            }
        }
    }

    /// Human-readable one-liner shown in the board panel.
    pub fn describe(&self) -> String {
        match self.name.as_str() {
            "apio" => "apio build → apio upload".into(),
            "openfpga" => "openFPGAPro".into(),
            "vivado" => "vivado batch (synth → bit → program)".into(),
            "custom" => "custom command steps".into(),
            other => format!("make (flow: {other})"),
        }
    }
}

/// Project-relative Tcl scripts the built-in Vivado flow sources.
pub const VIVADO_BUILD_TCL: &str = "vivado_build.tcl";
pub const VIVADO_PROG_TCL: &str = "vivado_prog.tcl";

/// Python interpreter used to bootstrap a venv: `$SVBOARD_PYTHON`, then
/// `python3`, then `python`.
fn python_launcher() -> String {
    if let Some(p) = std::env::var_os("SVBOARD_PYTHON") {
        return p.to_string_lossy().to_string();
    }
    "python3".into()
}

/// True when a usable apio launcher can be found (project/ancestor venv, a
/// system install under `~/.local/bin` …, or a bare `apio` on `$PATH`).
pub fn apio_ready(project_dir: &Path, named_venv: Option<&str>) -> bool {
    if apio_binary(project_dir, named_venv) != "apio" {
        return true;
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&paths) {
            if p.join("apio").is_file() {
                return true;
            }
        }
    }
    false
}

/// Resolve the apio launcher. Search order: a `venv` path from the board/
/// toolchain JSON; `.venv/bin/apio` — or, inside the project folder only, any
/// `*venv*/bin/apio` — walking the project folder *and its ancestors*, so a repo
/// whose parent workspace hosts the venv (e.g. `ws/.venv` when the project is
/// `ws/svboard`) still finds apio; then a system-wide install under
/// `~/.local/bin` etc.; finally the bare `apio` on PATH.
///
/// The differently-named-venv rule stops at the project folder on purpose: an
/// ancestor's *children* are not this project's toolchains, and searching them
/// meant a scratch folder with "venv" in its name — e.g. anything sitting in
/// `/tmp` — decided whether a design was considered ready to build.
pub fn apio_binary(project_dir: &Path, named_venv: Option<&str>) -> String {
    if let Some(v) = named_venv {
        let p = PathBuf::from(v).join("bin/apio");
        if p.exists() {
            return p.to_string_lossy().to_string();
        }
    }
    let scan = |dir: &Path, project: bool| -> Option<String> {
        let local = dir.join(".venv/bin/apio");
        if local.exists() {
            return Some(local.to_string_lossy().to_string());
        }
        // A venv with some other name counts only inside the project folder itself.
        // Repeating that sibling scan all the way up the ancestor chain put the
        // contents of /tmp into every project's toolchain search: a folder with "venv"
        // in its name, belonging to nothing, made a design's setup state depend on
        // which other programs happened to be writing temp folders at the time.
        if !project {
            return None;
        }
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.filter_map(|e| e.ok()) {
                let p = e.path();
                if p.is_dir() && p.to_string_lossy().contains("venv") && p.join("bin/apio").exists()
                {
                    return Some(p.join("bin/apio").to_string_lossy().to_string());
                }
            }
        }
        None
    };
    let mut dir = Some(project_dir.to_path_buf());
    let mut project = true;
    while let Some(d) = dir {
        if let Some(found) = scan(&d, project) {
            return found;
        }
        project = false;
        dir = d.parent().map(|p| p.to_path_buf());
    }
    for cand in [".cargo/bin/apio", ".local/bin/apio"] {
        if let Some(home) = std::env::var_os("HOME") {
            let p = PathBuf::from(home).join(cand);
            if p.exists() {
                return p.to_string_lossy().to_string();
            }
        }
    }
    "apio".into()
}

/// True when a usable `vivado` launcher can be found (`$PATH`, `$XILINX_VIVADO`,
/// or a common install tree under `/opt`, `/tools`, or `$HOME`).
pub fn vivado_ready() -> bool {
    vivado_binary() != "vivado" || which_on_path("vivado")
}

fn which_on_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    for p in std::env::split_paths(&paths) {
        if p.join(name).is_file() {
            return true;
        }
    }
    false
}

/// Resolve the Vivado batch launcher. Search order: `$XILINX_VIVADO/bin/vivado`,
/// then the newest `Vivado/<version>/bin/vivado` under common install roots
/// (`/tools/Xilinx`, `/opt/Xilinx`, `$HOME/Xilinx`, `$HOME/tools/Xilinx`), then
/// the bare `vivado` on `$PATH`.
pub fn vivado_binary() -> String {
    if let Some(root) = std::env::var_os("XILINX_VIVADO") {
        let p = PathBuf::from(root).join("bin/vivado");
        if p.is_file() {
            return p.to_string_lossy().to_string();
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for base in ["/tools/Xilinx", "/opt/Xilinx"] {
        roots.push(PathBuf::from(base));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join("Xilinx"));
        roots.push(home.join("tools/Xilinx"));
    }
    let mut found: Vec<PathBuf> = Vec::new();
    for root in roots {
        let vivado_dir = root.join("Vivado");
        let Ok(rd) = std::fs::read_dir(&vivado_dir) else {
            continue;
        };
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path().join("bin/vivado");
            if p.is_file() {
                found.push(p);
            }
        }
    }
    // Prefer the lexicographically latest version folder (2024.2 > 2023.1 …).
    found.sort();
    if let Some(p) = found.pop() {
        return p.to_string_lossy().to_string();
    }
    "vivado".into()
}

/// One on-board peripheral: its FPGA package pin(s), simulator kind, active
/// level, port-name aliases, and optional display color.
#[derive(Clone, Debug, PartialEq)]
pub struct Resource {
    pub name: String,
    pub kind: String,
    pub pins: Vec<String>,
    pub active_low: bool,
    pub aliases: Vec<String>,
    pub iostandard: Option<String>,
    pub note: Option<String>,
    /// Display color for simulator widgets (LEDs etc.): a color name
    /// (`red`, `green`, `amber`, …) or `#rrggbb` / `0xrrggbb`.
    pub color: Option<String>,
}

impl Resource {
    /// The resource's configured display color as RGB, if set and parseable.
    pub fn rgb(&self) -> Option<(u8, u8, u8)> {
        self.color.as_deref().and_then(parse_color)
    }
}

/// Parse a board-defined color into RGB. Accepts the common LED colors by
/// name and `#rrggbb` / `rrggbb` / `0xrrggbb` hex; `None` when unset/unknown.
pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim().to_lowercase();
    let named: (u8, u8, u8) = match s.as_str() {
        "red" => (235, 64, 52),
        "green" => (76, 175, 80),
        "blue" => (33, 150, 243),
        "amber" => (255, 179, 0),
        "yellow" => (255, 213, 79),
        "orange" => (255, 122, 0),
        "white" => (236, 236, 236),
        "cyan" => (0, 188, 212),
        "magenta" | "pink" => (233, 30, 99),
        "purple" => (171, 71, 188),
        _ => {
            let h = s.strip_prefix('#').or(s.strip_prefix("0x")).unwrap_or(&s);
            if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            (
                u8::from_str_radix(&h[0..2], 16).ok()?,
                u8::from_str_radix(&h[2..4], 16).ok()?,
                u8::from_str_radix(&h[4..6], 16).ok()?,
            )
        }
    };
    Some(named)
}

/// A complete board definition (parsed from board JSON).
#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    pub id: String,
    pub name: String,
    pub fpga: String,
    pub constraint_format: String,
    pub default_iostandard: String,
    pub toolchain: Toolchain,
    pub resources: Vec<Resource>,
    /// Where this definition was loaded from ("bundled", or a file path).
    pub source: String,
}

impl Board {
    pub fn from_json(v: &Value, source: &str) -> Option<Board> {
        let id = v.get("id").and_then(|x| x.as_str())?.to_string();
        let str_field = |key: &str, dflt: &str| -> String {
            v.get(key)
                .and_then(|x| x.as_str())
                .unwrap_or(dflt)
                .to_string()
        };
        let resources = v
            .get("resources")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|r| {
                        Some(Resource {
                            name: r.get("name").and_then(|x| x.as_str())?.to_string(),
                            kind: r
                                .get("kind")
                                .and_then(|x| x.as_str())
                                .unwrap_or("gpio")
                                .to_string(),
                            pins: str_array(r.get("pins")),
                            active_low: r
                                .get("activeLow")
                                .and_then(|x| x.as_bool())
                                .unwrap_or(false),
                            aliases: str_array(r.get("aliases")),
                            iostandard: r
                                .get("iostandard")
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string()),
                            note: r
                                .get("note")
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string()),
                            color: r
                                .get("color")
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string()),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Board {
            name: str_field("name", &id),
            fpga: str_field("fpga", ""),
            constraint_format: str_field("constraintFormat", "xdc"),
            default_iostandard: str_field("defaultIostandard", "LVCMOS33"),
            toolchain: v
                .get("toolchain")
                .map(Toolchain::from_json)
                .unwrap_or_else(|| Toolchain {
                    name: "apio".into(),
                    venv: None,
                    steps: vec![],
                    upload: None,
                    setup: vec![],
                    extra_build_args: vec![],
                    extra_upload_args: vec![],
                }),
            id: id.clone(),
            resources,
            source: source.to_string(),
        })
    }

    /// Resources that get an interactive simulator widget.
    pub fn sim_resources(&self) -> impl Iterator<Item = &Resource> {
        self.resources.iter().filter(|r| {
            matches!(
                r.kind.as_str(),
                "led" | "button" | "clock" | "gpio" | "uart" | "switch" | "dip"
            )
        })
    }

    /// Resources that should appear in a generated constraint file (known pins).
    pub fn constrained_resources(&self) -> impl Iterator<Item = &Resource> {
        self.resources
            .iter()
            .filter(|r| !r.pins.is_empty() && r.kind != "gpio")
    }

    /// True when `port` (a top-level design port name) belongs to this
    /// resource: exact (alias) match after stripping `[…]`, or alias followed
    /// by an element number (`led0`, `led_1`, `btn_2`…).
    pub fn port_matches(res: &Resource, port: &str) -> bool {
        let p = port.to_lowercase();
        let p = p
            .split(['[', '('])
            .next()
            .unwrap_or(&p)
            .trim_end_matches(['_', '-']);
        res.aliases.iter().any(|a| {
            let a = a.to_lowercase();
            if p == a {
                return true;
            }
            // alias + optional "_" + digits (the rest must be all digits)
            match p.strip_prefix(&a) {
                Some(rest) if !rest.is_empty() => {
                    let digits = rest.strip_prefix('_').unwrap_or(rest);
                    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
                }
                _ => false,
            }
        })
    }

    /// A generated `.xdc` constraint file pinning every design port to this
    /// board's pins. Ports are matched via each resource's aliases; for a bus
    /// port, successive matching resources take successive bus elements (so
    /// `output wire [1:0] leds` covers both LEDs) or an explicit `port[i]`
    /// element number when the design uses indexed names.
    pub fn generate_xdc(&self, ports: &[(String, String, usize)]) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "# svboard board constraints — {} ({}), generated {}\n",
            self.name,
            self.fpga,
            simple_date()
        ));
        out.push_str("# Edit freely: svboard only writes this when the file is missing.\n\n");
        for res in self.constrained_resources() {
            // first matching top-level port, in declaration order
            let Some((pname, _, width)) = ports.iter().find(|(n, _, _)| Self::port_matches(res, n))
            else {
                continue;
            };
            let std = res
                .iostandard
                .as_deref()
                .unwrap_or(&self.default_iostandard);
            let idx = match port_index(pname, res) {
                Some(i) => Some(i),
                None => {
                    if *width == 1 {
                        None // 1-bit port drives the single pin
                    } else {
                        // position of this resource among same-kind resources matching this port
                        let ord = self
                            .constrained_resources()
                            .filter(|r| r.kind == res.kind && Self::port_matches(r, pname))
                            .position(|r| r.name == res.name);
                        ord
                    }
                }
            };
            let pin = if res.pins.len() == 1 {
                res.pins[0].clone()
            } else {
                match idx {
                    Some(i) => match res.pins.get(i) {
                        Some(p) => p.clone(),
                        None => continue,
                    },
                    None => continue, // bare name + multi-pin resource: ambiguous, skip
                }
            };
            let port_ref = match (idx, *width) {
                (Some(i), w) if w > 1 => format!("{pname}[{i}]"),
                _ => pname.clone(),
            };
            out.push_str(&format!(
                "set_property -dict {{ PACKAGE_PIN {pin}   IOSTANDARD {std} }} [get_ports {{ {port_ref} }}]  # {}\n",
                res.name
            ));
        }
        out
    }

    /// A minimal board-project `apio.ini` for this board's apio flow.
    pub fn generate_apio_ini(&self, top: &str) -> String {
        format!(
            "# APIO project configuration file, generated by svboard.\n\
             # Board: {} ({})\n\n\
             [env:default]\nboard = {}\ntop-module = {}\n",
            self.name, self.fpga, self.id, top
        )
    }

    /// Non-project-mode Vivado Tcl that synthesises, places, routes and writes
    /// a bitstream for `top`. Sources are every `.v`/`.sv` in the project
    /// folder (testbenches matching `*_tb` / `tb_*` are skipped); every `.xdc`
    /// is read as constraints. Edit freely — svboard only writes this when
    /// asked (Board panel **+ vivado.tcl**).
    ///
    /// `fpga` should be the part string Vivado expects (e.g. `xc7a200tfbg484-1`);
    /// hyphens and case from the board JSON are passed through as-is.
    pub fn generate_vivado_build_tcl(&self, top: &str) -> String {
        // Brace-brace escapes Tcl/Rust: `{{` → `{` in the output. Named
        // `{part}` / `{top}` / `{name}` are the only Rust interpolations.
        format!(
            "\
# Vivado non-project build — generated by svboard for board '{name}' ({part}).\n\
# Edit freely: svboard only writes this when asked.\n\
# Requires: vivado on PATH (or $XILINX_VIVADO), plus a .xdc for pin constraints.\n\
# Part string should be what Vivado expects (e.g. xc7a200tfbg484-1).\n\
\n\
set _part {{{part}}}\n\
set _top {{{top}}}\n\
\n\
puts \"svboard: vivado build top=$_top part=$_part\"\n\
\n\
foreach f [lsort [glob -nocomplain *.v *.sv]] {{\n\
  set base [file rootname [file tail $f]]\n\
  if {{[string match *_tb $base] || [string match tb_* $base] || [string match *_testbench $base]}} {{\n\
    puts \"svboard: skip testbench $f\"\n\
    continue\n\
  }}\n\
  puts \"svboard: read $f\"\n\
  read_verilog -sv $f\n\
}}\n\
foreach f [lsort [glob -nocomplain *.xdc]] {{\n\
  puts \"svboard: constraints $f\"\n\
  read_xdc $f\n\
}}\n\
\n\
synth_design -top $_top -part $_part\n\
opt_design\n\
place_design\n\
route_design\n\
write_checkpoint -force ${{_top}}_routed.dcp\n\
write_bitstream -force ${{_top}}.bit\n\
puts \"svboard: wrote ${{_top}}.bit\"\n\
",
            name = self.name,
            part = self.fpga,
            top = top,
        )
    }

    /// Vivado Tcl that programs the first open hardware device with `<top>.bit`
    /// produced by [`Self::generate_vivado_build_tcl`].
    pub fn generate_vivado_prog_tcl(&self, top: &str) -> String {
        format!(
            "\
# Vivado hardware program — generated by svboard for board '{name}'.\n\
# Programs the first device on the open hardware target with {top}.bit.\n\
\n\
set _bit {{{top}.bit}}\n\
if {{![file exists $_bit]}} {{\n\
  error \"svboard: bitstream '$_bit' not found — run Build first\"\n\
}}\n\
\n\
open_hw_manager\n\
connect_hw_server -allow_non_jtag\n\
open_hw_target\n\
current_hw_device [lindex [get_hw_devices] 0]\n\
refresh_hw_device [current_hw_device]\n\
set_property PROGRAM.FILE $_bit [current_hw_device]\n\
program_hw_devices [current_hw_device]\n\
puts \"svboard: programmed $_bit\"\n\
",
            name = self.name,
            top = top,
        )
    }
}

fn simple_date() -> String {
    // stable, no chrono dependency: second-granularity epoch
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("@{secs}")
}

/// Index of a port inside a bus: `leds[1]` -> 1; `led1`/`btn_2` -> trailing
/// digit run after the alias; else `None`.
pub fn port_index(port: &str, res: &Resource) -> Option<usize> {
    if let Some(open) = port.find('[') {
        let rest = &port[open + 1..];
        if let Some(close) = rest.find(']') {
            return rest[..close].trim().parse().ok();
        }
    }
    let p = port.to_lowercase();
    let p = p.split(['[', '(']).next().unwrap_or(&p);
    let a = res
        .aliases
        .iter()
        .map(|a| a.to_lowercase())
        .filter(|a| p.starts_with(a))
        .max_by_key(|a| a.len())?;
    let tail = &p[a.len()..];
    let digits: String = tail.chars().skip_while(|c| !c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

// ------------------------------------------------------------------ registry

/// All known boards: bundled definitions, then user and workspace overrides.
pub struct Registry {
    pub boards: Vec<Board>,
}

impl Registry {
    /// Load bundled boards, then `~/.config/svboard/boards/*.json`, then
    /// `<ws_root>/boards/*.json` (a later file with the same id replaces an
    /// earlier definition).
    pub fn load(ws_root: Option<&Path>) -> Registry {
        let mut boards: Vec<Board> = Vec::new();
        let mut add = |b: Board| {
            if let Some(i) = boards.iter().position(|x| x.id == b.id) {
                boards[i] = b;
            } else {
                boards.push(b);
            }
        };
        for (id, text) in BUNDLED {
            match serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| Board::from_json(&v, "bundled"))
            {
                Some(b) => add(b),
                None => eprintln!("svboard: bundled board {id} is invalid"),
            }
        }
        let user_dir = crate::config::user_settings_path()
            .parent()
            .map(|p| p.join("boards"));
        for dir in [user_dir, ws_root.map(|r| r.join("boards"))]
            .into_iter()
            .flatten()
        {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.filter_map(|e| e.ok()) {
                    let path = e.path();
                    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string())
                    else {
                        continue;
                    };
                    if !name.ends_with(".json") {
                        continue;
                    }
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    let Ok(v) = serde_json::from_str::<Value>(&text) else {
                        eprintln!("svboard: bad board file {}: invalid JSON", path.display());
                        continue;
                    };
                    let Some(mut b) = Board::from_json(&v, &path.to_string_lossy()) else {
                        continue;
                    };
                    if b.id == "template" {
                        // sample file: expose it under the file's own name so it
                        // never shadows a real board.
                        b.id = format!(
                            "template-{}",
                            name.trim_start_matches('_').trim_end_matches(".json")
                        );
                    }
                    add(b);
                }
            }
        }
        boards.sort_by(|a, b| a.id.cmp(&b.id));
        Registry { boards }
    }

    pub fn find(&self, id: &str) -> Option<&Board> {
        self.boards.iter().find(|b| b.id == id)
    }

    /// Pick the board for a project folder:
    /// 1. the configured `board.id` (user or workspace setting),
    /// 2. an `apio.ini` whose `board =` line names a board,
    /// 3. a `boards/*.json` definition inside the folder,
    /// otherwise `None`.
    pub fn detect(&self, ws_root: Option<&Path>, board_id: Option<&str>) -> Option<&Board> {
        if let Some(id) = board_id.filter(|i| !i.is_empty()) {
            if let Some(b) = self.find(id) {
                return Some(b);
            }
        }
        if let Some(root) = ws_root {
            if let Ok(text) = std::fs::read_to_string(root.join("apio.ini")) {
                for line in text.lines() {
                    let l = line.trim();
                    if let Some((_, id)) = l.split_once('=')
                        && l.starts_with("board")
                    {
                        if let Some(b) = self.find(id.trim()) {
                            return Some(b);
                        }
                    }
                }
            }
            if let Ok(rd) = std::fs::read_dir(root.join("boards")) {
                for e in rd.filter_map(|e| e.ok()) {
                    let path = e.path();
                    if path.extension().and_then(|x| x.to_str()) != Some("json") {
                        continue;
                    }
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        if let Some(v) = serde_json::from_str::<Value>(&text).ok()
                            && let Some(id) = v.get("id").and_then(|x| x.as_str())
                            && let Some(b) = self.find(id)
                        {
                            return Some(b);
                        }
                    }
                }
            }
        }
        None
    }
}

// ------------------------------------------------- design-port ↔ board matching

/// A board resource linked to a concrete top-level port (or one bit of a bus).
#[derive(Clone, Debug)]
pub struct PortMap {
    pub res: Resource,
    pub port: String,
    /// Bit slice of the port this resource controls; `None` = whole port.
    pub lo: Option<usize>,
    pub width: usize,
}

/// Link every resource in `board` to a matching port of the loaded design's
/// top scope.
pub fn map_ports(board: &Board, sim: &Sim) -> Vec<PortMap> {
    if sim.top == usize::MAX {
        return Vec::new();
    }
    let sc = &sim.scopes[sim.top];
    let mut out = Vec::new();
    for res in board.sim_resources() {
        for (pname, sid, _) in &sc.ports {
            if !Board::port_matches(res, pname) {
                continue;
            }
            let w = sim.sigs[*sid].w;
            if w > 1 {
                // explicit element (`leds[0]`, `led0`) or positional fallback
                // (Nth matching same-kind resource drives bit N of the bus).
                let idx = port_index(pname, res).or_else(|| {
                    board
                        .sim_resources()
                        .filter(|r| r.kind == res.kind)
                        .position(|r| r.name == res.name)
                });
                if let Some(i) = idx.filter(|i| *i < w) {
                    out.push(PortMap {
                        res: res.clone(),
                        port: pname.clone(),
                        lo: Some(i),
                        width: 1,
                    });
                }
            } else {
                out.push(PortMap {
                    res: res.clone(),
                    port: pname.clone(),
                    lo: None,
                    width: 1,
                });
            }
            break;
        }
    }
    out
}

/// Bit location of a mapped port inside the simulator.
pub fn loc_of(sim: &Sim, m: &PortMap) -> Option<crate::sim::Loc> {
    if sim.top == usize::MAX {
        return None;
    }
    let sc = &sim.scopes[sim.top];
    let (_, sid, _) = sc.ports.iter().find(|(n, _, _)| n == &m.port)?;
    Some(crate::sim::Loc {
        sig: *sid,
        path: vec![],
        lo: m.lo.unwrap_or(0),
        w: m.width,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Board {
        let v = json!({
            "id": "test-board",
            "name": "Test",
            "fpga": "XC7A",
            "resources": [
                {"name": "CLK", "kind": "clock", "pins": ["J19"], "aliases": ["clk"]},
                {"name": "LED1", "kind": "led", "pins": ["M18"], "activeLow": true, "aliases": ["led", "leds"]},
                {"name": "LED2", "kind": "led", "pins": ["N18"], "activeLow": true, "aliases": ["led", "leds"]},
                {"name": "KEY1", "kind": "button", "pins": ["AA1"], "activeLow": true, "aliases": ["btn"]},
                {"name": "JP1", "kind": "gpio", "pins": [], "aliases": ["gpio"]}
            ]
        });
        Board::from_json(&v, "test").unwrap()
    }

    #[test]
    fn parses_bundled_board() {
        let (id, text) = BUNDLED[0];
        let v: Value = serde_json::from_str(text).unwrap();
        let b = Board::from_json(&v, "bundled").unwrap();
        assert_eq!(b.id, id);
        assert!(!b.resources.is_empty());
        assert!(
            b.resources
                .iter()
                .any(|r| r.kind == "clock" && r.pins == vec!["J19".to_string()])
        );
    }

    #[test]
    fn alias_matching() {
        let b = sample();
        let led = b.resources.iter().find(|r| r.name == "LED1").unwrap();
        assert!(Board::port_matches(led, "leds"));
        assert!(Board::port_matches(led, "leds[1]"));
        assert!(Board::port_matches(led, "led"));
        assert!(Board::port_matches(led, "led0"));
        assert!(Board::port_matches(led, "led_2"));
        assert!(!Board::port_matches(led, "leds_high"));
        assert!(!Board::port_matches(led, "clk"));
    }

    #[test]
    fn xdc_generation_maps_bus_elements() {
        let b = sample();
        let ports = vec![
            ("clk".to_string(), "input".to_string(), 1usize),
            ("leds".to_string(), "output".to_string(), 2usize),
        ];
        let x = b.generate_xdc(&ports);
        assert!(x.contains("PACKAGE_PIN J19"), "{x}");
        assert!(x.contains("leds[0]") && x.contains("M18"), "{x}");
        assert!(x.contains("leds[1]") && x.contains("N18"), "{x}");
        assert!(!x.contains("AA1"), "button not driven in this design: {x}");
    }

    #[test]
    fn port_index_extraction() {
        let b = sample();
        let led = b.resources.iter().find(|r| r.name == "LED2").unwrap();
        assert_eq!(port_index("leds[1]", led), Some(1));
        assert_eq!(port_index("led2", led), Some(2));
        let clk = b.resources.iter().find(|r| r.kind == "clock").unwrap();
        assert_eq!(port_index("clk", clk), None);
    }

    #[test]
    fn custom_toolchain_steps() {
        let v = json!({"id": "t", "toolchain": {"name": "custom", "steps": [["make", "synth"], ["make", "bit"]], "upload": ["make", "prog"]}});
        let b = Board::from_json(&v, "test").unwrap();
        let cmds = b.toolchain.build_cmds(Path::new("."));
        assert_eq!(
            cmds,
            vec![
                vec!["make".to_string(), "synth".to_string()],
                vec!["make".to_string(), "bit".to_string()]
            ]
        );
        assert_eq!(
            b.toolchain.upload_cmd(Path::new(".")),
            Some(vec!["make".to_string(), "prog".to_string()])
        );
    }

    /// Built-in Vivado flow: batch-mode build/program sourcing project Tcl,
    /// and no auto-install (proprietary toolchain).
    #[test]
    fn vivado_toolchain_batch_scripts() {
        let v = json!({
            "id": "t",
            "name": "Demo",
            "fpga": "xc7a200tfbg484-1",
            "toolchain": { "name": "vivado" }
        });
        let b = Board::from_json(&v, "test").unwrap();
        assert_eq!(
            b.toolchain.describe(),
            "vivado batch (synth → bit → program)"
        );
        assert!(b.toolchain.setup_cmds(Path::new(".")).is_empty());
        // needs_setup tracks whether vivado is findable on this machine
        assert_eq!(b.toolchain.needs_setup(Path::new(".")), !vivado_ready());

        let build = b.toolchain.build_cmds(Path::new("."));
        assert_eq!(build.len(), 1);
        assert!(
            build[0]
                .windows(2)
                .any(|w| w == ["-source", VIVADO_BUILD_TCL])
        );
        assert!(build[0].contains(&"-mode".to_string()) && build[0].contains(&"batch".to_string()));

        let up = b.toolchain.upload_cmd(Path::new(".")).unwrap();
        assert!(up.windows(2).any(|w| w == ["-source", VIVADO_PROG_TCL]));

        let tcl = b.generate_vivado_build_tcl("blinky");
        assert!(tcl.contains("set _part {xc7a200tfbg484-1}"));
        assert!(tcl.contains("set _top {blinky}"));
        assert!(tcl.contains("synth_design -top $_top -part $_part"));
        assert!(tcl.contains("write_bitstream -force ${_top}.bit"));
        // Rust must not leave broken `${_blinky}` interpolations behind
        assert!(!tcl.contains("${_blinky}"));

        let prog = b.generate_vivado_prog_tcl("blinky");
        assert!(prog.contains("set _bit {blinky.bit}"));
        assert!(prog.contains("program_hw_devices"));
    }

    /// A board can declare its own one-time setup steps (extensible per-board
    /// toolchain bootstrap) — literal command arrays run before the first build.
    #[test]
    fn custom_setup_steps_from_json() {
        let v = json!({"id": "t", "toolchain": {"name": "custom", "setup": [["sh", "-c", "make tools"], ["sh", "-c", "make drivers"]]}});
        let b = Board::from_json(&v, "test").unwrap();
        assert_eq!(
            b.toolchain.setup_cmds(Path::new(".")),
            vec![
                vec!["sh", "-c", "make tools"],
                vec!["sh", "-c", "make drivers"]
            ]
        );
        // custom flows are never auto-detected as needing setup
        assert!(!b.toolchain.needs_setup(Path::new(".")));
    }

    /// The apio flow bootstraps itself: with no apio found near the project,
    /// setup creates a project .venv, pip-installs apio, then installs apio's
    /// tool packages (paths are relative: steps run in the project dir). With
    /// an apio already available, setup only refreshes packages.
    #[test]
    fn apio_self_setup() {
        let b =
            Board::from_json(&json!({"id": "t", "toolchain": {"name": "apio"}}), "test").unwrap();
        let dir = std::env::temp_dir().join(format!("svboard-setup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // One resolution decides which plan is expected, and then the other question is
        // checked against it. Asking the filesystem twice and branching on the second answer
        // used to be the test's own flake: a sibling test writing a folder with "venv" in
        // its name could land between the two reads.
        let steps = b.toolchain.setup_cmds(&dir);
        if steps.len() == 3 {
            assert!(
                b.toolchain.needs_setup(&dir),
                "a bootstrap plan and `needs_setup` have to agree"
            );
            assert_eq!(&steps[0][1..], ["-m", "venv", ".venv"]);
            assert_eq!(
                &steps[1][1..],
                ["-m", "pip", "install", "--upgrade", "apio"]
            );
            assert_eq!(&steps[2][..], [".venv/bin/apio", "packages", "install"]);
        } else {
            assert_eq!(
                steps.len(),
                1,
                "either a bootstrap plan or a package install"
            );
            assert_eq!(&steps[0][1..], ["packages", "install"]);
            assert!(
                !b.toolchain.needs_setup(&dir),
                "apio was found, so there is nothing to bootstrap"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the project folder does *not* reach: a `*venv*` directory sitting beside it.
    /// A scratch folder in `/tmp` must not decide whether a design is considered buildable —
    /// that is how an unrelated program's temp folder used to be able to change the answer,
    /// and change it twice in the same call, because the search asked more than once.
    ///
    /// The three cases are three folders, because the project's own venv outranks an
    /// ancestor's, and that ordering is worth having its own assertion.
    #[test]
    fn a_venv_beside_the_project_is_not_this_projects_toolchain() {
        let base =
            std::env::temp_dir().join(format!("svboard-venv-siblings-{}", std::process::id()));
        let fresh = |name: &str| {
            let proj = base.join(name).join("proj");
            std::fs::create_dir_all(&proj).unwrap();
            (base.join(name), proj)
        };
        let write_apio = |dir: &Path| {
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::fs::write(dir.join("bin/apio"), "#!/bin/sh\n").unwrap();
        };

        // 1. a differently named venv in the project's parent: somebody else's environment
        let (root, proj) = fresh("siblings");
        write_apio(&root.join("project_venv"));
        let found = apio_binary(&proj, None);
        assert!(
            !found.contains("project_venv"),
            "an ancestor's children are not this project's toolchains: {found}"
        );

        // 2. the same venv, inside the project folder: the project's own, named freely
        let (_, proj) = fresh("own");
        write_apio(&proj.join("my_venv"));
        assert_eq!(
            apio_binary(&proj, None),
            proj.join("my_venv/bin/apio").to_string_lossy(),
            "named however its owner likes, but it has to be the project's own"
        );

        // 3. the workspace one level up hosts `.venv`: the case the ancestor walk exists for
        let (root, proj) = fresh("workspace");
        write_apio(&root.join(".venv"));
        assert_eq!(
            apio_binary(&proj, None),
            root.join(".venv/bin/apio").to_string_lossy(),
            "ws/.venv is still found for ws/proj"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// A named venv containing bin/apio counts as a ready toolchain.
    #[test]
    fn named_venv_counts_as_ready() {
        let dir = std::env::temp_dir().join(format!("svboard-venv-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/apio"), "#!/bin/sh\n").unwrap();
        assert!(apio_ready(
            Path::new("/nonexistent-project-xyz"),
            Some(dir.to_str().unwrap())
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apio_toolchain_defaults() {
        let v = json!({"id": "t", "toolchain": {"name": "apio"}});
        let b = Board::from_json(&v, "test").unwrap();
        let cmds = b.toolchain.build_cmds(Path::new("/nonexistent-project"));
        assert_eq!(cmds.len(), 1);
        // The apio binary: plain "apio" where it is only on PATH, the home-installed
        // path where ~/.local/bin or ~/.cargo/bin carries it — either is the toolchain.
        assert!(
            cmds[0][0] == "apio" || cmds[0][0].ends_with("/apio"),
            "the build command is the apio binary: {cmds:?}"
        );
        assert_eq!(cmds[0][1], "build");
        assert_eq!(
            b.toolchain.upload_cmd(Path::new("/nonexistent")).unwrap()[1],
            "upload"
        );
    }

    #[test]
    fn apio_ini_generation() {
        let b = sample();
        let ini = b.generate_apio_ini("main");
        assert!(ini.contains("board = test-board"));
        assert!(ini.contains("top-module = main"));
    }

    #[test]
    fn detects_board_from_apio_ini() {
        let dir = std::env::temp_dir().join(format!("svboard-board-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("apio.ini"),
            "[env:default]\nboard = microphase-a7-lite\ntop-module = main\n",
        )
        .unwrap();
        let reg = Registry::load(Some(&dir));
        let b = reg
            .detect(Some(&dir), None)
            .expect("board detected from apio.ini");
        assert_eq!(b.id, "microphase-a7-lite");
        let b2 = reg.detect(Some(&dir), Some("microphase-a7-lite")).unwrap();
        assert_eq!(b2.id, "microphase-a7-lite");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resource_colors() {
        let v = json!({
            "id": "c",
            "resources": [
                {"name": "L1", "kind": "led", "pins": ["A1"], "color": "red"},
                {"name": "L2", "kind": "led", "pins": ["A2"], "color": "#00FF00"},
                {"name": "L3", "kind": "led", "pins": ["A3"], "color": "0x102030"},
                {"name": "L4", "kind": "led", "pins": ["A4"]},
                {"name": "L5", "kind": "led", "pins": ["A5"], "color": "bogus"}
            ]
        });
        let b = Board::from_json(&v, "test").unwrap();
        assert_eq!(b.resources[0].rgb(), Some((235, 64, 52)));
        assert_eq!(b.resources[1].rgb(), Some((0, 255, 0)));
        assert_eq!(b.resources[2].rgb(), Some((16, 32, 48)));
        assert_eq!(b.resources[3].rgb(), None);
        assert_eq!(b.resources[4].rgb(), None);
    }

    #[test]
    fn maps_bundled_board_to_blinky_design() {
        // parse a blinky-style design and link the bundled board's resources
        let dir = std::env::temp_dir().join(format!("svboard-map-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("main.v");
        std::fs::write(
            &src,
            "module main (input clk, output wire [1:0] leds, input btn);\n\
             assign leds = {1'b1, ~clk};\nendmodule\n",
        )
        .unwrap();
        let text = std::fs::read_to_string(&src).unwrap();
        let toks = crate::lexer::tokenize(&text);
        let src_name = src.to_string_lossy().to_string();
        let mut p = crate::parser::Parser::new(toks, &src_name);
        let design = p.parse_design();
        let mut sim = Sim::new(design);
        sim.build("main");
        let reg = Registry::load(None);
        let b = reg.find("microphase-a7-lite").unwrap();
        let maps = map_ports(b, &sim);
        let led0 = maps.iter().find(|m| m.res.name == "LED1 (D6)");
        let led1 = maps.iter().find(|m| m.res.name == "LED2 (D5)");
        assert_eq!(
            led0.map(|m| (m.port.as_str(), m.lo)),
            Some(("leds", Some(0)))
        );
        assert_eq!(
            led1.map(|m| (m.port.as_str(), m.lo)),
            Some(("leds", Some(1)))
        );
        assert!(
            maps.iter()
                .any(|m| m.res.kind == "clock" && m.port == "clk")
        );
        // loc_of resolves the bit slices inside the simulator
        let l0 = loc_of(&sim, led0.unwrap()).unwrap();
        assert_eq!((l0.lo, l0.w), (0, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
