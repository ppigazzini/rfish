//! The module graph of `rfish-engine`, which `zone-check` reads for a wrong direction and for
//! a circle.
//!
//! Two modules of one crate may name each other and `cargo` builds them, so nothing but this
//! says which of the two can be read, tested or replaced without the other.
//!
//! The graph is read from the text: every `crate::` and `super::` path outside comments,
//! `use` trees included. A parent that names its own child (`pub use
//! worker::SearchWorker`) is the tree itself rather than an edge, and is not counted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// One module's source: its file, relative to the crate's `src/`, and the text of it.
pub(crate) struct Module {
    pub(crate) file: String,
    text: String,
}

impl Module {
    /// Hold TEXT with `\n` line ends, which a Windows checkout turns into `\r\n`.
    fn new(file: String, text: &str) -> Module {
        Module { file, text: text.replace("\r\n", "\n") }
    }
}

/// Every module of the crate by its path, `board::position`.
pub(crate) type Modules = BTreeMap<String, Module>;

/// Which part of a module's source to read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Everything above the `tests` module.
    Shipped,
    /// The whole file.
    WithTests,
}

/// Read the crate under ROOT.
pub(crate) fn read(root: &Path) -> Result<Modules, String> {
    let mut files = Vec::new();
    crate::gates::collect_rust(root, &mut files);
    let mut modules = BTreeMap::new();
    for file in files {
        let text =
            std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let rel = file.strip_prefix(root).map_err(|e| e.to_string())?;
        let mut parts: Vec<_> =
            rel.with_extension("").iter().map(|p| p.to_string_lossy().into_owned()).collect();
        if parts.last().is_some_and(|p| p == "mod" || p == "lib") {
            parts.pop();
        }
        let file = rel.to_string_lossy().replace('\\', "/");
        modules.insert(parts.join("::"), Module::new(file, &text));
    }
    Ok(modules)
}

/// Return each group of modules whose shipped code reaches one another, as sorted names.
pub(crate) fn circles(modules: &Modules) -> Vec<Vec<String>> {
    let edges: BTreeMap<&str, BTreeSet<String>> =
        modules.keys().map(|n| (n.as_str(), reads(n, Part::Shipped, modules))).collect();
    let reached: BTreeMap<&str, BTreeSet<&str>> =
        edges.keys().map(|&from| (from, reach(from, &edges))).collect();
    let mut groups = BTreeSet::new();
    for (&a, from_a) in &reached {
        let group: Vec<String> = from_a
            .iter()
            .filter(|&&b| b != a && reached[b].contains(a))
            .chain([&a])
            .map(ToString::to_string)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if group.len() > 1 {
            groups.insert(group);
        }
    }
    groups.into_iter().collect()
}

/// Return every module FROM reaches along EDGES.
fn reach<'a>(from: &str, edges: &'a BTreeMap<&str, BTreeSet<String>>) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut left: Vec<&str> = edges[from].iter().map(String::as_str).collect();
    while let Some(next) = left.pop() {
        if seen.insert(next) {
            left.extend(edges[next].iter().map(String::as_str));
        }
    }
    seen
}

/// Return the modules that PART of the module NAME reads.
pub(crate) fn reads(name: &str, part: Part, modules: &Modules) -> BTreeSet<String> {
    let text = &modules[name].text;
    let tests = text.find("\nmod tests {\n").unwrap_or(text.len());
    let mut found: BTreeSet<_> =
        paths(&text[..tests]).iter().filter_map(|p| resolve(name, p, modules)).collect();
    if part == Part::WithTests {
        // `super::` there is the module itself.
        let inner = format!("{name}::tests");
        found.extend(paths(&text[tests..]).iter().filter_map(|p| resolve(&inner, p, modules)));
        found.remove(name);
    }
    found
}

/// Return every `crate::` and `super::` path of TEXT, segment by segment.
fn paths(text: &str) -> Vec<Vec<String>> {
    let mut code = String::new();
    for line in text.lines() {
        code.push_str(line.split("//").next().unwrap_or_default());
        code.push('\n');
    }
    let mut paths = Vec::new();
    for (at, _) in code.match_indices("crate::").chain(code.match_indices("super::")) {
        let before = code[..at].chars().next_back();
        // `super::super::` is one path, read from its first segment.
        if !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':') {
            tree(&code[at..], &mut Vec::new(), &mut paths);
        }
    }
    paths
}

