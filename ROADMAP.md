# Roadmap

Strand today covers Rust, Python, JS/TS, and Go dependency scanning,
offline `.strand` graph storage, impact/blast-radius queries, deep
interprocedural analysis (`strand deep`), a desktop GUI, and agent
skills for CLI-driven use.

## Done

- **CI/GitHub Action integration** - `action.yml` at the repo root is a
  composite GitHub Action: it downloads the matching prebuilt release
  binary (Linux/macOS/Windows), then runs a single `strand` invocation.
  Use `uses: Biggest-Bee/Strand@<ref>` with `args:` (e.g. `scan . -o
  graph.strand`, `impact graph.strand my-node --transitive`, `diff old.strand
  new.strand`). Pin a release tag once one ships `action.yml`.
  `strand diff` already diffs two graphs (added/removed nodes and edges,
  `--json` output), so PR workflows can diff a baseline `.strand` against
  a freshly scanned one to report blast radius per change.
- **`strand watch`** - live rescan mode: watches a project directory,
  rebuilds the `.strand` graph on file changes, and prints an edge diff
  plus per-node blast radius (transitive dependents) after each rescan.
  This is the CLI half of language-server style feedback; LSP/editor
  integration remains open below.
- **Edge kinds survive `.strandb` stores** - `strand-store` `View` now
  carries per-edge kind tags through deltas, merge, and compaction, so
  `--min-confidence` filters and kind-aware queries behave the same on
  `.strandb` as on `.strand` files.
- **`strand diff --fail-on-added-impact N`** - `strand diff` now accepts
  a threshold flag: it computes the blast radius of added nodes and
  edges (transitive dependents in the new graph, honoring
  `--min-confidence`), reports it in both text and `--json` output, and
  exits non-zero when the count exceeds N - so PR workflows can fail on
  oversized blast radius. An example GitHub workflow under
  `.github/workflows/` remains open below.
- **Java source scanner** - `Lang::Java` / `strand scan --lang java`
  parses `.java` files with tree-sitter-java: package declarations,
  single-type/wildcard/static imports, and `extends`/`implements`
  supertypes are resolved through an FQN index to project files.
  Package membership surfaces as `jpkg:` nodes.
- **Monorepo-aware scanning** - `strand monorepo <dir>` detects
  packages by manifest (`package.json`, `Cargo.toml`, `pyproject.toml`,
  `go.mod`), runs one merged project scan, partitions edges/nodes into
  per-package `.strand` graphs under `.strand-monorepo/`, and writes a
  `monorepo.strand` root graph whose `pkg -> pkg` edges come from
  cross-package imports plus manifest-declared deps (npm `file:`/
  `workspace:`, cargo `path`/`workspace = true`, PEP 508 `file:`
  direct references, go `replace` directives).
- **LSP shim** - `strand lsp` speaks LSP over stdio: on
  `textDocument/didSave` it rescans the workspace, rebuilds the graph
  in a temp file, and publishes a diagnostic reporting the saved
  file's transitive blast radius. Initialize/shutdown/exit plus
  didSave; everything else gets `MethodNotFound`.

## Planned (open)

- **Broader source scanners** - lockfile/manifest scanning already covers
  ~30 ecosystems (Cargo, npm/yarn/pnpm/bun/deno, poetry/uv/pdm/conda,
  go.mod/sum, Maven pom, Gradle, Composer, Bundler/Gemfile, CocoaPods,
  NuGet, Swift Package.resolved, pubspec, stack, mix, Conan, Nix, Julia,
  rebar, renv) and source scanning covers Rust, Python, JS/TS, Go, and
  Java. What is missing is source-level parsing for the remaining
  languages: Ruby require, C#/using, PHP use/require,
  Elixir alias/import, Kotlin/Swift imports, etc. Each new language is a
  self-contained `scan_<lang>.rs` module in `strand-import`.
- **Deeper taint analysis in `strand deep`** - extend call-graph and
  summary solving toward source-to-sink taint tracking for security
  review workflows (currently covers call graphs, dynamic imports,
  and taint/null/leak findings at function-summary level).
- **Richer LSP features** - `strand lsp` currently reports blast radius
  on save; remaining work is incremental rescans (didChange with
  debounce), hover/completion for "what depends on this", and
  monorepo-aware diagnostics via `strand monorepo`.

## Ideas for contributors (unstarted)

### Analysis depth

- **Example diff-impact workflow** - `strand diff --fail-on-added-impact`
  is implemented; add a committed example GitHub workflow under
  `.github/workflows/` that scans baseline + PR graphs and fails the
  check when blast radius exceeds a threshold. Small, self-contained.
