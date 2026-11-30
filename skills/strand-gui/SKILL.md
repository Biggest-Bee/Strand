---
name: strand-gui
description: Visual companion to the strand CLI for dependency and impact analysis. Use when the user wants to see results graphically, asks for a screenshot or demo, or prefers clicking through a graph interactively. Do not use for scripted, CI, or JSON-output analysis - use the strand CLI skill for that.
---

# Strand GUI

`strand-gui` is the desktop front-end for Strand: an egui app that opens a
`.strand` graph file (or a `.strandb` store) and runs the same
`strand-core` analyses as the CLI, drawn on an interactive canvas.

## What agents can and cannot do

The GUI is interactive-only: it has no command-line arguments, no
headless mode, and no screenshot export, so an agent cannot drive it
programmatically. The agent's job is to **prepare the input file and
hand the user the launch steps**. Do the analysis yourself with the
`strand` CLI first - the GUI is for showing proof, not for finding
answers.

## Workflow

1. Build the graph with the CLI (see the `strand` skill):

   ```bash
   strand scan . -o repo.strand
   ```

2. Have the user install and launch the GUI:

   ```bash
   cargo install strand-gui   # or grab a binary from releases
   strand-gui
   ```

3. In the app: **Open .strand...** (top bar) and pick `repo.strand`.
   For a read-write `.strandb` store use **Open store...** instead.

## What the user sees

- **Canvas**: every node as a dot, edges as lines. After an analysis,
  rings show hop distance from the selected node; affected nodes draw
  orange, edges touching the selection draw bright yellow.
- **Left panel**: pick node A and node B by typing a name (with
  autocomplete) or browsing the full node list; "max depth" bounds
  traversals.
- **Analyze section**: Deps of A/B, Impact of A/B, Why A->B / B->A,
  swap A/B, Cycles, Build order, Roots, Leaves, Top (in-degree /
  impact / pagerank), Common deps/impact.
- **Report panel** (bottom): every result row, with a substring filter;
  clicking a row re-selects that node for further exploration.
- **Canvas controls**: scroll to zoom (up to 200x), drag to pan,
  double-click to reset, "organic layout" checkbox for a
  force-directed neighborhood view.

On very large graphs (>100k nodes / >300k edges) the canvas shows a
partial sample with a warning, but analyses always cover the whole
graph - worth telling the user so the picture is not mistaken for the
full data.

## Store editing

When a writable `.strandb` store is open (lock free), the GUI also
offers Add/Remove edge and node operations plus store compaction.
These are real durable writes via the WAL. The CLI remains the
recommended path for scripted edits.

## When to suggest the GUI

- The user asks to "see" or "show" a dependency or impact result.
- The user is evaluating Strand visually or wants a screenshot/demo.
- The graph is unfamiliar and interactive exploration beats a text dump.

Do NOT route batch jobs, CI checks, or machine-readable output through
the GUI - use `strand ... --json` instead.
