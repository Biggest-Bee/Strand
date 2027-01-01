# How Strand works - internals for learners

This document explains Strand from the inside out: how a directory of
source code becomes a `.strand` file, how that file is stored and read,
how every command answers its question, which bugs we hit along the way,
and which tradeoffs we chose (and why). Read top to bottom once, then
use it as a map while reading the code.

Companion docs: [`FORMAT.md`](FORMAT.md) is the normative binary spec,
[`FEATURES.md`](FEATURES.md) is the exhaustive feature/flag reference,
[`../README.md`](../README.md) is the user tour.

---

## 0. The 30-second mental model

Strand is a pipeline with three stages:

```
inputs (source dirs, lockfiles, CSVs, bundler stats, trace output)
   |   strand-import: produce an EdgeList = Vec<(src_name, dst_name, weight?, kind)>
   v
GraphBuilder (strand-core): sort names -> dense ids, dedupe, build CSR
   |   encode() -> Vec<u8> -> tmp file -> fsync -> rename
   v
.strand file (immutable, mmap-able, checksummed)
   |   strand-core: Graph::open validates once, then zero-copy slices
   v
algorithms (BFS, PageRank, SCC, paths) + strand-cli formatting
   v
your terminal / CI / GUI
```

The one convention everything shares: **an edge `A -> B` means "A depends
on B"**. The file stores both directions of that relation (forward CSR =
dependencies, reverse CSR = dependents) so "what does X need" and "what
breaks if X changes" are both O(degree) slice reads.

Everything downstream of the builder only ever sees node **names**
(strings) or dense **u32 ids** - never both mixed. The builder is the
single place where names become ids.

---

## 1. How nodes are found

A node in Strand is just a **string name**. There is no schema - the
name IS the identity. Three kinds of names exist in practice:

1. **Source files** - root-relative POSIX paths, e.g.
   `crates/strand-core/src/graph.rs`. Forward slashes always, even on
   Windows, so builds are platform-deterministic and names unique.
2. **Packages** - lockfile/manifest identities, usually `name` or
   `name@version` (see §3.4 for why the version suffix exists).
3. **Anything a CSV/edge-list input declares** - caller-defined names.

Nodes enter the graph through four doors:

### 1a. Explicit node declarations (`ScanOutput::nodes`, `add_node`)

Every source scanner returns `ScanOutput { edges, nodes, warnings }`.
`nodes` is *every source file discovered during the walk*, including
files with zero imports - an edgeless file is still a node, because "this
file exists and nothing depends on it" is real information (it's a `leaf`
in `strand leaves`). `strand scan` feeds these to
`GraphBuilder::add_node`, which puts them in `extra_nodes`.

Lockfile parsers do the same trick for packages with no recorded
dependencies: they emit a **self-loop** `(pkg, pkg)` as an edge-list
entry. `fill_builder` (`strand-import/src/lib.rs:245`) detects `src ==
dst` and converts it to `add_node` instead of an edge - so `cycles`
stays meaningful (a self-loop would make every package "cyclic") while
the node still exists.

### 1b. Edge endpoints (implicit)

`GraphBuilder::encode` collects every `src` and `dst` string from every
edge into a `BTreeSet` - any name appearing in an edge automatically
becomes a node. You never have to declare the endpoints of an edge.

### 1c. Kind/warning registrations

`set_kind(node, kind)` and the `intern()` arena also force names into the
node set (a node with a kind tag but no edges must still exist to carry
the tag). Interned names are always preserved as nodes for the same
reason.

### 1d. Name -> id assignment (the deterministic core)

In `GraphBuilder::encode` (`builder.rs:236`):

1. Collect all names into a `BTreeSet<&str>` - lexicographic order.
2. `names[i]` becomes node id `i`. **Id order == sorted name order.**
3. This single decision gives you, for free:
   - byte-identical output for identical input (determinism),
   - `Graph::node_id(name)` as a **binary search** over the name blob
     (`graph.rs:332`) - O(log n), zero allocation,
   - `name_index` degenerating to the identity permutation `[0..n)` -
     still written to disk "for format stability".

