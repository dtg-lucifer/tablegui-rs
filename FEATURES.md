# rstablegui — Features & Roadmap

`rstablegui` is a minimalistic, TablePlus-inspired database client built with **Rust** and **GPUI (`gpui 0.3.0` via `gpui-kit 1.2.0` / `gpui-component 1.2.0`)**.

---

## Implemented Features

### 1. Minimalistic TablePlus-Inspired UI, Central Component Hub & Zed-Style Tabs
- **Central shadcn/ui Component Hub** ([components.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/components.rs)): Reusable `AppButton` (`btn_primary`, `btn_outline`, `btn_ghost`, `btn_danger`, `btn_icon`), `ui_card`, `card_header`, `section_heading`, `form_field`, `setting_row`, `shadcn_badge`, `driver_badge`, `status_banner`, `segmented_bar` / `segmented_tab`, `sidebar_nav_item`, `rail_nav_button`, and `empty_state`.
- **Global Command Palette (`Ctrl+K` / `Cmd+K`)** ([app.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/app.rs)): Zero-idle-overhead modal quick-switcher using global keystroke interception (`Ctrl/Cmd+K`, `Enter` to jump, `Escape` to close) or the bottom status bar button to jump straight to open tabs, saved connections, `Migration`, or `Settings & MCP`.
- **Sleek Left Activity Rail & Clean Tab Bar**: Minimal `48px` left navigation rail (`Connections`, `Migrate Database`, `Settings & MCP`) and clean Zed-style top tab bar without top-right clutter.
- **TablePlus-style Connection Manager & Drag-and-Drop Organization** ([connection_manager.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/connection_manager.rs)): Left sidebar with connection search, `+` action popup menu (`New Connection` by driver, `Import from URL...`, `Create Folder / Group...`, `Manage Tags...`), collapsible connection folders, **Shift+Click range multi-select & Ctrl/Cmd+Click toggle** with active selection highlights, **single or bulk drag-and-drop onto any folder**, quick **Move to...** bulk bar, **searchable Database Engine & Driver dropdowns** across 15 database engines, engine badges (`Pg`, `SL`, `MY`, `MA`, `CR`, `CH`, `DK`, `MS`, `OR`, `MG`, `RD`, `CS`, `DY`, `BQ`, `SF`), colored tag pills, right-click context menus, inline URL copy button, and a card-based connection configuration pane.
- **Zed-style Colored Connection Tabs**: Each active database connection opens in its own tab with a colored top accent stripe, color dot, driver badge, tag pill, close button, and right-click tab context menu (`Refresh Schema & Data`, `Close Tab`, `Close Other Tabs`).
- **Workspace Views (`Data`, `Structure`, `ER Diagram`, `SQL` / `Query`)**:
  - **Virtualized Object Sidebar (`uniform_list`)**: Smooth scrolling over tables/views/collections/keys with active left accent stripe, hover highlights, and right-click context menu (`Open Data`, `Inspect Structure`, `Query in SQL Editor`, `Copy Name`, `Truncate...`, `Drop...`).
  - **Data Browser, Inline Grid Editing & Staging Queue, Multi-Sort, Bookmarks, Rich Viewers, PII Safe Mode & FK Inspector**:
    - Virtualized `DataTable` with **multi-column sorting** (`Shift+Click` headers + active sort indicator & `Clear Sort`), column resizing, `WHERE` / JSON filter bar, **Saved Table Filters / Bookmarks** (`Save Filter` & `Bookmarks` preset menu), pagination controls, unified **Export** dropdown (`CSV`, `JSON`, `SQL INSERTs` to Downloads/Home + clipboard), **Mask PII** toggle (`Safe Mode`), and clickable foreign-key chips opening the stacked **Foreign Key Inspector** sidebar.
    - **Inline Cell Double-Click Editing & Staging Queue**: Double-click any cell directly in the grid to edit inline, compose new rows via the **Grid Row Composer** (`+ Row`), stage `NULL` or row deletions with TablePlus-style dirty-cell/row highlighting, preview pending SQL (`Preview SQL`), batch commit via `Cmd/Ctrl+S` (or remapped keybinding), or `Discard`.
    - **Rich Cell Viewers** ([cell_viewer.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/cell_viewer.rs)): Interactive **JSON Tree Viewer** (collapsible nodes), **Hex / Binary Viewer** (offset + hex + ASCII dump), **Image Preview** (PNG, JPEG, GIF, WebP, SVG & Base64), and **Geometry / GIS Viewer** (WKT & GeoJSON 2D vector canvas).
  - **ER Diagram (Entity-Relationship) Visualizer** ([er_diagram.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/er_diagram.rs)): Interactive schema graph showing tables, PK/FK columns, Bezier foreign-key relationship edges, zoom controls, node selection/jump-to-data, and Mermaid `erDiagram` export.
  - **Structure Inspector, Schema Health Advisor, Seed Data & Syntax-Highlighted Codegen**: Column definitions, foreign key relationships, index listing, **Schema Health Advisor** (instant static checks for missing PKs & unindexed FK columns with one-click `Copy Fix SQL`), **Seed SQL** generator synthesizing sample `INSERT` rows directly into the SQL editor, and a **syntax-highlighted Schema-to-Code Generator** (`Editor::readonly(true)` + `syntect` across `Rust`, `TypeScript`, `Go`, and `SQL DDL`).
  - **SQL / Query Editor**: Syntax-highlighted multi-line `Editor` (`syntect`), real `sqlparser` inline syntax diagnostics & status indicator, context-aware `CompletionProvider` autocomplete (tables, columns, aliases, SQL keywords), one-click `Explain` (`EXPLAIN (COSTS true, FORMAT TEXT)` on PostgreSQL / `EXPLAIN QUERY PLAN` on SQLite), `Format` SQL helper, unified **Export** (`CSV`, `JSON`, `SQL INSERTs`), `Ctrl/Cmd+Enter` execution shortcut, right-click editor context menu, query history drawer, execution timing, and tabular results grid with row context menus.

