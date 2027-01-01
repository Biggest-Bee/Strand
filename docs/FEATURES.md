# Strand - Complete Feature Reference

Strand is a Rust dependency and impact-analysis toolkit. It scans source
trees, lockfiles, manifests, and edge-list files into a compact binary
graph format, then answers structural questions about that graph: what
depends on X, what breaks if X changes, is the build order correct, are
there cycles, which nodes are most critical.

Everything below is implemented and tested in this repository. The
normative binary-format spec lives in [`FORMAT.md`](FORMAT.md); the
user-facing tour lives in [`../README.md`](../README.md); open work
lives in [`../ROADMAP.md`](../ROADMAP.md). This file is the exhaustive middle layer:
every feature, flag, algorithm, and dependency, precisely.

---

## 1. What it is built with

Language and toolchain:

- **Rust, edition 2021**, workspace with `resolver = "2"`.
- Six crates under `crates/`, one binary per user-facing tool
  (`strand` CLI, `strand-gui` desktop app).
- Release profile: `lto = "thin"`, `codegen-units = 1`. Dev profile keeps
  `opt-level = 1` for the workspace but `opt-level = 3` for all
  dependencies, so `cargo run` stays usable while dependencies run at
  full speed.
- Platforms: Windows, macOS, Linux. Windows is a first-class target
  (the CLI test suite runs the real binary; the store takes care to
  drop mmaps before rewriting files because Windows locks them).

Key dependencies and what each is used for:

| Crate | Used by | Purpose |
|---|---|---|
| `memmap2` | strand-core | Memory-maps `.strand` files read-only; the entire query engine reads graph data zero-copy out of the mapping |
| `bytemuck` | strand-core | Zero-copy casting of mmap bytes into typed slices (`u32`, `f32`, `u64` CSR arrays) |
| `rayon` | core, import, deep, cli | Data parallelism: PageRank iterations, impact ranking, SCC condensation, lockfile/manifest scanning |
| `xxhash-rust` | core, store | `xxh64` file checksum (seed 0) and `xxh32` WAL record CRCs |
| `clap` (derive) | strand-cli | All 18 subcommands and ~60 flags are declared as typed structs |
| `serde` / `serde_json` / `serde_yml` / `toml` | throughout | JSON/YAML/TOML parsing for manifests, lockfiles, `cargo metadata`, `--json` output, store manifest, deep-analysis models |
| `thiserror` | all crates | Typed error enums per crate |
| `fd-lock` | strand-store | OS-level read/write file locking on `.strandb/lock` (exclusive = writer, shared = readers) |
| `tempfile` | cli, tests | Atomic `.tmp` + rename publish pattern and test fixtures |
| `petgraph` | core (dev), gui | Reference implementation for benchmarks; Tarjan SCC in the GUI's force layout |
| `tree-sitter` + grammars | import, deep | Parsers for Python, JS, TS, Go (and Rust via `syn`) |
| `syn` | strand-import | Full Rust parsing: `mod`/`use`/`#[path]`/`include!` resolution, grouped use trees, dep-info cross-checks |
| `eframe`/`egui` | strand-gui | Immediate-mode GUI (glow/OpenGL backend, egui `Painter` shapes) |
| `rfd` | strand-gui | Native file-open dialogs |
| `ureq` | cli, gui | Update checking against GitHub releases |
| `proptest`, `criterion` | dev-deps | Property tests and benchmarks (`cargo bench`, `cargo test`) |

No unsafe code in the query path; the mmap is read-only and every slice
is bounds-checked at open time (see FORMAT.md "Validation").

---

## 2. Repository layout

```
crates/
  strand-core/     .strand binary format, mmap reader, graph algorithms
  strand-import/   scanners and importers (source, lockfiles, manifests,
                   bundler stats, CSV/TSV edge lists)
  strand-store/    read-write .strandb store: WAL, deltas, compaction,
                   merged read view
  strand-deep/     interprocedural analysis: call graphs, IPA solvers,
                   taint/null/leak findings
  strand-cli/      the `strand` binary (all commands live in main.rs)
  strand-gui/      `strand-gui` desktop app (eframe/egui)
docs/
  FORMAT.md        normative .strand + .strandb format spec
  DEMO.md          demo script
.github/
  workflows/       ci.yml, release.yml
  action.yml       (repo root) composite GitHub Action
strand.rules       example architecture-rules file for `strand check`
```

