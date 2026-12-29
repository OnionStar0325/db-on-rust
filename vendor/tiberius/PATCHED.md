# tiberius 0.12.3 (patched: exact MONEY)

This is crates.io `tiberius` 0.12.3 with one change, so the app can show and
edit SQL Server `MONEY` and `SMALLMONEY` values with every digit they hold.

- `src/tds/codec/column_data/money.rs`: the value is returned as
  `ColumnData::Numeric` with scale 4. SQL Server sends an integer that counts
  1/10000; the published crate divides it as `f64`, so amounts from about
  549,755,813,888 can lose their last digits before the app sees them
  (922337203685477.5807 arrives as 922337203685477.6).
- Consequence for callers: read a `MONEY` column as `tiberius::numeric::Numeric`,
  no longer as `f64`.
- Everything else, including `Cargo.toml` and both license files, is the
  published crate byte for byte (sha256 of the `.crate` file:
  a1446cb4198848d1562301a3340424b4f425ef79f35ef9ee034769a9dd92c10d).
  The keys under `docker/certs` are upstream's public test certificates; the
  app does not use them.
- Wired in with `[patch.crates-io]` in the workspace `Cargo.toml`.
- License: MIT / Apache-2.0 (`LICENSE-MIT.txt`, `LICENSE-APACHE.txt`).

tiberius 0.13.0 (2026-09-24) still converts `MONEY` to `f64`, so upgrading does
not replace this copy. Remove it when a published release returns `MONEY`
without going through `f64`, or when the app stops using tiberius.

To upgrade: copy the new release here, apply the change above if it is still
needed, then run `cargo test -p db-drivers --test mssql_money_test`. That test
needs no server and fails when the change is missing.
