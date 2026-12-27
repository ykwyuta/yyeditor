# yydbmanager の Oracle・Db2 の TLS を RustCrypto にした確認（2026-12-27）

## 変えたこと

- Oracle（oracledb 26.0.0-beta.4）と Db2（rust-db2-driver `14999cd9`）を、TLS に `vendor/rustls-rustcrypto` を使う写しにした。
  通常の依存とビルド依存から、aws-lc-sys・aws-lc-rs・ring・cmake がなくなった（Windows・Linux）。
- PostgreSQL・MySQL・SQL Server の TLS は native-tls のまま。Windows は OS の Schannel、Linux は OpenSSL を使う。
- SQLite と DuckDB の本体は、これまでどおり C・C++。

## 確かめたこと（Windows、Rust 1.99）

- 手元の TLS のサーバーに、Db2 は `ca_file`、Oracle はウォレットの CA でつなぎ、RSA・P-256・P-384 の証明書で暗号の通信が始まること。
  CA を渡さなければ、名前と合い言葉を送る前に止まること（`tests/db2_transport.rs`）。
- コンテナの SQL Server 2022 と Oracle Database Free で、`docker_live` の試験（型・取り込み・書き出し・実行計画）。どちらも TLS なしの接続。

- Oracle の `TIMESTAMP WITH LOCAL TIME ZONE`: データベースの時間帯の時刻を、協定世界時として表示していたのを直した。データベースの時間帯を
  `+05:00` にしたコンテナで、正しい時点（PC の時間帯の時刻と時差）になることを `docker_live` の試験に足して確かめた。

- コンテナの MySQL 8.4 と Db2 12.1 で `docker_live` の試験。どちらも TLS なしの接続。Db2 は、列の名前・漢字の型・CLOB・BLOB・XML を
  読めるようにドライバーの写しを直し、その確かめを試験に足した。

## 確かめていないこと

- 本物の Db2 と、本物の Oracle への TLS の接続（Db2 のコンテナは、鍵を作る道具に足りない部品があり、TLS を有効にできなかった）。Linux での試験。