Dependency direction is strictly downward: `cli`/`gui` -> `deep`/`store`/
`import` -> `core`. `core` depends on nothing else in the workspace.

---

## 3. The `.strand` file format (summary)

Full spec: [`docs/FORMAT.md`](docs/FORMAT.md). Key properties:

- **Immutable, memory-mappable.** Writers encode the whole file in
  memory, write `<path>.tmp`, fsync, then rename - readers can mmap
  safely and never see a partial file.
- **Deterministic.** Node ids are dense `u32`s assigned by lexicographic
  node-name order; identical input produces a byte-identical file.
- **128-byte header**: magic `STRAND\0\1`, version 1, flags (bit 0 =
  f32 edge-weight sections present), `n_nodes`, `n_edges`, ten section
  offsets, xxh64 checksum over all post-header bytes.
- **Ten 8-byte-aligned sections**: forward CSR (offsets/targets/
  weights), reverse CSR (offsets/sources/weights), name offsets, UTF-8
  name blob, name index, `node_meta`.
- **Edge direction**: `A -> B` means "A depends on B". The reverse CSR
  answers "what depends on X" - the impact direction.
- **`node_meta`** carries interned node-kind strings, per-node kind ids,
  per-edge kind tags (forward + reverse CSR order), and an optional
  warnings blob appended by `scan`/`trace`/`deep` (readers that predate
  it never see it; `payload_len` stays payload-only).
- **Edge kinds** (confidence taxonomy, `EdgeKind` in strand-core):
  `Heuristic`=0 < `Traced`=1 < `Declared`=2 < `Resolved`=3 <
  `Static`=4. Files predating kinds read every edge as `Static`.
- **Validation**: `Graph::open` rejects bad magic/version/reserved
  bytes, wrong section layout, checksum mismatch, non-monotonic or
  out-of-bounds offsets/targets, invalid UTF-8 names, and truncated
  `node_meta` - all as clean errors, never panics. Section lengths use
  saturating arithmetic so hostile headers fail bounds checks instead
  of wrapping.

---

## 4. The `.strandb` store format (summary)

Full spec: FORMAT.md "Store directory format". A `.strandb/` directory:

- `lock` - `fd-lock` file; exclusive lock = single writer, shared locks
  = concurrent readers.
- `manifest.json` - `{version, epoch, base, wal}`, written via
  tmp+rename.
- `base-<epoch>.strand` - immutable CSR base (the format above).
- `wal-<epoch>.log` - append-only write-ahead log; each record is
  `[u32 len][u32 crc][payload]` where one record = one committed
  transaction of ops (`AddEdge`, `RemoveEdge`, `AddNode`, `RemoveNode`,
  `AddEdgeW`).

Semantics worth knowing:

- **Snapshot isolation**: readers get a consistent view of base+delta;
  writers stage ops in a `WriteTx` and `commit()` appends the WAL record,
  fsyncs (configurable via `Options::fsync_on_commit`), and applies to
  the in-memory delta atomically.
- **Torn-tail recovery**: replay stops at the first bad length/checksum/
  undecodable record, absorbing crash-truncated tails.
