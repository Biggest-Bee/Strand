//! Tests for monorepo-aware scanning (`monorepo::scan_monorepo`).

use std::fs;
use std::path::Path;

use strand_import::monorepo::scan_monorepo;
use strand_import::scan::Lang;

fn w(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// npm workspace + file deps, a python `file:` direct reference, and
/// a go `replace` to a local path.
fn fixture(root: &Path) {
    w(
        root,
        "package.json",
        "{\"name\":\"mono-root\",\"private\":true}",
    );
    w(
        root,
        "apps/web/package.json",
        "{\"name\":\"@mono/web\",\"dependencies\":{\"@mono/ui\":\"workspace:*\",\"react\":\"^18\"}}",
    );
    w(root, "apps/web/index.ts", "export const x = 1;\n");
    w(
        root,
        "packages/ui/package.json",
        "{\"name\":\"@mono/ui\",\"dependencies\":{\"@mono/core\":\"file:../../packages/core\"}}",
    );
    w(root, "packages/ui/index.ts", "export const y = 2;\n");
    w(
        root,
        "packages/core/package.json",
        "{\"name\":\"@mono/core\"}",
    );
    w(
        root,
        "svc/api/pyproject.toml",
        "[project]\nname = \"api\"\ndependencies = [\"pycore @ file:../../packages/pycore\", \"requests>=2.0\"]\n",
    );
    w(root, "svc/api/main.py", "print('hi')\n");
    w(
        root,
        "packages/pycore/pyproject.toml",
        "[project]\nname = \"pycore\"\ndependencies = []\n",
    );
    w(
        root,
        "tools/cli/go.mod",
        "module example.com/mono/cli\n\ngo 1.21\n\nrequire example.com/mono/lib v0.0.0\n\nreplace example.com/mono/lib => ../lib\n",
    );
    w(root, "tools/cli/main.go", "package main\nfunc main() {}\n");
    w(
        root,
        "tools/lib/go.mod",
        "module example.com/mono/lib\n\ngo 1.21\n",
    );
    w(root, "tools/lib/lib.go", "package lib\nfunc F() {}\n");
}

#[test]
fn scan_monorepo_detects_packages_and_root_edges() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let out = scan_monorepo(dir.path(), &[Lang::Js, Lang::Python, Lang::Go]).unwrap();

    // 8 packages: root + web + ui + core + api + pycore + cli + lib.
    assert_eq!(
        out.packages.len(),
        8,
        "packages: {:?}",
        out.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
    );

    let pkg = |name: &str| out.packages.iter().find(|p| p.name == name).unwrap();

    // npm `workspace:*` dep -> root edge web -> ui.
    // ui `file:` dep -> root edge ui -> core.
    // python `file:` direct reference -> api -> pycore.
    // go `replace` local path -> cli -> lib.
    let root_edges: Vec<(String, String)> = out
        .root
        .edges
        .iter()
        .map(|(s, d, ..)| (s.clone(), d.clone()))
        .collect();
    for (s, d) in [
        ("@mono/web", "@mono/ui"),
        ("@mono/ui", "@mono/core"),
        ("api", "pycore"),
        ("example.com/mono/cli", "example.com/mono/lib"),
    ] {
        assert!(
            root_edges.iter().any(|(a, b)| a == s && b == d),
            "missing root edge {s} -> {d}; edges: {root_edges:?}"
        );
    }

    // Per-package graphs contain their own files.
    assert!(pkg("@mono/web")
        .scan
        .nodes
        .iter()
        .any(|n| n == "apps/web/index.ts"));
    assert!(pkg("@mono/ui")
        .scan
        .nodes
        .iter()
        .any(|n| n == "packages/ui/index.ts"));
    // Files do not leak across package boundaries.
    assert!(!pkg("@mono/web")
        .scan
        .nodes
        .iter()
        .any(|n| n.contains("packages/ui")));

    // Root package exists and owns the root manifest.
    let root_pkg = pkg("mono-root");
    assert_eq!(root_pkg.rel_dir, "");
    assert!(root_pkg.scan.nodes.iter().any(|n| n == "package.json"));
}

#[test]
fn scan_monorepo_cargo_workspace_deps() {
    let dir = tempfile::tempdir().unwrap();
    w(
        dir.path(),
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.dependencies]\nshared = { path = \"crates/shared\" }\n",
    );
    w(
        dir.path(),
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nshared.workspace = true\nserde = \"1\"\n",
    );
    w(dir.path(), "crates/app/src/main.rs", "fn main() {}\n");
    w(
        dir.path(),
        "crates/shared/Cargo.toml",
        "[package]\nname = \"shared\"\nversion = \"0.1.0\"\n",
    );
    w(dir.path(), "crates/shared/src/lib.rs", "pub fn f() {}\n");

    let out = scan_monorepo(dir.path(), &[Lang::Rust]).unwrap();
    let root_edges: Vec<(String, String)> = out
        .root
        .edges
        .iter()
        .map(|(s, d, ..)| (s.clone(), d.clone()))
        .collect();
    assert!(
        root_edges.iter().any(|(s, d)| s == "app" && d == "shared"),
        "missing app -> shared; edges: {root_edges:?}"
    );
    // serde is external: no package named serde, so no root edge.
    assert!(!root_edges.iter().any(|(_, d)| d == "serde"));
}
