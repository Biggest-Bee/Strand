//! Monorepo-aware scanning: detect packages (directories with a
//! recognized manifest), run one project-wide source scan, then
//! partition the result into per-package graphs plus a root
//! package -> package graph.
//!
//! Package detection is manifest-driven: any directory containing
//! `package.json`, `Cargo.toml`, `pyproject.toml`, or `go.mod` is a
//! package. Nested packages are supported - a file belongs to the
//! nearest ancestor package directory. The repo root is always an
//! implicit package so files outside every manifest directory still
//! land somewhere.
//!
//! The root graph's `pkg -> pkg` edges come from two sources:
//! cross-package source edges (file in pkg A resolved to file in
//! pkg B) and manifest-declared inter-package deps (npm `file:`/`link:`
//! and workspace deps, cargo `path`/`workspace` deps, PEP 508 direct
//! references, go `replace` directives, and name matches between a
//! declared dep and a sibling package name).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::scan::{scan_project, Lang, ScanOutput};
use crate::EdgeList;
use strand_core::{EdgeKind, Result};

/// Ecosystem a package/dep spec belongs to. Matching a declared dep
/// to a sibling package is ecosystem-aware so an npm dep named
/// `serde` never edges to a cargo package named `serde`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Eco {
    Npm,
    Cargo,
    Python,
    Go,
}

/// One declared dependency from a manifest.
#[derive(Clone)]
enum DepSpec {
    /// Dependency identified by name within an ecosystem.
    Named { eco: Eco, name: String },
    /// `workspace = true` style dep: resolved later against
    /// `[workspace.dependencies]` (cargo only today).
    Inherited { name: String },
    /// Local path relative to the manifest's directory (or absolute).
    Path { rel: String },
    /// Local path relative to the repo root. Used for cargo
    /// `[workspace.dependencies]` path deps, which are written
    /// relative to the workspace root manifest, not the member's.
    PathFromRoot { rel: String },
}

/// One parsed manifest: ecosystem, package name, dep specs.
type ParsedManifest = (Eco, Option<String>, Vec<DepSpec>);

/// A detected package: a directory containing a recognized manifest.
pub struct Package {
    /// Display/package name (manifest `name`, go module path, or the
    /// directory name as fallback).
    pub name: String,
    /// Root-relative dir, `/` separators; "" for the repo root.
    pub rel_dir: String,
    pub abs_dir: PathBuf,
    /// Ecosystem of the manifest that supplied `name`.
    eco: Eco,
    /// Name used for dep matching (PEP 503-normalized for python).
    match_name: String,
    deps: Vec<DepSpec>,
}

/// Per-package scan result handed to the caller for graph building.
pub struct PkgScan {
    pub name: String,
    pub rel_dir: String,
    /// Filesystem-safe unique slug for output naming.
    pub slug: String,
    pub scan: ScanOutput,
}

/// Everything [`scan_monorepo`] produces.
pub struct MonorepoOutput {
    /// Per-package scans, sorted by `rel_dir` length (deepest first).
    pub packages: Vec<PkgScan>,
    /// Root package -> package graph. Nodes are package display
    /// names; edges are `Declared` for manifest deps and the source
    /// edge's kind for import-derived edges.
    pub root: ScanOutput,
    /// Non-fatal problems from the underlying scan plus partitioning.
    pub warnings: Vec<String>,
}

const MANIFESTS: &[&str] = &["package.json", "cargo.toml", "pyproject.toml", "go.mod"];

/// Scan `root` as a monorepo: detect packages, run one merged
/// project scan, partition edges/nodes per package, and build the
/// root package graph.
pub fn scan_monorepo(root: &Path, langs: &[Lang]) -> Result<MonorepoOutput> {
    let (pkgs, mut warnings) = detect_packages(root)?;
    let scan = scan_project(root, langs)?;
    warnings.extend(scan.warnings.iter().cloned());
    partition(root, pkgs, scan, warnings)
}

// ------------------------------------------------------------------
// Package detection
// ------------------------------------------------------------------

