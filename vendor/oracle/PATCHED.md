# oracle 0.6.3 (patched: read JSON columns)

This is crates.io `oracle` 0.6.3 with one change, so the app can read native
Oracle `JSON` columns (Oracle Database 21c and later).

- `src/sql_type/oracle_type.rs`, `var_create_param`: `OracleType::Json` is
  fetched as text (`DPI_ORACLE_TYPE_LONG_VARCHAR`, `NativeType::Char`). The
  published crate recognizes the type but fails every query that returns it
  with "unsupported Oracle type JSON".
- `Cargo.toml`: the example, test and dev-dependency entries are removed, and
  warnings are hidden as they are for any crates.io dependency.
- Removed from the published crate: `odpi/` (the C code comes from the
  `odpic-sys` crate), `docs/`, `examples/`, `tests/`.
- Wired in with `[patch.crates-io]` in the workspace `Cargo.toml`.
- License: UPL-1.0 / Apache-2.0. `LICENSE.txt` is the published crate's
  `odpi/LICENSE.txt`, which contains both license texts.

Verified with Oracle Instant Client 23.26. Instant Client 19 does not support
the JSON type and still fails with ORA-40569.

To upgrade: copy the new release here, apply the change above if it is still
needed, then run the Oracle live tests
(`cargo test -p db-drivers --features oracle --test oracle_live_test`).
