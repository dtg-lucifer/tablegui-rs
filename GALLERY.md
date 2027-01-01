# rstablegui — Screenshot Gallery

Visual tour of every screen and feature in **rstablegui**, connected to a local **PostgreSQL** (`launchcommerce`) instance and **Redis** (`localhost:6381`) cache.

Back to [README.md](README.md) · Full feature inventory in [FEATURES.md](FEATURES.md)

---

## Table of Contents
- [Onboarding & Connection Management](#onboarding--connection-management)
- [PostgreSQL & SQLite Workspaces](#postgresql--sqlite-workspaces)
- [Rich Cell Viewers & ER Diagram](#rich-cell-viewers--er-diagram)
- [Redis Workspace](#redis-workspace)
- [Navigation, Migration & Backup / Restore](#navigation-migration--backup--restore)
- [Settings, Keybindings & Embedded MCP Server](#settings-keybindings--embedded-mcp-server)

---

## Onboarding & Connection Management

### First-Launch Encrypted Vault Setup
Credentials and connection details are encrypted on disk (`0600`) using your choice of **OpenSSH Ed25519**, **GnuPG**, or **Manual Ed25519** cryptography.

![Vault Encryption Setup](docs/screenshots/vault-setup.png)

### Connection Manager & Folder Organization
Organize PostgreSQL, SQLite, MongoDB, and Redis connections into collapsible folders with tags, custom tab colors, `Shift+Click` range multi-select, drag-and-drop grouping, and live connection testing.

![Connections Manager](docs/screenshots/connections.png)

### Connection Creator — 15 Database Engines & Driver Selection
Select from 15 database engines (**PostgreSQL**, **SQLite**, **MySQL**, **MariaDB**, **CockroachDB**, **ClickHouse**, **DuckDB**, **Microsoft SQL Server**, **Oracle**, **MongoDB**, **Redis**, **Cassandra**, **DynamoDB**, **BigQuery**, **Snowflake**) and choose the connection driver (`Native`, `HTTP/REST`, `SigV4`, or `CLI`) from searchable dropdowns, or copy the CLI command in one click.

![Connection Creator Engine & Driver Dropdowns](docs/screenshots/connection-engines-dropdown.png)

### Import Connection from URL
Quickly import database URIs (`postgres://...`, `redis://...`, `mongodb://...`, `sqlite://...`) directly into the connection form.

![Import Connection from URL](docs/screenshots/url-import.png)

---

## PostgreSQL & SQLite Workspaces

### Inline Grid Editing, Staging Queue, Multi-Column Sorting & Bookmarks
Double-click cells directly in the grid to edit inline, compose new rows (`+ Row`), duplicate rows, highlight dirty cells, preview pending SQL (`Preview SQL`), and batch-commit (`Ctrl+S` / `Cmd+S`) or discard changes alongside `Shift+Click` multi-column sorting, filter bookmarks, and `Live 5s` auto-refresh.

![Inline Editing & Staging Queue](docs/screenshots/data-staging-multisort.png)

### Data Browser, Inline Cell Editor & Foreign-Key Drill-Down Sidebar
Virtualized data grid with Zed-style colored tabs, clickable foreign-key chips (`->`), a stacked right-hand **Foreign Key Inspector** sidebar, and bottom inline cell editing (`Update Cell`, `Set NULL`, `Delete Row`).

![PostgreSQL Data Browser & FK Drill-Down](docs/screenshots/postgres-data-fk.png)

### PII Safe Mode (`Mask PII`)
Toggle **Mask PII** to redact sensitive columns (`password`, `secret`, `token`, `api_key`, `hash`, `ssn`, etc.) in grids and exports for safe screen-sharing.

![PII Safe Mode](docs/screenshots/postgres-pii-mask.png)

### Structure Inspector
Inspect column types, nullability, primary keys, and default expressions for any table.

![Table Structure Inspector](docs/screenshots/postgres-structure.png)

### Foreign Keys, Indexes, Schema Health Advisor & Code Generator
Review table relations and indexes alongside live static **Schema Health Advisor** checks, one-click **Seed SQL** synthesis, and syntax-highlighted **Schema-to-Code Generation** (`Rust`, `TypeScript`, `Go`, `SQL DDL`).

![Schema Health Advisor & Code Generator](docs/screenshots/postgres-codegen-health.png)

### SQL Editor, Live Diagnostics & Results Grid
Syntax-highlighted multi-line SQL editor with `sqlparser` validation, context-aware autocomplete, basic formatting, `Export` (`CSV`, `JSON`, `SQL INSERTs`), and fast tabular results.

![SQL Editor & Query Results](docs/screenshots/postgres-sql-editor.png)

### Query Plan (`EXPLAIN`) & Query History Drawer
Run `EXPLAIN` directly on the active query and recall previous executions from the inline **Query History** drawer.

![EXPLAIN Plan & Query History](docs/screenshots/postgres-sql-explain-history.png)

---

## Rich Cell Viewers & ER Diagram

### Rich Cell Viewers (JSON Tree, Hex / Binary, Image & Geometry / GIS)
Inspect complex cell values with a collapsible **JSON Tree Viewer**, **Hex / Binary** offset dump, **Image Preview** (PNG, JPEG, GIF, WebP, SVG & Base64), and **Geometry / GIS** 2D vector canvas for WKT and GeoJSON geometries.

![Rich Cell Viewer - JSON Tree](docs/screenshots/rich-cell-viewer.png)

![Rich Cell Viewer - Geometry / GIS](docs/screenshots/rich-gis-viewer.png)

### Interactive ER Diagram Visualizer
Explore table schemas, primary/foreign-key columns, and Bezier foreign-key relationship edges on a zoomable ER canvas with Mermaid `erDiagram` export.

![ER Diagram Visualizer](docs/screenshots/er-diagram.png)

---

## Redis Workspace

### Multi-Type Redis Key Browser (`hash`, `set`, `zset`, `list`, `string`)
Browse Redis keys with type badges (`hash`, `set`, `zset`, `list`, `string`) and structured inspectors for every data type.

![Redis Hash Inspector](docs/screenshots/redis-browser-hash.png)

![Redis Set Inspector & Key Types](docs/screenshots/redis-browser-set.png)

### Redis Command & Query Editor
Execute Redis commands such as `ZRANGE ... WITHSCORES` directly in the editor and inspect structured results.

![Redis Query Editor](docs/screenshots/redis-query-editor.png)

---

## Navigation, Migration & Backup / Restore

### Global Command Palette (`Ctrl+K` / `Cmd+K`)
Jump immediately to open workspace tabs, saved connections, **Database Migration**, **Backup & Restore**, or **Settings & MCP**.

![Global Command Palette](docs/screenshots/command-palette.png)

### Cross-Engine Database Migration
Inspect source objects across engines, configure DDL/truncation/copy options, and run batched migrations with live transfer logs.

![Database Migration](docs/screenshots/migration.png)

### Database Backup & Restore
Integrated `pg_dump` / `pg_restore` / `psql`, `mongodump` / `mongorestore`, and SQLite online `.backup` workflows with live command preview.

![Database Backup & Restore](docs/screenshots/backup-restore.png)

---

## Settings, Keybindings & Embedded MCP Server

### Appearance & Theme Presets
Switch instantly between `TablePlus Dark`, `TablePlus Light`, `Zed One Dark`, and `Midnight Slate`.

![Settings - Appearance](docs/screenshots/settings-appearance.png)

### System Typography
Choose independently from detected OS font families and sizes for both the UI and the monospace SQL/data grid.

![Settings - Typography](docs/screenshots/settings-typography.png)

### Editor & Data Grid Defaults
Configure default pagination size, editor line numbers, and destructive query confirmations.

![Settings - Editor & Data Grid](docs/screenshots/settings-editor-grid.png)

### User-Remappable Keybindings
Record custom keyboard shortcuts for global navigation, query execution, staged commits, and Safe Mode toggles, or reset individual bindings to defaults.

![Settings - Keybindings](docs/screenshots/settings-keybindings.png)

### Embedded MCP Server (HTTP & `--mcp-stdio`) & Live Agent Request Log
Expose guarded schema inspection and read-only query tools (`list_connections`, `list_objects`, `describe_object`, `query`, `sample_data`) over HTTP JSON-RPC 2.0 or `--mcp-stdio` with Bearer auth, per-connection allowlists, one-click client config JSON, and live request logging.

![Settings - MCP Server](docs/screenshots/settings-mcp.png)

![Settings - MCP Client Config & Request Log](docs/screenshots/settings-mcp-logs.png)

### Vault & Encryption Management
Inspect active vault encryption metadata, lock the vault on demand, or reconfigure encryption methods (`SSH Ed25519`, `GPG`, `Manual Ed25519`).

![Settings - Vault & Encryption](docs/screenshots/settings-vault.png)