/// Find every directory containing a recognized manifest and parse
/// it into a [`Package`]. The root directory always yields a package
/// (implicit when it has no manifest) so unowned files have a home.
/// Returns packages plus non-fatal warnings.
fn detect_packages(root: &Path) -> Result<(Vec<Package>, Vec<String>)> {
    // Group manifest files by parent dir.
    let mut by_dir: BTreeMap<PathBuf, Vec<(Eco, PathBuf)>> = BTreeMap::new();
    let mut warnings = Vec::new();
    crate::scan::walk_files(root, root, &mut |_rel, abs| {
        let Some(name) = abs.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
            return;
        };
        if !MANIFESTS.contains(&name.as_str()) {
            return;
        }
        let eco = match name.as_str() {
            "package.json" => Eco::Npm,
            "cargo.toml" => Eco::Cargo,
            "pyproject.toml" => Eco::Python,
            "go.mod" => Eco::Go,
            _ => return,
        };
        let dir = abs.parent().unwrap_or(root).to_path_buf();
        by_dir.entry(dir).or_default().push((eco, abs));
    });

    // Read + parse all manifests; collect cargo workspace deps for
    // later `workspace = true` resolution.
    let mut cargo_ws_deps: HashMap<String, DepSpec> = HashMap::new();
    let mut parsed: Vec<(PathBuf, Vec<ParsedManifest>)> = Vec::new();
    for (dir, mans) in by_dir {
        let mut entries = Vec::new();
        for (eco, abs) in mans {
            let text = match fs::read_to_string(&abs) {
                Ok(t) => t,
                Err(e) => {
                    warnings.push(format!("{}: {e}", abs.display()));
                    continue;
                }
            };
            if eco == Eco::Cargo {
                collect_workspace_deps(&text, &abs, root, &mut cargo_ws_deps);
            }
            let (name, deps) = parse_manifest(eco, &text);
            entries.push((eco, name, deps));
        }
        if !entries.is_empty() {
            parsed.push((dir, entries));
        }
    }

    let mut pkgs: Vec<Package> = Vec::new();
    for (dir, entries) in parsed {
        // Name priority: npm > cargo > python > go.
        let mut name = None;
        let mut eco = Eco::Npm;
        let mut deps = Vec::new();
        for e in [Eco::Npm, Eco::Cargo, Eco::Python, Eco::Go] {
            if let Some((_, n, d)) = entries.iter().find(|(ec, ..)| *ec == e) {
                if name.is_none() {
                    name = n.clone();
                    eco = e;
                }
                deps.extend(d.iter().cloned());
            }
        }
        let rel_dir = dir
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let fallback = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "root".to_string());
        let name = name.unwrap_or(fallback);
        // Resolve `workspace = true` deps against workspace.dependencies.
        let deps: Vec<DepSpec> = deps
            .into_iter()
            .map(|d| match d {
                DepSpec::Inherited { name } => {
                    cargo_ws_deps.get(&name).cloned().unwrap_or(DepSpec::Named {
                        eco: Eco::Cargo,
                        name,
                    })
                }
                other => other,
            })
            .collect();
        pkgs.push(Package {
            match_name: match_name_for(eco, &name),
            name,
            rel_dir,
            abs_dir: dir,
            eco,
            deps,
        });
    }

    // Implicit root package when the root dir has no manifest.
    if !pkgs.iter().any(|p| p.rel_dir.is_empty()) {
        let fallback = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "root".to_string());
        pkgs.push(Package {
            name: fallback,
            rel_dir: String::new(),
            abs_dir: root.to_path_buf(),
            eco: Eco::Npm,
            match_name: String::new(),
            deps: Vec::new(),
        });
    }

    // Longest rel_dir first so prefix matching picks the nearest
    // ancestor package.
    pkgs.sort_by(|a, b| {
        b.rel_dir
            .len()
            .cmp(&a.rel_dir.len())
            .then(a.rel_dir.cmp(&b.rel_dir))
    });
    Ok((pkgs, warnings))
}