- **Compaction**: merges base+delta into a new base file, bumps epoch,
  garbage-collects stale files lazily (a file survives if a live
  snapshot still has it mmap'd). Auto-compaction triggers on a delta
  size threshold.
- **Edge kinds survive the store**: delta-sourced edges report
  `Declared`, base edges keep their recorded tag, and compaction writes
  merged kinds back into the new base.
- **Node tombstoning**: `RemoveNode` permanently retires a node id;
  re-adding the same name creates a new id ("generation"), and edges to
  the old id never resurrect.

---

## 5. CLI command reference

Binary: `strand`. clap-derive interface; every analysis command accepts
`--json` for machine-readable output. Commands that traverse edges also
accept `--min-confidence <static|resolved|declared|traced|heuristic>`
(edges below the threshold are invisible to the query).

### Graph construction

**`strand build <inputs...> -o <out.strand>`**
- Inputs (repeatable, merged into one graph): CSV/TSV edge lists,
  `cargo metadata` JSON. `--format` forces the input format
  (`auto` default); `--merge` picks the duplicate-edge policy
  (`sum` default).
- Auto-detection covers CSV/TSV, Cargo.lock, package-lock.json,
  yarn.lock, pnpm-lock.yaml, bun.lock/bun.lockb, deno.lock, poetry.lock,
  uv.lock, pdm.lock, Pipfile.lock, conda environment yml, go.mod/go.sum,
  pom.xml, build.gradle(.kts) + verification-metadata, composer.lock,
  Gemfile.lock, Cartfile, Podfile.lock, packages.lock.json, pubspec.lock,
  Package.resolved, stack.yaml.lock, mix.lock, conan.lock, flake.lock,
  Manifest.toml (Julia), rebar.lock/rebar.config, renv.lock, and more -
  roughly 30 lockfile/manifest ecosystems in `strand-import/src/locks.rs`
  and `manifests.rs`.
- Lockfile edges import at `resolved`/`declared` confidence and carry
  versioned package nodes, so `strand top --by impact` on an npm
  lockfile surfaces hub packages correctly.

**`strand scan <dir> [-o out.strand] [--lang rust|python|js|go|java|all]
[--import <file>]...`**
- Parses actual source code, not just manifests:
  - **Rust** (`syn`, full AST + visit): `mod` declarations, `use` trees
    (including grouped imports), `#[path]` attributes, `include!`,
    parent-module inference from file layout (heuristic edges),
    dep-info (`.d`) files emitted by rustc for cross-checking, and
    `strand: depends-on` escape-hatch comments.
  - **Python** (tree-sitter): `import`/`from ... import`, relative
    imports, `importlib`/dynamic-import literals with const-prop,
    `pytest_plugins`, `INSTALLED_APPS`, `conftest` conventions,
    entry-point providers/consumers, `pyproject.toml`/`setup.py`/
    `setup.cfg`/`Pipfile` manifests.
  - **JS/TS** (tree-sitter): `import`/`export ... from`/`require`,
    tsconfig `paths`/`extends`/JSONC/monorepo resolution, `.mts`/`.cts`/
    `.d.ts` extension remapping, `package.json` imports.
  - **Go** (line scanner + go.mod context): import specs resolved
    against `go.mod` modules and package dirs, nested-module
    detection, cgo `#cgo` directives -> `native:` nodes.
  - **Java** (tree-sitter-java): `package` declarations, single-type/
    wildcard/`static` imports, and `extends`/`implements`/`permits`
    supertypes resolved through an FQN index (`fqn -> file`) with
    candidate stripping for nested classes and static members.
    Package membership surfaces as `jpkg:<package>` nodes.
- Skips vendored/ignored dirs (`SKIP_DIRS`), dedups edges, emits
  warnings for dynamic import sites and parse failures (warnings are
  persisted into the graph's `node_meta` warnings blob and surfaced by
  `strand info`, the GUI, and `--json` output).
- `--import` merges extra edge-list inputs the static scan can't see:
  CSV/TSV, lockfiles, `cargo metadata`, `webpack --json` stats,
  `esbuild --metafile` JSON. Bundler-resolved dynamic imports land as
  `resolved`-confidence edges (`strand-import/src/bundler.rs`).

**`strand trace <dir> [-o out.strand] -- <cmd>`**
- Runs `<cmd>` under a Python import tracer (`sys.monitoring`-style
  hook via a wrapper script) and merges observed runtime imports into
  the graph as `traced` edges - the highest-confidence dynamic-import
  evidence short of `static`.

**`strand deep <dir> [-o out.strand] [--ipa-only] [--dump-callgraph]
[--analyze] [--models <dir>]`**
- Interprocedural analysis per language (Python, JS/TS, Go, Rust),
  implemented in `strand-deep` with tree-sitter fact extraction +
  per-language summary solvers (`solver_py/js/go/rs`, `ipa`,
  `callgraph`).
- `--analyze` runs the taint/null/leak solver over TOML "models"
  (embedded per-language defaults; `--models` overrides the directory).
  Findings carry provenance labels (source expressions or
  `resource:<kind>` handles) so reports can show *why* a site was
  flagged. Findings from all languages merge sorted by file/line.
- `--ipa-only` runs analysis without writing a graph; `--dump-callgraph`
  prints resolved `module.func -> module.func` edges.

### Live mode

**`strand watch [dir] [--lang ...] [--interval-ms 700]`**
- Polls the project directory (debounced: rescans only after the file
  set is stable for one interval), rebuilds the graph in memory, and
  prints a node/edge diff plus the blast radius (transitive dependents)
  of every changed file that is a graph node - capped at 200 changed
  files and top-8 listings so mass renames can't stall the watcher.
- This is the rescan engine intended to feed future LSP integration.

**`strand monorepo <dir> [-o out-dir] [--lang ...]`**
- Manifest-driven package detection: any directory containing
  `package.json`, `Cargo.toml`, `pyproject.toml`, or `go.mod` is a
  package (nested packages supported - a file belongs to the nearest
  ancestor manifest dir; the repo root is always an implicit package).
- Runs one merged `scan_project` pass, then partitions edges/nodes
  into per-package `ScanOutput`s. Repo paths have exactly one owner;
  non-path nodes (lockfile `name@version`, `gopkg:`/`native:`/`jpkg:`)
  fan out to every package declaring that dep name, falling back to
  the root package.
- Writes `<out-dir>/<slug>.strand` per package (default
  `<dir>/.strand-monorepo/`) plus `monorepo.strand`: a root graph
  whose nodes are package names and whose `pkg -> pkg` edges come from
  (a) cross-package source edges and (b) manifest-declared inter-package
  deps - npm `file:`/`link:`/`workspace:`/`npm:` aliases, cargo
  `path =` and `workspace = true` (resolved against
  `[workspace.dependencies]`, paths rebased to the repo root), PEP 508
  `name @ file:` direct references and poetry `path` deps, and go
  `require`+`replace => ../local` directives. Same-ecosystem name
  matching prevents an npm dep from edging to a cargo package.
- Implementation: `strand-import/src/monorepo.rs`.

**`strand lsp`**
- Minimal LSP server over stdio (`crates/strand-cli/src/lsp.rs`):
  `initialize`/`shutdown`/`exit` plus `textDocument/didSave`; all other
  requests get JSON-RPC `MethodNotFound`.
- On each save it rescans the workspace (`scan_project`, all langs),
  rebuilds the graph in a temp `.strand`, reverse-BFSes the saved
  file's node, and publishes a `textDocument/publishDiagnostics`
  notification: "N transitive dependent(s) - changes here may break
  them" (Warning at >=20, Information otherwise; a whole-file range
  computed from disk). Diagnostics are only republished when the
  message changes.
