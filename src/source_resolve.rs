use crate::{ast, lexer, parser, preproc};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

struct Source {
    path: PathBuf,
    design: ast::Design,
    packages_used: Vec<String>,
    package_dependencies: HashMap<String, Vec<String>>,
}

fn read_source(path: &Path) -> Result<Source, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut pp = preproc::Preproc::new();
    pp.add_include_dir(dir);
    let text = pp.run(&text, dir);
    let tokens = lexer::tokenize(&text);
    let packages_used = tokens.windows(2).filter_map(|pair| match pair {
        [lexer::Tok::Word(name), lexer::Tok::P("::")] => Some(name.clone()),
        _ => None,
    }).collect();
    let mut package_dependencies: HashMap<String, Vec<String>> = HashMap::new();
    let mut current_package = None;
    for pair in tokens.windows(2) {
        match pair {
            [lexer::Tok::Word(keyword), lexer::Tok::Word(name)] if keyword == "package" => {
                current_package = Some(name.clone());
            }
            [lexer::Tok::Word(keyword), _] if keyword == "endpackage" => {
                current_package = None;
            }
            [lexer::Tok::Word(name), lexer::Tok::P("::")] => {
                if let Some(package) = &current_package {
                    if name != package {
                        package_dependencies.entry(package.clone()).or_default().push(name.clone());
                    }
                }
            }
            _ => {}
        }
    }
    let design = parser::Parser::new(tokens, &path.to_string_lossy()).parse_design();
    Ok(Source { path: path.to_path_buf(), design, packages_used, package_dependencies })
}

pub(crate) fn instances(items: &[ast::GenItem], found: &mut Vec<String>) {
    for item in items {
        match item {
            ast::GenItem::Inst { module, .. } => found.push(module.clone()),
            ast::GenItem::ForGen { items, .. } => instances(items, found),
            ast::GenItem::IfGen { t, e, .. } => {
                instances(t, found);
                instances(e, found);
            }
            _ => {}
        }
    }
}

fn order_packages(
    name: &str,
    selected: &HashMap<String, usize>,
    sources: &[Source],
    visiting: &mut HashSet<String>,
    done: &mut HashSet<String>,
    result: &mut Vec<ast::PkgDef>,
) -> Result<(), String> {
    if done.contains(name) {
        return Ok(());
    }
    if !visiting.insert(name.to_string()) {
        return Err(format!("cyclic package dependencies involving '{name}'; use a file list"));
    }
    let index = selected[name];
    for dependency in sources[index].package_dependencies.get(name).into_iter().flatten() {
        if selected.contains_key(dependency) {
            order_packages(dependency, selected, sources, visiting, done, result)?;
        }
    }
    visiting.remove(name);
    done.insert(name.to_string());
    result.push(sources[index].design.packages.iter().find(|p| p.name == name).unwrap().clone());
    Ok(())
}

