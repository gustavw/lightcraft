//! `cargo xtask model`: the drawn design of linked libraries (`docs/linked-library/`) against the code.
//!
//! `c4_architecture.mdg` is drawn by hand; its last page's `trace` lines say which file and which decision belongs to
//! which component. From them `--write` makes `code_architecture.mdg` and `traceability.md`.
//! What is compared is what files import, and the methods that one adds to `Session` and another calls.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const DIR: &str = "docs/linked-library";
const C4: &str = "c4_architecture.mdg";
const CODE: &str = "code_architecture.mdg";
const DECISIONS: &str = "decisions.mdg";
const UI: &str = "user_interface.mdg";
const UI_COMMANDS: &str = "crates/ui-egui/src/menus/ui_commands.rs";
const TRACES: &str = "traceability.md";
/// Files that are not part of the product's design: tests, and what only they use.
const NOT_DRAWN: &[&str] = &["tests"];

/// A container of the C4 view: its id there, its crate, and where its code is, as a module path and a file or folder.
struct Part {
    id: &'static str,
    krate: &'static str,
    module: &'static [&'static str],
    path: &'static str,
}

const PARTS: &[Part] = &[
    Part { id: "app", krate: "lightcraft", module: &[], path: "apps/lightcraft/src/main.rs" },
    Part { id: "engine", krate: "lightcraft_engine", module: &["linked"], path: "crates/engine/src/linked" },
    Part { id: "photokit", krate: "lightcraft_photokit", module: &[], path: "crates/photokit/src" },
    Part { id: "provider", krate: "lightcraft_provider", module: &[], path: "crates/provider/src" },
    Part { id: "window", krate: "lightcraft_ui_egui", module: &["linked_library"], path: "crates/ui-egui/src/linked_library" },
    Part { id: "window", krate: "lightcraft_ui_egui", module: &["linked_cull"], path: "crates/ui-egui/src/linked_cull" },
];

type Path_ = Vec<String>;

/// One file of the code: its container, its id in the code view, and its module path with the crate first.
struct Module {
    part: &'static str,
    id: String,
    file: String,
    path: Path_,
    text: String,
}