- Save-only sync (`openClose:false`, no `didChange`), so it sees files
  as saved, not as typed. Protocol logs go to stderr; stdout carries
  only framed JSON-RPC.

### Graph queries (all take a `.strand` file; `--json` everywhere)

**`strand info <file>`** - header stats: node/edge counts, warnings.
**`strand nodes <file>`** - list every node name.

**`strand deps <file> <node> [--depth N]`** - what `<node>` depends on
(forward BFS), sorted by (depth, name).

**`strand impact <file> [nodes...] [--depth N] [--by-depth]
[--kind K] [--git-diff REF] [--git-dir DIR] [--max-impact N]`**
- Reverse BFS: everything that transitively depends on the seed(s).
- `--git-diff <ref>` shells out to `git diff --name-only <ref>` and maps
  changed paths onto graph nodes (exact path, package/dir-name segment,
  or path suffix) - the PR-review workflow.
- `--max-impact N` exits non-zero when the affected count exceeds N -
  the CI blast-radius gate.
- `--kind` filters reported nodes by `node_meta` kind.

**`strand why <file> <from> <to> [--all-paths] [--weighted]
[--limit K] [--max-depth D]`**
- Shortest dependency chain from -> to (BFS), or with `--all-paths` up
  to `--limit` (default 5) alternative shortest chains, or *every*
  simple chain up to `--max-depth` hops. `--weighted` switches to
  Dijkstra over f32 edge weights (unweighted graphs count edges as 1.0).

**`strand cycles <file>`** - Tarjan SCC; reports every cyclic component.

**`strand top <file> --by <metric> [-n 20] [--samples K] [--exact]
[--approx]`**
- Metrics: in-degree, out-degree, impact, pagerank.
- `--by impact` collapses the graph to its SCC condensation DAG and
  computes ancestor sets with bitsets - `O(E*C/64)` word-ops, memory-
  blocked to ~256MB. When the component count makes that too expensive
  it can fall back to landmark sampling (`--samples`, auto ~2G edge
  visits) or per-node BFS (`--exact` forces the slow path,
  `--approx` forces sampling for benchmarking).

