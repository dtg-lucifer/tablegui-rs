# rstablegui — Features & Roadmap

`rstablegui` is a minimalistic, TablePlus-inspired database client built with **Rust** and **GPUI (`gpui 0.3.0` via `gpui-kit 1.2.0` / `gpui-component 1.2.0`)**.

---

## Implemented Features

### 1. Minimalistic TablePlus-Inspired UI, Central Component Hub & Zed-Style Tabs
- **Central shadcn/ui Component Hub** ([components.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/components.rs)): Reusable `AppButton` (`btn_primary`, `btn_outline`, `btn_ghost`, `btn_danger`, `btn_icon`), `ui_card`, `card_header`, `section_heading`, `form_field`, `setting_row`, `shadcn_badge`, `driver_badge`, `status_banner`, `segmented_bar` / `segmented_tab`, `sidebar_nav_item`, `rail_nav_button`, and `empty_state`.
- **Global Command Palette (`Ctrl+K` / `Cmd+K`)** ([app.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/app.rs)): Zero-idle-overhead modal quick-switcher using global keystroke interception (`Ctrl/Cmd+K`, `Enter` to jump, `Escape` to close) or the bottom status bar button to jump straight to open tabs, saved connections, `Migration`, or `Settings & MCP`.
- **Sleek Left Activity Rail & Clean Tab Bar**: Minimal `48px` left navigation rail (`Connections`, `Migrate Database`, `Settings & MCP`) and clean Zed-style top tab bar without top-right clutter.
- **TablePlus-style Connection Manager & Drag-and-Drop Organization** ([connection_manager.rs](file:///home/piush/Prog/proj/rstablegui/src/ui/connection_manager.rs)): Left sidebar with connection search, `+` action popup menu (`New Connection` by driver, `Import from URL...`, `Create Folder / Group...`, `Manage Tags...`), collapsible connection folders, **Shift+Click range multi-select & Ctrl/Cmd+Click toggle** with active selection highlights, **single or bulk drag-and-drop onto any folder**, quick **Move to...** bulk bar, database engine badges (`Pg`, `SL`, `MG`, `RD`), colored tag pills, right-click context menus, inline URL copy button, and a card-based connection configuration pane.
- **Zed-style Colored Connection Tabs**: Each active database connection opens in its own tab with a colored top accent stripe, color dot, driver badge, tag pill, close button, and right-click tab context menu (`Refresh Schema & Data`, `Close Tab`, `Close Other Tabs`).
- **Workspace Views (`Data`, `Structure`, `SQL` / `Query`)**:
  - **Virtualized Object Sidebar (`uniform_list`)**: Smooth scrolling over tables/views/collections/keys with active left accent stripe, hover highlights, and right-click context menu (`Open Data`, `Inspect Structure`, `Query in SQL Editor`, `Copy Name`, `Truncate...`, `Drop...`).
  - **Data Browser, PII Safe Mode & Foreign Key Inspector**: Virtualized `DataTable` with column sorting, column resizing, `WHERE` / JSON filter bar, pagination controls, unified **Export** dropdown (`CSV`, `JSON`, `SQL INSERTs` to Downloads/Home + clipboard), **Mask PII** toggle (`Safe Mode` automatically masking sensitive columns such as `password`, `secret`, `token`, `api_key`, `ssn`, `hash` in grids & exports for safe screen-sharing), inline cell value inspector/editor (`Update Cell`, `Set NULL`), row deletion, right-click cell/row context menus, and clickable foreign-key chips opening a right sidebar displaying the linked record.
  - **Structure Inspector, Schema Health Advisor, Seed Data & Syntax-Highlighted Codegen**: Column definitions, foreign key relationships, index listing, **Schema Health Advisor** (instant static checks for missing PKs & unindexed FK columns with one-click `Copy Fix SQL`), **Seed SQL** generator synthesizing sample `INSERT` rows directly into the SQL editor, and a **syntax-highlighted Schema-to-Code Generator** (`Editor::readonly(true)` + `syntect` across `Rust`, `TypeScript`, `Go`, and `SQL DDL`).
  - **SQL / Query Editor**: Syntax-highlighted multi-line `Editor` (`syntect`), real `sqlparser` inline syntax diagnostics & status indicator, context-aware `CompletionProvider` autocomplete (tables, columns, aliases, SQL keywords), one-click `Explain` (`EXPLAIN (COSTS true, FORMAT TEXT)` on PostgreSQL / `EXPLAIN QUERY PLAN` on SQLite), `Format` SQL helper, unified **Export** (`CSV`, `JSON`, `SQL INSERTs`), `Ctrl/Cmd+Enter` execution shortcut, right-click editor context menu, query history drawer, execution timing, and tabular results grid with row context menus.

### 2. Supported Database Engines
- **PostgreSQL** (`tokio-postgres`): Connection testing, schema/table/view discovery, column & index inspection, paginated data browsing, `simple_query` multi-statement SQL execution, inline cell update & row delete.
- **SQLite** (`rusqlite` with `bundled`): File & `:memory:` databases, table/view listing with row counts, `PRAGMA` schema & index inspection, paginated browsing, multi-statement SQL execution, inline cell update & row delete.
- **MongoDB** (`mongodb`): Collection listing with estimated counts, sampled BSON field-type inference & index inspection, tabular document flattening, JSON filter browsing, and `db.<coll>.find(...)` / `aggregate([...])` / `countDocuments(...)` / `insertOne(...)` / `deleteMany(...)` / raw JSON command execution, plus cell update & document delete.
- **Redis** (`redis` tokio async): Key discovery (`KEYS *`) with `TYPE` and `TTL` metadata, structured inspection for `string`, `hash`, `list`, `set`, and `zset` keys, and raw Redis command execution in the query editor.

### 3. Connection Organization & Encrypted Vault Storage
- **Groups, Tags, & Colors**: Organize connections into custom groups, assign comma-separated tags, and pick per-connection preset colors for tabs and badges.
- **Encrypted Connections Vault** (`connections.vault.json` with `0600` Unix permissions): All connection details and credentials are encrypted on disk.
- **First-Launch Encryption Setup Dialog** (and Settings re-keying / vault locking):
  - **SSH Key**: Encrypts the vault using an OpenSSH Ed25519 key (`~/.ssh/*_ed25519` discovery or one-click `~/.ssh/rstablegui_ed25519` generation) via Ed25519→X25519 ECDH + HKDF-SHA256 + ChaCha20-Poly1305 AEAD, including passphrase-protected SSH key support.
  - **GPG**: Encrypts/decrypts via `gpg` using either a selected local GPG secret key or GPG symmetric AES256 passphrase.
  - **Manual Ed25519**: Generates or imports a raw 32-byte Ed25519 keypair, uses X25519 ECDH + HKDF-SHA256 + ChaCha20-Poly1305 AEAD, and allows storing the key in a `0600` local keyfile or prompting on every launch.

### 4. Embedded MCP Server (Model Context Protocol)
- **HTTP JSON-RPC 2.0 MCP Server** (`http://<host>:<port>/mcp`, default `127.0.0.1:7432`) embedded directly in the application.
- **Exposed MCP Tools & Resources**:
  - `list_connections`, `list_objects`, `describe_object`, `query`, `sample_data`, plus `resources/list` and `resources/read` (`rstablegui://connections/<id>/objects`).
- **General MCP Settings UI**:
  - Enable/disable server, configurable bind host/port, optional Bearer Token authentication with token regeneration, **Read-Only Guard** (blocks mutating SQL/Mongo/Redis operations), max row limit, per-connection allowlist, one-click copyable MCP Client Config JSON, and a live agent request log.

### 5. Database Migration (Schema & Data)
- **Cross-Engine Migration Tool**: Select source and target connections, inspect and select specific tables/collections/keys, configure options (`Create Tables`, `Truncate Target`, `Copy Rows`), translate column DDL across SQLite and PostgreSQL, transfer rows in batches (including SQL ↔ MongoDB document mapping and Redis → Redis key copy), and monitor live progress bars and transfer logs.

### 6. Dedicated Settings Menu (Sidebar Navigation + Embedded MCP)
- **Settings Sidebar Navigation**: Categorized left sidebar (`Appearance`, `Typography`, `Editor & Data Grid`, `MCP Server`, `Vault & Encryption`).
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
  - [release.yml](file:///home/piush/Prog/proj/rstablegui/.github/workflows/release.yml): Automated tagged (`v*`) release builds packaging `rstablegui-linux-x86_64.tar.gz` and `rstablegui-windows-x86_64.zip`.

---

## Missing / Not Yet Implemented Features (Common in Full Database Clients)

The following capabilities commonly found in mature database clients (TablePlus, DBeaver, DataGrip, pgAdmin, Compass, RedisInsight) are **not implemented yet** and remain candidates for future releases:

### Connectivity & Security
- **SSH Bastion / Jump-Host Tunneling**: Tunneling database TCP traffic through an SSH bastion host (the UI focuses on SSH-key vault encryption today).
- **TLS / SSL Client Certificate & CA Bundle Configuration**: Custom client key, client cert, and CA cert file pickers + TLS verification enforcement for PostgreSQL, MongoDB (`mongodb+srv` / custom CA), and Redis (`rediss://`).
- **Additional Database Engines**: MySQL / MariaDB, CockroachDB, ClickHouse, DuckDB, Microsoft SQL Server, Oracle, Cassandra, DynamoDB, BigQuery, Snowflake.
- **OS Keychain / Secret Service Integration**: Optional integration with macOS Keychain, Windows Credential Manager, or Linux Secret Service (`libsecret`).

### Data Browser & Editing
- **Inline Cell Double-Click Editing in Grid & Staging Queue (Commit/Discard)**: TablePlus-style staged dirty-cell highlighting (`Cmd/Ctrl+S` batch commit and SQL preview of pending edits) and adding new rows via a grid row composer.
- **Multi-Column Sorting & Saved Table Filters / Bookmarks**: Clicking multiple column headers or saving named filter presets.
- **Rich Cell Viewers**: Formatted JSON tree viewer, hex/binary viewer, image preview, and geometry/GIS viewer.

### SQL Editor & Developer Productivity
- **AST-Based SQL Formatter & Parameterized Snippets**: Full AST pretty-printer and reusable query snippet library (currently basic clause line-breaking).
- **Multiple Result Sets & Query Tabs**: Separate sub-tabs for running multiple statements side-by-side and pinning result tabs.
- **Graphical Query Plan Tree / Flamegraph**: Interactive node/cost tree overlay on top of text `EXPLAIN` output.
- **Query Cancellation**: Interrupting long-running queries mid-flight (`pg_cancel_backend`, `sqlite3_interrupt`, etc.).

### Schema, Import/Export & Administration
- **Visual Table / Schema Designer (DDL GUI)**: Creating and altering tables, columns, foreign keys, constraints, and triggers without writing `ALTER TABLE` manually.
- **Data Import Wizard & Parquet Export**: Importing CSV/JSON files directly into database tables and exporting columnar Parquet datasets (result-to-CSV/JSON export and per-row SQL `INSERT` export are already implemented).
- **ER Diagram (Entity-Relationship) Visualizer**: Interactive schema graph showing tables and foreign-key relationships.
- **Database Backup / Restore Wrappers**: Integrated `pg_dump` / `pg_restore`, `mongodump` / `mongorestore`, and SQLite `.backup` workflows.
- **Server Monitor & Process Manager**: Active sessions/queries (`pg_stat_activity`), locks viewer, Redis `MONITOR` / `SLOWLOG` / Pub-Sub live console, and MongoDB profiler.
- **MCP Stdio Transport Mode**: Standalone `--mcp-stdio` CLI entrypoint for agents that spawn local MCP processes directly over stdin/stdout (currently exposed over HTTP JSON-RPC 2.0).
- **User-Remappable Keybindings**: Customizing keyboard shortcuts beyond the built-in defaults (`Ctrl/Cmd+K`, `Ctrl/Cmd+Enter`).