### 2. Supported Database Engines & Driver Selection
Select both the target **Database Engine** and **Driver** from searchable dropdowns in the Connection Creator:
- **PostgreSQL** (`tokio-postgres` Native / `psql` CLI): Connection testing, schema/table/view discovery, column & index inspection, paginated data browsing, `simple_query` multi-statement SQL execution, inline cell update & row delete.
- **SQLite** (`rusqlite` bundled / `sqlite3` CLI): File & `:memory:` databases, table/view listing with row counts, `PRAGMA` schema & index inspection, paginated browsing, multi-statement SQL execution, inline cell update & row delete.
- **MySQL & MariaDB** (`mysql_async` pure-Rust TLS / `mysql` & `mariadb` CLI): Table/view discovery, `information_schema` column, index & FK inspection, paginated browsing, query execution, inline cell update & row delete.
- **CockroachDB** (`tokio-postgres` PG Wire / `cockroach sql` CLI): Full PostgreSQL-wire compatibility on port `26257`.
- **Microsoft SQL Server** (`tiberius` pure-Rust TDS / `sqlcmd` CLI): Table discovery, `INFORMATION_SCHEMA` & `sys.foreign_keys` / `sys.indexes` inspection, `OFFSET/FETCH` pagination, T-SQL execution, cell update & row delete.
- **Cassandra** (`scylla` pure-Rust CQL / `cqlsh` CLI): Keyspace/table discovery via `system_schema`, partition/clustering key detection, CQL execution, cell update & row delete.
- **ClickHouse** (HTTP JSON API / `clickhouse-client` CLI): HTTP/HTTPS `FORMAT JSON` execution, `system.tables` / `system.columns` inspection, browsing & queries.
- **DuckDB** (`duckdb -json` CLI): File & `:memory:` DuckDB querying, `information_schema` / `PRAGMA table_info` inspection, JSON result parsing.
- **Oracle** (ORDS REST SQL API / `sqlplus` CLI): `USER_TABLES` discovery, `OFFSET/FETCH` browsing, and SQL execution.
- **DynamoDB** (AWS HTTP API with SigV4 / AWS CLI): `ListTables`, `DescribeTable`, `Scan`, and PartiQL `ExecuteStatement` against AWS or local DynamoDB.
- **BigQuery & Snowflake** (REST API v2 / `bq` & `snowsql` CLI): Standard SQL / Snowflake SQL API execution and `INFORMATION_SCHEMA` discovery.
- **MongoDB** (`mongodb` Native / `mongosh` CLI): Collection listing with estimated counts, sampled BSON field-type inference & index inspection, tabular document flattening, JSON filter browsing, and `db.<coll>.find(...)` / `aggregate([...])` / `countDocuments(...)` / `insertOne(...)` / `deleteMany(...)` / raw JSON command execution, plus cell update & document delete.
- **Redis** (`redis` tokio async / `redis-cli`): Key discovery (`KEYS *`) with `TYPE` and `TTL` metadata, structured inspection for `string`, `hash`, `list`, `set`, and `zset` keys, and raw Redis command execution in the query editor.

