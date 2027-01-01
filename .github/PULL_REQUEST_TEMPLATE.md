## Summary

<!-- Briefly describe what this pull request changes and why. -->

## Related Issue

<!-- Link the issue this PR addresses, e.g., Fixes #123 or Relates to #456. -->

Fixes #

## Type of Change

- [ ] Bug fix (non-breaking change fixing an issue)
- [ ] New feature (non-breaking change adding functionality)
- [ ] UI / UX or theme improvement
- [ ] Database driver / engine support
- [ ] Performance or refactoring change
- [ ] Packaging / CI / documentation update
- [ ] Breaking change (explain impact and migration steps below)

## Affected Area

<!-- Check or list the components / engines touched by this PR. -->

- [ ] Connection Manager / Encrypted Vault
- [ ] Workspace / Data Grid / Inline Editing
- [ ] Query Editor / Autocomplete / Explain
- [ ] Schema Tools / ER Diagram / Codegen / Health Advisor
- [ ] Backup & Restore / Cross-Engine Migration
- [ ] Embedded MCP Server (`HTTP` / `--mcp-stdio`)
- [ ] Settings / Keybindings / Installer / Packaging

## Verification

Please describe the tests and checks you ran locally (matching `.github/workflows/ci.yml`):

- [ ] `cargo check --all-targets`
- [ ] `cargo test`
- [ ] `cargo clippy --all-targets` / `cargo fmt --check`
- [ ] `desktop-file-validate packaging/linux/rstablegui.desktop` (if Linux packaging changed)
- [ ] Tested manually in the GUI (specify OS & database engine below)

**Environment tested on:**
- **OS / Display:** <!-- e.g., Ubuntu 24.04 (Wayland), Windows 11 -->
- **Database Engine(s):** <!-- e.g., PostgreSQL 16, SQLite, Redis -->

## Screenshots / Demo (if applicable)

<!-- Add before/after screenshots or recordings for any UI changes. -->

## Checklist

- [ ] My changes follow the existing code style and architecture
- [ ] I have added or updated tests where appropriate
- [ ] I have updated documentation (`README.md`, `FEATURES.md`, etc.) if user-facing behavior changed
- [ ] No real credentials, secrets, or sensitive test data are included in the diff
