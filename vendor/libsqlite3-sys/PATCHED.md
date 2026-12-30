# libsqlite3-sys 0.31.0 (patched: SQLite3 Multiple Ciphers)

This is crates.io `libsqlite3-sys` 0.31.0 with two changes.

1. The bundled SQLite source `sqlite3/sqlite3.c` is replaced by the SQLite3
   Multiple Ciphers amalgamation, so the app can open encrypted SQLite databases
   (SQLCipher, ChaCha20, AES, RC4, Ascon, AEGIS).
   Without a key it behaves exactly like plain SQLite.
2. `build.rs` turns on two more SQLite options, so every build of the app (dev,
   tests, CI, releases, web and desktop) has the same functions without any
   environment variable. `crates/db-drivers/tests/sqlite_functions_test.rs`
   fails if either is missing.
   - `SQLITE_ENABLE_MATH_FUNCTIONS`: SQRT, POWER, MOD, LN, SIN and so on
   - `SQLITE_ENABLE_PERCENTILE`: MEDIAN, PERCENTILE, PERCENTILE_CONT, PERCENTILE_DISC

Details:

- SQLite3 Multiple Ciphers 2.7.1 (based on SQLite 3.54.1),
  https://github.com/utelle/SQLite3MultipleCiphers (MIT license)
- Source: `sqlite3mc-2.7.1-sqlite-3.54.1-amalgamation.zip`
  (sha256 d6bc59678e015c5ac6d3ec5d7b657c351230b36c8052b185e446c9d52ba01af0)
  - `sqlite3mc_amalgamation.c` -> `sqlite3/sqlite3.c`
  - `sqlite3.h`, `sqlite3ext.h` -> `sqlite3/`
- Unchanged: the rest of `build.rs`, `src/`, the prebuilt bindings
  (`sqlite3/bindgen_bundled_version*.rs`, generated for SQLite 3.48.0; SQLite
  keeps its C API backward compatible, so they are a subset of 3.54.1).
- Removed from the published crate: the `sqlcipher/` source (not used).
- Wired in with `[patch.crates-io]` in the workspace `Cargo.toml`.
- License of the sqlite3mc source: `LICENSE-sqlite3mc` (MIT); libsqlite3-sys: `LICENSE` (MIT).

To upgrade: download a newer amalgamation zip from the releases page, replace
the three files above, keep the two options in `build.rs`, update the version
lines here, then run the SQLite driver tests
(`cargo test -p db-drivers --test sqlite_cipher_test --test sqlite_functions_test`).