### 3. Connection Organization & Encrypted Vault Storage
- **Groups, Tags, & Colors**: Organize connections into custom groups, assign comma-separated tags, and pick per-connection preset colors for tabs and badges.
- **Encrypted Connections Vault** (`connections.vault.json` with `0600` Unix permissions): All connection details and credentials are encrypted on disk.
- **First-Launch Encryption Setup Dialog** (and Settings re-keying / vault locking):
  - **SSH Key**: Encrypts the vault using an OpenSSH Ed25519 key (`~/.ssh/*_ed25519` discovery or one-click `~/.ssh/rstablegui_ed25519` generation) via Ed25519→X25519 ECDH + HKDF-SHA256 + ChaCha20-Poly1305 AEAD, including passphrase-protected SSH key support.
  - **GPG**: Encrypts/decrypts via `gpg` using either a selected local GPG secret key or GPG symmetric AES256 passphrase.
  - **Manual Ed25519**: Generates or imports a raw 32-byte Ed25519 keypair, uses X25519 ECDH + HKDF-SHA256 + ChaCha20-Poly1305 AEAD, and allows storing the key in a `0600` local keyfile or prompting on every launch.

### 4. Embedded MCP Server (HTTP & Stdio Transport)
- **HTTP JSON-RPC 2.0 MCP Server** (`http://<host>:<port>/mcp`, default `127.0.0.1:7432`) embedded directly in the application.
- **MCP Stdio Transport Mode (`--mcp-stdio`)**: Standalone CLI entrypoint (`rstablegui --mcp-stdio` with optional `--read-only`) serving newline-delimited JSON-RPC 2.0 over stdin/stdout (logs directed to stderr) for local agent process spawning.
- **Exposed MCP Tools & Resources**:
  - `list_connections`, `list_objects`, `describe_object`, `query`, `sample_data`, plus `resources/list` and `resources/read` (`rstablegui://connections/<id>/objects`).
- **General MCP Settings UI**:
  - Enable/disable server, configurable bind host/port, optional Bearer Token authentication with token regeneration, **Read-Only Guard** (blocks mutating SQL/Mongo/Redis operations), max row limit, per-connection allowlist, one-click copyable HTTP & `--mcp-stdio` Client Config JSON, and a live agent request log.

