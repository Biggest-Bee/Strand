# Security Policy

## Supported versions

Strand is pre-1.0. Only the latest release on
[crates.io](https://crates.io/crates/strand-cli) and the current `main`
branch receive security fixes.

| Version | Supported |
|---|---|
| latest release (v2026-11-28.1+) | yes |
| older releases | no |

## Reporting a vulnerability

Please do **not** open a public issue for security vulnerabilities.

Report privately via [GitHub Security Advisories](https://github.com/Biggest-Bee/Strand/security/advisories/new)
on this repository. Include:

- A description of the vulnerability and its impact
- Steps to reproduce or a proof of concept
- Affected versions, if known

You can expect an acknowledgment within a few days. If the report is
accepted, a fix and credit (unless you prefer to stay anonymous) will be
published in the release notes once a patched version ships.

## Scope

In scope:

- Memory-safety or correctness bugs in the `.strand` parser that could
  crash or corrupt data on untrusted input files
- Path traversal or arbitrary file access during `strand scan` /
  `strand import` of untrusted projects
- Secrets or credentials exposed in logs, `.strand` files, or scan output
- Supply-chain issues in published crates (malicious or vulnerable deps)

Out of scope:

- Findings inside scanned third-party code (Strand reports them; they
  belong to those projects)
- Theoretical issues requiring local code execution already
- Missing best-practice hardening with no concrete exploit path