/// Read one path at the head of TEXT, a `{..}` group as one path per branch, into OUT.
/// Return what follows it.
fn tree<'a>(text: &'a str, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) -> &'a str {
    let depth = prefix.len();
    let mut rest = text.trim_start();
    loop {
        if let Some(mut group) = rest.strip_prefix('{') {
            loop {
                group = tree(group, prefix, out).trim_start();
                match group.strip_prefix(',') {
                    Some(more) if !more.trim_start().starts_with('}') => group = more,
                    Some(more) => break rest = more.trim_start(),
                    None => break rest = group,
                }
            }
            rest = rest.strip_prefix('}').unwrap_or(rest);
            break;
        }
        let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
        prefix.push(rest[..end].to_string());
        rest = &rest[end..];
        if let Some(more) = rest.strip_prefix("::") {
            rest = more;
            continue;
        }
        out.push(prefix.clone());
        // `as name`, or the `*` of a glob.
        rest = rest.find([',', '}', ';']).map_or("", |at| &rest[at..]);
        break;
    }
    prefix.truncate(depth);
    rest
}

/// Name the module that PATH, written in module FROM, lands in. `None` for FROM itself and
/// for the crate root, whose re-exports belong to the modules they come from.
fn resolve(from: &str, path: &[String], modules: &Modules) -> Option<String> {
    let mut at: Vec<&str> = from.split("::").filter(|s| !s.is_empty()).collect();
    let mut path = path;
    if path.first().is_some_and(|s| s == "crate") {
        at.clear();
        path = &path[1..];
    }
    while path.first().is_some_and(|s| s == "super") {
        at.pop();
        path = &path[1..];
    }
    at.extend(path.iter().map(String::as_str));
    while !at.is_empty() {
        let name = at.join("::");
        if modules.contains_key(&name) {
            return (name != from).then_some(name);
        }
        at.pop();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(files: &[(&str, &str)]) -> Modules {
        files.iter().map(|(n, t)| ((*n).to_string(), Module::new(String::new(), t))).collect()
    }

    #[test]
    fn a_circle_is_found_through_a_use_tree_and_a_bare_path() {
        let g = graph(&[
            ("board", ""),
            ("board::a", "use crate::{board::{b::{X, Y as Z}, c}, other};\n"),
            ("board::b", "fn f() { super::c::g(); }\n"),
            ("board::c", "use super::super::board::a::T;\n"),
            ("other", "use crate::board::a::T;\n"),
        ]);
        assert_eq!(circles(&g), [["board::a", "board::b", "board::c", "other"]]);
    }

    #[test]
    fn a_comment_a_test_and_a_child_make_no_edge() {
        let g = graph(&[
            ("board", "pub mod a;\npub use a::T;\n"),
            (
                "board::a",
                "//! See [`crate::board::b`].\nuse super::U;\n#[cfg(test)]\nmod tests {\n    use super::super::b::V;\n}\n",
            ),
            ("board::b", "use super::a::T;\n"),
        ]);
        assert_eq!(circles(&g), [[""; 0]; 0]);
        assert_eq!(reads("board::a", Part::Shipped, &g), BTreeSet::from(["board".to_string()]));
        let with_tests = BTreeSet::from(["board".to_string(), "board::b".to_string()]);
        assert_eq!(reads("board::a", Part::WithTests, &g), with_tests);
    }

    #[test]
    fn a_checkout_with_crlf_line_ends_reads_the_same() {
        let a = "use super::b::U;\n#[cfg(test)]\nmod tests {\n    use super::super::c::V;\n}\n";
        for text in [a.to_string(), a.replace('\n', "\r\n")] {
            let g = graph(&[("a", &text), ("b", ""), ("c", "")]);
            assert_eq!(reads("a", Part::Shipped, &g), BTreeSet::from(["b".to_string()]));
        }
    }

    #[test]
    fn the_engine_has_no_circle() {
        let g = read(&crate::workspace_root().join("crates/rfish-engine/src")).expect("readable");
        assert!(g.len() > 30, "only {} modules read", g.len());
        assert_eq!(circles(&g), [[""; 0]; 0]);
    }
}
