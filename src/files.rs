//! File-system helpers behind the Explorer: creating, renaming, deleting,
//! cutting and copying files and folders, plus starter templates for new
//! source files.
use std::path::{Path, PathBuf};

/// Check that `name` is a single, usable file or folder name.
pub fn validate_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("enter a name".into());
    }
    if n == "." || n == ".." || n.contains(['/', '\\', '\0']) {
        return Err("name must not contain path separators".into());
    }
    Ok(())
}

/// Append `.sv` when `name` has no extension.
pub fn with_default_ext(name: &str) -> String {
    let n = name.trim();
    if Path::new(n).extension().is_some() || n.starts_with('.') {
        n.to_string()
    } else {
        format!("{n}.sv")
    }
}

/// One choice in the Explorer's "what kind of file?" picker: the label the
/// user picks, the extension it stands for (`""` = no extension), and what the
/// new file starts with.
pub struct Kind {
    pub label: &'static str,
    pub ext: &'static str,
    pub note: &'static str,
}

/// File types offered when creating a file, in the order they are listed:
/// what svboard has a template or highlighting for first, then the common
/// extras. Any other type still works — pick nothing and type the extension
/// into the name box.
pub const KINDS: &[Kind] = &[
    Kind {
        label: "SystemVerilog",
        ext: "sv",
        note: "module skeleton",
    },
    Kind {
        label: "Verilog",
        ext: "v",
        note: "module skeleton",
    },
    Kind {
        label: "SystemVerilog header",
        ext: "svh",
        note: "include guard",
    },
    Kind {
        label: "Python testbench",
        ext: "py",
        note: "testbench for the loaded design",
    },
    Kind {
        label: "Filelist",
        ext: "f",
        note: "empty file",
    },
    Kind {
        label: "XDC constraints",
        ext: "xdc",
        note: "empty file",
    },
    Kind {
        label: "JSON",
        ext: "json",
        note: "empty file",
    },
    Kind {
        label: "Markdown",
        ext: "md",
        note: "empty file",
    },
    Kind {
        label: "Tcl",
        ext: "tcl",
        note: "empty file",
    },
    Kind {
        label: "Shell script",
        ext: "sh",
        note: "empty file",
    },
    Kind {
        label: "C source",
        ext: "c",
        note: "empty file",
    },
    Kind {
        label: "Plain text",
        ext: "txt",
        note: "empty file",
    },
    Kind {
        label: "CSV",
        ext: "csv",
        note: "empty file",
    },
    Kind {
        label: "no extension",
        ext: "",
        note: "empty file",
    },
];

/// The kind whose extension `name` already has, so the picker can show what a
/// typed name means ("tb.py" -> Python).
pub fn kind_of_name(name: &str) -> Option<&'static Kind> {
    let ext = Path::new(name.trim())
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    KINDS
        .iter()
        .find(|k| !k.ext.is_empty() && k.ext.eq_ignore_ascii_case(ext))
}

/// Point `name` at extension `ext` (`""` drops it), keeping the stem the user
/// typed: "adder" + "py" -> "adder.py", "adder.sv" + "py" -> "adder.py". A
/// leading dot is part of a name, not an extension, so ".gitignore" + "py"
/// appends rather than rewrites.
pub fn set_ext(name: &str, ext: &str) -> String {
    let n = name.trim();
    if n.is_empty() {
        return String::new();
    }
    let stem = match n.rfind('.') {
        Some(i) if i > 0 => n[..i].trim_end(),
        _ => n,
    };
    if ext.is_empty() {
        stem.to_string()
    } else {
        format!("{stem}.{ext}")
    }
}

/// Starter content for a new file, chosen from its extension. `py` is the
/// Python testbench template to use for `.py` files.
pub fn template_for(name: &str, py: &str) -> String {
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("top");
    let ident: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    match p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("sv") | Some("v") => format!(
            "module {ident} (\n    input  logic       clk,\n    input  logic       rst,\n    output logic [7:0] q\n);\n\n    always_ff @(posedge clk) begin\n        if (rst) q <= '0;\n        else     q <= q + 1;\n    end\n\nendmodule\n"
        ),
        Some("svh") | Some("vh") => {
            let guard = ident.to_ascii_uppercase();
            format!("`ifndef {guard}_H\n`define {guard}_H\n\n`endif\n")
        }
        Some("py") => py.to_string(),
        _ => String::new(),
    }
}

