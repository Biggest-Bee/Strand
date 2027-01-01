//! `strand lsp`: a minimal language-server shim over stdio.
//!
//! On `textDocument/didSave` it rescans the workspace, rebuilds the
//! dependency graph in a temp file, and publishes a diagnostic with
//! the saved file's transitive blast radius ("changes here affect N
//! dependents"). All protocol traffic is JSON-RPC framed with
//! `Content-Length` headers; human-readable logs go to stderr, which
//! LSP reserves for exactly that.
//!
//! Deliberately small: initialize/shutdown/exit plus didSave. Other
//! requests get a JSON-RPC `MethodNotFound` so clients degrade
//! gracefully instead of hanging.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use strand_core::algo::{self, Dir};
use strand_core::view::ConfidenceView;
use strand_core::{Error, Graph, GraphBuilder, Result};
use strand_import::scan::{scan_project, Lang};

/// Entry point for `strand lsp`. Blocks on stdin until `exit`.
pub fn run() -> Result<()> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut out = io::stdout().lock();
    let mut root: Option<PathBuf> = None;
    // uri -> last published message; avoids republishing identical
    // diagnostics on every save.
    let mut last: BTreeMap<String, String> = BTreeMap::new();
    let mut exiting = false;

    while !exiting {
        let Some(v) = read_message(&mut input)? else {
            break;
        };
        let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = v.get("id").filter(|i| !i.is_null()).cloned();
        match method {
            "initialize" => {
                root = extract_root(&v["params"]);
                eprintln!(
                    "strand lsp: workspace root = {}",
                    root.as_ref()
                        .map(|r| r.display().to_string())
                        .unwrap_or_else(|| "<none>".into())
                );
                let result = serde_json::json!({
                    "protocolVersion": v["params"]["protocolVersion"]
                        .as_str()
                        .unwrap_or("3.17.0"),
                    "capabilities": {
                        // Save-only sync: we never see edits, only
                        // the moment the file hits disk.
                        "textDocumentSync": {
                            "openClose": false,
                            "save": { "includeText": false }
                        }
                    },
                    "serverInfo": {
                        "name": "strand",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                });
                write_msg(
                    &mut out,
                    &serde_json::json!({
                        "jsonrpc": "2.0", "id": id, "result": result
                    }),
                )?;
            }
            "shutdown" => {
                write_msg(
                    &mut out,
                    &serde_json::json!({"jsonrpc": "2.0", "id": id, "result": null}),
                )?;
            }
            "exit" => exiting = true,
            "textDocument/didSave" => {
                if let Some(uri) = v["params"]["textDocument"]["uri"].as_str() {
                    if let Err(e) = on_save(uri, root.as_deref(), &mut out, &mut last) {
                        eprintln!("strand lsp: didSave failed: {e}");
                    }
                }
            }
            _ => {
                if id.is_some() {
                    write_msg(
                        &mut out,
                        &serde_json::json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": {
                                "code": -32601,
                                "message": format!("method not found: {method}")
                            }
                        }),
                    )?;
                }
                // Notifications we don't handle are silently dropped.
            }
        }
    }
    Ok(())
}

/// Read one `Content-Length`-framed JSON-RPC message. `Ok(None)` on
/// clean EOF.
fn read_message(input: &mut dyn BufRead) -> Result<Option<serde_json::Value>> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        let n = input.read_line(&mut line)?;
        if n == 0 {
            return Ok(None); // EOF before any header
        }
        let line = line.trim_end();
        if line.is_empty() {
            break; // blank line ends the header block
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            content_length = v.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = content_length else {
        return Err(Error::Usage("lsp: message with no Content-Length".into()));
    };
    let mut buf = vec![0u8; len];
    input.read_exact(&mut buf)?;
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|e| Error::Usage(format!("lsp: bad JSON-RPC message: {e}")))
}

fn write_msg(out: &mut impl Write, v: &serde_json::Value) -> Result<()> {
    let body = serde_json::to_vec(v).map_err(|e| Error::Usage(format!("lsp: serialize: {e}")))?;
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(&body)?;
    out.flush()?;
    Ok(())
}

