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
