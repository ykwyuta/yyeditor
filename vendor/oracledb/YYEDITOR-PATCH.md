# yyeditor's oracledb 26.0.0-beta.4 source patch

This directory contains the crates.io release `oracledb 26.0.0-beta.4`, upstream
commit `e2578c8b96ba19d58ad8ebdf28097757cd471d54` (see `.cargo_vcs_info.json`).
Upstream: https://github.com/oracle/rust-oracledb . License: UPL-1.0 OR Apache-2.0;
the original copyright headers, `LICENSE.txt` and `NOTICE.txt` are retained.

Local changes (2026-12-27):

- `Cargo.toml`: `rustls` without its default features (no aws-lc), and the
  `vendor/rustls-rustcrypto` provider as a path dependency. The development
  dependencies, tests, examples and test-schema binaries are not included.
- `src/transport.rs`: build the TLS configuration with the RustCrypto provider, and
  return an error instead of panicking on an invalid TLS server name.

`Cargo.toml.orig` records the unmodified published source manifest. This is a local
source patch, not a published upstream release. yydbmanager uses the published
crate; keep the two versions the same.