fn modules(root: &Path) -> Result<Vec<Module>, String> {
    let mut out = Vec::new();
    for part in PARTS {
        let base = root.join(part.path);
        let mut files = Vec::new();
        if part.path.ends_with(".rs") {
            files.push((base.clone(), Path_::new()));
        } else {
            let own = base.with_extension("rs");
            if own.is_file() {
                files.push((own, Path_::new()));
            }
            below(&base, &mut Path_::new(), &mut files)?;
        }
        for (file, under) in files {
            let path: Path_ = std::iter::once(part.krate).chain(part.module.iter().copied()).map(str::to_owned).chain(under).collect();
            let name = path[1..].join("_");
            let id = format!("{}_{}", part.id, if name.is_empty() { "root" } else { &name });
            let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let file = file.strip_prefix(root).unwrap_or(&file).to_string_lossy().replace('\\', "/");
            out.push(Module { part: part.id, id, file, path, text });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

fn below(dir: &Path, under: &mut Path_, out: &mut Vec<(PathBuf, Path_)>) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if NOT_DRAWN.contains(&name.as_str()) {
            continue;
        }
        let root = matches!(name.as_str(), "lib" | "main") && under.is_empty();
        if !root {
            under.push(name);
        }
        if path.is_dir() {
            below(&path, under, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push((path, under.clone()));
        }
        if !root {
            under.pop();
        }
    }
    Ok(())
}

/// The names and marks of a file, without comments, texts and `#[cfg(test)]` items' attributes.
fn tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    let at = |i: usize| chars.get(i).copied().unwrap_or(' ');
    while i < chars.len() {
        let c = at(i);
        if c == '/' && at(i + 1) == '/' {
            while i < chars.len() && at(i) != '\n' {
                i += 1;
            }
        } else if c == '"' {
            i += 1;
            while i < chars.len() && at(i) != '"' {
                i += if at(i) == '\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c.is_alphanumeric() || c == '_' {
            let start = i;
            while at(i).is_alphanumeric() || at(i) == '_' {
                i += 1;
            }
            out.push(chars[start..i].iter().collect());
        } else if c == ':' && at(i + 1) == ':' {
            out.push("::".into());
            i += 2;
        } else {
            if !c.is_whitespace() {
                out.push(c.into());
            }
            i += 1;
        }
    }
    out
}

/// The same without what only tests have.
fn without_tests(tokens: Vec<String>) -> Vec<String> {
    let mark = ["#", "[", "cfg", "(", "test", ")", "]"];
    let (mut out, mut i) = (Vec::with_capacity(tokens.len()), 0);
    while i < tokens.len() {
        if !tokens[i..].iter().zip(mark).all(|(t, m)| t == m) || tokens.len() - i < mark.len() {
            out.push(tokens[i].clone());
            i += 1;
            continue;
        }
        let mut deep = 0_usize;
        while let Some(token) = tokens.get(i) {
            i += 1;
            match token.as_str() {
                "{" => deep += 1,
                "}" => deep = deep.saturating_sub(1),
                _ => {}
            }
            if deep == 0 && matches!(token.as_str(), ";" | "}") {
                break;
            }
        }
    }
    out
}

/// A path a file names, and whether it only hands it on (`pub use`).
struct Named {
    path: Path_,
    handed_on: bool,
}

/// Every path a file names, `use a::{b, c}` as two. `below` are the names of the modules in it.
fn paths(tokens: &[String], below: &[&str]) -> Vec<Named> {
    fn tree(tokens: &[String], i: &mut usize, mut prefix: Path_, out: &mut Vec<Path_>) {
        while let Some(token) = tokens.get(*i) {
            if token == "{" {
                *i += 1;
                while tokens.get(*i).is_some_and(|t| t != "}") {
                    let before = *i;
                    tree(tokens, i, prefix.clone(), out);
                    if tokens.get(*i).is_some_and(|t| t == ",") || *i == before {
                        *i += 1;
                    }
                }
                *i += 1;
                return;
            }
            prefix.push(token.clone());
            *i += 1;
            if tokens.get(*i).is_none_or(|t| t != "::") {
                break;
            }
            *i += 1;
        }
        if tokens.get(*i).is_some_and(|t| t == "as") {
            *i += 2;
        }
        out.push(prefix);
    }
    let (mut named, mut i) = (Vec::new(), 0);
    while i < tokens.len() {
        let token = tokens[i].as_str();
        let starts = i == 0 || tokens[i - 1] != "::";
        let mut out = Vec::new();
        let handed_on = token == "use" && i > 0 && matches!(tokens[i - 1].as_str(), "pub" | ")");
        if token == "use" {
            i += 1;
            tree(tokens, &mut i, Path_::new(), &mut out);
        } else if starts
            && (matches!(token, "crate" | "super" | "self") || token.starts_with("lightcraft_") || below.contains(&token))
            && tokens.get(i + 1).is_some_and(|t| t == "::")
        {
            tree(tokens, &mut i, Path_::new(), &mut out);
        } else {
            i += 1;
        }
        named.extend(out.into_iter().map(|path| Named { path, handed_on }));
    }
    named
}

/// Which modules each one names, by id.
fn imports(modules: &[Module]) -> BTreeMap<&str, BTreeSet<&str>> {
    // (the module, the module's name in front) for every path of each module
    let full = |m: &Module, path: &Path_| {
        let mut full = match path[0].as_str() {
            "crate" => vec![m.path[0].clone()],
            name if name.starts_with("lightcraft_") => Path_::new(),
            _ => m.path.clone(),
        };
        for part in path {
            match part.as_str() {
                "crate" | "self" => {}
                "super" => drop(full.pop()),
                _ => full.push(part.clone()),
            }
        }
        // the engine hands the interface on under this name
        if full.len() > 2 && full[..3] == ["lightcraft_engine", "linked", "provider"] {
            full = vec!["lightcraft_provider".into()];
        }
        full
    };
    let near = |full: &Path_| modules.iter().filter(|o| full.starts_with(&o.path)).max_by_key(|o| o.path.len());
    let below = |m: &Module| {
        let inside = modules.iter().filter(|o| o.path.len() == m.path.len() + 1 && o.path.starts_with(&m.path));
        inside.filter_map(|o| Some(o.path.last()?.as_str())).collect::<Vec<_>>()
    };
    let named: Vec<(&Module, Vec<Named>)> = modules.iter().map(|m| (m, paths(&without_tests(tokens(&m.text)), &below(m)))).collect();
    // a name that a module hands on, and where it really is
    let mut handed_on: BTreeMap<Path_, &Module> = BTreeMap::new();
    for (m, names) in &named {
        for n in names.iter().filter(|n| n.handed_on) {
            if let (Some(o), Some(last)) = (near(&full(m, &n.path)).filter(|o| o.id != m.id), n.path.last()) {
                handed_on.entry(m.path.iter().chain([last]).cloned().collect()).or_insert(o);
            }
        }
    }
    let mut out = BTreeMap::new();
    for (m, names) in &named {
        let to: &mut BTreeSet<&str> = out.entry(m.id.as_str()).or_default();
        for n in names.iter().filter(|n| !n.handed_on) {
            let full = full(m, &n.path);
            let plain = !matches!(n.path[0].as_str(), "crate" | "super" | "self") && !n.path[0].starts_with("lightcraft_");
            let Some(o) = near(&full) else { continue };
            let really = full.get(..=o.path.len()).and_then(|name| handed_on.get(name)).copied().unwrap_or(o);
            // a name without a module here, such as `use objc2::…`, ends at the file it is in
            if really.id != m.id && (!plain || o.path.len() > m.path.len()) {
                to.insert(really.id.as_str());
            }
        }
    }
    out
}

/// Which modules call a method that another one adds to `Session`, by id.
fn calls(modules: &[Module]) -> BTreeSet<(&str, &str)> {
    let texts: Vec<(&str, Vec<String>)> = modules.iter().map(|m| (m.id.as_str(), without_tests(tokens(&m.text)))).collect();
    let mut owner: BTreeMap<&str, &str> = BTreeMap::new();
    for (id, tokens) in &texts {
        let mut deep = None;
        for (i, token) in tokens.iter().enumerate() {
            match (token.as_str(), deep) {
                ("{", None) if i > 1 && tokens[i - 2..i] == ["impl", "Session"] => deep = Some(1_usize),
                ("{", Some(n)) => deep = Some(n + 1),
                ("}", Some(n)) => deep = (n > 1).then(|| n - 1),
                ("fn", Some(1)) => drop(tokens.get(i + 1).map(|name| owner.insert(name, id))),
                _ => {}
            }
        }
    }
    let mut out = BTreeSet::new();
    for (id, tokens) in &texts {
        for at in tokens.windows(3) {
            let called = at[0] == "." && matches!(at[2].as_str(), "(" | "::") || at[0] == "Session" && at[1] == "::";
            let name = if at[0] == "." { &at[1] } else { &at[2] };
            if let Some(of) = owner.get(name.as_str()).filter(|of| called && *of != id) {
                out.insert((*id, *of));
            }
        }
    }
    out
}

/// Components that use each other in a circle, if any do.
fn circle(real: &BTreeSet<(String, String)>) -> Option<Vec<String>> {
    let starts: BTreeSet<&String> = real.iter().map(|e| &e.0).collect();
    starts.into_iter().find_map(|start| {
        let mut ways = vec![vec![start.clone()]];
        let mut seen = BTreeSet::new();
        while let Some(way) = ways.pop() {
            for (_, to) in real.iter().filter(|e| Some(&e.0) == way.last()) {
                let further: Vec<String> = way.iter().chain([to]).cloned().collect();
                if to == start {
                    return Some(further);
                }
                if seen.insert(to.clone()) {
                    ways.push(further);
                }
            }
        }
        None
    })
}

/// What the C4 view draws and traces.
#[derive(Default)]
struct Drawn {
    /// Component → the container whose page it is on, and its name.
    components: BTreeMap<String, (String, String)>,
    containers: BTreeSet<String>,
    relations: BTreeSet<(String, String)>,
    /// Components that every other one on their page builds on. A note there says so instead of arrows.
    foundations: BTreeSet<String>,
    /// (component, relation, target)
    traces: Vec<(String, String, String)>,
}

fn quoted(line: &str) -> String {
    line.split('"').nth(1).unwrap_or_default().to_owned()
}

fn drawn(text: &str) -> Drawn {
    let mut d = Drawn::default();
    let mut container = String::new();
    for line in text.lines().map(str::trim) {
        let args = |call: &str| line.strip_prefix(call).map(|rest| rest.split([',', ')']).map(|a| a.trim().to_owned()).collect::<Vec<_>>());
        if let Some(a) = args("c4.Container_Boundary(") {
            container = a[0].trim_end_matches("_box").to_owned();
        } else if let Some(a) = args("c4.Component(") {
            d.components.insert(a[0].clone(), (container.clone(), quoted(line)));
        } else if let Some(a) = args("c4.Container(") {
            d.containers.insert(a[0].clone());
        } else if let Some(a) = args("c4.Rel(").filter(|a| a.len() > 1) {
            d.relations.insert((a[0].clone(), a[1].clone()));
        } else if let Some(names) = line.strip_prefix("# foundations:") {
            d.foundations.extend(names.split_whitespace().map(str::to_owned));
        } else if let Some((from, rest)) = line.strip_prefix("trace ").and_then(|l| l.split_once("->"))
            && let Some((to, how)) = rest.split_once(':')
        {
            d.traces.push((from.trim().into(), how.trim().into(), to.trim().into()));
        }
    }
    d
}

/// The code view and the matrix, from the traces and the code.
fn generated(modules: &[Module], d: &Drawn, decisions: &[(String, String)]) -> (String, String) {
    let by = |how: &str, to: &str| d.traces.iter().filter(|t| t.1 == how && t.2 == to).map(|t| t.0.clone()).collect::<Vec<_>>();
    let mut code = String::new();
    let mut table = String::from(
        "# Traceability\n\nMade by `cargo xtask model --write`. Do not edit it by hand.\n\n| Container | Component | Files |\n|---|---|---|\n",
    );
    let parts: BTreeSet<&str> = modules.iter().map(|m| m.part).filter(|p| *p != "app").collect();
    for part in parts {
        code += &format!(
            "---\npage: \"{part}\"\nmode: layered\ndirection: TB\n---\n\ngeneral.Text(code_{part}_title, \"<b>{part}: which file has what</b>\")\n\n"
        );
        for (id, (_, name)) in d.components.iter().filter(|c| c.1.0 == part) {
            let own: Vec<&Module> = modules.iter().filter(|m| by("realized-by", &format!("code.{}", m.id)).contains(id)).collect();
            code += &format!("general.VerticalContainer(code_{id}, \"{name}\"):\n");
            for m in &own {
                let label = m.file.rsplit('/').next().unwrap_or_default();
                code += &format!("    general.RoundedRectangle({}, \"{label}\")\n", m.id);
            }
            let files: Vec<String> = own.iter().map(|m| format!("`{}`", m.file)).collect();
            table += &format!("| {part} | {name} | {} |\n", files.join("<br>"));
        }
        code.push('\n');
    }
    table += "\n## Decisions\n\n| Decision | Kept by |\n|---|---|\n";
    for (id, name) in decisions {
        let names: Vec<String> =
            by("satisfies", &format!("decisions.{id}")).iter().filter_map(|c| d.components.get(c)).map(|c| c.1.clone()).collect();
        table += &format!("| {name} | {} |\n", names.join(", "));
    }
    (code, table)
}

/// What doesn't agree, one sentence each.
fn disagreements(modules: &[Module], d: &Drawn, uses: &BTreeMap<&str, BTreeSet<&str>>, decisions: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    let mut home: BTreeMap<&str, &str> = BTreeMap::new();
    for (from, how, to) in &d.traces {
        if !d.components.contains_key(from) {
            out.push(format!("{C4}: a trace from `{from}`, which is no component"));
        }
        let known = match (how.as_str(), to.split_once('.')) {
            ("realized-by", Some(("code", id))) => {
                let module = modules.iter().find(|m| m.id == id);
                if let Some(m) = module
                    && let Some(other) = home.insert(&m.id, from)
                {
                    out.push(format!("{} belongs to both `{other}` and `{from}`", m.file));
                }
                module.is_some()
            }
            ("satisfies", Some(("decisions", id))) => decisions.iter().any(|x| x.0 == id),
            _ => false,
        };
        if !known {
            out.push(format!("{C4}: `{from}` is traced to `{to}` as `{how}`, which doesn't exist"));
        }
    }
    for m in modules.iter().filter(|m| m.part != "app" && !home.contains_key(m.id.as_str())) {
        out.push(format!("{}: no component has it. Add `trace <component> -> code.{} : realized-by` to {C4}", m.file, m.id));
    }
    for (id, (part, name)) in &d.components {
        if !home.values().any(|c| c == id) {
            out.push(format!("{C4}: \"{name}\" has no code"));
        }
        for m in modules.iter().filter(|m| home.get(m.id.as_str()) == Some(&id.as_str()) && m.part != part) {
            out.push(format!("{}: it is in {}, and \"{name}\" is drawn in {part}", m.file, m.part));
        }
    }
    for (id, name) in decisions {
        if !d.traces.iter().any(|t| t.1 == "satisfies" && t.2 == format!("decisions.{id}")) {
            out.push(format!("{DECISIONS}: nothing keeps \"{name}\""));
        }
    }
    // arrows: between containers, and between the components of one
    let mut real = BTreeSet::new();
    for m in modules {
        for o in uses.get(m.id.as_str()).into_iter().flatten().filter_map(|to| modules.iter().find(|o| o.id == **to)) {
            if m.part != o.part {
                real.insert((m.part.to_owned(), o.part.to_owned()));
            } else if let (Some(a), Some(b)) = (home.get(m.id.as_str()), home.get(o.id.as_str()))
                && a != b
            {
                real.insert(((*a).to_owned(), (*b).to_owned()));
            }
        }
    }
    let parts: BTreeSet<&str> = PARTS.iter().map(|p| p.id).collect();
    let part_of = |id: &str| d.components.get(id).map(|c| c.0.clone());
    let compared =
        |(a, b): &&(String, String)| (parts.contains(a.as_str()) && parts.contains(b.as_str())) || part_of(a).is_some_and(|p| Some(p) == part_of(b));
    let shown: BTreeSet<_> = d.relations.iter().filter(compared).cloned().collect();
    let untold = real.difference(&shown).filter(|(_, to)| !d.foundations.contains(to));
    out.extend(untold.map(|(a, b)| format!("`{a}` uses `{b}`, and {C4} doesn't draw it")));
    out.extend(shown.difference(&real).map(|(a, b)| format!("{C4} draws `{a}` → `{b}`, and the code has no such use")));
    out.extend(circle(&real).map(|c| format!("these use each other in a circle: {}", c.join(" → "))));
    out.extend(parts.iter().filter(|p| !d.containers.contains(**p)).map(|p| format!("{C4}: no container `{p}`")));
    out
}

/// The menu entries of linked libraries in the table `commands` that the page of today's menus in `mdg` doesn't show.
fn not_in_menus(commands: &str, mdg: &str) -> Vec<String> {
    let today = mdg.split("\n---\n").take(2).collect::<String>();
    let ours = commands.lines().filter(|l| l.trim().starts_with("(crate::linked_library::")).map(quoted);
    ours.filter(|title| !today.contains(&format!("\"{title}"))).collect()
}

/// The first name of every call that draws something with an identifier.
fn ids(mdg: &str) -> Vec<String> {
    let calls = mdg.lines().map(str::trim).filter(|l| ["c4.", "general."].iter().any(|p| l.starts_with(p)));
    calls
        .filter(|l| !l.contains(".Rel("))
        .filter_map(|l| l.split_once('(')?.1.split([',', ')']).next())
        .filter(|id| !id.starts_with('"'))
        .map(str::to_owned)
        .collect()
}

pub fn run(root: &Path, write: bool) -> Result<(), String> {
    let wrong = checked(root, write)?;
    if !wrong.is_empty() {
        return Err(wrong.join("\n"));
    }
    println!("model: the drawn design of linked libraries is that of the code");
    Ok(())
}

fn checked(root: &Path, write: bool) -> Result<Vec<String>, String> {
    let dir = root.join(DIR);
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).map(|t| t.replace("\r\n", "\n")).map_err(|e| format!("{DIR}/{name}: {e}"));
    let modules = modules(root)?;
    let mut uses = imports(&modules);
    for (from, to) in calls(&modules) {
        uses.entry(from).or_default().insert(to);
    }
    let d = drawn(&read(C4)?);
    let decisions: Vec<(String, String)> = read(DECISIONS)?
        .lines()
        .filter_map(|l| l.trim().strip_prefix("general.RoundedRectangle("))
        .map(|l| (l.split(',').next().unwrap_or_default().to_owned(), quoted(l)))
        .collect();
    let mut wrong = disagreements(&modules, &d, &uses, &decisions);
    let (code, table) = generated(&modules, &d, &decisions);
    for (name, text) in [(CODE, code), (TRACES, table)] {
        if write {
            std::fs::write(dir.join(name), text).map_err(|e| format!("{name}: {e}"))?;
        } else if read(name).unwrap_or_default() != text {
            wrong.push(format!("{DIR}/{name} is older than the code. Run `cargo xtask model --write`"));
        }
    }
    let commands = std::fs::read_to_string(root.join(UI_COMMANDS)).map_err(|e| format!("{UI_COMMANDS}: {e}"))?;
    wrong.extend(not_in_menus(&commands, &read(UI)?).into_iter().map(|t| format!("{UI} doesn't show the menu entry `{t}` on its first page")));
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.filter_map(|e| Some(e.ok()?.path())).collect();
    files.sort();
    for file in files.iter().filter(|f| f.extension().is_some_and(|e| e == "mdg")) {
        let picture = std::fs::read_to_string(file.with_extension("drawio")).unwrap_or_default();
        let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        let missing: Vec<String> = ids(&text).into_iter().filter(|id| !picture.contains(&format!("id=\"{id}\""))).collect();
        if !missing.is_empty() {
            wrong.push(format!("{DIR}/{name}.drawio lacks {}. Run `mdg {DIR}/{name}.mdg`", missing.join(", ")));
        }
    }
    Ok(wrong)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drawn_design_is_that_of_the_code() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        assert_eq!(checked(&root, false).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn an_import_that_is_not_drawn_is_told_and_so_is_an_arrow_without_one() {
        let module = |id: &str, path: &[&str], text: &str| Module {
            part: "engine",
            id: id.into(),
            file: format!("{id}.rs"),
            path: path.iter().map(|p| (*p).to_owned()).collect(),
            text: text.into(),
        };
        let modules = [
            module("a", &["lightcraft_engine", "linked", "a"], "// super::c::X\nuse super::{b::{X, Y}, Z};\n"),
            module("b", &["lightcraft_engine", "linked", "b"], "fn f() -> &'static str { \"super::a::X\" }"),
            module("c", &["lightcraft_engine", "linked", "c"], ""),
        ];
        let page = "c4.Container_Boundary(engine_box, \"E\"):\n c4.Component(x, \"X\")\n c4.Component(y, \"Y\")\n c4.Component(z, \"Z\")\n\
                    trace x -> code.a : realized-by\ntrace y -> code.b : realized-by\ntrace z -> code.c : realized-by\n";
        let told = |page: &str| {
            let all = disagreements(&modules, &drawn(page), &imports(&modules), &[]);
            all.into_iter().filter(|w| !w.contains("no container")).collect::<Vec<_>>()
        };
        assert!(told(&format!("{page}# foundations: y\n")).is_empty());
        let right = format!("{page}c4.Rel(x, y, \"uses\")\n");
        assert!(told(&right).is_empty(), "{:?}", told(&right));
        assert!(told(page)[0].contains("`x` uses `y`"));
        assert!(told(&format!("{right}c4.Rel(x, z, \"uses\")\n"))[0].contains("`x` → `z`"));
        let back = [
            module("c", &["lightcraft_engine", "linked", "c"], "use super::a::X;"),
            module("a", &["lightcraft_engine", "linked", "a"], "use super::c::X;"),
        ];
        let page = page.replace("trace y -> code.b : realized-by\n", "").replace(" c4.Component(y, \"Y\")\n", "")
            + "c4.Rel(x, z, \"\")\nc4.Rel(z, x, \"\")\n";
        let round = disagreements(&back, &drawn(&page), &imports(&back), &[]);
        assert!(round.iter().any(|w| w.contains("circle")), "{round:?}");
        assert!(told(&right.replace("trace z", "trace nobody")).len() >= 2);
    }

    #[test]
    fn a_method_of_the_session_is_a_use_of_the_file_that_adds_it() {
        let module = |id: &str, text: &str| Module { part: "engine", id: id.into(), file: String::new(), path: Vec::new(), text: text.into() };
        let modules = [
            module("a", "impl Session { pub fn held(&self) { if x { y } } fn own(&self) {} } impl Other { fn len(&self) {} }"),
            module("b", "fn f(s: &Session) { s.held(); s.len(); }"),
            module("c", "fn g(s: &Session) { Session::own(s) } // s.held()"),
        ];
        assert_eq!(calls(&modules), [("b", "a"), ("c", "a")].into());
    }

    #[test]
    fn a_menu_entry_that_is_not_drawn_among_todays_is_told() {
        let commands =
            "(crate::linked_library::A, \"Open It\", None, \"File\"),\n(crate::linked_library::B, \"Close It\", None, \"File\"),\n(\"x\", \"X\")";
        let mdg = "---\npage: \"1\"\n---\ngeneral.Rectangle(a, \"Open It\")\n\n---\npage: \"2\"\n---\ngeneral.Rectangle(b, \"Close It\")\n";
        assert_eq!(not_in_menus(commands, mdg), ["Close It"]);
    }
}
