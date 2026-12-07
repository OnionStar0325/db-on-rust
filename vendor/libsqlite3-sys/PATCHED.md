# libsqlite3-sys 0.31.0 (patched: SQLite3 Multiple Ciphers)

This is crates.io `libsqlite3-sys` 0.31.0 with one change: the bundled SQLite
source `sqlite3/sqlite3.c` is replaced by the SQLite3 Multiple Ciphers
amalgamation, so the app can open encrypted SQLite databases
(SQLCipher, ChaCha20, AES, RC4, Ascon, AEGIS).
Without a key it behaves exactly like plain SQLite.

- SQLite3 Multiple Ciphers 2.7.1 (based on SQLite 3.54.1),
  https://github.com/utelle/SQLite3MultipleCiphers (MIT license)
- Source: `sqlite3mc-2.7.1-sqlite-3.54.1-amalgamation.zip`
  (sha256 d6bc59678e015c5ac6d3ec5d7b657c351230b36c8052b185e446c9d52ba01af0)
  - `sqlite3mc_amalgamation.c` -> `sqlite3/sqlite3.c`
  - `sqlite3.h`, `sqlite3ext.h` -> `sqlite3/`
- Unchanged: `build.rs`, `src/`, the prebuilt bindings
  (`sqlite3/bindgen_bundled_version*.rs`, generated for SQLite 3.48.0; SQLite
  keeps its C API backward compatible, so they are a subset of 3.54.1).
- Removed from the published crate: the `sqlcipher/` source (not used).
- Wired in with `[patch.crates-io]` in the workspace `Cargo.toml`.
- License of the sqlite3mc source: `LICENSE-sqlite3mc` (MIT); libsqlite3-sys: `LICENSE` (MIT).

To upgrade: download a newer amalgamation zip from the releases page, replace
the three files above, update the version lines here, then run the SQLite
driver tests (`cargo test -p db-drivers --test sqlite_cipher_test`).
