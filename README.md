# Strand

[![HOL Guard](https://img.shields.io/endpoint?url=https%3A%2F%2Fhol.org%2Fapi%2Fregistry%2Fbadges%2Fplugin%3Fslug%3Dbiggest-bee%252Fstrand%26metric%3Drelease)](https://hol.org/registry/plugins/biggest-bee%2Fstrand?utm_source=hol_marketplace&amp;utm_medium=plugins_badge&amp;utm_campaign=plugins&amp;utm_content=biggest-bee%2Fstrand&amp;ref=plugin-author-4f46bccb)

[![CI](https://github.com/Biggest-Bee/Strand/actions/workflows/ci.yml/badge.svg)](https://github.com/Biggest-Bee/Strand/actions/workflows/ci.yml)
[![Plugin Scanner](https://github.com/Biggest-Bee/Strand/actions/workflows/plugin-scanner.yml/badge.svg)](https://github.com/Biggest-Bee/Strand/actions/workflows/plugin-scanner.yml)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white)](https://discord.gg/kNCE7R3v8)

![Strand desktop app showing dependency analysis results](docs/screenshot.png)

A Rust **dependency and impact analysis tool** built on a fast,
memory-mapped **CSR (compressed sparse row) graph engine**.

Strand answers the question *"what breaks if I change X?"* in a second or
two, even on graphs with tens of millions of edges, with no server and
no query language. `strand deep` goes further: offline interprocedural
analysis (taint, null, resource-leak findings) for Python, JS/TS, Go,
and Rust source trees.

```console
$ strand build deps.csv -o deps.strand
$ strand impact deps.strand serde_json
impact of [serde_json]: 20 affected (6 direct, 14 transitive)
$ strand why deps.strand my-app serde_json
my-app -> serde -> serde_json
```

## Why Strand

Existing tools are either in-memory libraries (petgraph, igraph, NetworkX)
or server databases (Neo4j). Strand's niche:

1. **Fast-open, zero-copy, single-file graphs.** A `.strand` file is a
   memory-mapped CSR with forward *and* reverse adjacency. Opening is a
   header parse + validation; traversals read straight from the mapping.
2. **Dependency/impact analysis as a first-class feature**: blast radius,
   why-paths, cycle detection, risk ranking, build order - all deterministic
   and scriptable (`--json` everywhere).
3. **Embeddable**: `Graph::open("x.strand")` from Rust, no server.

**`strand-store`** is an embeddable read-write graph store -
"SQLite for graphs" - with transactions, snapshots, a write-ahead log,
crash-safe compaction, and the same analysis algorithms running on the
merged view.

## Repository layout

```
crates/
  strand-core/      file format, mmap reader, builder, algorithms
  strand-deep/      interprocedural analysis engine (IPA + taint/null/leak
                    solvers for Python, JS/TS, Go, Rust)
  strand-import/    importers (cargo metadata JSON, CSV/TSV edge lists)
  strand-cli/       the `strand` binary
  strand-store/     embeddable read-write store (base + WAL delta)
  strand-gui/       desktop GUI (eframe/egui) for browsing + analysis
docs/
  FORMAT.md         binary format spec (normative, .strand + .strandb)
testdata/           sample graphs used by tests and docs
```

Tests live in each crate's `tests/` directory (see [Testing](#testing)).

## Install

**Prebuilt binaries** - grab the archive for your platform from
[Releases](https://github.com/Biggest-Bee/Strand/releases) and verify it
against `SHA256SUMS.txt`. Archives cover Windows x86_64, Linux x86_64
(glibc 2.35), macOS arm64, and macOS x86_64 (runs under Rosetta 2 on
Apple Silicon, natively on Intel). Each archive contains `strand` (CLI)
and `strand-gui` (desktop GUI).

> The binaries are **unsigned**: Windows SmartScreen ("Windows protected
> your PC") and macOS Gatekeeper ("cannot be opened because the
> developer cannot be verified") will warn on first run. That's expected
> - right-click → Open (macOS) or *More info → Run anyway* (Windows),
> or build from source below.

**From crates.io** (needs a Rust toolchain, no repo clone):

```console
cargo install strand-cli strand-gui   # full Strand: CLI + GUI
cargo install strand-cli              # CLI only (`strand`)
cargo install strand-gui              # GUI only (`strand-gui`)
```

Re-running any of these installs the latest published version - same
command updates an existing install.

**From source** (needs a Rust toolchain):

```console
cd path/to/Strand
cargo install --path crates/strand-cli   # the `strand` CLI
cargo install --path crates/strand-gui   # the desktop GUI
```

Both binaries include a lightweight **version check**: at most once
per 24h they query crates.io in the background (800ms timeout, silent
when offline) and note it when a newer release exists - stderr for the
CLI, a notice card/top-bar label for the GUI. Disable with
`STRAND_NO_UPDATE_CHECK=1`.

`cargo install` puts the binaries in `%USERPROFILE%\.cargo\bin`
(`C:\Users\<you>\.cargo\bin` on Windows), which rustup adds to PATH
automatically. For the prebuilt binaries instead, extract the archive
to a folder of your choice (e.g. `%LOCALAPPDATA%\Programs\strand`) and
add that folder to your user PATH if it isn't picked up.

## Quick start

```console
# From an edge list (src,dst[,weight]; "src depends on dst"):
strand build deps.csv -o deps.strand

# Multiple inputs merge into one graph (names must match across files):
strand build frontend.csv backend.csv meta.json -o all.strand

# From cargo metadata:
cargo metadata --format-version 1 > meta.json
strand build meta.json -o deps.strand

# Or straight from lockfiles/manifests (auto-detected by filename;
# renamed files are content-sniffed. ~30 formats: Cargo.lock,
# package-lock/npm-shrinkwrap, yarn.lock, pnpm-lock.yaml, bun.lock,
# deno.lock, poetry/uv/pdm/conda locks, go.mod/go.sum/go.work.sum,
# pom.xml, Gradle lockfiles + verification metadata,
# composer/Gemfile/Podfile/Carthage locks, NuGet paket/
# packages.lock.json, Swift Package.resolved, pubspec, stack, mix,
# conan, flake, Julia manifest, rebar, renv):
strand build Cargo.lock -o deps.strand      # Rust
strand build package-lock.json -o deps.strand  # npm
strand build poetry.lock -o deps.strand    # Python/poetry
strand build go.mod -o deps.strand         # Go
strand build pom.xml -o deps.strand        # Maven
# (--format auto|csv|cargo|cargo-lock|npm-lock|poetry-lock|go-mod|
#  pom|webpack|esbuild overrides detection)

# Scan a project folder and build a source-level dependency graph
# (skips target/, .git/, node_modules/, and build-output dirs like
# .next/, dist/, out/, coverage/, .turbo/, .firebase/):
strand scan ./my-project -o deps.strand

# Rust (mod/use/#[path]/include!/...crate paths), Python (import/from,
# relative + absolute imports resolved against ancestor dirs so nested
# package roots like repo/pkg/pkg/ work, literal import_module()/
# __import__() calls, and entry points from pyproject.toml/setup.cfg/
# setup.py - variable-referenced dicts included), JS/TS
# (import/export-from/require, index resolution,
# tsconfig/jsconfig paths+extends+baseUrl, package.json "imports"),
# Go (import specs resolved against go.mod modules and package dirs),
# Java (package/import/extends/implements resolved through an FQN
# index to project files; package membership as jpkg: nodes).
# A file argument scans its project root (nearest ancestor manifest).
# Edges static analysis can't see can be declared manually:
#   # strand: depends-on pkg/target.py   (Python)
#   // strand: depends-on src/b.rs       (Rust/JS/TS)
#   // strand: depends-on util/helper.go (Go)
# Dynamic sites it can't resolve (computed module names, require(expr),
# computed entry_points) are reported as per-file warnings.
# --lang rust|python|js|go|java restricts to one language; default scans all.
strand scan ./my-project --lang python -o pydeps.strand

# `scan` also picks up dependency manifests and config files
# language-agnostically: requirements*.txt, pyproject.toml, Pipfile,
# setup.cfg/py, package.json, Cargo.toml, composer.json, Gemfile,
# pubspec.yaml(+overrides), Podfile, Package.swift, deno.json,
# environment.yml, *.csproj/*.fsproj/*.vbproj + Directory.Packages.props,
# paket.dependencies, libs.versions.toml, stack.yaml, mix.exs,
# Cartfile, conanfile.txt/py, vcpkg.json, flake.nix/shell.nix,
# build.zig.zon, gleam.toml, pixi.toml, shard.yml, cpanfile,
# *.rockspec, dub.json, description, deps.edn/bb.edn/project.clj,
# *.sbt, rebar.config, *.cabal, CMakeLists.txt/*.cmake, meson.build,
# chart.yaml, Brewfile, docker-compose/compose.yml, Dockerfile/
# *.dockerfile FROM images, .github/workflows + .gitlab-ci.yml `uses:`,
# .cargo/config*, .npmrc, pip.conf/ini, .pypirc, Bazel
# WORKSPACE/MODULE.bazel/.bzl, Gradle *.gradle(.kts), Terraform *.tf,
# and version pins (.python-version/.nvmrc/.tool-versions). Lockfile
# transitive chains and local package-cache probes (pub, Go module,
# NuGet, Maven) layer on top wherever those ecosystems' caches exist.

# Python projects: merge runtime-observed edges. Runs your command
# under an import hook, so computed import_module() names, getattr
# lazy-imports, and entry points actually loaded at runtime become
# real edges (coverage = what the command exercised):
strand trace ./my-project -o traced.strand -- pytest

# Deep scan: everything `scan` does (same .strand output unless
# --ipa-only), plus interprocedural analysis
# (the `strand-deep` engine - call graphs, dynamic-import()
# resolution, and taint/null/leak findings) for Python, JS/TS, Go,
# and Rust. Slower than `scan`; use for security/bug review:
strand deep ./my-project --analyze
strand deep ./my-project -o deep.strand   # custom graph output

#   -o, --output     output .strand file (default: <dir-name>.strand)
#   --analyze        print taint/null/leak findings with call paths
#                    and confidence, plus a blind-spot report for
#                    calls the analyzer couldn't resolve
#   --dump-callgraph print resolved `module.func -> module.func` edges
#   --ipa-only       run IPA + solver only; skip writing the graph
#   --models <dir>   override the embedded per-language TOML models
#                    (python/js/go/rust sources, sinks, sanitizers)
#
# Example finding:
#   [Shell] main.go:20 exec.Command - src:Env (via main -> Server.Run) [90%]
#
# Bug classes: taint (env/request/file data -> shell/SQL/eval sinks),
# null/None/nil/Option reaching derefs or unwraps, and resource leaks
# (defer/RAII-aware). Sources, sinks and sanitizers are TOML data -
# see crates/strand-deep/src/models/. The same engine is available
# to the GUI ("Deep scan..." button) and as a library:
#   strand_deep::analyze::analyze_project(root)

# Analyze:
strand info deps.strand
strand nodes deps.strand          # list every node name
strand deps deps.strand my-crate --depth 3
strand impact deps.strand serde --by-depth
strand why deps.strand my-app serde_json
strand cycles deps.strand
strand top deps.strand --by impact -n 20
# huge DAGs: landmark-sampling estimate, top rows reranked exactly;
# tune with --samples N, force sampling with --approx (benchmarking),
# force exact (slow!) with --exact
strand order deps.strand --critical-path
strand roots deps.strand
strand leaves deps.strand
strand common deps.strand deps a b

# Impact of everything changed vs a git ref (CI use):
# maps `git diff --name-only <ref>` paths onto graph nodes - exact path
# for file-level scan graphs, directory/package segment for cargo graphs.
strand impact deps.strand --git-diff origin/main --max-impact 25
# exits non-zero when the blast radius exceeds --max-impact

# Export diagrams for docs/PRs (Graphviz DOT or Mermaid):
strand export deps.strand --format mermaid --impact serde_json --depth 2
strand export deps.strand --format dot --why my-app serde_json

# Ask the build tool: merge edges the project's bundler already
# resolved. `webpack --json > stats.json` gives per-module deps
# (aliases, dynamic requires, loader chains); `esbuild --metafile`
# gives per-input imports. Edges import as `resolved` confidence:
strand scan ./web-app -o app.strand --import stats.json
strand build stats.json -o bundler.strand   # bundler edges alone

# Enforce architecture rules (exit 1 on violations, CI-friendly):
# strand.rules:
#   forbid ui/ -> db/        # substring match on node names
#   forbid *.test -> src/    # * and ? globs also work
strand check deps.strand            # reads ./strand.rules
strand check deps.strand --rules ci.rules --json

# Diff two graphs (e.g. rescan after changes, no git required):
strand diff old.strand new.strand
# --fail-on-added-impact N exits 1 when the transitive blast radius of
# added nodes/edges exceeds N - CI gate for oversized changes:
strand diff old.strand new.strand --fail-on-added-impact 50

# Watch a project: rescans on file changes and prints the edge diff plus
# per-file blast radius after each rebuild (debounced polling):
strand watch . --interval-ms 700

# Monorepo: detect packages by manifest (package.json, Cargo.toml,
# pyproject.toml, go.mod), scan once, and write one .strand graph per
# package plus monorepo.strand - a root graph whose pkg -> pkg edges
# come from cross-package imports and declared deps (npm file:/
# workspace:, cargo path/workspace = true, PEP 508 file: refs, go
# replace directives):
strand monorepo . --out-dir .strand-monorepo

# LSP server: speak Language Server Protocol over stdio. On every
# didSave it rescans the workspace and publishes a diagnostic with the
# saved file's blast radius ("N transitive dependents"). Point your
# editor's LSP client at `strand lsp`:
strand lsp

# Filter by edge confidence. Every edge carries a provenance tag:
#   static     - directly parsed syntax (import, use, mod, literal require)
#   resolved   - literal-derived: const-prop imports, glob expansions,
#                entry-point consumer links
#   declared   - config/comment declarations: depends-on, entry-point
#                targets, pytest_plugins, INSTALLED_APPS, conftest
#   traced     - runtime-observed via `strand trace`
#   heuristic  - inferred (e.g. Rust parent module from file layout)
# --min-confidence hides edges below the threshold from traversal
# commands (deps, impact, why, top, order, roots, leaves, common,
# cycles, diff, export). E.g. review only human-declared edges:
strand impact deps.strand my-lib --min-confidence declared
strand deps deps.strand app --min-confidence static   # literal imports only
```

The analysis commands (`info`, `nodes`, `deps`, `impact`, `why`,
`cycles`, `top`, `order`, `roots`, `leaves`, `common`, `check`,
`diff`) accept `--json` for CI use; `build`/`scan`/`trace`/`deep`
write graphs and reports, and `export` emits DOT/Mermaid.

## The store (`strand-store`)

For graphs that change, `strand-store` keeps the immutable `.strand` base
and layers a small write-optimized delta on top:

```rust
use strand_store::Store;

let db = Store::open("graph.strandb")?;

// One writer at a time (enforced by an fd-lock file); readers are unblocked.
{
    let mut tx = db.begin_write()?;
    tx.add_edge("app", "lib")?;
    tx.remove_edge("app", "old-lib")?;
    tx.commit()?;              // WAL append + fsync -> durable
}

// Any number of consistent point-in-time snapshots; compaction never
// invalidates them (they pin their own Arc'd base+delta).
let snap = db.begin_read()?;
let view = snap.view();                  // implements strand_core::view::GraphView
let depths = strand_core::algo::bfs(&view, &[core_id], Dir::In, None);

db.compact()?;   // fold delta into a fresh base-<epoch>.strand, atomic manifest swap

// Or let it manage itself: commits auto-compact once the delta passes
// Options::compact_threshold_ops (default 1M ops; best-effort).
//
// Heads-up on delta RAM: each applied op costs ~100+ bytes in the
// in-memory delta maps, so 1M ops ≈ ~120MB. The effective threshold is
// max(compact_threshold_ops, base_edges/10) - on a 50M-edge base the
// delta can reach ~5M ops (~580MB) before auto-compaction kicks in.
// Lower compact_threshold_ops if that spike matters.
```

- **Durability**: each commit is one WAL record `[len][crc][ops]`, fsynced
  before `commit()` returns. On open, replay stops at the first bad
  checksum - torn tail writes lose at most the uncommitted tail.
- **Reads**: with an empty delta, neighbor iteration *is* the pure CSR fast
  path; with a small delta, untouched nodes still take it (per-node merge
  only where the delta has ops).
- **Compaction**: rebuilds a new immutable base, fsyncs, atomically swaps
  `manifest.json`, reclaims old epoch files lazily. Live snapshots keep
  their pinned `Arc`s, so readers are never blocked. Measured on a
  50M-edge base with a 1k-op delta: ~3 min and ~1.2 GB peak - it
  rebuilds the whole file, so keep GUI auto-compaction off (it is, by
  default) and let the ratio threshold keep it rare. A streaming
  merge is the planned fix.
- **Node removal**: `remove_node` tombstones the id; re-adding the name
  creates a fresh id, so stale incident edges never resurrect.

Store layout and the WAL/op encoding are specified in
[`docs/FORMAT.md`](docs/FORMAT.md#store-directory-format-strandb).

## Desktop app (`strand-gui`)

A native window (eframe/egui, no webview) for people who'd rather click
than type.

**From a repo checkout** (always runs the newest source - the launcher
pulls `main` then builds only what changed):

- Windows: double-click **`strand-gui.bat`** in the repo root
- macOS/Linux: run **`./strand-gui.sh`** from the repo root

Both need the Rust toolchain installed; the first launch compiles the
GUI (a few minutes), later launches are instant. This is the best way
to try unreleased changes - it never drifts from the checkout.

**Installed binary** (works from any directory, no repo needed):

```console
cargo install strand-cli strand-gui   # full Strand: CLI + GUI
# or
cargo install strand-gui              # GUI only (`strand-gui`)
cargo install --path crates/strand-gui   # build the local checkout instead
```

`strand-gui` then works from any directory.

- **Open .strand…** loads an immutable graph; **Open store…** loads a
  `.strandb` directory (read-write if the lock is free, read-only
  otherwise - analyses work identically on the merged view); **Close**
  unloads the current graph; **Instructions** opens a full reference of
  every button and canvas gesture.
- `.strand` files carry their **scan warnings** (dynamic imports,
  parse errors, files the scanner couldn't reach) - they show as an
  amber "Scan warnings" section in the left panel, and `strand info`
  lists them on the CLI. A graph with warnings means the edge set may
  be incomplete.
- **Deep scan…** picks any project directory and runs the
  `strand-deep` engine on a worker thread - the same taint/null/leak
  solvers as `strand deep --analyze` for Python, JS/TS, Go, and Rust.
  Findings land in the report panel grouped by language with per-
  language solver stats. Works with no graph open; independent of the
  canvas.
- First launch shows a short **card tutorial** (right arrow or Next to
  advance); a marker file in `~/.strand/` means it only appears once.
- Pick nodes A and B three ways: the boxes autocomplete as you type (up
  to 8 case-insensitive substring matches; the index is skipped on graphs
  over 200k nodes), **click a node on the canvas** (click = A,
  shift+click = B), or browse every name in the **Browse nodes** panel
  (same click/shift+click rules). Then run **Deps of A/B**,
  **Impact of A/B**, **Why A->B** or **Why B->A**, **swap A/B**,
  **Cycles**, **Build order**, **Roots**, **Leaves**,
  **Top** (in-degree / impact / pagerank), and **Common deps/impact** -
  all with an optional depth limit.
- The bottom report panel lists full results - even ones too large to
  draw - with a **filter box** (case-insensitive substring, shows
  "shown of total") and clickable rows: click re-selects a node as A,
  right-click re-selects it as B.
- The canvas draws the graph and supports **scroll/pinch zoom** (up to
  200×, toward the cursor), **drag pan**, and **double-click reset**.
  Hovering a node shows its name and dep/dependent counts.
- After an impact/deps run the canvas switches to **ring layout by BFS
  depth**; selecting a node alone also clusters its 3-hop neighborhood.
  The **organic layout** toggle runs a deterministic force-directed
  layout on that neighborhood (SCCs collapsed to super-nodes, computed
  on a worker thread); **Clear highlight** resets selections, rings, and
  layout back to the scatter view.
- Edges are tiered: edges touching your A/B selection draw bright yellow
  with a black outline on top, highlight-set edges amber, everything
  else dim. On huge highlight sets the middle tier is skipped so the
  canvas stays readable - the report list still has every node.
  Edges incident to A/B are always drawn (up to 96 neighbors each way),
  even when they fall outside the sampled edge set - neighbors beyond
  the node cap appear as small dots ringing the selected node.
- It handles up to 100k nodes / 300k edges: past 8k nodes it switches to
  cheap square markers, and opening a larger file shows a warning that
  the canvas is a partial sample (analyses always cover the full graph).
- Analyses, the name index, node focusing, and the organic layout all
  run on **worker threads** - the window stays responsive while they
  compute. Very large graphs may still show "analyzing…" for a while;
  the canvas itself is capped (see warning above) since hit-testing
  and repaints scale with drawn nodes.
- With a writable store open, the **Edit store** panel commits real
  transactions: **Add/Remove edge A->B** and **Add/Remove node A** (names
  come from the A/B boxes; edges auto-create missing nodes). Edits are
  WAL-durable immediately and show up in subsequent analyses.

`.strand` files stay strictly read-only; store edits go through
`strand-store` transactions (fsync'd WAL + atomic delta apply).

### Opening `.strand` files by double-click

`.strand` is a binary memory-mapped format, so editors/IDEs can't
render it - the GUI is the viewer. To make double-clicking a `.strand`
file open Strand:

- **Windows**: right-click the file → *Open with* → *Choose another
  app* → select `strand-gui.exe` → tick *Always use this app*.
- **macOS**: right-click → *Get Info* → *Open with* → select
  `strand-gui` → *Change All*.
- **Linux**: create a `~/.local/share/applications/strand.desktop`
  entry with `Exec=/path/to/strand-gui %f` and `MimeType=` for the
  extension, then set it as default for `.strand` files.

Alternatively use **Open .strand…** inside the app.

## Agent skill

[`skills/strand/SKILL.md`](skills/strand/SKILL.md) documents Strand for
AI coding agents: install via `cargo install strand-cli`, scan a project
to a `.strand` graph, and query it (`impact`, `why`, `deps`, `top`,
`cycles`, `order`, `diff`, `check`) - every query command supports
`--json` for machine-readable output. `strand deep --analyze` adds
interprocedural taint/null/leak findings. The CLI is fully offline and
deterministic; agents should treat scan warnings (listed by
`strand info`) as signals that results are incomplete.

Supported clients: any agent that can run shell commands (Claude Code,
Codex, Cursor, Gemini CLI, etc.). Tested with `cargo install` on
Windows, Linux, and macOS.

## File format

See [`docs/FORMAT.md`](docs/FORMAT.md). Highlights:

- 128-byte header + 10 sections, all 8-byte aligned, little-endian.
- Forward and reverse CSR adjacency, sorted targets, optional f32 weights.
- xxh64 checksum over all post-header bytes; readers validate magic,
  version, layout, monotonic offsets, target bounds, and UTF-8 names before
  trusting any slice. Corrupt/truncated files produce clean errors.
- Node ids are dense `u32`s assigned by lexicographic name order, so builds
  are **byte-for-byte deterministic**.

## Benchmarks

Criterion, synthetic graph (i5-1335U, 12 threads, 8GB RAM, release build):

| Operation | 200k nodes / ~1M edges |
|---|---|
| `strand/open` (mmap + full validation + checksum) | ~21 ms |
| reverse BFS (`impact`) | ~35 ms |
| Tarjan SCC (iterative) | ~94 ms |
| PageRank (100 iters, rayon) | ~151 ms |
| petgraph: build `Graph` + one BFS, same edges | ~123 ms |

Store read path (`strand-store`, 20k nodes / 100k edges, reverse BFS over
the merged view vs the same BFS on the bare `Graph`):

| View | time |
|---|---|
| pure CSR `Graph` | ~7 µs |
| store snapshot, empty delta | ~8-11 µs |
| store snapshot, 200-edge delta | ~9-23 µs |

Timings are microseconds on a small graph and fluctuate run-to-run; the
structural point is that the empty-delta path is within ~10-20% of pure CSR
and the merge cost is proportional to delta-touched nodes, not graph size.
Reproduce: `cargo bench -p strand-store`.

Notes:

- `open` validates *everything* (layout, monotonic offsets, target bounds,
  UTF-8 names, xxh64 checksum over the whole file), so its cost scales with
  file size. Measured on a 790MB / 50M-edge file (below): ~0.5s warm,
  ~1.8s cold.
  The mapping itself is zero-copy - traversals touch only the pages they
  need.
- petgraph has no on-disk CSR format; the comparison above is in-memory
  construction + BFS, not open+query. Strand's advantage is that the "open"
  cost is paid once and queries then run directly on the mapped file with
  no per-query deserialization.
- `impact_sizes` (used by `top --by impact`) collapses the graph to its
  SCC condensation DAG and computes ancestor sets with bitsets -
  `O(E·C/64)` word-ops, memory-blocked to ~256MB. On graphs whose
  component count makes that too expensive it falls back to a
  per-node reverse BFS (fine for small/medium graphs; see Limitations).

Reproduce: `cargo bench` (env `STRAND_BENCH_NODES`, `STRAND_BENCH_EDGES`).

### Large graph (10M nodes / 50M edges)

`cargo run --release -p strand-core --example bigbench` streams a
10,000,000-node / 50,000,000-edge graph (790MB `.strand` file) directly in
the file format, then times the real open + analyses. Measured on an
i5-1335U (12 threads, 8GB RAM); page cache warm unless noted:

| Operation | time |
|---|---|
| file generation (streaming writer) | ~3.7 s |
| `Graph::open` (mmap + validation + xxh64 over 790MB) | ~0.5 s warm / ~1.8 s cold |
| forward BFS visiting all 10M nodes / 50M edges | ~1.3 s |
| Tarjan SCC (iterative) | ~9 s |
| PageRank (~0.12 s/iter, rayon) | ~0.25 s - converged in ~2 iters |
| `top --by impact` (SCC condensation + bitsets) | ~17 s total incl. open+SCC |

Caveat: the synthetic graph is near-regular (every node has exactly 5
out-edges) *and* collapses into one giant SCC, so the condensation has a
single component and the bitsets are tiny - the ~17 s `top --by impact`
row does not represent a large mostly-acyclic graph (that's what the
sampling path covers, e.g. the 300k-node run). PageRank also converges
unusually fast here. Real dependency graphs are skewed with a few hub
nodes; expect more iterations there. BFS and SCC times are edge-count
bound and should transfer to skewed graphs.

### Real-world graph (npm lockfiles)

Merged the committed `package-lock.json` files from three public repos -
[axios](https://github.com/axios/axios), [lodash](https://github.com/lodash/lodash),
[microsoft/TypeScript](https://github.com/microsoft/TypeScript) - into one
graph (1,778 nodes / 3,790 edges / 105KB):

```console
strand build axios-lock.json lodash-lock.json ts-lock.json -o web.strand
strand top web.strand --by impact -n 5
```

```
top 5 by Impact:
      209.0000  safe-buffer
      208.0000  isarray
      198.0000  yallist
      194.0000  inherits
      188.0000  pseudomap
```

`top --by impact` completes in ~0.13s and correctly surfaces the classic
npm hub packages. `impact semver` reports 182 affected packages - the
kind of blast-radius answer `--git-diff` + `--max-impact` is built for.

## Testing

`cargo test` runs ~263 tests across the workspace:

- **core algorithms** (`strand-core/tests/algorithms.rs`): BFS/depths,
  shortest & k-shortest paths, non-shortest `paths_within_depth`,
  Tarjan SCC + self-loops, critical path, weighted Dijkstra,
  PageRank sanity, common sets.
- **impact ranking verified against brute force**:
  `impact_sizes_match_bfs` and `impact_sizes_match_bfs_on_cycles` check
  every node's count against a naive per-node reverse BFS, acyclic and
  cyclic; `impact_sizes_blocked_bitsets` exercises the multi-block
  (50k-component chain) path;
  `impact_sizes_approx_tracks_exact` checks the landmark-sampling
  estimate is deterministic and tracks exact counts on a test graph;
  `impact_approx_tracks_exact_on_random_dag` compares sampled vs exact
  on a 2k-node random DAG (top-20 overlap, Spearman rank correlation,
  and exact reranking of top candidates).
- **proptest** (`proptests.rs`): random graphs built, re-opened, and
  compared against an independent in-memory reference.
- **roundtrip/corruption/determinism** (`roundtrip.rs`): byte-identical
  output regardless of input order, duplicate-edge merging, node kinds,
  truncations and bit flips produce clean errors (never panics).
- **scanner** (`strand-import/tests/scan.rs`): Rust `mod`/`use`/
  `#[path]`/`include!` via `syn`, Python and JS/TS imports via
  tree-sitter, grouped `use` trees and `use`-inside-fn, parse-failure
  warnings, docstring/string/comment false-positive rejection,
  Python absolute
  imports resolving against ancestor package roots (nested `pkg/pkg/`
  layouts), `tsconfig`/`jsconfig`
  `paths` aliases + `baseUrl` + `extends` inheritance, JSONC comments/
  trailing commas, per-package configs in monorepos, `package.json`
  `"imports"` (`#alias`), multiline/parenthesized imports, template-
  literal `require()`, dedup,
  char literals vs lifetimes, raw strings,
  non-ASCII, plus a dogfood test that scans Strand's own repo.
- **store** (`strand-store/tests/store.rs`): transactions, persistence,
  snapshots, compaction (incl. weighted edges), read-only rejection,
  WAL torn-tail/bit-flip recovery, a model-based randomized op test, and
  a crash-consistency harness that corrupts the WAL at random points and
  verifies the store always equals exactly some prefix of committed
  transactions (500 cases in CI, 10,000 via
  `cargo test -p strand-store -- --ignored`), plus the auto-compaction
  threshold.
- **CLI end-to-end** (`strand-cli/tests/cli.rs`): build (single and
  multi-input), info/nodes/deps/impact/why/cycles/top/order/roots/leaves/
  common/scan/export/check/diff, `--git-diff` seed resolution, `--max-impact`
  gating, impact-count consistency, and missing-node errors via
  `CARGO_BIN_EXE_strand`.
- **rule engine unit tests** (`strand-cli/src/check.rs`): rules-file
  parsing, comment/blank handling, malformed-rule rejection, substring
  vs glob pattern semantics (`*`/`?`).
- **lockfile importers** (`strand-import/tests/locks.rs`): the major
  formats incl. npm nested `node_modules` resolution and
  `name@version` disambiguation when multiple versions are installed,
  poetry dev-dependencies, go.mod directive boundaries, pom parent
  inheritance, and format auto-detection.
- **deep-analysis engine** (`strand-deep`, 51 tests): taint
  env-to-shell/SQL cross-function flows, sanitizer stops, null/None/
  nil/Option guard narrowing, per-index array and per-field struct
  tracking, resource leaks incl. defer/RAII handling, method-call
  resolution via receiver types, cross-file/cross-package module
  flows, `include_str!`/`format!` handling, and SCC fixpoint
  convergence.

Tests live next to the code: `crates/strand-core/tests/` (algorithms,
proptest, roundtrip/corruption/determinism), `crates/strand-cli/`
(`tests/cli.rs` end-to-end plus `src/check.rs` unit tests),
`crates/strand-deep/src/` (per-language solver unit tests inline),
`crates/strand-import/tests/` (`scan.rs`, `locks.rs`, `manifests.rs`,
`caches.rs`, `bundler.rs`, `resolution.rs`), and
`crates/strand-store/tests/store.rs`.

```console
cargo test
```

## Limitations

- No query language - Rust API + CLI + desktop GUI.
- The GUI canvas caps at 100k nodes / 300k edges with level-of-detail
  rendering; beyond that use the CLI. Store edits are limited to
  node/edge add/remove - no batch import or schema changes from the GUI.
- `top --by impact` uses SCC condensation + bitset ancestor sets
  (`O(E·C/64)` word-ops, processed in ~256MB column blocks) when the op
  count fits the budget. On huge mostly-acyclic graphs (`C` ≈ V) it
  switches to a deterministic landmark-sampling estimate
  (`impact_sizes_approx`, ~2G edge visits). The estimate is unbiased
  but *not* uniform-accuracy: high-impact nodes (the top of the
  ranking) are accurate, low-impact nodes are noisy and often estimate
  as 0 - fine for ranking, near-ties can misorder. The CLI reranks the
  top candidates with exact per-node BFS (boundary ties included,
  budget-capped), prints the landmark count, marks approximate rows
  with `~`, and reports per-node `exact` flags in `--json`.
  `--samples N` overrides the landmark count; `--approx` forces
  sampling even when exact is affordable (benchmarking/validation);
  `--exact` forces the exact algorithm even over budget (per-node BFS
  fallback - can be very slow on huge DAGs). Estimates are clamped to
  `n-1`. The library function `impact_sizes()` itself falls back to
  exact per-node BFS for *any* graph over the bitset budget - which can
  run for hours on a large mostly-acyclic DAG; use `impact_sizes_auto`
  for the sampling path.
- `why --all-paths` enumerates alternative *shortest* chains (cap via
  `--limit`), or every simple chain up to `--max-depth N` hops. Both are
  step-budgeted and report truncation, so dense graphs can't hang.
- Weighted edges: `why --weighted` runs Dijkstra over edge weights
  (unweighted graphs count every edge as 1.0). The store preserves
  weights through compaction.
- The store is single-writer per directory (one process holds the write
  lock); scale-out means one store per shard - e.g. one `.strandb` per
  top-level subtree or per service, queried independently. Cross-shard
  queries are not supported yet.
- Store node ids are **not stable across compaction**: the new base
  renumbers nodes by name, so anything holding ids across a compaction
  (selections, cached lookups) goes stale. Use node *names* as stable
  keys - `node_id`/`node_name` re-resolve cheaply.
- Edges carry an optional confidence/provenance tag (`EdgeKind`:
  `static` > `resolved` > `declared` > `traced` > `heuristic`), stored
  as per-edge `u8` tables inside `node_meta` only when any edge is
  non-`static` - all-static graphs are byte-identical to the old
  format, and old readers ignore the tail. There are still no
  dependency-type distinctions (dev vs build vs optional, import vs
  require); importers that know the kind collapse them into one edge.
- `strand deep` analysis is a **may-analysis without type
  information**: dynamic dispatch, reflection, FFI boundaries, and
  receivers that aren't statically bound stay unresolved (counted in
  the blind-spot report, never guessed). Resolution is syntactic and
  scope-aware: `x = new C()` / `x = C()` seeds, `this.x = new C()` /
  `self.x = C()` attribute seeds, `new C()` reaching
  `constructor`/`__init__`/`__new__`, `this.m()` / `self.m()` inside
  the class body, plus a callsite-agreement pass that seeds a
  parameter or assignment target with a class only when *every*
  observed callsite/return agrees (disagreement stays unresolved),
  and `f().m()` resolves through the callee's inferred return class.
  Container element types also seed (`x = [C()]` / `x[i] = C()` ->
  `x[0].m()`). Remaining gaps: element types built by unsupported
  expressions (mutated collections, mixed-type literals), callsites
  the graph never saw (dynamic imports, reflection), and genuinely
  ambiguous types. Findings are heuristic -
  expect false positives on heavily dynamic code and false negatives
  where values flow through unsupported constructs. Per-language
  coverage differs: Go relies on syntactic type seeding for
  cross-function method calls, and Rust reports no local leak findings
  (RAII closes on drop) though `returns_unclosed` metadata still flows
  through summaries - explicit leak-intent calls (`mem::forget`,
  `Box::leak`, `ManuallyDrop::new`) do report Leak findings, but RAII
  suppression remains unsound for `Rc`/`Arc` reference cycles, which
  can leak without a finding. Model files
  (`crates/strand-deep/src/models/`) define sources/sinks per language
  and are a starting point, not exhaustive.
- Store delta is in-memory, but commits auto-compact once it passes
  `Options::compact_threshold_ops` (default 1M ops, 0 disables) - the
  delta can still spike RAM between compactions, and readers pin their
  snapshot's delta until they drop it.
- Crash safety covers WAL commits and manifest swaps; orphaned
  `*.tmp` files from interrupted writes are garbage-collected on open
  (writers only publish via rename).
- mmap assumes files aren't truncated *while mapped* (inherent SIGBUS
  risk - a crash, not a degraded result). Mitigations in place: open
  validates magic, section bounds, and an xxh64 payload checksum, so
  pre-existing corruption fails cleanly; every write goes through a
  temp file + fsync + rename (manifest included); the `.strandb`
  store holds an fd lock so a second writer gets a clear
  read-only error instead of corrupting data. The residual case is
  an external process truncating or rewriting a `.strand` file
  in place during a read - avoid editing graph files while tools
  have them open.
- `strand scan` parses sources with real parsers - `syn` for Rust,
  tree-sitter for Python, JS/TS, and Java (package/import/
  extends/implements via an FQN index), a line scanner for Go import
  specs - so comments, string literals, and
  grouped `use` trees (`use a::{b, c::d}`) are handled by the grammar,
  not text matching. It handles `mod`/`use`/`#[path]`/`include!` (Rust),
  `import`/`from` incl. relative imports and literal
  `import_module()`/`__import__()` calls, plus entry-point targets
  from `pyproject.toml`, `setup.cfg`, and `setup.py` (the config file
  becomes the edge source) (Python),
  `import`/`export-from`/`require`/dynamic `import()` (JS/TS),
  including `tsconfig`/`jsconfig` `paths` aliases and
  `baseUrl` (JSONC-tolerant, `extends` chains followed, nearest config
  per file for monorepos) and `package.json` `"imports"` (`#alias`),
  and `import` specs resolved against `go.mod` modules (Go).
  Computed imports are resolved when every piece is a literal-derived
  constant: a per-file set-of-strings pass folds `+`, f-strings,
  `%`, `.format`, `"".join`, ternaries, dict subscripts, and loops over
  literal collections (set size capped at 64; mutations and unknown
  values stay dynamic). The same pass also propagates literal call-site
  arguments one hop: `def load(name): import_module(name)` called as
  `load('ldap')` in the same file resolves through the parameter.
  Sites that still can't resolve are counted per file and reported as
  warnings - with a "(N read env vars/config)" hint when the argument
  mentions `environ`/`getenv`/config-style sources. Literal glob patterns expand against the
  scanned files: Python `glob.glob`/`iglob`/`Path.glob`, JS
  `require.context`, `import.meta.glob`, and template/`+`-concat
  dynamic imports with a static directory anchor. Framework
  conventions add edges imports never show: Python `pytest_plugins`,
  Django `INSTALLED_APPS` dotted strings (longest resolvable module
  prefix wins), and `conftest.py` ancestors of test files.
  Files that fail to parse are skipped with a warning (the scan may be
  incomplete). It misses
  macro-generated modules (a real parser can't see
  them either without expanding macros - `cargo expand` output is a
  workaround for inspection, not for scanning), `include_str!` payloads,
  and dynamic language tricks whose values only exist at runtime -
  env vars, config, cross-function data flow, and `entry_points` built
  by function calls stay
  invisible, so runtime-only dependencies can be missed. Each such
  site is counted and reported as a per-file warning ("N dynamic
  import site(s)") so incomplete results are visible. For Rust, when
  `target/` contains cargo dep-info (`.d` files from a prior
  `cargo check`/`build`), two cross-checks run: source files rustc
  read but the scanner didn't reach, and scanned files rustc compiled
  with no incoming `mod` edge (the macro-generated-module signature,
  excluding crate roots like `lib.rs`/`tests/`). For the edgeless
  files, Rust's deterministic module layout (`a/b/c.rs` is declared
  by `a/b.rs` or `a/b/mod.rs`, `src/x.rs` by the crate root) lets the
  scanner infer and add the parent edge; only files with no existing
  candidate stay warnings. `entry_points(group="x")` and
  `entry_points().select(group="x")` callers link to every target
  declared in that group across `pyproject.toml`, `setup.cfg`, and
  `setup.py`; a bare `entry_points()` links to all declared targets.
  For JS/TS, `strand scan --import <file>` (or `strand build`)
  accepts bundler metadata - `webpack --json` stats and
  `esbuild --metafile` JSON - whose resolved module edges import as
  `resolved` confidence. This is the escape hatch for what static
  analysis structurally cannot see: ask the tool that already did
  the resolution. And
  `# strand: depends-on <path>` /
  `// strand: depends-on <path>` comments add manual edges for the
  cases you know about (paths resolve relative to the file's dir,
  then the project root). For Python, `strand trace <dir> -- <cmd>`
  goes further: it runs the command under an import hook and merges
  every observed `.py -> .py` import into the graph, covering the
  computed-name and `getattr` cases for whatever the command
  exercised. It then prints a coverage report - scanned `.py` files
  the command never loaded are listed as `dark:`, so untested paths
  stay visible instead of silently absent. Interpreter flags that
  bypass the hook (`python -S`, `-I`, `-E`) are detected up front and
  warned about. Nodes are file
  paths, so it answers "what breaks if I change `src/foo.rs`?" -
  package-level questions still want `cargo metadata` input.
  Unresolvable imports and third-party packages are dropped entirely
  (they are not nodes); the node set is exactly the source files found
  under the scan root.

## License

[MIT](LICENSE) - permissive, do whatever you want, just keep the
copyright notice.