**`strand order <file> [--critical-path]`** - topological build order;
`--critical-path` also prints the longest dependency chain.

**`strand roots <file>` / `strand leaves <file>`** - nodes with no
in-edges / no out-edges.

**`strand common <file> <deps|impact> <a> <b>`** - shared dependency
set or shared impact set of two nodes.

**`strand diff <old> <new> [--min-confidence ...] [--fail-on-added-impact
N]`**
- Name-set diff of two graphs: added/removed nodes and edges (capped
  listings at 100).
- `--fail-on-added-impact N`: seeds a reverse BFS (`Dir::In`, unbounded)
  on the NEW graph with every node touched by an added node or edge
  (both endpoints), honoring `--min-confidence`. Prints the blast
  radius (`added-impact blast radius: N nodes` / `added_impact` +
  `added_impact_threshold` in `--json`), then exits 1 if it exceeds N -
  the "did this PR touch something critical" CI gate. Removed items are
  not seeds: deleting a dependency cannot break the new graph's
  dependents.

**`strand check <file> [--rules F] [--max-chains K]`**
- Architecture linting against a rules file (default `./strand.rules`;
  example in repo root). Rules like `forbid ui/ -> db/` and
  `forbid *.test -> src/` use substring + `*`/`?` glob matching on node
  names. Violations exit 1 and can resolve a target node plus up to
  `--max-chains` dependency chains explaining how the forbidden edge
  arose - CI-friendly.

**`strand export <file> --format dot|mermaid [--impact N...] [--why
FROM TO] [--weighted] [--depth N] [--max-edges 1000] [-o out]`**
- Emits Graphviz DOT or Mermaid for an impact subgraph or a `--why`
  path - hand off huge graphs to Graphviz/dot for offline rendering.

### The desktop app

**`strand-gui`** (`cargo install strand-gui`, or `./strand-gui.sh` /
`strand-gui.bat` in the repo root; `.strand` files can be associated
with it for double-click open)
- eframe/egui immediate-mode UI. Opens `.strand` files (mmap'd,
  lazy paging) and `.strandb` stores via `strand-store`'s `View`.
- Renders up to 100k nodes / 300k edges with LOD degradation: circles
  become 3px rects past 8k nodes, only highlighted edges draw past 150k.
  Edges are batched `egui::Shape::line_segment` grouped into 5 tiers
  (cold/tier1/tier2 x outline/core) colored by edge kind; pan/zoom is
  per-vertex transform math.
- **Ring layout by BFS depth** for impact results (golden-angle spiral
  scatter otherwise), plus a single-threaded deterministic
  Fruchterman-Reingold force layout on a worker thread (SCC-collapsed,
  capped at 1,500 nodes within 3 hops of the selection, generation-
  counter cancellation).
- Left panel: node/edge tables, "Scan warnings" section surfacing the
  persisted warnings blob, analysis views (Top by in-degree/impact/
  PageRank, Common deps/impact) matching the CLI's algorithms.
- Update checker via `ureq`; `FALLBACK_VERSIONS` in `update_check.rs`
  and `Notice.md` are bumped on every release.

### Distribution

- `cargo install strand-cli strand-gui` from crates.io.
- `.github/action.yml` - composite GitHub Action: downloads the matching
  prebuilt release binary (Linux/macOS/Windows) and runs one `strand`
  invocation (`uses: Biggest-Bee/Strand@<ref>` with `args:`).
- `release.yml` - versioned tags `vYYYY-MM-DD.N`, builds release
  binaries, runs `cargo publish` on the binary crates.

---

## 6. Algorithm inventory (`strand-core/src/algo`)

All algorithms run against the `GraphView` trait, so they work identically
on `.strand` files, `.strandb` store views, and filtered
`ConfidenceView`s.

- **`bfs`** - bidirectional-capable BFS returning per-node depth
  (`Dir::Out` = dependencies, `Dir::In` = dependents), optional depth
  cap. The primitive behind `deps`, `impact`, `diff`, `watch`, `export`.
- **`impact_sizes`** - per-node transitive-dependent counts. Primary
  path: SCC condensation to a DAG + bitset ancestor sets
  (`O(E*C/64)`); falls back to landmark-sampling approximation or exact
  per-node BFS depending on graph shape and flags. `rerank_impact_exact`
  re-scores the top candidates exactly with `par_iter`.