/// Parse one manifest file into (package name, dep specs).
fn parse_manifest(eco: Eco, text: &str) -> (Option<String>, Vec<DepSpec>) {
    match eco {
        Eco::Npm => package_json_manifest(text),
        Eco::Cargo => cargo_manifest(text),
        Eco::Python => pyproject_manifest(text),
        Eco::Go => go_mod_manifest(text),
    }
}

fn package_json_manifest(text: &str) -> (Option<String>, Vec<DepSpec>) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return (None, Vec::new());
    };
    let name = v["name"].as_str().map(|s| s.to_string());
    let mut deps = Vec::new();
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(obj) = v[section].as_object() {
            for (key, val) in obj {
                let spec = val.as_str().unwrap_or("");
                deps.push(npm_dep_spec(key, spec));
            }
        }
    }
    (name, deps)
}

/// npm dep value -> spec. `file:`/`link:`/`portal:` are local paths,
/// `workspace:`/`npm:` refer by name, everything else is a registry
/// dep identified by its key.
fn npm_dep_spec(key: &str, spec: &str) -> DepSpec {
    for pre in ["file:", "link:", "portal:"] {
        if let Some(rest) = spec.strip_prefix(pre) {
            return DepSpec::Path {
                rel: rest.to_string(),
            };
        }
    }
    if let Some(rest) = spec.strip_prefix("npm:") {
        // `npm:real-name@1.2` aliases: dep identity is the real name.
        return DepSpec::Named {
            eco: Eco::Npm,
            name: npm_real_name(rest),
        };
    }
    DepSpec::Named {
        eco: Eco::Npm,
        name: key.to_string(),
    }
}

/// `real-name@1.2` / `@scope/real@1.2` -> package name portion.
fn npm_real_name(spec: &str) -> String {
    let spec = spec.trim();
    if let Some(rest) = spec.strip_prefix('@') {
        // Scoped: name ends at the second '@' (version separator).
        return match rest.find('@') {
            Some(i) => format!("@{}", &rest[..i]),
            None => spec.to_string(),
        };
    }
    match spec.find('@') {
        Some(i) => spec[..i].to_string(),
        None => spec.to_string(),
    }
}

const CARGO_DEP_SECTIONS: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

fn cargo_manifest(text: &str) -> (Option<String>, Vec<DepSpec>) {
    let Ok(v) = toml::from_str::<toml::Value>(text) else {
        return (None, Vec::new());
    };
    let name = v
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(|s| s.to_string());
    let mut deps = Vec::new();
    collect_cargo_deps(&v, CARGO_DEP_SECTIONS, &mut deps);
    // [target.<triple>.dependencies] etc.
    if let Some(targets) = v.get("target").and_then(|t| t.as_table()) {
        for (_triple, tv) in targets {
            collect_cargo_deps(tv, CARGO_DEP_SECTIONS, &mut deps);
        }
    }
    (name, deps)
}

fn collect_cargo_deps(v: &toml::Value, sections: &[&str], deps: &mut Vec<DepSpec>) {
    for sec in sections {
        if let Some(tbl) = v.get(*sec).and_then(|s| s.as_table()) {
            for (key, val) in tbl {
                deps.push(cargo_dep_spec(key, val));
            }
        }
    }
}

fn cargo_dep_spec(key: &str, val: &toml::Value) -> DepSpec {
    match val {
        toml::Value::String(_) => DepSpec::Named {
            eco: Eco::Cargo,
            name: key.to_string(),
        },
        toml::Value::Table(t) => {
            if t.get("workspace").and_then(|w| w.as_bool()) == Some(true) {
                return DepSpec::Inherited {
                    name: key.to_string(),
                };
            }
            if let Some(p) = t.get("path").and_then(|p| p.as_str()) {
                return DepSpec::Path { rel: p.to_string() };
            }
            let name = t.get("package").and_then(|p| p.as_str()).unwrap_or(key);
            DepSpec::Named {
                eco: Eco::Cargo,
                name: name.to_string(),
            }
        }
        _ => DepSpec::Named {
            eco: Eco::Cargo,
            name: key.to_string(),
        },
    }
}

