# rstablegui

A minimalistic, TablePlus-inspired multi-database client built with **Rust** and **GPUI (`gpui 0.3.0`)**.

Supports **PostgreSQL**, **SQLite**, **MongoDB**, **Redis**, **MySQL / MariaDB**, **CockroachDB**, **ClickHouse**, **DuckDB**, **Microsoft SQL Server**, **Oracle**, **Cassandra**, **DynamoDB**, **BigQuery**, and **Snowflake** with hardware-accelerated rendering, an encrypted credential vault (SSH Ed25519 / GPG / Manual Ed25519), Zed-style colored tabs, an embedded **MCP server** (HTTP & `--mcp-stdio`), interactive ER diagrams, integrated database backups, cross-engine migration, and zero-overhead developer tooling.

> **⚠️ Windows Compatibility & Collaboration Notice:** The Windows build has not been thoroughly tested yet, so there can always be bugs or platform-specific issues on Windows. We warmly welcome testers, bug reports, pull requests, and collaborators for this project — please open an issue or PR if you'd like to help test or contribute!

---

## Table of Contents

- [Screenshots](#screenshots) (full tour in [GALLERY.md](GALLERY.md))
- [Features](#features)
- [Highlights](#highlights)
- [Installation](#installation)
  - [Option 1: Quick Install via `curl` (Recommended)](#option-1-quick-install-via-curl-recommended)
  - [Option 2: Manual Install from GitHub Releases](#option-2-manual-install-from-github-releases)
  - [Option 3: Build & Install from Source](#option-3-build--install-from-source)
- [Uninstalling](#uninstalling)
  - [Linux](#linux)
  - [Windows](#windows)
- [CI/CD Workflows](#cicd-workflows)

---

## Screenshots

### Connection Manager & Folder Organization
Organize connections across 15 database engines into collapsible folders with tags, custom tab colors, `Shift+Click` range multi-select, drag-and-drop grouping, and live connection testing.

![Connections Manager](docs/screenshots/connections.png)

### Workspace, Data Browser & Foreign-Key Drill-Down
Virtualized data grid with Zed-style colored tabs, inline cell double-click editing & staging queue, multi-column sorting, filter bookmarks, clickable foreign-key chips (`->`), stacked **Foreign Key Inspector** sidebar, and rich cell viewers.

![PostgreSQL Data Browser & FK Drill-Down](docs/screenshots/postgres-data-fk.png)

> **More Screenshots:** View the full gallery covering **First-Launch Vault Setup**, **URL Import**, **PII Safe Mode**, **Rich Cell Viewers**, **ER Diagram**, **Structure & Schema Health Advisor**, **Codegen**, **SQL Editor & EXPLAIN**, **Redis Multi-Type Browser**, **Command Palette**, **Database Migration**, **Backup & Restore**, and **Settings / Keybindings / Embedded MCP Server** in **[GALLERY.md](GALLERY.md)**.

---

## Features

1. **15 Database Engines & Driver Selection**: Connect to **PostgreSQL**, **SQLite**, **MySQL**, **MariaDB**, **CockroachDB**, **ClickHouse**, **DuckDB**, **Microsoft SQL Server**, **Oracle**, **MongoDB**, **Redis**, **Cassandra**, **DynamoDB**, **BigQuery**, and **Snowflake** using searchable **Database Engine** and **Driver** dropdowns in the connection creator.
2. **Encrypted Credentials Vault**: All saved connection configurations and passwords are encrypted on disk (`0600`) via **OpenSSH Ed25519**, **GnuPG**, or **Manual Ed25519** (X25519 ECDH + HKDF-SHA256 + ChaCha20-Poly1305 AEAD).
3. **TablePlus-Style Connection Manager**: Searchable sidebar, collapsible folders, `Shift+Click` / `Ctrl+Click` multi-select, bulk drag-and-drop organization, colored tags, URI import (`postgres://`, `mysql://`, `sqlite://`, etc.), and one-click CLI command copy (`psql`, `mysql`, `mongosh`, `redis-cli`, etc.).
4. **Inline Grid Editing & Staging Queue**: Double-click any grid cell to edit inline, add rows via the **Grid Row Composer** (`+ Row`), duplicate existing rows into the composer, highlight dirty cells/rows, preview generated SQL (`BEGIN; ... COMMIT;`), and batch-commit (`Ctrl/Cmd+S`) or discard changes.
5. **Multi-Column Sorting, Filter Bookmarks & Live Auto-Refresh**: `Shift+Click` multiple column headers for multi-column sorting, save named `WHERE` filter & sort presets under **Bookmarks**, and toggle **Live 5s** auto-refresh for real-time monitoring.
6. **Rich Cell Viewers**: Inspect complex cell values with a collapsible **JSON Tree Viewer**, **Hex / Binary Viewer**, **Image Preview** (PNG, JPEG, GIF, WebP, SVG & Base64), and **Geometry / GIS Viewer** (WKT & GeoJSON 2D vector canvas).
7. **Interactive ER Diagram Visualizer**: Explore table schemas, primary/foreign-key columns, and Bezier foreign-key relationship edges on a zoomable ER canvas with Mermaid `erDiagram` export.
8. **Foreign-Key Drill-Down & PII Safe Mode**: Follow clickable foreign-key chips into a stacked right-hand inspector sidebar, and toggle **Mask PII** to redact sensitive columns in grids and exports (`CSV`, `JSON`, `SQL INSERTs`).
9. **SQL / Query Editors, Snippets & Schema Tools**: `sqlparser` inline diagnostics, dialect-aware autocomplete, one-click `Explain` plans, **SQL Snippets**, **Schema Health Advisor**, **Schema-Aware Seed SQL**, and syntax-highlighted **Schema-to-Code Generation** (`Rust`, `TypeScript`, `Go`, `SQL DDL`).
10. **Integrated Backup & Restore Wrappers**: Run `pg_dump` / `pg_restore` / `psql`, `mongodump` / `mongorestore`, and native online SQLite `.backup` / restore workflows with live command preview.
11. **Cross-Engine Database Migration**: Translate schemas and copy batched rows across SQL, MongoDB, and Redis connections with progress tracking and logs.
12. **Embedded MCP Server (HTTP & `--mcp-stdio`)**: Expose guarded schema inspection and query tools over local HTTP JSON-RPC 2.0 (`127.0.0.1:7432/mcp`) or standalone `--mcp-stdio` stdin/stdout transport for AI agents.
13. **User-Remappable Keybindings & Theme/Font Customization**: Interactive keystroke recorder for all global and workspace shortcuts (`Settings -> Keybindings`), 4 surface themes, and OS system font pickers.

---

## Highlights

- **15 Database Engines**: Native pure-Rust drivers (`tokio-postgres`, `rusqlite`, `mysql_async`, `tiberius`, `scylla`, `mongodb`, `redis`), HTTP/REST/SigV4 adapters (ClickHouse, Oracle ORDS, DynamoDB, BigQuery, Snowflake), and CLI driver options (DuckDB, `psql`, `mysql`, etc.).
- **TablePlus-Style Workspace**: Virtualized data grid (`DataTable`), multi-column sorting, inline double-click editing with staging queue (`Cmd/Ctrl+S`), Grid Row Composer, filter bookmarks, rich cell viewers, ER diagram visualizer, foreign-key drill-down sidebar, and **PII Safe Mode** (`Mask PII`).
- **Engine-Specific Query Editors & Autocomplete**:
  - **SQL Engines**: `sqlparser` live diagnostics, keyword/table/column autocomplete, `Explain` (`EXPLAIN` / `EXPLAIN QUERY PLAN`), SQL Snippets, basic SQL formatter, and `Ctrl+Enter` execution.
  - **Redis**: Command & live key autocomplete (`RedisCompletionProvider`) with multi-type browser (`string`, `hash`, `list`, `set`, `zset`).
  - **MongoDB**: Collection & query helper autocomplete (`MongoCompletionProvider`) with document flattening.
- **Zero-Overhead Schema Tools**:
  - **Schema Health Advisor**: Live static checks for missing primary keys and unindexed foreign keys with one-click remediation SQL.
  - **Syntax-Highlighted Schema-to-Code Generator**: Instant `Rust`, `TypeScript`, `Go`, and `SQL DDL` generation from table metadata.
  - **Schema-Aware Seed SQL**: Generates ready-to-run `INSERT` rows respecting PostgreSQL/SQLite `CHECK` constraints, `pg_enum` labels, `varchar(N)` limits, defaults, and sampled parent foreign keys.
  - **Export**: Unified CSV, JSON, and SQL `INSERT` exports (saved to Downloads/Home and copied to clipboard).
- **Global Command Palette (`Ctrl+K` / `Cmd+K`, Remappable)**: Jump immediately to open tabs, saved connections, **Migration**, **Backup & Restore**, or **Settings & MCP**.
- **Embedded MCP Server**: Local HTTP JSON-RPC 2.0 server (`http://127.0.0.1:7432/mcp` by default) and standalone `--mcp-stdio` CLI mode with Bearer auth, read-only guard, allowlists, and live request log.
- **Database Migration & Backup/Restore**: Cross-engine schema translation and batched data copy, plus integrated `pg_dump` / `pg_restore`, `mongodump` / `mongorestore`, and SQLite `.backup`.

See [FEATURES.md](FEATURES.md) for the complete feature inventory and roadmap.

---

## Installation

### Option 1: Quick Install via `curl` (Recommended)

Use [`install.sh`](install.sh) or [`install.bat`](install.bat) to automatically download the latest GitHub Release archive, extract it, and install `rstablegui` on your system.

#### Linux (`x86_64`)
```bash
curl -fsSL https://raw.githubusercontent.com/dtg-lucifer/tablegui-rs/master/install.sh | bash
```
For system-wide installation (`/usr/local/bin` and `/usr/local/share`):
```bash
curl -fsSL https://raw.githubusercontent.com/dtg-lucifer/tablegui-rs/master/install.sh | sudo bash -s -- --system
```

#### Windows (`x86_64`, Command Prompt / `cmd.exe`)
```bat
curl -fsSL https://raw.githubusercontent.com/dtg-lucifer/tablegui-rs/master/install.bat -o "%TEMP%\rstablegui-install.bat" && call "%TEMP%\rstablegui-install.bat" && del /q "%TEMP%\rstablegui-install.bat"
```

---

### Option 2: Manual Install from GitHub Releases

Prebuilt Linux (`x86_64`) and Windows (`x86_64`) archives are published to the **Releases** tab on GitHub.

#### Linux (`.tar.gz` + `.desktop` launcher)
```bash
# Download and extract rstablegui-linux-x86_64.tar.gz from GitHub Releases, then:
tar -xzf rstablegui-linux-x86_64.tar.gz
cd rstablegui-linux
./scripts/install-linux.sh
```
This installs:
- Binary to `~/.local/bin/rstablegui` (add `~/.local/bin` to `PATH` if not already present)
- SVG icon to `~/.local/share/icons/hicolor/scalable/apps/rstablegui.svg`
- Application launcher entry to `~/.local/share/applications/rstablegui.desktop`

For system-wide installation (`/usr/local/bin` and `/usr/local/share`), run:
```bash
sudo ./scripts/install-linux.sh --system
```

#### Windows (`.zip` + Start Menu shortcut)
1. Download `rstablegui-windows-x86_64.zip` from GitHub Releases and extract it.
2. Open PowerShell inside the extracted folder and run:
   ```powershell
   powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -NoBuild
   ```
This installs `rstablegui.exe` to `%LOCALAPPDATA%\rstablegui\bin`, adds it to your user `PATH`, and creates a Start Menu shortcut.

---

### Option 3: Build & Install from Source

#### Prerequisites (Linux)
- **Rust toolchain** (`rustup` / `cargo` stable, Rust 2024 edition)
- System libraries required by GPUI & desktop integration:
  - **Arch Linux**:
    ```bash
    sudo pacman -S --needed base-devel pkgconf fontconfig freetype2 libxkbcommon libxkbcommon-x11 wayland libxcb openssl
    ```
  - **Ubuntu / Debian**:
    ```bash
    sudo apt-get update && sudo apt-get install -y \
      build-essential pkg-config libfontconfig1-dev libfreetype-dev \
      libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libxcb1-dev \
      libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libssl-dev desktop-file-utils
    ```

#### Build & Install (Linux)
```bash
git clone <your-repo-url> rstablegui
cd rstablegui

# Run tests and stage optimized release bundle into dist/rstablegui-linux/
./scripts/build.sh --release --test

# Install binary, icon, and .desktop entry for your user (~/.local)
./scripts/install-linux.sh
```
> **Note:** `scripts/build.sh` automatically configures `PKG_CONFIG_PATH` across `/usr/lib/pkgconfig` and `/usr/share/pkgconfig` so `fontconfig` resolves cleanly across Linux distributions.

#### Build & Install (Windows)
Ensure Visual Studio C++ Build Tools and the Rust MSVC toolchain are installed:
```powershell
git clone <your-repo-url> rstablegui
cd rstablegui
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1
```

---

## Uninstalling

### Linux
Run the uninstall script to remove the `rstablegui` binary, SVG icon, and `.desktop` launcher:
```bash
# User-local installation (~/.local)
./scripts/uninstall-linux.sh

# System-wide installation (/usr/local)
sudo ./scripts/uninstall-linux.sh --system
```
By default, your saved settings and encrypted connection vault (`~/.config/rstablegui`) are preserved. To delete them as well, pass `--purge-config`:
```bash
./scripts/uninstall-linux.sh --purge-config
```

### Windows
Run the PowerShell uninstall script to remove `%LOCALAPPDATA%\rstablegui`, the Start Menu shortcut, and the user `PATH` entry:
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1
```
By default, your saved settings and encrypted connection vault (`%APPDATA%\rstablegui`) are preserved. To delete them as well, pass `-PurgeConfig`:
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1 -PurgeConfig
```

---

## CI/CD Workflows

- **CI** ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)): Validates `packaging/linux/rstablegui.desktop`, checks compilation (`cargo check --all-targets`), runs tests (`cargo test`), and verifies release builds on both `ubuntu-latest` and `windows-latest`.
- **Release** ([`.github/workflows/release.yml`](.github/workflows/release.yml)): Triggered manually via `workflow_dispatch` (with an optional `version` input, falling back to `Cargo.toml` when omitted); builds `rstablegui-linux-x86_64.tar.gz` and `rstablegui-windows-x86_64.zip` and publishes them inside a full GitHub Release named `Latest-v<version>`. Normal pushes to `main`/`master` only run CI.