### 5. Database Migration & Backup / Restore
- **Cross-Engine Migration Tool**: Select source and target connections, inspect and select specific tables/collections/keys, configure options (`Create Tables`, `Truncate Target`, `Copy Rows`), translate column DDL across SQLite and PostgreSQL, transfer rows in batches (including SQL ↔ MongoDB document mapping and Redis → Redis key copy), and monitor live progress bars and transfer logs.
- **Database Backup / Restore Wrappers** ([backup.rs](file:///home/piush/Prog/proj/rstablegui/src/backup.rs), [backup_view.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/backup_view.rs)): Integrated workflows for PostgreSQL (`pg_dump` / `pg_restore` / `psql` with Custom, Plain SQL, Tar, Directory formats), MongoDB (`mongodump` / `mongorestore` with gzip & archive support), and SQLite online `.backup` / restore via `rusqlite::backup::Backup`.

### 6. Dedicated Settings Menu (Sidebar Navigation, Keybindings & Embedded MCP)
- **Settings Sidebar Navigation**: Categorized left sidebar (`Appearance`, `Typography`, `Editor & Data Grid`, `Keybindings`, `MCP Server`, `Vault & Encryption`).
- **User-Remappable Keybindings** ([keybindings.rs](file:///home/piush/Prog/proj/rstablegui/src/keybindings.rs)): Interactive keystroke recorder and per-action reset for Command Palette, Run Query, Commit Staged Edits, Refresh Data, Explain Query, Format SQL, Toggle Safe Mode, New Connection, and Close Tab.
- **Appearance & Theme**: Presets for `TablePlus Dark`, `TablePlus Light`, `Zed One Dark`, and `Midnight Slate`.
- **System Fonts & Typography**: Dynamically enumerates installed OS font families (`cx.text_system().all_font_names()`) with searchable pickers and independent font family & font size controls for UI and Editor/Table monospace text.
- **Behavior & Security**: Configurable default page size, line numbers toggle, destructive query confirmation toggle, vault locking, and encryption method reconfiguration.

### 7. Build Optimization, Packaging, Installers & CI/CD
- **Tuned Cargo Profiles** ([Cargo.toml](file:///home/piush/Prog/proj/rstablegui/Cargo.toml)): Trimmed `tokio`/`futures` feature sets, removed unused crates, `[profile.dev.package."*"] opt-level = 3`, `[profile.release]` (`lto = "thin"`, `strip = "symbols"`, `panic = "abort"`), and `[profile.dist]` (`lto = "fat"`).
- **Build & Install Scripts**:
  - [build.sh](file:///home/piush/Prog/proj/rstablegui/scripts/build.sh): Supports `--debug`, `--release`, `--dist`, `--test`, auto-configures `PKG_CONFIG_PATH`, and stages release bundles into `dist/rstablegui-linux/`.
  - [install-linux.sh](file:///home/piush/Prog/proj/rstablegui/scripts/install-linux.sh): Installs binary (`~/.local/bin` or `--system` `/usr/local/bin`), SVG icon ([rstablegui.svg](file:///home/piush/Prog/proj/rstablegui/assets/rstablegui.svg)), and Freedesktop launcher ([rstablegui.desktop](file:///home/piush/Prog/proj/rstablegui/packaging/linux/rstablegui.desktop)), plus `--uninstall`.
  - [install-windows.ps1](file:///home/piush/Prog/proj/rstablegui/scripts/install-windows.ps1): Installs `rstablegui.exe` to `%LOCALAPPDATA%\rstablegui\bin`, adds to user `PATH`, creates a Start Menu shortcut, and supports `-Uninstall`.
- **GitHub Actions CI/CD**:
  - [ci.yml](file:///home/piush/Prog/proj/rstablegui/.github/workflows/ci.yml): Multi-OS (`ubuntu-latest`, `windows-latest`) `.desktop` validation, `cargo check`, `cargo test`, and release build verification.
  - [release.yml](file:///home/piush/Prog/proj/rstablegui/.github/workflows/release.yml): Manual `workflow_dispatch` release builds (accepting an optional `version` input or defaulting to `Cargo.toml`) packaging `rstablegui-linux-x86_64.tar.gz` and `rstablegui-windows-x86_64.zip` into a full GitHub Release named `Latest-v<version>`.

---

## Missing / Not Yet Implemented Features (Common in Full Database Clients)

The following capabilities commonly found in mature database clients (TablePlus, DBeaver, DataGrip, pgAdmin, Compass, RedisInsight) are **not implemented yet** and remain candidates for future releases:

### Connectivity & Security
- **SSH Bastion / Jump-Host Tunneling**: Tunneling database TCP traffic through an SSH bastion host (the UI focuses on SSH-key vault encryption today).
- **TLS / SSL Client Certificate & CA Bundle Configuration**: Custom client key, client cert, and CA cert file pickers + TLS verification enforcement for PostgreSQL, MongoDB (`mongodb+srv` / custom CA), and Redis (`rediss://`).
- **OS Keychain / Secret Service Integration**: Optional integration with macOS Keychain, Windows Credential Manager, or Linux Secret Service (`libsecret`).

### SQL Editor & Developer Productivity
- **AST-Based SQL Formatter & Parameterized Snippets**: Full AST pretty-printer and reusable query snippet library (currently basic clause line-breaking).
- **Multiple Result Sets & Query Tabs**: Separate sub-tabs for running multiple statements side-by-side and pinning result tabs.
- **Graphical Query Plan Tree / Flamegraph**: Interactive node/cost tree overlay on top of text `EXPLAIN` output.
- **Query Cancellation**: Interrupting long-running queries mid-flight (`pg_cancel_backend`, `sqlite3_interrupt`, etc.).

### Schema, Import/Export & Administration
- **Visual Table / Schema Designer (DDL GUI)**: Creating and altering tables, columns, foreign keys, constraints, and triggers without writing `ALTER TABLE` manually.
- **Data Import Wizard & Parquet Export**: Importing CSV/JSON files directly into database tables and exporting columnar Parquet datasets (result-to-CSV/JSON export and per-row SQL `INSERT` export are already implemented).
- **Server Monitor & Process Manager**: Active sessions/queries (`pg_stat_activity`), locks viewer, Redis `MONITOR` / `SLOWLOG` / Pub-Sub live console, and MongoDB profiler.
