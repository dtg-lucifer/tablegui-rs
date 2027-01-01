# rstablegui

A minimalistic, TablePlus-inspired multi-database client built with **Rust** and **GPUI (`gpui 0.3.0`)**.

Supports **PostgreSQL**, **SQLite**, **MongoDB**, and **Redis** with hardware-accelerated rendering, an encrypted credential vault (SSH Ed25519 / GPG / Manual Ed25519), Zed-style colored tabs, an embedded **MCP server**, cross-engine database migration, and zero-overhead developer tooling.

---

## Table of Contents

- [Screenshots](#screenshots) (full tour in [GALLERY.md](GALLERY.md))
- [Highlights](#highlights)
- [Installation](#installation)
  - [Option 1: Install from GitHub Releases (Prebuilt Binaries)](#option-1-install-from-github-releases-prebuilt-binaries)
  - [Option 2: Build & Install from Source](#option-2-build--install-from-source)
- [Uninstalling](#uninstalling)
  - [Linux](#linux)
  - [Windows](#windows)
- [CI/CD Workflows](#cicd-workflows)

---

## Screenshots

### Connection Manager & Folder Organization
Organize PostgreSQL, SQLite, MongoDB, and Redis connections into collapsible folders with tags, custom tab colors, `Shift+Click` range multi-select, drag-and-drop grouping, and live connection testing.

![Connections Manager](docs/screenshots/connections.png)

### Workspace, Data Browser & Foreign-Key Drill-Down
Virtualized data grid with Zed-style colored tabs, clickable foreign-key chips (`->`), stacked **Foreign Key Inspector** sidebar, and bottom inline cell editing.

![PostgreSQL Data Browser & FK Drill-Down](docs/screenshots/postgres-data-fk.png)

> **More Screenshots:** View the full gallery covering **First-Launch Vault Setup**, **URL Import**, **PII Safe Mode**, **Structure & Schema Health Advisor**, **Codegen**, **SQL Editor & EXPLAIN**, **Redis Multi-Type Browser**, **Command Palette**, **Database Migration**, and **Settings & Embedded MCP Server** in **[GALLERY.md](GALLERY.md)**.

---

## Highlights

- **4 Database Engines**: PostgreSQL (`tokio-postgres`), SQLite (`rusqlite` bundled), MongoDB (`mongodb`), and Redis (`redis`).
- **TablePlus-Style Workspace**: Virtualized data grid (`DataTable`), column sorting/resizing, foreign-key drill-down sidebar, inline cell editing & deletion, right-click row/table context menus, and **PII Safe Mode** (`Mask PII`) for screen-sharing.
- **Engine-Specific Query Editors & Autocomplete**:
  - **PostgreSQL / SQLite**: `sqlparser` live diagnostics, SQL keyword/table/column autocomplete, `Explain` (`EXPLAIN` / `EXPLAIN QUERY PLAN`), basic SQL formatter, and `Ctrl+Enter` execution.
  - **Redis**: Command & live key autocomplete (`RedisCompletionProvider`) with multi-type browser (`string`, `hash`, `list`, `set`, `zset`).
  - **MongoDB**: Collection & query helper autocomplete (`MongoCompletionProvider`) with document flattening.
- **Zero-Overhead Schema Tools**:
  - **Schema Health Advisor**: Live static checks for missing primary keys and unindexed foreign keys with one-click remediation SQL.
  - **Syntax-Highlighted Schema-to-Code Generator**: Instant `Rust`, `TypeScript`, `Go`, and `SQL DDL` generation from table metadata.
  - **Schema-Aware Seed SQL**: Generates ready-to-run `INSERT` rows respecting PostgreSQL/SQLite `CHECK` constraints, `pg_enum` labels, `varchar(N)` limits, defaults, and sampled parent foreign keys.
  - **Export**: Unified CSV, JSON, and SQL `INSERT` exports (saved to Downloads/Home and copied to clipboard).
- **Global Command Palette (`Ctrl+K` / `Cmd+K`)**: Jump immediately to open tabs, saved connections, **Migration**, or **Settings & MCP**.
- **Embedded MCP Server**: Local HTTP JSON-RPC 2.0 server (`http://127.0.0.1:7432/mcp` by default) with Bearer auth, read-only guard, allowlists, and live request log.
- **Database Migration**: Cross-engine schema translation and batched data copy across PostgreSQL, SQLite, MongoDB, and Redis.

See [FEATURES.md](FEATURES.md) for the complete feature inventory and roadmap.

---

## Installation

### Option 1: Install from GitHub Releases (Prebuilt Binaries)

Every push and tagged release publishes prebuilt Linux (`x86_64`) and Windows (`x86_64`) archives to the **Releases** tab on GitHub.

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

### Option 2: Build & Install from Source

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
- **Release** ([`.github/workflows/release.yml`](.github/workflows/release.yml)): Triggered automatically on pushes to `main`/`master` and on `v*` tags; builds `rstablegui-linux-x86_64.tar.gz` and `rstablegui-windows-x86_64.zip` and publishes them to the GitHub **Releases** tab.