- **`pagerank`** - power iteration with rayon-parallel edge sweeps and
  parallel reduction; tolerance + max-iter configurable.
- **`strongly_connected` / `condensation`** - iterative Tarjan SCC and
  DAG condensation (no recursion, safe on deep graphs).
- **`shortest_path` / `k_shortest_paths` / `paths_within_depth`** -
  BFS-based path enumeration for `why`.
- **`shortest_path_weighted` (+ CSR variants)** - Dijkstra for `--weighted`.
- **`analyze` (order.rs)** - topological build order + critical path.
- **`reachable_set` / `common`** - set operations for `common` command.
- **`depth_counts`** - histogram of BFS depths for `--by-depth` output.

Parallelism: PageRank sweeps, impact reranking, SCC condensation, and
all of `strand-import`/`strand-deep` scanning use rayon; the GUI's force
layout is deliberately single-threaded and deterministic.

---

## 7. Deep analysis (`strand-deep`)

- **Fact extraction**: tree-sitter parses (Python/JS/TS/Go) and `syn`
  (Rust) produce per-function facts - calls, returns, resources
  acquired, branches, loops - reused from `scan_project_with_py` so the
  parse is paid once.
- **Call graphs + IPA**: per-language solvers build function summaries
  and resolve call targets interprocedurally; `--dump-callgraph` exposes
  the resolved edges.
- **Findings**: taint, null-dereference, and resource-leak analyses over
  user-supplied TOML models (`--models`), with provenance labels.
- Determinism: solvers are designed so repeated runs report identical
  findings.

---

## 8. Testing and verification

- `cargo test --workspace`: unit + integration tests across all crates -
  50 scan tests (incl. Java scanner and monorepo partitioning),
  40 lockfile tests, 26 manifest tests, 20 store tests
  (including model-based random ops and crash-consistency recovery),
  15 algorithm tests (impact sizes cross-checked against brute-force
  BFS, on cyclic graphs too), and 13 end-to-end CLI tests that shell out
  to the real binary.
- `proptest` property tests on core algorithms and the store.
- `criterion` benchmarks (`cargo bench`): `strand-core` graph bench and
  `strand-store` store bench; env-tunable synthetic sizes.
- CI (`.github/workflows/ci.yml`): `cargo test` on ubuntu+windows,
  release-build parity check, `cargo audit` + `cargo deny`, and a
  self-scan dogfood job that runs `strand scan .` on the repo itself.
- `strand scan`'s own test suite includes `scan_own_repo_is_sane` - the
  scanner validates against its own repository.
- Known-answer correctness for `top --by impact` is verified against
  brute-force BFS in `impact_sizes_match_bfs*` tests.

Measured performance (README benchmarks, i5-1335U, release build):
open+validate a 790MB / 10M-node / 50M-edge `.strand` in ~0.5s warm;
full-graph BFS ~1.3s; Tarjan SCC ~9s; `top --by impact` ~17s end-to-end.
The mmap means RAM tracks pages touched, not file size.

---

## 9. Known limitations

- Source-level scanning covers Rust, Python, JS/TS, Go, and Java -
  other ecosystems are lockfile/manifest-level.
- `strand monorepo` detects npm/cargo/python/go packages only, rescans
  the whole repo per invocation, and its `pkg -> pkg` edges are
  manifest-declared plus path-level cross-package imports (no
  per-ecosystem module-resolution across package boundaries).
- `strand lsp` rescans the full project on every save (no incremental
  updates) and only reports blast radius - no hover/completion yet.
- `strand deep` is a may-analysis without full type information;
  dynamic dispatch is best-effort per language.
- GUI rendering is CPU-tessellated egui shapes (glow/OpenGL backend);
  caps at 100k nodes / 300k edges with LOD degradation. wgpu is not
  enabled.
- `watch` is polling-based, not OS-level file events.
- The `--git-diff` mapping is heuristic (exact path, then
  package/dir-name, then suffix) and can miss or over-match on unusual
  layouts.

---

## 10. Release process

Per `AGENTS.md`: bump crate versions, `cargo check --workspace` to sync
`Cargo.lock`, commit + tag `vYYYY-MM-DD.N`, push, `cargo publish` each
changed binary crate, and update `FALLBACK_VERSIONS` in both
`update_check.rs` copies plus `Notice.md`. Repo rule: no em/en dashes
anywhere - plain hyphens only.