- **Source-to-sink taint rules** - let users declare sources (HTTP input,
  env vars, file reads) and sinks (SQL, exec, deserialization) per
  language in a config file; `strand deep` already has function summaries
  and taint/null/leak findings, so this is mostly rule plumbing + tests.
- **Call-graph accuracy pass** - measure and improve `strand deep`
  precision: virtual dispatch resolution for JS/TS, trait-object calls
  for Rust, interface dispatch for Go. Publish a precision report so
  improvements are measurable.
- **Incremental `strand deep`** - cache function summaries keyed by
  source hash so re-analysis after small edits is near-instant. The
  solver already works per-function; this is a persistence layer.
- **Cross-language edges** - FFI boundaries (Python ctypes/CFFI, JS
  N-API/node-gyp, Rust cdylib, JNI) as first-class edges so blast radius
  crosses language boundaries.

### Ecosystem coverage

- **`.strandb` store browser in `strand-gui`** - the GUI opens `.strand`
  files; add `.strandb` read support via `strand-store`'s `View` so the
  GUI can browse live stores, run impact queries, and show WAL status.
- **Per-language source scanners** (see Planned) - next highest ROI:
  C# (Unity/.NET games) or Ruby. Each scanner needs: import/use
  parsing, relative+absolute resolution, manifest-aware roots
  (pom.xml, *.csproj, build.gradle), and tests in
  `crates/strand-import/tests/scan.rs` style.
- **Monorepo depth** - `strand monorepo` covers npm/cargo/python/go
  manifests; extend detection to Gradle multi-project builds,
  `pnpm-workspace.yaml`/`package.json` workspaces globs, and
  aggregated blast-radius reports across the root graph.
- **VCS-aware scanning** - `--changed-since <ref>` for `strand scan`
  itself (not just `impact --git-diff`), so CI only scans touched
  packages in large repos.

### UX and tooling

- **LSP shim** - wrap `strand watch` in a language-server protocol
  server: `textDocument/didSave` triggers a rescan of that file's
  project, `strand impact` results become diagnostics on the saved file
  ("N dependents affected"). Prototype in Python or Rust; VS Code
  extension can come later.
- **Watch-mode GUI panel** - surface `strand watch` output (edge diffs,
  blast radius) inside `strand-gui` as a live panel.
- **Graph export formats** - `strand export` covers GraphML/dot/csv/json;
  add GEXF, Neo4j Cypher `CREATE` scripts, or Graphviz `neato`-friendly
  layered output for larger graphs.
- **Query language / saved queries** - a small DSL or config file for
  recurring questions ("all paths from web layer to DB layer",
  "cycles through package X") so teams don't retype CLI invocations.
- **HTML/SVG report export** - `strand impact --html` producing a
  self-contained blast-radius report (interactive tree or sunburst) for
  PR descriptions and wiki pages.
- **TUI mode** - `strand ui` interactive terminal browser: fuzzy node
  search, impact drill-down, `why` path tracing. `ratatui` or similar.

### Infrastructure and scale

- **Plugin/extension API** - custom scanners and analysis passes loaded
  from config or dynamic libraries, with a stable trait surface in
  `strand-import`/`strand-deep`.
- **Parallel scan** - `scan_project` is currently single-threaded;
  `rayon` is already a dependency. Parallelize per-file parsing and
  merge results. Big win on large repos.
- **Incremental `.strand` rebuild** - reuse unchanged subtrees' CSR
  sections across rescans instead of full rebuild (pairs with `watch`).
- **Graph streaming for huge repos** - a mode that emits edges to
  stdout/pager instead of materializing the full graph, for monorepos
  where even mmap'd CSR is too big.
- **`.strand` file diffing at binary level** - structural diff (added/
  removed sections) rather than name-set diff, for forensic analysis of
  graph changes.
- **Telemetry-free usage stats opt-in** - anonymous counters (graph size,
  command mix) to guide roadmap priorities; must be strictly opt-in.

### Distribution

- **Prebuilt GUI binaries** - `release.yml` already builds `strand-gui`
  per-platform; publish install scripts and winget/scoop/homebrew entries
  instead of the `strand-gui.bat` source-build flow.
- **Docker image** - `strand` CLI in a minimal container for CI pipelines
  that can't use the GitHub Action (GitLab, Jenkins, local CI).
- **Language bindings** - `strand-core` is a clean mmap reader; exposing
  it to Python (PyO3) or Node (napi) would let editor plugins and scripts
  query graphs without shelling out.
- **Web demo / playground** - a WASM build of `strand-core` + a small
  graph uploaded in-browser, for demos and docs.
