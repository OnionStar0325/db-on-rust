# SQLCipher interop fixtures

Encrypted databases created by the real SQLCipher library (SQLCipher 4.12.0 community,
via the Python package `sqlcipher3-wheels`), not by sqlite3mc. `sqlite_cipher_test.rs`
opens each one through the SQLite driver with the settings in `manifest.json` and
compares the values with the expected digest computed by SQLCipher itself.

Regenerate (needs `pip install sqlcipher3-wheels`):

    python gen.py .

`digest.sql` must stay identical to `DIGEST_SQL` in `sqlite_cipher_test.rs`.