/// Pull `[workspace.dependencies]` out of a Cargo.toml for later
/// `workspace = true` resolution. Path specs are rewritten relative
/// to the repo root because members resolve them from their own dir.
fn collect_workspace_deps(
    text: &str,
    manifest_abs: &Path,
    repo_root: &Path,
    ws: &mut HashMap<String, DepSpec>,
) {
    let Ok(v) = toml::from_str::<toml::Value>(text) else {
        return;
    };
    if let Some(tbl) = v
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(|d| d.as_table())
    {
        let base = manifest_abs.parent().unwrap_or(repo_root).to_path_buf();
        for (key, val) in tbl {
            let mut spec = cargo_dep_spec(key, val);
            if let DepSpec::Path { rel } = &spec {
                if !Path::new(rel).is_absolute() {
                    let abs = normalize_abs(&base.join(rel));
                    if let Ok(r) = abs.strip_prefix(repo_root) {
                        spec = DepSpec::PathFromRoot {
                            rel: r.to_string_lossy().replace('\\', "/"),
                        };
                    }
                }
            }
            ws.insert(key.clone(), spec);
        }
    }
}

fn pyproject_manifest(text: &str) -> (Option<String>, Vec<DepSpec>) {
    let Ok(v) = toml::from_str::<toml::Value>(text) else {
        return (None, Vec::new());
    };
    let project = v.get("project");
    let name = project
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(|s| s.to_string());
    let mut deps = Vec::new();
    if let Some(p) = project {
        if let Some(arr) = p.get("dependencies").and_then(|d| d.as_array()) {
            for s in arr.iter().filter_map(|s| s.as_str()) {
                deps.push(pep508_dep(s));
            }
        }
        if let Some(opt) = p.get("optional-dependencies").and_then(|o| o.as_table()) {
            for (_feat, arr) in opt {
                if let Some(arr) = arr.as_array() {
                    for s in arr.iter().filter_map(|s| s.as_str()) {
                        deps.push(pep508_dep(s));
                    }
                }
            }
        }
    }
    // Poetry-style [tool.poetry.dependencies].
    if let Some(tbl) = v
        .get("tool")
        .and_then(|t| t.get("poetry"))
        .and_then(|p| p.get("dependencies"))
        .and_then(|d| d.as_table())
    {
        for (key, val) in tbl {
            if key == "python" {
                continue;
            }
            if let Some(p) = val.get("path").and_then(|p| p.as_str()) {
                deps.push(DepSpec::Path { rel: p.to_string() });
            } else {
                deps.push(DepSpec::Named {
                    eco: Eco::Python,
                    name: pep503(key),
                });
            }
        }
    }
    (name, deps)
}

/// PEP 508 requirement string -> dep spec. Handles `name @ file:...`
/// direct references and strips version specifiers/extras.
fn pep508_dep(spec: &str) -> DepSpec {
    let spec = spec.trim();
    // Direct reference: `name @ file:...` (spaces optional around @).
    if let Some(i) = spec.find('@') {
        let url = spec[i + 1..].trim_start();
        if let Some(p) = url.strip_prefix("file:") {
            // file:../x, file:///abs/x, file://host/path (approximation:
            // host is dropped, which is fine for local monorepo deps).
            let p = p.strip_prefix("//").unwrap_or(p);
            return DepSpec::Path { rel: p.to_string() };
        }
    }
    // Leading run of name characters ([A-Za-z0-9._-]).
    let end = spec
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
        .unwrap_or(spec.len());
    DepSpec::Named {
        eco: Eco::Python,
        name: pep503(&spec[..end]),
    }
}