Tradeoff recorded here: sorting names means node ids carry no semantic
meaning (id 42 isn't "the 42nd file found", it's "the name that sorts
42nd"). We chose determinism + cheap lookup over insertion-order
semantics. If you ever need stable ids across builds, the answer is
"they're stable *because names are stable*" - rename a file and its id
changes, which is correct: it's a different node.

---

## 2. How edges are found

Edges come from five different producer families, all emitting the same
`EdgeList` shape. `strand-import` is where "the real world" gets
translated into "A depends on B".

### 2.1 Explicit edge lists (`strand build`)

`Format` enum in `lib.rs` + `parse()` dispatch. `detect_format` first
matches on **file name** (unambiguous: `cargo.lock`, `yarn.lock`,
`Package@swift-5.9.resolved` variants, etc.), then **sniffs content**
for renamed files (`"lockfileVersion"` -> npm, `lockfileVersion:` ->
pnpm, `yarn lockfile` -> yarn, `<project`+`<dependencies>` -> pom,
`module ` -> go.mod, `generated by Cargo` -> Cargo.lock, etc.). JSON
falls back to `cargo metadata` format; anything else is CSV/TSV.

- **CSV/TSV**: `src,dst[,weight]` per line. Bug history: the original
  parser treated the first line as data unconditionally - a header row
  `src,dst` silently became a phantom edge between nodes literally
  named "src" and "dst" (fixed in `7331f45`, "CSV header bug"). It now
  skips a header row when the first two fields look like column names.
- **`cargo metadata` JSON**: workspace members -> their dependencies,
  resolved through the metadata's package graph.
- **`--merge sum|max`**: when several inputs produce the same `(src,dst)`
  pair, weights sum (default) or max. Kinds always merge by **max
  confidence** - the strongest claim about an edge wins (see §5).

### 2.2 Lockfile/manifest parsers (~30 ecosystems)

`locks.rs` + `manifests.rs` + `caches.rs`. Each parser understands its
format's quirks:

- **Versioned nodes**: npm/Cargo/Poetry allow several installed
  versions of one package. Nodes are named `name@version`
  (`nv()` at `locks.rs:55`); a dependency that pins one version gets an
  edge to `name@ver`, while a spec that *could* match several versions
  gets "may-edges" to the bare `name` plus `name -> name@ver`
  disambiguation edges. The `@` split (`split_nv`) requires a digit
  after `@` so scoped packages (`@scope/name`) and `name@range` specs
  don't get mangled.
  - *Bug*: "npm dup versions" (`5a02e13`) - duplicate versions of the
    same package collapsed into one node, losing edges; fixed by the
    `name@version` scheme above.
- **Transitive vs flat**: parsers emit *real* dependency edges where the
  format records them (Cargo.lock `dependencies` arrays, poetry.lock
  `dependencies` groups, pnpm/yarn resolution graphs, go.mod requires,
  pom dependencies, composer packages, pubspec, stack, mix, julia
  Manifest.toml, conda-lock, pdm.lock, deno.lock specifiers). Where a
  format only records flat pins (Gemfile.lock-ish, rebar.lock,
  renv.lock, Cartfile.resolved, gradle.lockfile coordinates,
  verification-metadata), the parser emits `root -> pin` edges only -
  honest flatness beats invented precision.
- **`bun.lockb` is binary**: a real parser walks its buffer/string table
  format (`locks.rs:2105+`) rather than treating it as text - added in
  `0c1dd5f`.
- **deno.lock** originally produced no usable edges; `bef669f` made it
  emit "real edges" from its `remote`/`npm` specifier graph.
- **Local caches enrich flat lockfiles** (`caches.rs`): when a lockfile
  only pins versions, strand probes well-known local caches - Go module
  cache (`$GOPATH/pkg/mod`, incl. escaped uppercase `!x` encoding),
  pub cache, stack pantry/snapshots, mix deps `_build`, renv library,
  Carthage checkouts, erlang `.app` `applications`, nuget cache nuspec,
  maven `~/.m2` poms, conda pkgs, swift checkouts - to recover
  *transitive* edges the lockfile itself doesn't record. `0e2a663`
  "enrich flat lockfiles via local package caches".

### 2.3 Source scanners (`strand scan`)

`scan.rs` (~6k lines) - the most sophisticated producer. Walks the tree
skipping `SKIP_DIRS` (`target`, `.git`, `node_modules`, `dist`,
`.next`, `coverage`, framework caches - `build` deliberately NOT
skipped since some projects keep real sources there), parses each file
with a **real parser**, resolves references to files, and emits edges.

- **Rust uses `syn`** (full AST + `visit`): `mod foo;` declarations,
  `use` trees including grouped imports (`use a::{b, c::{d, e}}`),
  `#[path = "..."]` attributes, `include!("...")`, and *parent-module
  inference* - `src/foo/bar.rs` implicitly depends on `src/foo.rs` /
  `src/foo/mod.rs` (heuristic edge). Macros that expand to modules are
  NOT followed (documented limitation). External crates ignored.
  `ed24fc5` added cross-checking Rust sources against rustc dep-info
  (`.d`) files so `cargo build`-observed edges can be compared.
- **Python/JS/TS/Java use tree-sitter** (Java via `tree-sitter-java`):
  real grammars, so comments,
  string literals, and broken-code recovery are handled by the parser,
  not regex. Go uses a purpose-built line scanner for import specs
  (simpler grammar surface; tree-sitter-go lives in `strand-deep`
  instead). (Before this - `ef95d27` "Parse scan sources with real
  parsers" - scanning was text matching and produced false edges from
  commented-out or string-embedded imports. `77dc8f7` had already built
  a unified Rust lexer to mask comments/strings/chars/raw strings for
  the same reason.)
- **Java specifics**: `java_file_refs` extracts `package`, `import`
  (single/wildcard/`static`), and supertype clauses. One subtlety: the
  grammar has no `type` node kind - types are `type_identifier`,
  `scoped_type_identifier`, `generic_type`, etc., appearing under
  `type_list`/`superclass`/`type_bound` clause nodes. Resolution is a
  two-pass index: every file's FQN (`package` + file stem) maps to its
  path, then imports/supertypes resolve by exact FQN, trailing-segment
  stripping (nested classes, `import static a.b.C.member`), wildcard
  package expansion, and same-package fallback.
- **Resolution is a chain of strategies**, cheapest/most-certain first:
  literal relative imports -> package/manifest context -> tsconfig/
  jsconfig `paths` aliases + `extends` (JSONC-tolerant, monorepo-aware -
  `9a8b3e0`) -> `package.json` `"imports"` -> glob expansion ->
  framework conventions (`pytest_plugins`, `INSTALLED_APPS`,
  `conftest.py`, entry-point providers/consumers, `setup.py`/
  `pyproject` entry points - `d7ed6f2`, `3446aee`) -> **dynamic-import
  literals** with constant propagation (`importlib.import_module("x")`,
  `import("./" + name)` where `name` is a tracked const -
  `eff5a5f` "resolve computed imports, globs, and framework
  conventions") -> anything still unresolved becomes a **warning**
  ("N dynamic import site(s) - edges may be incomplete") rather than a
  silent miss or a fake edge.
- **Rust scanner specifics**: `#[path]`/`include!` resolution
  (`f3214f1`), parent-module inference (`f492ed8`), dep-info
  cross-check. `scan_resolves_mod_and_use`, `scan_rust_grouped_use_trees`
  etc. are the regression tests.
- **Performance**: per-language scans run under `rayon`
  (`09b3192`), and `scan_project_with_py` hands back each Python file's
  text+tree so `strand deep` reuses the parse instead of tree-sitter-
  parsing every file twice (`ece3e5f` "lazy env, query walks, shared
  trees" - the deep scan was paying double parse cost).

### 2.4 Bundler metadata (`--import` on scan, or `strand build`)

`bundler.rs` imports `webpack --json` stats (per-module resolved deps -
aliases, dynamic requires, loader chains) and `esbuild --metafile`
(per-input imports). These exist because static scanning can't see what
the *bundler* resolved - edges land as `resolved` confidence
(`a570f9f` "ask the build tool").

### 2.5 Runtime tracing (`strand trace`)

Wraps a command (`strand trace ./proj -- pytest`) with a Python import
hook that records every module actually imported at runtime, then merges
those as `traced` edges - observed truth about dynamic imports.
`832d80d` "close remaining visibility gaps".

### 2.6 Edge confidence (`EdgeKind`)

Every edge carries a `u8` tag recording *how we know*:

```
Heuristic=0 < Traced=1 < Declared=2 < Resolved=3 < Static=4
```

- `static` - directly parsed syntax (import/use/mod/literal require)
- `resolved` - literal-derived: const-prop imports, glob expansions,
  bundler stats, lockfile-resolved versions
- `declared` - config/comment declarations: `strand: depends-on`,
  entry points, `pytest_plugins`, `INSTALLED_APPS`, conftest, lockfile
  manifests, user `add_edge`
- `traced` - runtime-observed via `strand trace`
- `heuristic` - inferred: Rust parent module from file layout

`--min-confidence <level>` on any traversal command filters edges below
the threshold - "show me only what a human declared" or "only literal
imports". Files written before kinds existed read every edge as
`Static` (the most permissive assumption - old graphs keep working).

*Bug/tradeoff*: `becb745` introduced the taxonomy. The subtle part is
merge semantics - when duplicate edges disagree, **max confidence
wins** (`builder.rs:290` `last.3 = last.3.max(k)`), because "we proved it
statically" should beat "we guessed it". And `298400d` fixed weighted
shortest paths ignoring the filter - confidence had to be honored in
Dijkstra too, not just BFS.

---

## 3. From EdgeList to `.strand` (`GraphBuilder::encode`)

`builder.rs` is ~550 lines and does everything in memory, then one
atomic write:

1. **Name set**: union of edge endpoints + `extra_nodes` + kinded nodes
   + interned arena names -> `BTreeSet` -> sorted `Vec<&str>` -> id =
   index (§1d).
2. **Resolve + sort**: every edge becomes `(src_id, dst_id, weight,
   kind)`, sorted by `(src,dst)`; duplicates merge weight (`Sum` or
   `Max`) and kind (max confidence).
3. **Dual CSR**: `build_csr` runs twice - once on edges, once on the
   reversed edge list - producing `(offsets, targets, weights, kinds)`
   for both directions. Offsets are `u64` prefix sums; targets `u32`;
   weights `f32` (only emitted when `weighted` flag set); kinds `u8`
   (only emitted when any edge is non-`Static`).
4. **Names**: concatenated UTF-8 blob + `u64` offsets; `name_index` is
   the identity permutation.
5. **`node_meta`**: interned kind strings + per-node kind ids + the two
   edge-kind tables (fwd CSR order, then rev CSR order) + optional
   warnings blob.
6. **Layout + checksum**: `format::layout` computes all 10 section
   offsets deterministically (8-byte aligned, saturating arithmetic so
   hostile `n_nodes`/`n_edges` can't wrap lengths small enough to pass
   bounds checks); body assembled; `xxh64(body)` into the header;
   header + body = file bytes.
7. **Publish**: write `<path>.tmp`, `sync_all()`, `rename` - atomic, so
   a crash never leaves a torn `.strand` at the final path.

### Bugs and subtleties captured in this file

- **Warnings-blob sentinel bug** (`builder.rs:322-334`): when a graph
  has warnings but no kinds/edge-kinds, `encode_meta` returns the
  "empty" encoding - which is *exactly* `payload_len = 0` as 8 bytes.
  Appending the warnings blob after that made the section longer than
  8 bytes, and old readers slice `payload_len` (=0) so they'd be fine -
  BUT the sentinel only works "while the section is exactly 8 bytes".
  With warnings appended, readers that *do* parse meta would see
  `payload_len=0` followed by warning bytes - fine - except the code
  comment says the sentinel `payload_len=8`... the actual fix: rewrite
  the sentinel to a real `payload_len=0` encoding before appending, so
  no reader can mistake the warnings header for kind data. Lesson:
  **length-prefixed sections need their emptiness sentinel to stay
  valid at every possible total length**.
- **Self-loops** (§1a): lockfile parsers emit `(pkg,pkg)` node
  declarations; `fill_builder` must strip them or `cycles` reports every
  package as a cycle.
- **`name_index` is written even though it's always identity** - format
  stability beats saving `n*4` bytes; if a future format allows
  non-sorted names, the section is already there.
- **Old-reader/new-file compat in both directions**: edge-kind tables
  are omitted entirely for all-`Static` graphs (files stay
  byte-identical to pre-kinds format); unknown kind tags read as
  `Static`; warnings live *outside* `payload_len` so pre-warnings
  readers slice exactly the payload and never see them.

---

## 4. Reading: `Graph::open` and the mmap

`graph.rs` + `mmap.rs` + `format.rs`. The read path is the performance
core of Strand:

1. `File::open` + `memmap2::Mmap` read-only. **The only `unsafe` in
   strand-core is the mmap itself.**
2. `decode_header`: magic `STRAND\0\1`, version==1, reserved bytes zero.
3. **Three-pass layout validation**: compute layout assuming
   `name_bytes_len=0` -> read `name_offsets[n]` to get the real blob
   length -> recompute with `node_meta` = "rest of file" -> verify
   every section fits in the file AND every stored offset equals the
   computed deterministic offset. A hand-crafted file can't smuggle
   sections past the layout.
4. **xxh64 over all post-header bytes** - full-file integrity, ~0.5s on
   a 790MB file warm.
5. `parse_meta`: kind table + edge-kind table offsets + warnings blob,
   all bounds-checked.
6. Cast section bytes to typed slices via `bytemuck::try_cast_slice` -
   validated once, then `out_targets(id)` etc. are pure slice indexing:
   `targets[offsets[i]..offsets[i+1]]`. No deserialization, ever.

`node_id(name)` = binary search over the sorted name blob.
`node_name(id)` = slice the blob at `name_offsets[id]..[id+1]` - a
`&str` borrowed from the mmap, zero copy.

**Tradeoff**: open pays O(file size) for the checksum and validation -
~0.5s warm on 790MB/50M edges - in exchange for queries that never
touch a parser or allocator. The mmap means untouched pages never even
load into RAM; a `deps` query on one node reads maybe 3 pages.

**Windows gotcha** (seen in `watch_rebuild`'s comment): an open mmap
*locks the file* - you cannot rewrite a `.strand` while a `Graph` holds
it. `watch` writes to a temp path and drops the old `Graph` first.

---

## 5. The `.strandb` store (`strand-store`)

For graphs that *change*, immutable `.strand` files are wrong - you
can't append to a checksummed mmap'd file. The store is a directory:

```
my.strandb/
  lock                  fd-lock: exclusive=writer, shared=readers
  manifest.json         {version, epoch, base, wal} via tmp+rename
  base-<epoch>.strand   immutable CSR base
  wal-<epoch>.log       append-only committed transactions
```

- **WriteTx**: stage `AddEdge`/`RemoveEdge`/`AddNode`/`RemoveNode`/
  `AddEdgeW` ops (name-based, not id-based - see below), `commit()`
  appends one WAL record `[u32 len][u32 crc32][payload]`, fsyncs
  (optional via `Options::fsync_on_commit`), applies to the in-memory
  delta. Atomic commit unit = one record.
- **Crash recovery**: replay stops at the first bad length/crc/undecodable
  record - torn tail writes from a crash are absorbed, committed prefix
  survives. Tests: `wal_torn_tail_recovers_prefix`,
  `mid_log_corruption_is_an_error`, `crash_consistency_*`.
- **Reads**: `View` merges base `Graph` + delta on the fly. Delta edges
  report kind `Declared` (a user-written edge IS a declaration);
  base edges keep their file tag. Merge cost is proportional to
  delta-touched nodes, not graph size (~10-20% over pure CSR when
  delta is empty, per the store bench).
- **Compaction**: merge base+delta -> new `base-<epoch+1>.strand`, bump
  epoch, GC stale files lazily (can't delete a file a live snapshot
  still has mmap'd). Auto-compaction on a delta-size threshold bounds
  delta RAM (`b1cc67c`, `85481bf` "make_mut deltas, ratio threshold,
  safer auto-compact").
- **Node tombstoning**: `RemoveNode` retires the node *id* forever;
  re-adding the same name mints a NEW id. Edges to the old id never
  resurrect. Readers resolve name -> newest live id. This is the
  "generational" answer to "what does remove+add mean" - chosen over
  id-reuse because stale edges pointing at a recycled id would
  silently corrupt the graph.
- **Why name-based WAL ops**: ids are assigned at base-build time and
  shift on compaction; names are the only identity stable across
  epochs. Ops resolve names->ids at apply time against base+delta.

---

## 6. How each command works mechanically

All commands follow the same skeleton in `main.rs`: parse args (clap
derive structs, ~60 flags total) -> `open_graph`/`scan_project` -> run
`algo::*` against a `GraphView` (either `Graph` or `ConfidenceView` or
the store `View`) -> format text or `--json` -> `Err(Usage)` maps to
exit code 1 in `main`.

`ConfidenceView` (`core/view.rs`) is the key abstraction: it wraps any
`GraphView` and filters edges by kind-tag >= threshold, so EVERY
algorithm automatically respects `--min-confidence` without knowing
kinds exist.

- **`build`**: `parse` each input (`detect_format`) -> `EdgeList`s ->
  `fill_builder` (self-loops -> `add_node`, weights/kinds preserved) ->
  `build` (encode + atomic write). Multiple inputs merge into one
  builder.
- **`scan`**: `scan_project(root, langs)` -> `ScanOutput` -> nodes via
  `add_node`, warnings via `add_warning`, edges via `fill_builder` ->
  `build`. `--import` files go through the same `parse`/`fill_builder`
  path as `build` inputs.
- **`trace`**: `scan_project` + run user command under the Python
  import-hook tracer -> merge observed imports as `traced` edges.
- **`deep`**: `scan_project_with_py` (reuses Python trees) ->
  `ipa::parse_all_sources` -> `callgraph::build` -> per-language solvers
  (`solver_py/js/go/rs`) -> optional taint/null/leak `--analyze` over
  TOML models -> findings printed sorted by file/line; `-o` writes a
  `.strand` like `scan` does. Perf history: `0257875` "parser reuse,
  gated queries, IPA prefilters" and `becdabb` "skip deep-scan
  teardown: exit after output instead of freeing GBs" - the deep scan
  on large repos allocates enough that orderly teardown was measurably
  slow, so it just exits.
- **`info`/`nodes`**: header stats / iterate `0..n_nodes` +
  `node_name`. (`5a02e13` fixed `nodes` cmd output.)
- **`deps`**: `node_id(name)` -> `algo::bfs(view, &[id], Dir::Out,
  depth)` -> filter `!= UNVISITED && != 0` -> sort by (depth, name).
- **`impact`**: seeds -> `bfs(Dir::In)` ("who depends on me") ->
  affected set. `--git-diff` runs `git diff --name-only <ref>` in
  `--git-dir`, maps changed paths to nodes by exact path ->
  package/dir-name segment -> path suffix (first match wins -
  heuristic, documented). `--max-impact` returns `Err(Usage)` -> exit 1
  *after* printing, so CI logs keep the report.
- **`why`**: `shortest_path` (BFS) or `k_shortest_paths` /
  `paths_within_depth` for `--all-paths`; `--weighted` swaps to
  Dijkstra (`shortest_path_weighted*`). `93b6cf5` added
  `--all-paths --max-depth` for non-shortest chains; `07e7cbc` added
  weighted why.
- **`cycles`**: iterative Tarjan `strongly_connected`, report
  components with >1 node (or self-loops, though `fill_builder`
  strips those).
- **`top`**: `--by in-degree|out-degree|pagerank|impact`. Impact uses
  `impact_sizes_auto`: SCC-condensation DAG + bitset ancestor sets
  (`O(E*C/64)`, ~256MB blocked) when affordable; landmark-sampling
  approximation (`impact_sizes_approx`, `--samples`, auto ~2G edge
  visits) or exact per-node BFS (`--exact`) otherwise. `634797e`
  introduced the approx path for huge mostly-acyclic graphs where the
  condensation bitset matrix would explode; `9a8b3e0` added the exact
  top-rerank so approx-ranked heads get rescored precisely; `c9cedb6`
  "clamp approx estimates" fixed approx counts overshooting n_nodes.
- **`order`**: topological sort over the condensation DAG + critical
  path (longest chain).
- **`roots`/`leaves`**: `in_degree==0` / `out_degree==0`.
- **`common`**: `deps` = intersection of forward reachable sets,
  `impact` = intersection of reverse reachable sets (`sets.rs`).
- **`diff`**: the only command comparing TWO graphs. `graph_snapshot`
  reduces each graph to `(BTreeSet<name>, BTreeSet<(src_name,dst_name)>)`
  - pure set algebra on **names**, so graphs built at different times
  with different internal id assignments still diff correctly. Then
  `--fail-on-added-impact` (added in `0168e17`) maps the added names
  back to ids **in the new graph** and runs `bfs(Dir::In)` for the
  blast radius - names for comparison, ids for traversal, `node_id`
  bridging the two.
- **`check`**: `strand.rules` patterns (`forbid a -> b`, substring +
  `*`/`?` globs) matched against edge name pairs; violations exit 1 and
  `--max-chains` resolves a target node + dependency chains showing how
  the forbidden edge arose (`d67318f`, unit-tested in `6f0656d`).
- **`export`**: DOT or Mermaid for `--impact` subgraphs or `--why`
  paths (`3138101`), `--max-edges` capped.
- **`watch`**: polling loop (`--interval-ms`, default 700ms debounced)
  over `watch_signature` (rel_path -> (len, mtime) for every file,
  honoring `SKIP_DIRS`), `watch_rebuild` re-scans + re-encodes to a temp
  `.strand` + reopens, `watch_report` diffs node/edge name-sets and
  BFS's blast radius per changed file (capped 200 files / top-8 print).
  Polling chosen over fsnotify: zero new deps, debounced, and the
  signature map doubles as the change detector.
- **`monorepo`**: `monorepo.rs` detects packages by manifest
  (`package.json`/`Cargo.toml`/`pyproject.toml`/`go.mod` dirs, nested
  packages owned by nearest ancestor), runs ONE `scan_project` pass,
  then partitions the merged `EdgeList`: repo paths (checked via
  `root.join(node).is_file()`) have exactly one owner - longest
  `rel_dir` prefix - while non-path nodes (`name@version` lockfile
  entries, synthetic `gopkg:`/`native:`/`jpkg:`) fan out to every
  package that declares the name, falling back to the root package.
  The root `monorepo.strand` graph's `pkg -> pkg` edges merge
  cross-package source edges with manifest-declared deps, matched
  ecosystem-aware (npm `file:`/`workspace:`/`npm:` aliases, cargo
  `path`/`workspace = true` rebased to repo root via a `PathFromRoot`
  spec, PEP 508 `name @ file:` refs, go `replace => ../local`).
- **`lsp`**: `lsp.rs` is a stdio JSON-RPC server (hand-rolled
  `Content-Length` framing - no lsp-types dep). `didSave` ->
  `scan_project` -> temp `.strand` -> `bfs(Dir::In)` on the saved
  file's node -> `publishDiagnostics` with the blast radius, republished
  only when the message changes. Save-only sync; all logs go to stderr
  so stdout stays protocol-clean.

---

## 7. Bugs we actually hit (by commit)

Condensed from git history - each is a real bug that shipped or was
caught in review/dogfooding:

| Commit | Bug | Lesson |
|---|---|---|
| `7331f45` | CSV header row parsed as an edge; multiline imports missed; diff output wrong | dogfooding strand on itself found all three |
| `5a02e13` | Python package roots resolved wrong; npm duplicate versions collapsed nodes; `nodes` cmd broken | versioned `name@ver` nodes + package-root rules |
| `c9cedb6` | approx impact estimates could exceed n_nodes; release workflow used wrong package name | clamp estimates; release parity job exists because of this class of bug |
| `938a4f3` | param-position bugs in deep solvers (args bound to wrong params) | solver fact extraction needed position-aware binding |
| `6b9b65a` / `5c54a14` / `ec31459` | `f().m()` receiver type, container element-type seeds, `new_expression` call nodes missed in JS facts | deep analysis needed several receiver-shape fixes |
| `75d1b3c` | SIGPIPE panic when piping `strand` output to `head` | Rust prints to closed pipe = panic; handled |
| `5e08aad` | macOS release smoke failed: archive listing must be single-line for bash `for` | shell quoting in CI is a bug farm |
| `d1ce6b7` | `strand-gui.bat`: paren in echo text closed `if` block early | batch files are landmines |
| `d544bb3` | `cargo audit` + `cargo deny` CI job failed | supply-chain scanning added `bc1d29b` after |
| `0c1dd5f` | `bun.lockb` is binary, not JSONC; deno.lock had no real edges; gradle module cache edges missing | each format's quirks demanded a real parser |
| `becdabb` | deep scan teardown freed GBs slowly | `std::process::exit` after output on huge analyses |
| `298400d` | `--min-confidence` ignored by weighted shortest paths | new filters must be audited against EVERY traversal, not just BFS |
| builder meta | warnings blob broke the empty-payload sentinel (§3) | length-prefixed formats: sentinel validity at all lengths |
| store | WAL torn-tail/mid-log corruption, compaction GC of mmap'd files, Windows file locking | durability tests + lazy GC + drop-mmap-before-rewrite discipline |

The pattern across all of them: **dogfooding** (`strand scan .` on the
repo itself, now a CI job) and **property tests** (`impact_sizes` vs
brute-force BFS, store model-based random ops) catch what unit tests
miss.

---

## 8. Tradeoffs we chose (and the alternatives we rejected)

1. **mmap + validate-once vs deserialize-on-open**: chose zero-copy CSR
   slices. Cost: open is O(file size) for checksum+validation (~0.5s/790MB).
   Rejected: per-query deserialization (petgraph-style) - pays parse cost
   every run and needs RAM proportional to graph size.
2. **Dual CSR (fwd+rev) vs single direction**: ~8 bytes/edge extra buys
   O(1) "dependents of X" - the impact direction is the product's whole
   point, so it's not optional.
3. **Name-sorted ids vs insertion/hashed ids**: determinism + binary-
   search lookup + byte-identical rebuilds. Cost: ids are meaningless
   semantically; rename = new node (which is arguably correct anyway).
4. **Edge kinds as optional u8 tables**: omitted when all-`Static` so old
   files stay byte-identical and old readers unaffected; unknown tags
   degrade to `Static`. Cost: `node_meta` parsing has three generations
   of compat to maintain (pre-kinds, kinds, kinds+warnings).
5. **Warnings inside the file vs stderr-only**: persisted in `node_meta`
   so `info`/GUI/CI can surface "edges may be incomplete" without
   rescanning. Cost: the sentinel bug above; mitigated by keeping the
   blob outside `payload_len`.
6. **Immutable `.strand` + `.strandb` store vs mutable graph**: files
   stay checksum-able and mmap-safe; mutation lives in WAL+delta with
   snapshot isolation. Cost: two formats, merge-on-read complexity,
   tombstoned ids. Rejected: in-place mutation - loses atomicity,
   determinism, and mmap safety.
7. **Name-based diff vs id-based**: `diff` compares name sets because
   two graphs built at different times assign different ids to the same
   logical node. Cost: O(names) string sets - fine at Strand's scale.
8. **Three-tier impact ranking (exact bitset / landmark approx / per-node
   BFS)**: exact is `O(E*C/64)` which explodes on huge DAGs; approx is
   ~2G-edge-visit landmark sampling; `--exact`/`--approx`/`--samples`
   are escape hatches. Chosen over "always exact" (too slow on npm-scale
   graphs) and "always approx" (wrong answers on small graphs where exact
   is free).
9. **Polling `watch` vs fsnotify**: zero dependencies, debounce is
   trivial, signature map doubles as change detector. Cost: up to
   `interval_ms` latency and a full directory stat per poll - acceptable
   for a dev-loop tool.
10. **tree-sitter for py/js/ts/java, `syn` for Rust, line scanner for
    Go**: real parsers over regex/text matching after early scanner
    bugs. `syn` for Rust because Rust's `use`/`mod`/`#[path]` semantics
    need real AST; tree-sitter for the rest because error recovery on
    half-written files matters while coding. Go stayed a line scanner -
    its import surface is one `import` block per file, not worth a
    grammar. Cost: two parser ecosystems, tree-sitter FFI.
11. **Warnings for unresolvable dynamic imports vs fake edges**: a
    `import("./" + name)` we can't resolve becomes a warning, not a
    guessed edge - false edges corrupt blast-radius answers worse than
    admitted gaps.
12. **GUI on egui Painter (CPU tessellation) vs custom GPU renderer**:
    ships fast, one immediate-mode codebase, LOD caps keep it usable to
    300k edges. Cost: CPU-bound frames; wgpu migration is the documented
    future path.
13. **Single-threaded deterministic force layout vs parallel**: layout
    runs on a worker thread (UI stays responsive) but is deliberately
    single-threaded + RNG-free so the same graph always lays out
    identically - reproducibility beats speed for a dev tool.
14. **`strand deep` exits via process exit on huge analyses**: freeing
    GBs of solver state was measurably slow; correctness unaffected.
    Ugly but honest - documented in `becdabb`.

---

## 9. Reading order for a newcomer

1. `docs/FORMAT.md` - what the file IS (skim the header/sections tables).
2. `crates/strand-core/src/builder.rs` `encode()` - how names become a
   file (§3 above mirrors it).
3. `crates/strand-core/src/graph.rs` `open()` + one accessor - how the
   file becomes queries.
4. `crates/strand-core/src/algo/bfs.rs` + `algo/mod.rs` `impact_sizes*`
   - the two algorithms everything else reuses.
5. `crates/strand-import/src/lib.rs` `detect_format`/`fill_builder` -
   the EdgeList contract.
6. `crates/strand-import/src/scan.rs` top matter + one language impl -
   how source becomes edges.
7. `crates/strand-cli/src/main.rs` `cmd_scan` -> `cmd_diff` - commands
   are thin: parse -> algo -> print.
8. `crates/strand-store/src/lib.rs` + `wal.rs` - only if you care about
   mutation.

Everything else (GUI, deep analysis, lockfile breadth) is the same
pattern applied to a bigger input surface.
