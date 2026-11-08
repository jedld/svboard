//! File-system helpers behind the Explorer: creating, renaming and deleting
//! files and folders, plus starter templates for new source files.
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
}