/// Resolve dependencies in the selected file's directory without changing its top.
pub fn resolve(path: &Path) -> Result<(ast::Design, String), String> {
    let root = read_source(path)?;
    if root.design.modules.is_empty() {
        return Err(format!("no modules found in {}", path.display()));
    }
    let top = crate::pick_top(&root.design);
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut siblings = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("cannot read entry in {}: {e}", dir.display()))?;
        let p = entry.path();
        if p.file_name() != path.file_name() && matches!(p.extension().and_then(|s| s.to_str()), Some("sv" | "v")) && p.is_file() {
            siblings.push(p);
        }
    }
    siblings.sort();
    let mut sources = vec![root];
    for sibling in siblings {
        sources.push(read_source(&sibling)?);
    }
    let mut module_sources: HashMap<String, Vec<usize>> = HashMap::new();
    let mut package_sources: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, source) in sources.iter().enumerate() {
        for module in &source.design.modules {
            module_sources.entry(module.name.clone()).or_default().push(i);
        }
        for package in &source.design.packages {
            package_sources.entry(package.name.clone()).or_default().push(i);
        }
    }
    let choose = |name: &str, candidates: &[usize], kind: &str| -> Result<usize, String> {
        if candidates.contains(&0) { return Ok(0); }
        if candidates.len() == 1 { return Ok(candidates[0]); }
        Err(format!("ambiguous {kind} '{name}' in {}; use a file list to choose sources",
            candidates.iter().map(|&i| sources[i].path.display().to_string()).collect::<Vec<_>>().join(", ")))
    };
    let mut design = ast::Design { modules: Vec::new(), packages: Vec::new() };
    let mut queue = VecDeque::from([top.clone()]);
    let mut seen_modules = HashSet::new();
    let mut pending_packages: VecDeque<String> = VecDeque::new();
    let mut seen_packages = HashSet::new();
    let mut selected_packages = HashMap::new();
    let mut package_order = Vec::new();
    let mut scanned_sources = HashSet::new();
    while !queue.is_empty() || !pending_packages.is_empty() {
        let index = if let Some(name) = queue.pop_front() {
            if !seen_modules.insert(name.clone()) { continue; }
            let Some(candidates) = module_sources.get(&name) else { continue };
            let i = choose(&name, candidates, "module")?;
            let module = sources[i].design.modules.iter().find(|m| m.name == name).unwrap();
            let mut children = Vec::new();
            instances(&module.items, &mut children);
            queue.extend(children);
            design.modules.push(module.clone());
            i
        } else {
            let name = pending_packages.pop_front().unwrap();
            if !seen_packages.insert(name.clone()) { continue; }
            let Some(candidates) = package_sources.get(&name) else { continue };
            let i = choose(&name, candidates, "package")?;
            selected_packages.insert(name.clone(), i);
            package_order.push(name);
            i
        };
        if scanned_sources.insert(index) {
            pending_packages.extend(sources[index].packages_used.iter().cloned());
        }
    }
    let mut visiting = HashSet::new();
    let mut done = HashSet::new();
    for name in package_order {
        order_packages(&name, &selected_packages, &sources, &mut visiting, &mut done, &mut design.packages)?;
    }
    Ok((design, top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "svboard-resolve-{}-{}",
                std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn write(&self, name: &str, content: &str) -> String {
            let path = self.0.join(name);
            std::fs::write(&path, content).unwrap();
            path.to_string_lossy().into_owned()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn resolves_hierarchy_generate_and_package_without_selecting_testbench() {
        let f = Fixture::new();
        let top = f.write("root.sv", "module root(input config_pkg::word_t data, input logic [config_pkg::WIDTH-1:0] bus); branch b(); endmodule");
        f.write("branch.sv", "module branch; if (1) begin: g leaf u(); end endmodule");
        f.write("leaf.sv", "module leaf; endmodule");
        f.write("config.sv", "package config_pkg; parameter WIDTH = base_pkg::WIDTH; typedef struct packed { logic [7:0] bits; } word_t; endpackage");
        f.write("base.sv", "package base_pkg; parameter WIDTH = 8; endpackage");
        f.write("tb.sv", "module tb_unrelated; endmodule");
        let (sim, chosen) = App::build_design(&[top.clone()], &top).unwrap();
        assert_eq!(chosen, "root");
        assert!(sim.scopes.iter().any(|s| s.module == "branch"));
        assert!(sim.scopes.iter().any(|s| s.module == "leaf"));
        assert!(!sim.scopes.iter().any(|s| s.module == "tb_unrelated"));
        let data = sim.scopes[sim.top].signals["data"];
        assert_eq!(sim.sigs[data].w, 8);
        let bus = sim.scopes[sim.top].signals["bus"];
        assert_eq!(sim.sigs[bus].w, 8);
        assert!(sim.warnings.is_empty(), "{:?}", sim.warnings);
        let layout = crate::layout::build_layout(&sim, &crate::layout::Params::default());
        assert!(layout.boxes.len() >= 3);
    }

    #[test]
    fn reports_ambiguous_modules_and_missing_modules() {
        let f = Fixture::new();
        let top = f.write("root.sv", "module root; leaf u(); endmodule");
        f.write("one.sv", "module leaf; endmodule");
        f.write("two.sv", "module leaf; endmodule");
        let err = resolve(Path::new(&top)).unwrap_err();
        assert!(err.contains("ambiguous module 'leaf'"), "{err}");
        std::fs::remove_file(f.0.join("one.sv")).unwrap();
        std::fs::remove_file(f.0.join("two.sv")).unwrap();
        let (sim, _) = App::build_design(&[top.clone()], &top).unwrap();
        assert!(sim.warnings.iter().any(|w| w.contains("leaf")), "{:?}", sim.warnings);
    }

    #[test]
    fn explicit_file_list_does_not_discover_siblings() {
        let f = Fixture::new();
        let top = f.write("root.sv", "module root; leaf u(); endmodule");
        f.write("leaf.sv", "module leaf; endmodule");
        let list = f.write("design.f", "root.sv\n");
        let (sim, _) = App::build_design(&[top], &list).unwrap();
        assert!(sim.warnings.iter().any(|w| w.contains("leaf")));
        assert!(App::build_design(&[f.0.join("missing.sv").to_string_lossy().into_owned()], &list)
            .err().unwrap().contains("cannot read"));
    }

    #[test]
    fn picks_root_when_child_is_instantiated_in_generate() {
        let f = Fixture::new();
        let top = f.write("root.sv", "module tb_leaf; endmodule\nmodule root; if (1) begin: g tb_leaf u(); end endmodule");
        let (sim, chosen) = App::build_design(&[top.clone()], &top).unwrap();
        assert_eq!(chosen, "root");
        assert!(sim.scopes.iter().any(|scope| scope.module == "tb_leaf"));
    }

    #[test]
    fn switching_back_reloads_changed_or_new_siblings() {
        let f = Fixture::new();
        let top = f.write("root.sv", "module root; leaf u(); endmodule");
        let other = f.write("other.sv", "module other; endmodule");
        let mut app = App::blank();
        app.load_file(&top);
        assert!(app.sim.warnings.iter().any(|w| w.contains("leaf")));
        app.switch_design(&other);
        f.write("leaf.sv", "module leaf; endmodule");
        app.switch_design(&top);
        assert!(app.sim.scopes.iter().any(|s| s.module == "leaf"));
        app.switch_design(&other);
        f.write("leaf.sv", "module leaf; nested u(); endmodule");
        f.write("nested.sv", "module nested; endmodule");
        app.switch_design(&top);
        assert!(app.sim.scopes.iter().any(|s| s.module == "nested"));
    }
}
