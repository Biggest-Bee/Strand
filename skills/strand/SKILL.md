---
name: strand
description: Map a codebase's dependency graph and answer impact questions. Use when asked what depends on a file or module, what would break if something changes, why two modules are connected, or for taint/security findings. Runs fully offline via the `strand` CLI.
---

# Strand

Strand is a deterministic, offline static-analysis toolkit. It scans a
project into a compact `.strand` graph file, then answers structural
questions about it. No LLM, no API keys, no network access.

## Install

```bash
cargo install strand-cli        # the `strand` CLI
cargo install strand-gui        # optional desktop GUI
```

Prebuilt binaries for Windows, Linux, and macOS are on the
[releases page](https://github.com/Biggest-Bee/Strand/releases).

## Quickstart

```bash
strand scan . -o repo.strand    # build the graph (Rust, Python, JS/TS, Go)
strand info repo.strand         # stats + any scan warnings
strand nodes repo.strand        # list every node
```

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
`impact` to seed from changed files, `--min-confidence static|resolved|
declared|traced|heuristic` to filter edge trust levels.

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
- **Treat results as incomplete when warnings exist** - say so when
  reporting findings rather than presenting them as exhaustive.

## Supported clients

Any agent or tool that can run shell commands can use Strand: the CLI is
the integration surface, `--json` output is the machine interface, and
`strand-gui` provides a visual browser for human review.