/// Workspace root from `initialize` params: prefer `rootUri`, fall
/// back to the first `workspaceFolders` entry.
fn extract_root(params: &serde_json::Value) -> Option<PathBuf> {
    if let Some(uri) = params["rootUri"].as_str() {
        if let Some(p) = uri_to_path(uri) {
            return Some(p);
        }
    }
    params["workspaceFolders"]
        .as_array()
        .and_then(|f| f.first())
        .and_then(|f| f["uri"].as_str())
        .and_then(uri_to_path)
}

/// `file:///C:/x/y` (or `file:///x/y`) -> local path, percent-decoded.
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    // file://host/path -> treat host as part of path only for
    // localhost/empty; other hosts we can't map, bail.
    let (host, path) = decoded.split_once('/').unwrap_or((decoded.as_str(), ""));
    if !host.is_empty() && host != "localhost" {
        return None;
    }
    let mut p = PathBuf::from(if path.is_empty() { "/" } else { path });
    // Windows: /C:/x -> C:/x
    if let Some(stripped) = p.to_str().and_then(|s| s.strip_prefix('/')) {
        if stripped.len() >= 2 && stripped.as_bytes()[1] == b':' {
            p = PathBuf::from(stripped);
        }
    }
    Some(p)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// didSave handler: rescan the workspace, rebuild the graph in a
/// temp file, and publish the saved file's blast-radius diagnostic.
fn on_save(
    uri: &str,
    root: Option<&Path>,
    out: &mut impl Write,
    last: &mut BTreeMap<String, String>,
) -> Result<()> {
    let Some(root) = root else {
        eprintln!("strand lsp: didSave before initialize root, ignored");
        return Ok(());
    };
    let Some(path) = uri_to_path(uri) else {
        return Ok(());
    };
    let Ok(rel) = path.strip_prefix(root) else {
        return Ok(()); // file outside the workspace
    };
    let rel = rel.to_string_lossy().replace('\\', "/");

    let scan = scan_project(
        root,
        &[Lang::Rust, Lang::Python, Lang::Js, Lang::Go, Lang::Java],
    )?;

    // Build the graph in a temp dir; it must outlive `Graph::open`.
    let dir = tempfile::tempdir()?;
    let gpath = dir.path().join("strand-lsp.strand");
    let mut b = GraphBuilder::new();
    for n in &scan.nodes {
        b.add_node(n.clone());
    }
    strand_import::fill_builder(scan.edges, &mut b)?;
    b.build(&gpath)?;
    let g = Graph::open(&gpath)?;

    // Diagnostic range: whole file, computed from disk (the file was
    // just saved, so disk content is current).
    let (last_line, last_col) = file_extent(&path);
    let range = serde_json::json!({
        "start": {"line": 0, "character": 0},
        "end": {"line": last_line, "character": last_col}
    });

    let (message, severity) = match g.node_id(&rel) {
        Some(id) => {
            let gv = ConfidenceView::new(&g, 0);
            let depths = algo::bfs(&gv, &[id], Dir::In, None);
            let affected = depths
                .iter()
                .filter(|&&d| d != algo::UNVISITED && d != 0)
                .count();
            if affected == 0 {
                (
                    "strand: no dependents - changes here affect nothing in the graph".to_string(),
                    3, // Information
                )
            } else {
                (
                    format!(
                        "strand: {affected} transitive dependent(s) - changes here may break them"
                    ),
                    if affected >= 20 { 2 } else { 3 }, // Warning / Information
                )
            }
        }
        None => (
            "strand: file is not a node in the dependency graph".to_string(),
            3,
        ),
    };

    // Only republish when the message actually changed.
    if last.get(uri) == Some(&message) {
        return Ok(());
    }
    last.insert(uri.to_string(), message.clone());

    let diag = serde_json::json!({
        "range": range,
        "severity": severity,
        "source": "strand",
        "message": message
    });
    write_msg(
        out,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": { "uri": uri, "diagnostics": [diag] }
        }),
    )
}

/// (last line index, last line length) for the diagnostic range.
fn file_extent(path: &Path) -> (u32, u32) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (0, 0);
    };
    // Number of '\n' = index of the final (possibly empty) line.
    let last_line = text.bytes().filter(|&b| b == b'\n').count() as u32;
    let last_len = text.rsplit('\n').next().unwrap_or("").len() as u32;
    (last_line, last_len)
}
