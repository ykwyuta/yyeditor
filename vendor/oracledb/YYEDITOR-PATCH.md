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

- `src/ora_type/timestamp.rs`: return `TIMESTAMP WITH TIME ZONE` in its own offset
  (the release combines the UTC clock time with the offset), return a value with a named
  region as UTC instead of panicking, and format negative minute offsets.

`Cargo.toml.orig` records the unmodified published source manifest. This is a local
source patch, not a published upstream release. Both yysheet
(`crates/yy-db`) and yydbmanager (`yy-db-core`) use this directory.
