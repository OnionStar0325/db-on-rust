# db-on-rust

[한국어](README.md) | **English**

A fast SQL client for multiple database systems, written in Rust.

db-on-rust is a cross-platform database management tool built on Rust and the Tokio async runtime.

> [!WARNING]
> **This project was written with AI.** Most of the code and documentation was written with AI coding tools. It may contain untested behavior or bugs, so use it with care.
> - Before you connect to a production database, try the tool against a development or test database first.
> - Back up your data before any operation that changes it (Apply in the result grid, or running UPDATE, DELETE or DDL statements).
> - This software is provided "as is". The authors are not responsible for data loss or outages caused by its use.

- 📖 **User manual**: [https://onionstar0325.github.io/db-on-rust/manual/index.en.html](https://onionstar0325.github.io/db-on-rust/manual/index.en.html) (Korean: [index.html](https://onionstar0325.github.io/db-on-rust/manual/); to read it offline, get `db-on-rust-<version>-manual.zip` from Releases)
- ⬇️ **Download**: [Releases](https://github.com/OnionStar0325/db-on-rust/releases/latest) (Windows, macOS, Linux)

---

## 🌟 Features

### 1. Write SQL faster

Tables, columns after an alias, and keywords are suggested as you type. Type a few letters, press <kbd>Enter</kbd> to pick a name, and you have a join query ready to run.

![Writing a join query by picking tables and columns from auto-completion, then running it](docs/manual/video/readme-autocomplete.gif)

### 2. Explore data easily

In a wide result, press <kbd>Ctrl</kbd>+<kbd>O</kbd> and type part of a column name to jump straight to that column.

![Typing part of a column name in the result grid to jump to a column far to the right](docs/manual/video/readme-goto-column.gif)

JSON View shows the selected row as expanded JSON and filters it by keyword or regular expression. Click a matching line and the grid moves to that column too.

![Filtering JSON View by keyword and regular expression, then clicking a line to move the grid to that column](docs/manual/video/readme-json-search.gif)

### 3. Update data easily

Edit cells in the grid and the `UPDATE` statements are written for you. Review them, then click **Apply** to send them to the database.

![Editing two cells in the result grid, reviewing the UPDATE statements, and applying them to the database](docs/manual/video/grid-edit.gif)

### 4. Compare records

Select several rows and press <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> to see them side by side with the differences highlighted. You can show only the columns that differ, or compare the rows as JSON.

![Comparing three rows side by side and showing only the columns that differ](docs/manual/video/readme-row-compare.gif)

### 5. Run on several databases and compare

Run one query on several databases at once and see all the results in a single grid. Click **Differences** (**차이** in the video) to keep only the rows that differ from the baseline database or exist on one side only.

![Running one query on the production, staging and development databases, viewing one merged grid, then only the differences](docs/manual/video/readme-multi-db.gif)

### All features

1. **Multiple databases, extensible design**
   - Built-in support for Oracle, Microsoft SQL Server, MySQL / MariaDB, PostgreSQL and SQLite.
   - Opens encrypted SQLite databases (SQLite3 Multiple Ciphers: SQLCipher, ChaCha20, AES, RC4, Ascon, AEGIS).
   - New database drivers plug in through the `DbConnection`, `SchemaProvider` and `DbDriver` traits.
2. **Variable binding**
   - Supports colon (`:var`) and dollar (`$var`, `$1`) variables out of the box.
   - You can register your own patterns: MyBatis `#{var}`, template `${var}`, or a custom regular expression.
   - Variables are converted to each database's placeholder style (`$1`, `@p1`, `?` and so on) and sent as bound parameters, never pasted into the SQL text, which prevents SQL injection.
3. **Fast auto-completion**
   - Suggestions appear as you type, served from an in-memory **trie (prefix tree)** index.
   - Covers ANSI SQL keywords and functions, plus the schemas, tables, views and columns of the connected database, which are cached as they are loaded.
4. **Multiple connections and parallel queries**
   - Each database connection has its own independent session.
   - `ParallelQueryExecutor` runs one query on several databases at the same time and collects the results.
   - Running queries can be cancelled immediately (based on `CancellationToken`).
5. **Edit data in the result grid and apply it as SQL**
   - Tracks the cells you change, add or delete in the grid (dirty tracking).
   - Generates safe `UPDATE`, `INSERT` and `DELETE` statements based on the primary key and optimistic concurrency control.
   - Shows a Dry-Run preview (a diff of the statements) before anything runs.
6. **JSON View for the result grid**
   - Detects JSON/JSONB columns and text values that contain JSON.
   - Shows them as a collapsible tree, with JSONPath search, formatting and copy.
7. **Environment colors and safeguards**
   - Every connection has an environment profile: `Production` (red), `Staging` (orange), `Development` (green) or `Local` (gray).
   - The environment color is always shown on the editor tab, as a glow along the top edge of the editor, and in the status bar.
   - On production connections, statements that change or delete data (DML and DDL such as `UPDATE`, `DELETE`, `DROP`) need confirmation before they run.
8. **Built-in SQL formatter**
   - Normalizes keyword case (table and column names stay as typed on MySQL and SQL Server) and puts the main clauses (SELECT, FROM, WHERE, JOIN and so on) on separate, indented lines.
9. **Cross-platform**
   - Native builds for Windows, macOS (Intel and Apple Silicon) and Linux.

---

## 📂 Project structure

```text
db-on-rust/
├── Cargo.toml                    # Cargo workspace definition
├── README.md                     # Project overview and guide (Korean)
├── README.en.md                  # Project overview and guide (English)
├── docs/                         # Technical documentation
│   ├── manual/                   # User manual, Korean and English (published on GitHub Pages)
│   ├── ARCHITECTURE.md           # System architecture and layers
│   ├── DATABASE_DRIVERS.md       # Driver implementation and extension guide
│   ├── ADDING_A_DRIVER.md        # Steps for adding a new driver
│   ├── FEATURES_GUIDE.md         # Implementation details of the main features
│   └── MANUAL_GUIDE.md           # How to write the user manual (Korean; version tags and history)
├── frontend/                     # Web UI (React, Monaco editor, Vite)
├── scripts/                      # Scripts for the web and desktop builds and the offline manual
├── crates/
│   ├── db-core/                  # Shared data model, traits and engines
│   │   ├── src/traits.rs         # DbConnection, SchemaProvider
│   │   ├── src/model.rs          # QueryResult, ColumnMeta, DataValue
│   │   ├── src/binder.rs         # Regex-based variable binding parser
│   │   ├── src/diff.rs           # Turns grid changes into SQL statements
│   │   ├── src/autocomplete.rs   # In-memory trie index for auto-completion
│   │   └── src/env.rs            # Environment profiles and colors
│   ├── db-drivers/               # Database drivers and the parallel executor
│   │   ├── src/factory.rs        # Driver factory and ParallelQueryExecutor
│   │   ├── src/sqlite.rs         # SQLite driver
│   │   ├── src/postgres.rs       # PostgreSQL driver
│   │   ├── src/mysql.rs          # MySQL driver
│   │   ├── src/mssql.rs          # SQL Server driver
│   │   └── src/oracle.rs         # Oracle driver
│   ├── db-formatter/             # SQL formatter
│   ├── db-server/                # HTTP API server with the UI built in (web build)
│   ├── db-desktop/               # Desktop app (native window around the same server)
│   ├── os-verify/                # OS account confirmation (Windows Hello, Touch ID, polkit)
│   └── db-cli/                   # CLI for demos and for testing the core engine
```

---

## 🚀 Quick start

### 1) Run the web client (Rust server with the built UI)
```bash
# Build the frontend (once, and again whenever the UI changes)
cd frontend
npm install
npm run build
cd ..

# Start the server (port 8080)
cargo run -p db-server
```
Then open `http://127.0.0.1:8080` in a web browser. The full UI is available there: editor, result grid, JSON View, multi-database queries and so on.

---

### 2) Development mode (Vite hot reload + Rust API)
```bash
# Terminal 1: start the Rust API server
cargo run -p db-server

# Terminal 2: start the Vite dev server with hot reload
cd frontend
npm run dev
# Open http://localhost:3000 in a browser
```

---

### 3) Unit tests and CLI demo
```bash
# Run all Rust unit tests
cargo test

# Run the CLI demo of the core features
cargo run -p db-cli
```

---

## 🏗️ Build types

The same server (`crates/db-server`) and UI (`frontend`) are built in two forms. Both **embed the UI in the executable**, so you only need to ship a single file.

| | Web build | Desktop app |
|---|---|---|
| Crate | `db-server` | `db-desktop` |
| Form | HTTP server, used from a browser | Native window that runs the same server and UI |
| Build script | `scripts/build-web.ps1` (`.sh`) | `scripts/build-desktop.ps1` (`.sh`) |
| Output | `release/web/db-server(.exe)` | `release/desktop/db-on-rust(.exe)` |
| Port | `127.0.0.1:8080` by default (`--port`) | A random free port on every start; not reachable from other machines |
| Data folder | `./data` (`--data-dir`, `DBTOOL_DATA_DIR`) | The user data folder (`%APPDATA%\DbTool` and so on; change it with `DBTOOL_DATA_DIR`) |
| Requirements | None | Windows: WebView2 runtime (included in Windows 11) / Linux: webkit2gtk |

```
# Run the web build
release/web/db-server.exe --port 8080        # Options: --host, --port, --data-dir, --static-dir, --allow-remote

# Run the desktop app
release/desktop/db-on-rust.exe
```

- **Security**: the server has no login of its own and runs SQL with the saved connection details. For this reason it only accepts requests from the local machine (the loopback address `127.0.0.1`) by default. To bind it to another address you must pass `--allow-remote` (or set `DBTOOL_ALLOW_REMOTE=1`); do this only behind an authenticating proxy or a VPN. Every request is checked for its `Host` and `Origin` headers, so other websites cannot call the local API, including through DNS rebinding.
- **Oracle**: put the Oracle Instant Client folder (`instantclient*`) next to the executable and it is added to `PATH` automatically.
- **Development mode**: run `cargo run -p db-server` and `cd frontend && npm run dev`; Vite forwards `/api` requests to port 8080. Debug builds read the UI from the file system, so a rebuilt frontend is picked up without rebuilding the server.
- The desktop app (`db-desktop`) is left out of the default `cargo build` / `cargo test` targets because it depends on a system WebView. Build it with `cargo build -p db-desktop`.

### Saved connections and schema cache

The desktop app always saves them to files in the data folder. The web build does so only when started with `--persist` (or `DBTOOL_PERSIST=1`).

```
<data folder>/
  connections.json                List of connections (URLs without passwords)
  cache/<connection id>.json      Schema object cache for each connection
  cache/<connection id>.usage     How often each auto-completion item was chosen
  history/<connection id>.jsonl   Query history (the latest 1000 entries per connection)
  client-state.json               UI state such as the tab list and settings
  tabs/<tab id>.sql               SQL of each tab
```

- **Passwords** are not written to these files. They are kept in the OS credential store (Windows Credential Manager, macOS Keychain or the Linux Secret Service), keyed by the connection id. If a password cannot be found there, the connection is loaded without it and marked with ⚠; enter the password again in the connection settings.
- If **Save password** is not checked for a connection (the default for new connections), the password is not stored anywhere. You enter it when you connect, and it is kept in memory only until the app closes.
- **Show a saved password** (desktop app): the eye button in the password field of the connection settings shows the password after the OS confirms your account. Windows uses Windows Hello (or your account password if Hello is not set up), macOS uses Touch ID or your login password, and Linux asks for the current user's password through polkit. After you confirm once, you are not asked again until you close the connection settings. The web build cannot show saved passwords.
- **Set up Linux to show passwords**: polkit confirms your account only when an administrator has installed a policy file. Install the one from the downloaded archive (or `release/desktop` if you built the app) once. Without it, only showing passwords and exporting with passwords are refused; everything else works.
  ```bash
  sudo install -m 644 io.github.onionstar0325.db-on-rust.policy /usr/share/polkit-1/actions/
  ```
- The **schema cache** is restored from these files at startup, so the object tree and auto-completion work right away. It is not refreshed automatically. Refresh it in the schema cache window; running DDL statements also refreshes it. Changing only the password keeps the cache, because the database is the same.
- **Settings > Storage** shows where data is stored and can open the folder (desktop app). It can also export and import connections (including passwords is optional and works only in the desktop app: they are written as plain text, and your account is confirmed for each export) and list or delete the saved cache files.
- If the connections file is damaged, it is kept as `connections.json.bad` and the app starts with an empty connection list. Files are written to a temporary file first and then swapped in, so an existing file is not corrupted if the app stops halfway.

---

## 📄 License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The third-party libraries in `vendor/` keep their own licenses.