/// Create a new file `name` inside `dir` containing `content`; never overwrites.
pub fn create_file(dir: &Path, name: &str, content: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let path = dir.join(name.trim());
    if path.exists() {
        return Err(format!("{} already exists", name.trim()));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(&path, content).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Create a new folder `name` inside `dir`.
pub fn create_dir(dir: &Path, name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let path = dir.join(name.trim());
    if path.exists() {
        return Err(format!("{} already exists", name.trim()));
    }
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Rename `path` to `new_name` within the same folder; never overwrites.
pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    validate_name(new_name)?;
    let dest = path.with_file_name(new_name.trim());
    if dest == path {
        return Ok(dest);
    }
    if dest.exists() {
        return Err(format!("{} already exists", new_name.trim()));
    }
    std::fs::rename(path, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// What the Explorer is holding for a paste: the entries that were cut or
/// copied, and whether the originals go away (`cut`) or stay (`copy`).
///
/// This is svboard's own clipboard, not the system one. The system clipboard
/// carries text here — `Copy Path` puts a path in it, and the editor copies
/// selections — and there is no portable way to put *files* on it or read them
/// back. A file that was cut in a file manager and pasted into svboard would
/// also be a silent cross-process move, which is not something to do quietly to
/// someone's source tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

/// The new spelling of `p` when `old` (a file, or a folder whose whole subtree
/// moved) became `new`, or `None` when `p` is not under `old`.
///
/// Everything else in the program knows a file by its path — open tabs, dirty
/// buffers, the editor's undo state, the design's own source list — so a move
/// that rewrites only the entry that was clicked leaves a tab pointing at a
/// file that no longer exists.
pub fn moved_to(p: &str, old: &str, new: &str) -> Option<String> {
    if p == old {
        Some(new.to_string())
    } else {
        p.strip_prefix(&format!("{old}/"))
            .map(|rest| format!("{new}/{rest}"))
    }
}

/// A name in `dir` that does not collide with what is already there: `a.sv`
/// becomes `a (2).sv`, then `a (3).sv` — the VS Code/GNOME shape, with the
/// number inside the stem so the extension still means what it says.
pub fn unique_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    for n in 2..1000 {
        let cand = format!("{stem} ({n}){ext}");
        if !dir.join(&cand).exists() {
            return cand;
        }
    }
    format!("{stem}.{}{}", std::process::id(), ext)
}

/// Copy a file, or a folder with everything in it. Symlinks are followed rather
/// than re-created: a source tree's symlinks are rare, and copying them as files
/// is easier to reason about than half-preserving them.
fn copy_all(src: &Path, dst: &Path) -> Result<(), String> {
    if src.is_dir() {
        std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        let rd = std::fs::read_dir(src).map_err(|e| e.to_string())?;
        for e in rd.flatten() {
            let name = e.file_name();
            copy_all(&e.path(), &dst.join(name))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dst)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// What a paste did: `(from, to)` for each entry that landed, and why the ones
/// that did not are still there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paste {
    pub done: Vec<(PathBuf, PathBuf)>,
    pub skipped: Vec<String>,
}

/// Paste the clipboard into `dest`, naming copies `name (2)` rather than
/// overwriting, and refusing the moves that cannot mean anything — a folder
/// inside itself, a file pasted where it already is.
///
/// A cut is one `rename` when the filesystem can do it, and a copy-then-delete
/// when it cannot (a paste across mounts). Copy never touches the source, so a
/// failed copy leaves both the original and whatever was partly written — the
/// skipped entry says which.
pub fn paste(clip: &Clip, dest: &Path) -> Paste {
    let mut rep = Paste::default();
    if !dest.is_dir() {
        rep.skipped.push(format!(
            "{} is not a folder, so there is nowhere to paste into",
            dest.display()
        ));
        return rep;
    }
    for src in &clip.paths {
        let name = match src.file_name() {
            Some(n) => n.to_string_lossy().to_string(),
            None => {
                rep.skipped
                    .push(format!("{} has no name to paste under", src.display()));
                continue;
            }
        };
        if dest == src.as_path() || dest.starts_with(src) {
            // `rtl` into `rtl/rtl` would be a folder holding itself, and a copy
            // of it there would be an endless tree. Either way the answer is no.
            rep.skipped.push(if clip.cut {
                format!("{name} cannot be moved inside itself")
            } else {
                format!("{name} cannot be copied inside itself")
            });
            continue;
        }
        if clip.cut && src.parent() == Some(dest) {
            // not an error, just nothing to do — and saying so beats a folder
            // that silently reappears with a `(2)` on the end
            rep.skipped
                .push(format!("{name} is already in {}", dest.display()));
            continue;
        }
        let target = dest.join(unique_name(dest, &name));
        let moved = if clip.cut {
            std::fs::rename(src, &target)
                // cross-device: copy then remove, which is what a move means
                // when the filesystem cannot rename its way across a mount
                .or_else(|_| copy_all(src, &target).and_then(|()| delete(src)))
        } else {
            copy_all(src, &target)
        };
        match moved {
            Ok(()) => rep.done.push((src.clone(), target)),
            Err(e) => rep.skipped.push(format!(
                "{}: {e}",
                src.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    rep
}

/// Source extensions the declaration index understands.
pub const HDL_EXTS: &[&str] = &["sv", "svh", "v", "vh"];

/// True for a hardware description source: `.sv`/`.v` and their include headers.
pub fn is_hdl(p: &str) -> bool {
    Path::new(p)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| HDL_EXTS.contains(&e))
}

/// Folders that are not this project's own source: build output, dependencies,
/// version-control internals. Walking them would index a thousand files nobody
/// is trying to follow, and the first keystroke after opening the folder would
/// stall the UI.
const SKIP_DIRS: &[&str] = &[
    "target",
    "build",
    "obj",
    "out",
    "node_modules",
    "__pycache__",
    "venv",
    ".git",
];

/// Every HDL source under `dir`, in a stable order, at most `limit` of them.
///
/// This is what makes a declaration in a file that was never opened followable:
/// the index covers the project's files, not only its open tabs. The walk is
/// breadth-first with a depth cap and stops at `limit`, because a vendor tree is
/// not what a person is trying to jump to and indexing it is not free.
pub fn hdls_under(dir: &Path, limit: usize) -> Vec<PathBuf> {
    walk_under(dir, limit, 8, &mut |p| p.to_str().is_some_and(is_hdl))
}

/// The one directory walk the app has, shared by the declaration index
/// (`hdls_under`) and project-wide search (`crate::search`). Hidden entries and
/// build output are never descended into: a vendor tree or a `target/` is not what
/// a person is searching for, and walking it is not free.
///
/// Depth is a parameter because the two callers want different caps — jumping to a
/// declaration cares about the project's own few levels, while "search everything I
/// have" cares about a deeply nested `ip/` tree.
pub fn walk_under(
    dir: &Path,
    limit: usize,
    max_depth: usize,
    accept: &mut impl FnMut(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> =
        std::collections::VecDeque::from([(dir.to_path_buf(), 0)]);
    while let Some((d, depth)) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        // a stable order: the index is keyed by path, but the jump list and the
        // "nearest" tie-break read better when files come in directory order
        let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        names.sort();
        for path in names {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if path.is_dir() {
                if depth >= max_depth || name.starts_with('.') || SKIP_DIRS.contains(&name.as_str())
                {
                    continue;
                }
                queue.push_back((path, depth + 1));
            } else if accept(&path) {
                out.push(path);
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

/// Delete a file, or a folder with everything in it.
pub fn delete(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("svboard-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_are_validated() {
        assert!(validate_name("a.sv").is_ok());
        assert!(validate_name("  ").is_err());
        assert!(validate_name("../x").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("..").is_err());
    }

    #[test]
    fn default_extension() {
        assert_eq!(with_default_ext("adder"), "adder.sv");
        assert_eq!(with_default_ext("tb.py"), "tb.py");
        assert_eq!(with_default_ext(" x.v "), "x.v");
        assert_eq!(with_default_ext(".f"), ".f");
    }

    #[test]
    fn the_type_picker_renames_the_extension() {
        assert_eq!(set_ext("adder", "sv"), "adder.sv");
        assert_eq!(set_ext("adder.sv", "py"), "adder.py");
        assert_eq!(set_ext("adder.", "md"), "adder.md");
        assert_eq!(set_ext("adder.sv", ""), "adder");
        assert_eq!(set_ext("notes.txt", "txt"), "notes.txt");
        assert_eq!(set_ext("  ", "sv"), "");
        assert_eq!(set_ext(".gitignore", "py"), ".gitignore.py");
        assert_eq!(set_ext(".gitignore", ""), ".gitignore");
    }

    #[test]
    fn every_kind_is_pickable_and_names_itself() {
        let mut labels = std::collections::HashSet::new();
        for k in KINDS {
            assert!(!k.label.is_empty(), "a kind needs a label");
            assert!(labels.insert(k.label), "two kinds called {}", k.label);
            // picking a kind leaves a name the picker reads back the same way
            let name = set_ext("x", k.ext);
            if !k.ext.is_empty() {
                assert_eq!(
                    kind_of_name(&name).map(|k2| k2.ext),
                    Some(k.ext),
                    "{} is not recognised after being picked",
                    k.label
                );
                // and what it promises about the content is what it gives
                let templated = !template_for(&name, "PY").is_empty();
                assert_eq!(
                    templated,
                    k.note != "empty file",
                    "{} says {}/empty file",
                    k.label,
                    k.note
                );
            }
        }
        assert_eq!(kind_of_name("tb.py").map(|k| k.ext), Some("py"));
        assert_eq!(kind_of_name("DUT.SV").map(|k| k.ext), Some("sv"));
        assert_eq!(kind_of_name("nope.zzz").map(|k| k.ext), None);
        assert_eq!(kind_of_name("Makefile").map(|k| k.ext), None);
    }

    #[test]
    fn templates_follow_extension() {
        let sv = template_for("my-adder.sv", "");
        assert!(sv.starts_with("module my_adder ("));
        assert!(sv.contains("endmodule"));
        assert_eq!(template_for("t.py", "PY"), "PY");
        assert_eq!(template_for("notes.txt", "PY"), "");
        assert!(template_for("defs.svh", "").contains("`ifndef DEFS_H"));
    }

    #[test]
    fn cut_moves_a_file_and_a_folder_with_everything_in_it() {
        let d = tmp("cut");
        let src = d.join("rtl");
        create_dir(&src, "inner").unwrap();
        create_file(&src.join("inner"), "a.sv", "A").unwrap();
        create_file(&src, "top.v", "T").unwrap();
        let dst = create_dir(&d, "out").unwrap();
        let rep = paste(
            &Clip {
                paths: vec![src.clone()],
                cut: true,
            },
            &dst,
        );
        assert!(rep.skipped.is_empty(), "{:?}", rep.skipped);
        assert_eq!(rep.done, vec![(src.clone(), dst.join("rtl"))]);
        assert!(!src.exists(), "a cut leaves nothing behind");
        assert_eq!(
            std::fs::read_to_string(dst.join("rtl/inner/a.sv")).unwrap(),
            "A",
            "the whole subtree came with it"
        );
        assert_eq!(std::fs::read_to_string(dst.join("rtl/top.v")).unwrap(), "T");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_keeps_the_original_and_names_the_copy_rather_than_overwriting() {
        let d = tmp("copy");
        let a = create_file(&d, "a.sv", "one").unwrap();
        let sub = create_dir(&d, "sub").unwrap();
        paste(
            &Clip {
                paths: vec![a.clone()],
                cut: false,
            },
            &sub,
        );
        let first = sub.join("a.sv");
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "one");
        assert_eq!(
            std::fs::read_to_string(&a).unwrap(),
            "one",
            "copy keeps the original"
        );
        // pasting the same thing again into the same folder does not clobber
        paste(
            &Clip {
                paths: vec![a.clone()],
                cut: false,
            },
            &sub,
        );
        assert!(sub.join("a (2).sv").is_file());
        assert_eq!(
            std::fs::read_to_string(&first).unwrap(),
            "one",
            "the first copy is intact"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_paste_that_cannot_mean_anything_is_said_rather_than_attempted() {
        let d = tmp("bad");
        let rtl = create_dir(&d, "rtl").unwrap();
        let here = create_file(&d, "note.md", "n").unwrap();
        let rep = paste(
            &Clip {
                paths: vec![rtl.clone()],
                cut: true,
            },
            &rtl,
        );
        assert!(
            rep.skipped
                .iter()
                .any(|s| s.contains("rtl") && s.contains("inside itself")),
            "{:?}",
            rep.skipped
        );
        // cutting a file onto the folder it is already in is nothing to do — and
        // must not quietly leave a second copy with `(2)` on the end
        let rep = paste(
            &Clip {
                paths: vec![here.clone()],
                cut: true,
            },
            &d,
        );
        assert!(
            rep.skipped
                .iter()
                .any(|s| s.contains("note.md") && s.contains("already in")),
            "cutting a file where it already lives is nothing to do: {:?}",
            rep.skipped
        );
        assert!(d.join("note.md").is_file() && !d.join("note (2).md").exists());
        assert!(rtl.is_dir() && here.is_file(), "nothing was disturbed");
        // but *copying* into the same folder is a duplicate, which is a real thing
        let rep = paste(
            &Clip {
                paths: vec![here.clone()],
                cut: false,
            },
            &d,
        );
        assert_eq!(rep.done.len(), 1);
        assert!(d.join("note (2).md").is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pasting_into_something_that_is_not_a_folder_is_refused() {
        let d = tmp("notdir");
        let f = create_file(&d, "f.txt", "").unwrap();
        let rep = paste(
            &Clip {
                paths: vec![d.join("f.txt")],
                cut: true,
            },
            &f,
        );
        assert_eq!(rep.done.len(), 0);
        assert!(
            rep.skipped[0].contains("not a folder"),
            "the reason is the folder, not the file: {:?}",
            rep.skipped
        );
        assert!(f.is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_moved_file_carries_its_whole_subtree_of_paths() {
        assert_eq!(
            moved_to("/p/rtl/a.sv", "/p/rtl/x", "/p/rtl/y"),
            None,
            "a sibling of the thing that moved did not move"
        );
        assert_eq!(
            moved_to("/p/rtl/a.sv", "/p/rtl", "/p/rtl2"),
            Some("/p/rtl2/a.sv".to_string()),
            "a file under a folder that moved follows it"
        );
        assert_eq!(
            moved_to("/p/rtl", "/p/rtl", "/p/rtl2"),
            Some("/p/rtl2".to_string()),
            "the folder itself becomes the new path"
        );
        assert_eq!(
            moved_to("/p/rtl2", "/p/rtl", "/p/rtl3"),
            None,
            "prefix matching is per component, not per string: /p/rtl2 is not inside /p/rtl"
        );
        assert_eq!(
            moved_to("/p/rtl/deep/deeper/x.v", "/p/rtl", "/p/new"),
            Some("/p/new/deep/deeper/x.v".to_string())
        );
    }

    #[test]
    fn a_name_that_is_taken_steps_aside_without_losing_the_extension() {
        let d = tmp("uniq");
        create_file(&d, "a.sv", "").unwrap();
        create_file(&d, "a (2).sv", "").unwrap();
        assert_eq!(unique_name(&d, "a.sv"), "a (3).sv");
        assert_eq!(unique_name(&d, "b.sv"), "b.sv");
        assert_eq!(unique_name(&d, "Makefile"), "Makefile");
        create_dir(&d, "sub").unwrap();
        assert_eq!(unique_name(&d, "sub"), "sub (2)");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn create_rename_delete_round_trip() {
        let d = tmp("rt");
        let f = create_file(&d, "a.sv", "x").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "x");
        assert!(create_file(&d, "a.sv", "y").is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "x");
        let g = rename(&f, "b.sv").unwrap();
        assert!(!f.exists() && g.exists());
        create_file(&d, "c.sv", "").unwrap();
        assert!(rename(&g, "c.sv").is_err());
        let sub = create_dir(&d, "sub").unwrap();
        assert!(create_dir(&d, "sub").is_err());
        create_file(&sub, "z.v", "").unwrap();
        delete(&sub).unwrap();
        delete(&g).unwrap();
        assert!(!sub.exists() && !g.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The declaration index covers the project's own sources, which is what lets
    /// Ctrl+Click follow a module whose file was never opened. The walk that feeds
    /// it has to find those files and nothing that is not this project.
    #[test]
    fn the_walk_finds_the_projects_own_sources_and_skips_the_rest() {
        let d = tmp("walk");
        let mk = |p: &str| {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "module m; endmodule\n").unwrap();
        };
        mk("rtl/top.sv");
        mk("rtl/counter.sv");
        mk("rtl/inc/svboard_defs.svh");
        mk("tb/tb.v");
        mk("notes.md");
        mk(".git/hooks/x.sv");
        mk("target/gen.v");
        mk("node_modules/pkg/y.v");
        let mut got: Vec<String> = hdls_under(&d, 50)
            .iter()
            .map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().to_string())
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                "rtl/counter.sv",
                "rtl/inc/svboard_defs.svh",
                "rtl/top.sv",
                "tb/tb.v",
            ],
            "the project's sources, and nothing else"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A vendor tree or a generated checkout can hold ten thousand Verilog files.
    /// Indexing all of them would stall the app for no benefit, so the walk stops.
    #[test]
    fn the_walk_stops_at_its_limit() {
        let d = tmp("walkcap");
        for i in 0..40 {
            std::fs::write(d.join(format!("m{i}.v")), "module m; endmodule\n").unwrap();
        }
        assert_eq!(hdls_under(&d, 12).len(), 12);
        assert_eq!(
            hdls_under(&d, 100).len(),
            40,
            "under the limit it takes them all"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_source_is_hdl_by_its_extension() {
        for p in ["a.sv", "a.v", "a.svh", "a.vh", "/x/y/rtl/top.sv"] {
            assert!(is_hdl(p), "{p} is a source");
        }
        for p in ["a.py", "a.f", "a.md", "a.vcd", "a", "top.sv2"] {
            assert!(!is_hdl(p), "{p} is not a source");
        }
    }
}
