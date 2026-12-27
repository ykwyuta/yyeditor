# yyeditor's rust-db2-driver source patch

This directory contains https://github.com/ykwyuta/rust-db2-driver at commit
`14999cd983a666b209f0446b398005b141bebb08`. License: MIT; `LICENSE` and `NOTICE.md`
are retained.

Local changes (2026-12-27):

- `Cargo.toml`: `rustls` without its `ring` feature, and the `vendor/rustls-rustcrypto`
  provider as a path dependency. The development dependencies, tests and examples are
  not included.
- `src/client.rs` (`connect_tls`) and the example in `README.md`: use the RustCrypto
  provider.
- `src/sql.rs`, `src/ddm.rs` and `README.md`: return column names (TYPSQLDA, SQLDARD); read
  GRAPHIC, VARGRAPHIC, CLOB, DBCLOB, BLOB and XML columns (RTNEXTDTA, EXTDTA); decode each
  query block once instead of from the first row again. Offer these to the driver itself.

`Cargo.toml.orig` records the unmodified manifest. Once the driver itself lets the
caller choose the TLS provider without `ring`, return to a dependency pinned by a full
commit SHA and remove this directory.
