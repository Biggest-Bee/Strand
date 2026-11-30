---
name: strand
description: Map a codebase's dependency graph and answer impact questions. Use when asked what depends on a file or module, what would break if something changes, why two modules are connected, or for taint/security findings from `strand deep`. Runs fully offline via the `strand` CLI. Do not use for questions about a single file where grep is enough.
---

# Strand

Strand is a deterministic, offline static-analysis toolkit. It scans a
project into a compact `.strand` graph file, then answers structural
questions about it. No LLM, no API keys, no network access.

## Install

```bash
cargo install strand-cli        # installs the `strand` binary
cargo install strand-gui        # optional desktop GUI
```

Prebuilt binaries for Windows, Linux, and macOS are on the
[releases page](https://github.com/Biggest-Bee/Strand/releases).

If `strand` is not on PATH after install, check `~/.cargo/bin`. If it
is not installed at all, tell the user and offer the install command -
do not guess at graph contents.

## Quickstart

```bash
strand scan . -o repo.strand    # build the graph (Rust, Python, JS/TS, Go)
strand info repo.strand         # stats + any scan warnings
strand nodes repo.strand        # list every node
```

The `.strand` file is a **snapshot**. Re-run `strand scan` after code
changes before querying again, and add `*.strand` to `.gitignore`.

Use `strand scan` by default. Run `strand deep` only for security or
bug review - it is slower, and on very large repos ask the user first.

## Node names

Nodes are identified by their exact string form - for scanned projects
that is the root-relative path with forward slashes (`src/parser.rs`,
`pkg/module.py`). Lockfile-imported graphs also contain package nodes.

Always find the exact name first:

```bash
strand nodes repo.strand | grep -i auth
```

Pass names to query commands exactly as printed by `strand nodes`.

## Query commands

All take the `.strand` file first, then arguments. Every query command
supports `--json` for machine-readable output.

| Command | Question it answers |
|---|---|
| `strand impact FILE NODES...` | Everything affected if these nodes change (blast radius) |
| `strand deps FILE NODE` | Direct + transitive dependencies of a node |
| `strand why FILE A B` | Shortest dependency chain between two nodes |
| `strand top FILE --by in-degree\|impact\|pagerank` | Riskiest / most-connected nodes |
| `strand cycles FILE` | Strongly connected components (dependency cycles) |
| `strand order FILE` | Dependencies-first build order + critical path |
| `strand roots FILE` / `strand leaves FILE` | Entry points / leaf libraries |
| `strand common FILE deps\|impact A B` | What two nodes share |
| `strand diff OLD.strand NEW.strand` | Graph changes between two scans |
| `strand check FILE` | Enforce architecture rules from `strand.rules` |

Useful flags: `--depth N` to bound traversal, `--git-diff REF` on
`impact` to seed from files changed vs a git ref, `--min-confidence`
to filter edge trust (below).

### Example

```bash
$ strand impact repo.strand src/app.py --json
{
  "by_depth": { "1": ["src/run.py"] },
  "direct": 1,
  "seeds": ["src/app.py"],
  "total_affected": 1,
  "transitive": 0
}
```

## Edge confidence

Every edge carries a provenance tag, most to least trusted:

- `static` - parsed directly from syntax (import, use, require)
- `resolved` - literal-derived resolutions (const-prop, globs, entry points)
- `declared` - explicit human declarations (`depends-on` comments, config)
- `traced` - runtime-observed via `strand trace`
- `heuristic` - inferred (e.g. Rust parent modules from file layout)

`--min-confidence static|resolved|declared|traced|heuristic` hides edges
below the threshold from traversal commands - use it when you need to
review only directly-parsed edges or only human-declared ones.

## Deep analysis

```bash
strand deep . -o repo.strand --analyze
```

Adds interprocedural callgraph resolution plus taint, null, and leak
findings for Python, JS/TS, Go, and Rust. Slower than `scan`; use for
security or bug review.

## Reading warnings

Scans report what they could not resolve (dynamic imports, parse errors,
dependency gaps) as warnings stored inside the `.strand` file.

- `strand info FILE` lists them; every other command prints a stderr
  notice like `graph has N scan warning(s)`.
- **Quote the warning count in your final answer** and treat results as
  incomplete when warnings exist - say so explicitly rather than
  presenting findings as exhaustive.

## How agents use it

Strand is invoked entirely through shell commands; `--json` output is
the machine interface. It works with any agent that can run a terminal
(Claude Code, Codex, Cursor, Gemini CLI, etc.). An MCP server wrapper
may come later.

If the user wants to see results visually (a graph canvas, hop rings,
clickable reports) rather than as text, hand off to the `strand-gui`
skill - it covers preparing the `.strand` file and launching the
desktop app.