/// PEP 503 normalization: lowercase, runs of -_. become '-'.
fn pep503(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_sep = true; // leading separators collapse away
    for c in name.trim().chars() {
        if c == '-' || c == '_' || c == '.' {
            if !last_sep {
                out.push('-');
                last_sep = true;
            }
        } else {
            out.push(c.to_ascii_lowercase());
            last_sep = false;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn go_mod_manifest(text: &str) -> (Option<String>, Vec<DepSpec>) {
    let mut module: Option<String> = None;
    let mut requires: Vec<String> = Vec::new();
    let mut replaces: Vec<(String, String)> = Vec::new(); // (module, target)
    let mut in_require = false;
    let mut in_replace = false;

    for raw in text.lines() {
        let line = raw.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if in_require {
            if line.starts_with(')') {
                in_require = false;
                continue;
            }
            let toks: Vec<&str> = line.split_whitespace().collect();
            if toks.len() >= 2 {
                requires.push(toks[0].to_string());
            }
            continue;
        }
        if in_replace {
            if line.starts_with(')') {
                in_replace = false;
                continue;
            }
            parse_replace_line(line, &mut replaces);
            continue;
        }
        if let Some(rest) = line.strip_prefix("module ") {
            module = Some(rest.trim().trim_matches('"').to_string());
        } else if line == "require (" {
            in_require = true;
        } else if let Some(rest) = line.strip_prefix("require ") {
            let toks: Vec<&str> = rest.split_whitespace().collect();
            if !toks.is_empty() {
                requires.push(toks[0].to_string());
            }
        } else if line == "replace (" {
            in_replace = true;
        } else if let Some(rest) = line.strip_prefix("replace ") {
            parse_replace_line(rest, &mut replaces);
        }
    }

    // Apply replaces: local path -> Path spec; module -> module
    // becomes a Named dep on the replacement module path.
    let mut deps = Vec::new();
    for req in requires {
        if let Some((_, target)) = replaces.iter().find(|(m, _)| *m == req) {
            if is_local_path(target) {
                deps.push(DepSpec::Path {
                    rel: target.clone(),
                });
            } else {
                // `=> other.com/mod v1.2`: dep on the replacement module.
                let mod_path = target.split_whitespace().next().unwrap_or(target);
                deps.push(DepSpec::Named {
                    eco: Eco::Go,
                    name: mod_path.to_string(),
                });
            }
        } else {
            deps.push(DepSpec::Named {
                eco: Eco::Go,
                name: req,
            });
        }
    }
    (module, deps)
}

fn parse_replace_line(line: &str, replaces: &mut Vec<(String, String)>) {
    // `A [v] => B [v]` - module is the first token, target after `=>`.
    let Some((lhs, rhs)) = line.split_once("=>") else {
        return;
    };
    let module = lhs.split_whitespace().next().unwrap_or("");
    if module.is_empty() {
        return;
    }
    let target = rhs.trim();
    if target.is_empty() {
        return;
    }
    replaces.push((module.to_string(), target.to_string()));
}

fn is_local_path(s: &str) -> bool {
    s.starts_with("./") || s.starts_with("../") || s.starts_with('/') || s.starts_with('\\')
}

// ------------------------------------------------------------------
// Partitioning
// ------------------------------------------------------------------

/// Name used for dep<->package matching per ecosystem.
fn match_name_for(eco: Eco, name: &str) -> String {
    match eco {
        Eco::Python => pep503(name),
        _ => name.to_string(),
    }
}

/// Does `node` refer to a real file under `root`? Dep names like
/// `react` or `name@1.2.3` never exist on disk; repo paths do.
fn is_repo_path(root: &Path, node: &str) -> bool {
    if node.contains(':') || node.starts_with('@') {
        return false;
    }
    root.join(node).is_file()
}

/// Strip a lockfile-style `name@version` / `@scope/name@version`
/// suffix to get the bare dep name for declaring-package lookup.
fn dep_base(node: &str) -> &str {
    if let Some(rest) = node.strip_prefix('@') {
        // Scoped: cut at the second '@'.
        if let Some(i) = rest.find('@') {
            return &node[..1 + i];
        }
        return node;
    }
    if let Some(i) = node.rfind('@') {
        // Only treat as versioned if the tail looks like a version
        // (starts with a digit) so `foo@bar` file-ish names survive.
        let tail = &node[i + 1..];
        if tail.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return &node[..i];
        }
    }
    node
}

/// Lexically normalize `.`/`..` in an absolute-ish path so prefix
/// comparisons against package dirs work.
fn normalize_abs(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Find the package whose abs_dir is the longest prefix of `abs`.
fn pkg_at_dir(pkgs: &[Package], abs: &Path) -> Option<usize> {
    let norm = normalize_abs(abs);
    pkgs.iter()
        .enumerate()
        .filter(|(_, p)| norm.starts_with(&p.abs_dir))
        .max_by_key(|(_, p)| p.abs_dir.components().count())
        .map(|(i, _)| i)
}

/// Partition the merged project scan into per-package outputs plus
/// the root package graph.
fn partition(
    root: &Path,
    pkgs: Vec<Package>,
    scan: ScanOutput,
    warnings: Vec<String>,
) -> Result<MonorepoOutput> {
    let n = pkgs.len();
    let root_idx = pkgs.iter().position(|p| p.rel_dir.is_empty()).unwrap_or(0);

    // pkg_of: repo-path node -> owning package (longest rel_dir
    // prefix; packages are sorted deepest-first).
    let pkg_of = |node: &str| -> Option<usize> {
        for (i, p) in pkgs.iter().enumerate() {
            if p.rel_dir.is_empty() {
                continue;
            }
            if node == p.rel_dir || node.starts_with(&format!("{}/", p.rel_dir)) {
                return Some(i);
            }
        }
        if is_repo_path(root, node) {
            return Some(root_idx);
        }
        None
    };

    // dep name (normalized) -> packages declaring it, for attributing
    // lockfile `name@version` nodes that are not repo paths.
    let mut declaring: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for (i, p) in pkgs.iter().enumerate() {
        // A package's own name/module path also resolves to it, so
        // lockfile nodes like `example.com/mod` or `@scope/pkg@1.0`
        // attribute to the package they name.
        if !p.match_name.is_empty() {
            declaring.entry(p.match_name.clone()).or_default().insert(i);
        }
        for d in &p.deps {
            if let DepSpec::Named { eco, name } = d {
                let key = match_name_for(*eco, name);
                declaring.entry(key).or_default().insert(i);
            }
        }
    }

    // owners_of: node -> package indices that should carry it.
    // Repo paths have exactly one owner; dep names fan out to every
    // package declaring them; anything else falls back to root.
    let owners_of = |node: &str, cache: &mut HashMap<String, Vec<usize>>| -> Vec<usize> {
        if let Some(v) = cache.get(node) {
            return v.clone();
        }
        let v = if is_repo_path(root, node) {
            vec![pkg_of(node).unwrap_or(root_idx)]
        } else {
            let base = dep_base(node);
            let mut set = declaring.get(base).cloned().unwrap_or_default();
            if set.is_empty() {
                let norm = pep503(base);
                if norm != base {
                    set = declaring.get(&norm).cloned().unwrap_or_default();
                }
            }
            if set.is_empty() {
                vec![root_idx]
            } else {
                set.into_iter().collect()
            }
        };
        cache.insert(node.to_string(), v.clone());
        v
    };

    let mut per_pkg_nodes: Vec<BTreeSet<String>> = vec![BTreeSet::new(); n];
    let mut per_pkg_edges: Vec<EdgeList> = vec![Vec::new(); n];
    // root graph: (src_idx, dst_idx) -> max edge kind seen.
    let mut root_edges: BTreeMap<(usize, usize), EdgeKind> = BTreeMap::new();
    let mut cache: HashMap<String, Vec<usize>> = HashMap::new();

    fn note_cross(
        s: usize,
        d: usize,
        kind: EdgeKind,
        root_edges: &mut BTreeMap<(usize, usize), EdgeKind>,
    ) {
        if s == d {
            return;
        }
        let e = root_edges.entry((s, d)).or_insert(kind);
        if (kind as u8) > (*e as u8) {
            *e = kind;
        }
    }

    // Partition isolated/declared nodes first.
    for node in &scan.nodes {
        for &i in &owners_of(node, &mut cache) {
            per_pkg_nodes[i].insert(node.clone());
        }
    }

    for (s, d, w, kind) in scan.edges {
        let s_owners = owners_of(&s, &mut cache);
        let d_path_owner = if is_repo_path(root, &d) {
            pkg_of(&d)
        } else {
            None
        };
        for &i in &s_owners {
            // Cross-package file edge: also aggregate pkg->pkg.
            if let Some(dpi) = d_path_owner {
                if dpi != i {
                    note_cross(i, dpi, kind, &mut root_edges);
                }
            }
            per_pkg_edges[i].push((s.clone(), d.clone(), w, kind));
            per_pkg_nodes[i].insert(s.clone());
            per_pkg_nodes[i].insert(d.clone());
        }
    }

    // Manifest-declared inter-package deps -> root graph edges.
    for (i, p) in pkgs.iter().enumerate() {
        for d in &p.deps {
            let target = match d {
                DepSpec::Named { eco, name } => pkgs.iter().enumerate().position(|(j, q)| {
                    j != i && q.eco == *eco && q.match_name == match_name_for(*eco, name)
                }),
                DepSpec::Path { rel } | DepSpec::PathFromRoot { rel } => {
                    let base = if matches!(d, DepSpec::PathFromRoot { .. }) {
                        root.to_path_buf()
                    } else {
                        p.abs_dir.clone()
                    };
                    let abs = if Path::new(rel).is_absolute() {
                        PathBuf::from(rel)
                    } else {
                        base.join(rel)
                    };
                    pkg_at_dir(&pkgs, &abs).filter(|&j| j != i)
                }
                DepSpec::Inherited { .. } => None, // resolved during detect
            };
            if let Some(j) = target {
                note_cross(i, j, EdgeKind::Declared, &mut root_edges);
            }
        }
    }

    // Package display names for root graph nodes; disambiguate
    // collisions with the rel_dir.
    let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for p in &pkgs {
        *name_counts.entry(p.name.as_str()).or_default() += 1;
    }
    let node_name = |i: usize| -> String {
        let p = &pkgs[i];
        if name_counts[p.name.as_str()] > 1 {
            let tag = if p.rel_dir.is_empty() {
                "root".to_string()
            } else {
                p.rel_dir.clone()
            };
            format!("{} ({})", p.name, tag)
        } else {
            p.name.clone()
        }
    };

    let mut root_nodes: BTreeSet<String> = BTreeSet::new();
    let mut root_edge_list: EdgeList = Vec::new();
    for (&(s, d), &kind) in &root_edges {
        let sn = node_name(s);
        let dn = node_name(d);
        if sn != dn {
            root_nodes.insert(sn.clone());
            root_nodes.insert(dn.clone());
            root_edge_list.push((sn, dn, None, kind));
        }
    }
    // Isolated packages still appear as nodes.
    for i in 0..n {
        root_nodes.insert(node_name(i));
    }

    // Slugs must be unique and filesystem-safe.
    let mut used_slugs: BTreeMap<String, usize> = BTreeMap::new();
    let packages: Vec<PkgScan> = pkgs
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let base = if p.rel_dir.is_empty() {
                "_root".to_string()
            } else {
                p.rel_dir
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>()
            };
            let count = used_slugs.entry(base.clone()).or_default();
            *count += 1;
            let slug = if *count > 1 {
                format!("{base}_{count}")
            } else {
                base
            };
            PkgScan {
                name: node_name(i),
                rel_dir: p.rel_dir.clone(),
                slug,
                scan: ScanOutput {
                    edges: std::mem::take(&mut per_pkg_edges[i]),
                    nodes: per_pkg_nodes[i].iter().cloned().collect(),
                    warnings: Vec::new(),
                },
            }
        })
        .collect();

    Ok(MonorepoOutput {
        packages,
        root: ScanOutput {
            edges: root_edge_list,
            nodes: root_nodes.into_iter().collect(),
            warnings: Vec::new(),
        },
        warnings,
    })
}
