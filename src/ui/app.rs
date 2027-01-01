use crate::crypto::{self, EncryptedVaultFile, UnlockSecret};
use crate::keybindings;
use crate::mcp::{self, McpOpenTabSummary, McpServerHandle, McpSharedState, McpUiCommand, McpUiTarget};
use crate::models::{AppSettings, ConnectionConfig, VaultData};
use crate::ui::backup_view::BackupView;
use crate::ui::components::{
    BadgeTone, btn_icon, btn_outline, driver_badge, rail_nav_button, shadcn_badge,
};
use crate::ui::connection_manager::{ConnectionManagerEvent, ConnectionManagerView};
use crate::ui::first_launch::{VaultAuthEvent, VaultGateView};
use crate::ui::mcp_view::{McpView, McpViewEvent};
use crate::ui::migration_view::MigrationView;
use crate::ui::settings_view::{SettingsEvent, SettingsView};
use crate::ui::theme::{apply_settings_to_theme, parse_hex_hsla};
use crate::ui::workspace::{ConnectionWorkspace, WorkspaceEvent, WorkspaceMode};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use uuid::Uuid;

#[derive(Debug, Clone)]
enum PaletteAction {
    SwitchTab(String),
    OpenConn(ConnectionConfig),
    GoConnections,
    GoMigration,
    GoBackup,
    GoSettings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivePage {
    Connections,
    Workspace(String), // tab_id
    Migration,
    Backup,
    Settings,
}

pub struct OpenTab {
    pub tab_id: String,
    pub connection: ConnectionConfig,
    pub workspace: Entity<ConnectionWorkspace>,
}

pub struct AppShell {
    pub settings: AppSettings,
    pub unlocked: bool,
    pub vault_header: Option<EncryptedVaultFile>,
    pub vault_data: VaultData,
    pub unlock_secret: UnlockSecret,

    pub gate_view: Option<Entity<VaultGateView>>,
    pub conn_manager: Option<Entity<ConnectionManagerView>>,
    pub migration_view: Option<Entity<MigrationView>>,
    pub backup_view: Option<Entity<BackupView>>,
    pub mcp_view: Option<Entity<McpView>>,
    pub settings_view: Option<Entity<SettingsView>>,

    pub open_tabs: Vec<OpenTab>,
    pub active_page: ActivePage,

    pub mcp_shared: McpSharedState,
    pub mcp_handle: Option<McpServerHandle>,
    pub mcp_error: Option<String>,
    pub vault_error: Option<String>,

    // Global Ctrl+K / Cmd+K Command Palette (renders only when toggled open)
    pub palette_open: bool,
    pub palette_input: Entity<InputState>,
    pub palette_query: String,

    _subs: Vec<Subscription>,
}

impl AppShell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = crate::settings::load_settings();
        apply_settings_to_theme(&settings, cx);

        let mcp_shared = McpSharedState::new(VaultData::default(), settings.mcp.clone());
        let palette_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Jump to connection, open tab, Migration, or Settings...")
        });
        let palette_sub = cx.subscribe_in(&palette_input, window, |this, input, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Change => {
                    this.palette_query = input.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some((_, _, _, action)) = this.palette_entries().into_iter().next() {
                        this.execute_palette_action(action, window, cx);
                    }
                }
                _ => {}
            }
        });

        let weak_shell = cx.entity().downgrade();
        let key_intercept_sub = cx.intercept_keystrokes(move |ev, window, cx| {
            let Some(ent) = weak_shell.upgrade() else {
                return;
            };
            let ks = ev.keystroke.clone();
            let handled = ent.update(cx, |this, cx| {
                // If Settings -> Keybindings is recording a new shortcut, let it capture first.
                if let Some(sv) = &this.settings_view {
                    let captured = sv.update(cx, |v, cx| v.capture_recorded_keystroke(&ks, cx));
                    if captured {
                        return true;
                    }
                }

                if ks.key.eq_ignore_ascii_case("escape") {
                    if this.palette_open {
                        this.palette_open = false;
                        cx.notify();
                        return true;
                    }
                    if let ActivePage::Workspace(tid) = &this.active_page {
                        if let Some(tab) = this.open_tabs.iter().find(|t| &t.tab_id == tid) {
                            let ws_handled = tab.workspace.update(cx, |ws, cx| {
                                if ws.cell_viewer.is_some() {
                                    ws.cell_viewer = None;
                                    cx.notify();
                                    true
                                } else if ws.inline_edit.is_some() {
                                    ws.cancel_inline_edit(cx);
                                    true
                                } else {
                                    false
                                }
                            });
                            if ws_handled {
                                return true;
                            }
                        }
                    }
                    return false;
                }

                if !this.unlocked {
                    return false;
                }

                let kb = this.settings.keybindings.clone();
                if keybindings::matches_shortcut(&ks, &kb.command_palette) {
                    this.toggle_palette(window, cx);
                    return true;
                }
                if keybindings::matches_shortcut(&ks, &kb.new_connection) {
                    this.active_page = ActivePage::Connections;
                    if let Some(cm) = &this.conn_manager {
                        cm.update(cx, |cm, cx| {
                            cm.create_new_connection(
                                crate::models::DbDriver::Postgres,
                                None,
                                window,
                                cx,
                            );
                        });
                    }
                    cx.notify();
                    return true;
                }
                if keybindings::matches_shortcut(&ks, &kb.close_tab) {
                    if let ActivePage::Workspace(tid) = this.active_page.clone() {
                        this.close_tab(&tid, cx);
                        return true;
                    }
                }

                if let ActivePage::Workspace(tid) = &this.active_page {
                    if let Some(tab) = this.open_tabs.iter().find(|t| &t.tab_id == tid) {
                        let ws = tab.workspace.clone();
                        if keybindings::matches_shortcut(&ks, &kb.commit_edits) {
                            ws.update(cx, |ws, cx| {
                                if ws.pending_changes_count() > 0 {
                                    ws.commit_staged_changes(cx);
                                }
                            });
                            return true;
                        }
                        if keybindings::matches_shortcut(&ks, &kb.run_query) {
                            ws.update(cx, |ws, cx| {
                                if ws.mode == WorkspaceMode::Sql {
                                    ws.run_sql_query(cx);
                                }
                            });
                            return true;
                        }
                        if keybindings::matches_shortcut(&ks, &kb.refresh_data) {
                            ws.update(cx, |ws, cx| {
                                ws.load_data(cx);
                            });
                            return true;
                        }
                        if keybindings::matches_shortcut(&ks, &kb.explain_query) {
                            ws.update(cx, |ws, cx| {
                                if ws.mode == WorkspaceMode::Sql {
                                    ws.run_explain_query(cx);
                                }
                            });
                            return true;
                        }
                        if keybindings::matches_shortcut(&ks, &kb.format_sql) {
                            ws.update(cx, |ws, cx| {
                                if ws.mode == WorkspaceMode::Sql && ws.config.driver.is_sql() {
                                    let fmt = crate::sql_intel::format_sql_basic(
                                        &ws.sql_editor.read(cx).value(),
                                    );
                                    ws.sql_editor
                                        .update(cx, |ed, cx| ed.set_value(&fmt, window, cx));
                                }
                            });
                            return true;
                        }
                        if keybindings::matches_shortcut(&ks, &kb.toggle_safe_mode) {
                            ws.update(cx, |ws, cx| {
                                ws.toggle_safe_mode(cx);
                            });
                            return true;
                        }
                    }
                }
                false
            });
            if handled {
                cx.stop_propagation();
            }
        });

        let mut shell = Self {
            settings,
            unlocked: false,
            vault_header: None,
            vault_data: VaultData::default(),
            unlock_secret: UnlockSecret::None,
            gate_view: None,
            conn_manager: None,
            migration_view: None,
            backup_view: None,
            mcp_view: None,
            settings_view: None,
            open_tabs: Vec::new(),
            active_page: ActivePage::Connections,
            mcp_shared,
            mcp_handle: None,
            mcp_error: None,
            vault_error: None,
            palette_open: false,
            palette_input,
            palette_query: String::new(),
            _subs: vec![palette_sub, key_intercept_sub],
        };

        if !crypto::vault_exists() {
            shell.show_gate(None, None, window, cx);
        } else if let Some((header, data, secret)) = crypto::try_auto_unlock() {
            shell.on_vault_unlocked(header, data, secret, window, cx);
        } else {
            match crypto::read_vault_header() {
                Ok(header) => shell.show_gate(Some(header), None, window, cx),
                Err(_) => shell.show_gate(None, None, window, cx),
            }
        }

        shell
    }

    fn show_gate(
        &mut self,
        header: Option<EncryptedVaultFile>,
        preserve_data: Option<VaultData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unlocked = false;
        self.open_tabs.clear();
        self.mcp_handle = None;
        let gate = cx.new(|cx| match header {
            Some(h) => VaultGateView::new_unlock(h, window, cx),
            None => VaultGateView::new_first_launch(preserve_data, window, cx),
        });
        let sub = cx.subscribe_in(&gate, window, |this, _, ev, window, cx| {
            let VaultAuthEvent::Unlocked {
                vault_file,
                data,
                secret,
            } = ev;
            this.on_vault_unlocked(vault_file.clone(), data.clone(), secret.clone(), window, cx);
        });
        self._subs.push(sub);
        self.gate_view = Some(gate);
        cx.notify();
    }

    fn on_vault_unlocked(
        &mut self,
        vault_file: EncryptedVaultFile,
        data: VaultData,
        secret: UnlockSecret,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unlocked = true;
        self.gate_view = None;
        self.vault_header = Some(vault_file.clone());
        self.vault_data = data.clone();
        self.unlock_secret = secret.clone();
        self.mcp_shared.update_vault(data.clone());
        self.mcp_shared.enable_persistence(
            Some((vault_file.clone(), secret)),
            self.settings.saved_filters.clone(),
        );
        let (mcp_ui_tx, mut mcp_ui_rx) = futures::channel::mpsc::unbounded::<McpUiCommand>();
        self.mcp_shared.set_ui_sender(mcp_ui_tx);
        cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(cmd) = mcp_ui_rx.next().await {
                let Ok(_) = this.update_in(cx, |this, window, cx| {
                    this.handle_mcp_ui_command(cmd, window, cx);
                }) else {
                    break;
                };
            }
        })
        .detach();

        let cm = cx.new(|cx| ConnectionManagerView::new(data.clone(), window, cx));
        let cm_sub = cx.subscribe_in(&cm, window, |this, _, ev, window, cx| match ev {
            ConnectionManagerEvent::SaveVault(new_data) => {
                this.persist_vault(new_data.clone(), cx);
            }
            ConnectionManagerEvent::ConnectTo(conn) => {
                this.open_connection_tab(conn.clone(), window, cx);
            }
        });

        let mig = cx.new(|_| MigrationView::new(data.connections.clone()));
        let bkp = cx.new(|cx| BackupView::new(data.connections.clone(), window, cx));

        self.restart_mcp_server();
        let mcp_running = self.mcp_handle.is_some();
        let mcp_settings_init = self.settings.mcp.clone();
        let mcp_shared_init = self.mcp_shared.clone();
        let mcp_v = cx.new(|cx| {
            McpView::new(
                mcp_settings_init,
                data.connections.clone(),
                mcp_shared_init,
                mcp_running,
                window,
                cx,
            )
        });
        let mcp_sub = cx.subscribe_in(&mcp_v, window, |this, _, ev, _, cx| {
            let McpViewEvent::ApplySettings(mcp_cfg) = ev;
            this.settings.mcp = mcp_cfg.clone();
            let _ = crate::settings::save_settings(&this.settings);
            this.mcp_shared.update_settings(mcp_cfg.clone());
            this.restart_mcp_server();
            let running = this.mcp_handle.is_some();
            let msg = this.mcp_error.clone();
            if let Some(mv) = &this.mcp_view {
                mv.update(cx, |v, cx| {
                    v.sync_state(this.vault_data.connections.clone(), running, msg, cx);
                });
            }
            cx.notify();
        });

        let set_v = cx.new(|cx| {
            SettingsView::new(
                self.settings.clone(),
                Some(vault_file),
                mcp_v.clone(),
                window,
                cx,
            )
        });
        let set_sub = cx.subscribe_in(&set_v, window, |this, _, ev, window, cx| match ev {
            SettingsEvent::Updated(new_settings) => {
                this.settings = new_settings.clone();
                for tab in &this.open_tabs {
                    tab.workspace.update(cx, |ws, cx| {
                        ws.page_size = new_settings.page_size.max(25);
                        ws.keybindings = new_settings.keybindings.clone();
                        cx.notify();
                    });
                }
                cx.notify();
            }
            SettingsEvent::LockVault => {
                let header = this.vault_header.clone();
                this.show_gate(header, None, window, cx);
            }
            SettingsEvent::ReconfigureEncryption => {
                let existing = Some(this.vault_data.clone());
                this.show_gate(None, existing, window, cx);
            }
        });

        self._subs.push(cm_sub);
        self._subs.push(mcp_sub);
        self._subs.push(set_sub);

        self.conn_manager = Some(cm);
        self.migration_view = Some(mig);
        self.backup_view = Some(bkp);
        self.mcp_view = Some(mcp_v);
        self.settings_view = Some(set_v);
        self.active_page = ActivePage::Connections;
        self.sync_mcp_ui_snapshot();
        cx.notify();
    }

    fn sync_mcp_ui_snapshot(&self) {
        let active_str = match &self.active_page {
            ActivePage::Connections => "connections".to_string(),
            ActivePage::Migration => "migration".to_string(),
            ActivePage::Backup => "backup".to_string(),
            ActivePage::Settings => "settings".to_string(),
            ActivePage::Workspace(tid) => format!("workspace:{tid}"),
        };
        let tabs: Vec<McpOpenTabSummary> = self
            .open_tabs
            .iter()
            .map(|t| McpOpenTabSummary {
                tab_id: t.tab_id.clone(),
                connection_id: t.connection.id.clone(),
                connection_name: t.connection.name.clone(),
                driver: t.connection.driver.display_name().to_string(),
            })
            .collect();
        self.mcp_shared.update_ui_snapshot(active_str, tabs);
    }

    fn handle_mcp_ui_command(
        &mut self,
        cmd: McpUiCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            McpUiCommand::VaultUpdated(new_data) => {
                self.vault_data = new_data.clone();
                if let Some(cm) = &self.conn_manager {
                    cm.update(cx, |c, cx| c.sync_vault(new_data.clone(), window, cx));
                }
                if let Some(mig) = &self.migration_view {
                    mig.update(cx, |m, cx| m.update_connections(new_data.connections.clone(), cx));
                }
                if let Some(bkp) = &self.backup_view {
                    bkp.update(cx, |b, cx| b.update_connections(new_data.connections.clone(), cx));
                }
                if let Some(mv) = &self.mcp_view {
                    let running = self.mcp_handle.is_some();
                    mv.update(cx, |v, cx| {
                        v.sync_state(new_data.connections.clone(), running, None, cx);
                    });
                }
                if let Ok(new_header) = crypto::read_vault_header() {
                    self.vault_header = Some(new_header.clone());
                    if let Some(sv) = &self.settings_view {
                        sv.update(cx, |v, cx| v.refresh_vault_header(Some(new_header), cx));
                    }
                }
            }
            McpUiCommand::FiltersUpdated(filters) => {
                self.settings.saved_filters = filters.clone();
                for tab in &self.open_tabs {
                    tab.workspace.update(cx, |w, cx| {
                        w.saved_filters = filters.clone();
                        cx.notify();
                    });
                }
            }
            McpUiCommand::Navigate(target) => match target {
                McpUiTarget::Connections => self.active_page = ActivePage::Connections,
                McpUiTarget::Migration => self.active_page = ActivePage::Migration,
                McpUiTarget::Backup => self.active_page = ActivePage::Backup,
                McpUiTarget::Settings => self.active_page = ActivePage::Settings,
                McpUiTarget::OpenConnection {
                    connection_id,
                    object_name,
                    mode,
                } => {
                    if let Some(conn) = self
                        .vault_data
                        .connections
                        .iter()
                        .find(|c| c.id == connection_id)
                        .cloned()
                    {
                        self.open_connection_tab(conn, window, cx);
                        if let ActivePage::Workspace(tid) = &self.active_page {
                            if let Some(tab) = self.open_tabs.iter().find(|t| &t.tab_id == tid) {
                                tab.workspace.update(cx, |ws, cx| {
                                    if let Some(m) = mode.as_deref() {
                                        ws.mode = match m {
                                            "structure" => WorkspaceMode::Structure,
                                            "er" => {
                                                ws.load_er_diagram(cx);
                                                WorkspaceMode::Diagram
                                            }
                                            "sql" => WorkspaceMode::Sql,
                                            _ => WorkspaceMode::Data,
                                        };
                                    }
                                    if let Some(obj_name) = object_name.as_deref() {
                                        if let Some(obj) = ws
                                            .objects
                                            .iter()
                                            .find(|o| o.name == obj_name)
                                            .cloned()
                                        {
                                            ws.select_object(obj, cx);
                                        }
                                    }
                                    cx.notify();
                                });
                            }
                        }
                    }
                }
            },
            McpUiCommand::Refresh => {
                if let ActivePage::Workspace(tid) = &self.active_page {
                    if let Some(tab) = self.open_tabs.iter().find(|t| &t.tab_id == tid) {
                        tab.workspace.update(cx, |ws, cx| {
                            ws.refresh_objects(cx);
                            ws.load_data(cx);
                        });
                    }
                }
            }
        }
        self.sync_mcp_ui_snapshot();
        cx.notify();
    }

    fn persist_vault(&mut self, new_data: VaultData, cx: &mut Context<Self>) {
        self.vault_data = new_data.clone();
        self.mcp_shared.update_vault(new_data.clone());
        if let Some(mig) = &self.migration_view {
            mig.update(cx, |m, cx| m.update_connections(new_data.connections.clone(), cx));
        }
        if let Some(bkp) = &self.backup_view {
            bkp.update(cx, |b, cx| b.update_connections(new_data.connections.clone(), cx));
        }
        if let Some(mv) = &self.mcp_view {
            let running = self.mcp_handle.is_some();
            mv.update(cx, |v, cx| {
                v.sync_state(new_data.connections.clone(), running, None, cx);
            });
        }

        if let Some(header) = &self.vault_header {
            let gpg_pass = match &self.unlock_secret {
                UnlockSecret::GpgPassphrase(p) => Some(p.as_str()),
                _ => None,
            };
            if let Err(e) = crypto::encrypt_and_save_vault(&header.method, &new_data, gpg_pass) {
                self.vault_error = Some(format!("Failed to save encrypted vault: {e:#}"));
            } else {
                self.vault_error = None;
                if let Ok(new_header) = crypto::read_vault_header() {
                    self.vault_header = Some(new_header.clone());
                    self.mcp_shared.enable_persistence(
                        Some((new_header.clone(), self.unlock_secret.clone())),
                        self.settings.saved_filters.clone(),
                    );
                    if let Some(sv) = &self.settings_view {
                        sv.update(cx, |v, cx| v.refresh_vault_header(Some(new_header), cx));
                    }
                }
            }
        }
        cx.notify();
    }

    fn restart_mcp_server(&mut self) {
        if let Some(mut handle) = self.mcp_handle.take() {
            handle.stop();
        }
        self.mcp_error = None;
        if self.settings.mcp.enabled {
            match mcp::start_mcp_server(self.mcp_shared.clone()) {
                Ok(handle) => {
                    self.mcp_handle = Some(handle);
                }
                Err(e) => {
                    self.mcp_error = Some(format!("{e:#}"));
                }
            }
        }
    }

    fn open_connection_tab(
        &mut self,
        conn: ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page_size = self.settings.page_size;
        let kb = self.settings.keybindings.clone();
        let filters = self.settings.saved_filters.clone();
        // Focus existing tab if already open for the same connection ID; recreate if endpoint changed
        if let Some(idx) = self
            .open_tabs
            .iter()
            .position(|t| t.connection.id == conn.id)
        {
            let same_endpoint = self.open_tabs[idx].connection.same_endpoint(&conn);
            let tid = self.open_tabs[idx].tab_id.clone();
            self.open_tabs[idx].connection = conn.clone();
            if !same_endpoint {
                let ws = cx.new(|cx| {
                    ConnectionWorkspace::new(tid.clone(), conn, page_size, kb, filters, window, cx)
                });
                self.subscribe_workspace(&ws, window, cx);
                self.open_tabs[idx].workspace = ws;
            }
            self.active_page = ActivePage::Workspace(tid);
            cx.notify();
            return;
        }

        let tab_id = Uuid::new_v4().to_string();
        let tid = tab_id.clone();
        let cfg = conn.clone();
        let workspace =
            cx.new(|cx| ConnectionWorkspace::new(tid, cfg, page_size, kb, filters, window, cx));
        self.subscribe_workspace(&workspace, window, cx);

        self.open_tabs.push(OpenTab {
            tab_id: tab_id.clone(),
            connection: conn,
            workspace,
        });
        self.active_page = ActivePage::Workspace(tab_id);
        cx.notify();
    }

    fn subscribe_workspace(
        &mut self,
        ws: &Entity<ConnectionWorkspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe_in(ws, window, |this, _, ev: &WorkspaceEvent, _, cx| {
            match ev {
                WorkspaceEvent::SaveFilter(flt) => {
                    this.settings.saved_filters.push(flt.clone());
                    let _ = crate::settings::save_settings(&this.settings);
                }
                WorkspaceEvent::DeleteFilter(id) => {
                    this.settings.saved_filters.retain(|f| &f.id != id);
                    let _ = crate::settings::save_settings(&this.settings);
                }
            }
            let filters = this.settings.saved_filters.clone();
            for tab in &this.open_tabs {
                tab.workspace.update(cx, |w, cx| {
                    w.saved_filters = filters.clone();
                    cx.notify();
                });
            }
        });
        self._subs.push(sub);
    }

    fn close_other_tabs(&mut self, keep_tab_id: &str, cx: &mut Context<Self>) {
        self.open_tabs.retain(|t| t.tab_id == keep_tab_id);
        self.active_page = ActivePage::Workspace(keep_tab_id.to_string());
        cx.notify();
    }

    fn palette_entries(&self) -> Vec<(String, String, &'static str, PaletteAction)> {
        let q = self.palette_query.trim().to_lowercase();
        let mut entries: Vec<(String, String, &'static str, PaletteAction)> = Vec::new();

        for tab in &self.open_tabs {
            let hay = format!(
                "{} {} {}",
                tab.connection.name,
                tab.connection.driver.display_name(),
                tab.connection.subtitle()
            )
            .to_lowercase();
            if q.is_empty() || hay.contains(&q) {
                entries.push((
                    tab.connection.name.clone(),
                    format!(
                        "Active Tab · {} · {}",
                        tab.connection.driver.display_name(),
                        tab.connection.subtitle()
                    ),
                    "TAB",
                    PaletteAction::SwitchTab(tab.tab_id.clone()),
                ));
            }
        }

        for conn in &self.vault_data.connections {
            let hay = format!(
                "{} {} {} {} {}",
                conn.name,
                conn.group,
                conn.tags.join(" "),
                conn.driver.display_name(),
                conn.subtitle()
            )
            .to_lowercase();
            if q.is_empty() || hay.contains(&q) {
                entries.push((
                    conn.name.clone(),
                    format!(
                        "{} · {}{}",
                        conn.driver.display_name(),
                        conn.subtitle(),
                        if conn.group.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", conn.group)
                        }
                    ),
                    conn.driver.short_badge(),
                    PaletteAction::OpenConn(conn.clone()),
                ));
            }
        }

        for (title, sub, kind, act) in [
            (
                "Connections Manager",
                "Create, import, edit, or group database connections",
                "VIEW",
                PaletteAction::GoConnections,
            ),
            (
                "Database Migration",
                "Copy schema and data between any supported database sources",
                "VIEW",
                PaletteAction::GoMigration,
            ),
            (
                "Database Backup & Restore",
                "pg_dump / pg_restore, mongodump / mongorestore, and SQLite .backup",
                "VIEW",
                PaletteAction::GoBackup,
            ),
            (
                "Settings & MCP Server",
                "Appearance, Editor, Keybindings, Vault encryption, and MCP Server",
                "VIEW",
                PaletteAction::GoSettings,
            ),
        ] {
            if q.is_empty() || title.to_lowercase().contains(&q) || sub.to_lowercase().contains(&q)
            {
                entries.push((title.to_string(), sub.to_string(), kind, act));
            }
        }

        entries.truncate(12);
        entries
    }

    fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_open = false;
        match action {
            PaletteAction::SwitchTab(tid) => {
                self.active_page = ActivePage::Workspace(tid);
            }
            PaletteAction::OpenConn(cfg) => {
                self.open_connection_tab(cfg, window, cx);
            }
            PaletteAction::GoConnections => {
                self.active_page = ActivePage::Connections;
            }
            PaletteAction::GoMigration => {
                self.active_page = ActivePage::Migration;
            }
            PaletteAction::GoBackup => {
                self.active_page = ActivePage::Backup;
            }
            PaletteAction::GoSettings => {
                self.active_page = ActivePage::Settings;
            }
        }
        cx.notify();
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.unlocked {
            return;
        }
        self.palette_open = !self.palette_open;
        if self.palette_open {
            self.palette_query.clear();
            self.palette_input.update(cx, |inp, cx| {
                inp.set_value("", window, cx);
            });
            self.palette_input.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn close_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        let Some(pos) = self.open_tabs.iter().position(|t| t.tab_id == tab_id) else {
            return;
        };
        self.open_tabs.remove(pos);
        if self.active_page == ActivePage::Workspace(tab_id.to_string()) {
            if let Some(next) = self
                .open_tabs
                .get(pos)
                .or_else(|| pos.checked_sub(1).and_then(|i| self.open_tabs.get(i)))
            {
                self.active_page = ActivePage::Workspace(next.tab_id.clone());
            } else {
                self.active_page = ActivePage::Connections;
            }
        }
        cx.notify();
    }
}

impl Render for AppShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();

        if !self.unlocked {
            return div()
                .size_full()
                .when_some(self.gate_view.clone(), |this, gate| this.child(gate))
                .into_any_element();
        }
        self.sync_mcp_ui_snapshot();

        // Zed-style colored tab bar + right-side feature tools
        let is_connections = self.active_page == ActivePage::Connections;

        let mut tab_strip = h_flex()
            .flex_1()
            .h_full()
            .items_center()
            .overflow_x_scrollbar()
            .child(
                // Connections Home tab
                div()
                    .id(SharedString::from("tab-home-connections"))
                    .h_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .border_r_1()
                    .border_color(theme.border)
                    .bg(if is_connections {
                        theme.tab_active
                    } else {
                        theme.tab
                    })
                    .hover(|s| s.bg(theme.tab_active.opacity(0.7)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_page = ActivePage::Connections;
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::LayoutDashboard).size_3p5())
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if is_connections {
                                gpui_kit::FontWeight::SEMIBOLD
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .text_color(if is_connections {
                                theme.tab_active_foreground
                            } else {
                                theme.tab_foreground
                            })
                            .child("Connections"),
                    ),
            );

        for (idx, tab) in self.open_tabs.iter().enumerate() {
            let active = self.active_page == ActivePage::Workspace(tab.tab_id.clone());
            let tab_color = parse_hex_hsla(&tab.connection.color);
            let tid_select = tab.tab_id.clone();
            let tid_close = tab.tab_id.clone();
            let tid_menu_refresh = tab.tab_id.clone();
            let tid_menu_close = tab.tab_id.clone();
            let tid_menu_others = tab.tab_id.clone();
            let ws_refresh = tab.workspace.clone();
            let ent_tab = cx.entity();
            let tag_pill = tab.connection.primary_tag().map(|t| t.to_string());

            tab_strip = tab_strip.child(
                div()
                    .id(("conn-tab", idx))
                    .h_full()
                    .relative()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(theme.border)
                    .bg(if active {
                        theme.tab_active
                    } else {
                        tab_color.opacity(0.08)
                    })
                    .hover(|s| {
                        if active {
                            s
                        } else {
                            s.bg(tab_color.opacity(0.16))
                        }
                    })
                    // Top Zed-style colored accent bar on each connection tab
                    .child(
                        div()
                            .w_full()
                            .h(px(if active { 3.0 } else { 2.0 }))
                            .bg(if active {
                                tab_color
                            } else {
                                tab_color.opacity(0.55)
                            }),
                    )
                    .child(
                        h_flex()
                            .id(("conn-tab-body", idx))
                            .flex_1()
                            .px_2p5()
                            .gap_2()
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_page = ActivePage::Workspace(tid_select.clone());
                                cx.notify();
                            }))
                            .context_menu(move |menu, _, _| {
                                let e_ref = ent_tab.clone();
                                let e_cls = ent_tab.clone();
                                let e_oth = ent_tab.clone();
                                let ws_r = ws_refresh.clone();
                                let t_r = tid_menu_refresh.clone();
                                let t_c = tid_menu_close.clone();
                                let t_o = tid_menu_others.clone();
                                menu.item(
                                    PopupMenuItem::new("Refresh Schema & Data")
                                        .icon(gpui_kit::assets::IconName::RefreshCw)
                                        .on_click(move |_, _, cx| {
                                            ws_r.update(cx, |ws, cx| {
                                                ws.refresh_objects(cx);
                                                ws.load_data(cx);
                                            });
                                            e_ref.update(cx, |this, cx| {
                                                this.active_page = ActivePage::Workspace(t_r.clone());
                                                cx.notify();
                                            });
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("Close Tab")
                                        .icon(IconName::Close)
                                        .on_click(move |_, _, cx| {
                                            e_cls.update(cx, |this, cx| {
                                                this.close_tab(&t_c, cx);
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("Close Other Tabs").on_click(
                                        move |_, _, cx| {
                                            e_oth.update(cx, |this, cx| {
                                                this.close_other_tabs(&t_o, cx);
                                            });
                                        },
                                    ),
                                )
                            })
                            .child(driver_badge(
                                tab.connection.driver.short_badge(),
                                parse_hex_hsla(tab.connection.driver.badge_hex()),
                                tab_color,
                                18.0,
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(if active {
                                        gpui_kit::FontWeight::SEMIBOLD
                                    } else {
                                        gpui_kit::FontWeight::NORMAL
                                    })
                                    .text_color(if active {
                                        theme.tab_active_foreground
                                    } else {
                                        theme.tab_foreground
                                    })
                                    .child(tab.connection.name.clone()),
                            )
                            .when_some(tag_pill, |this, tag| {
                                this.child(shadcn_badge(tag, BadgeTone::Custom(tab_color), cx))
                            })
                            .child(
                                div()
                                    .id(("close-tab", idx))
                                    .p_0p5()
                                    .rounded_sm()
                                    .hover(|s| s.bg(theme.muted))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(&tid_close, cx);
                                    }))
                                    .child(
                                        Icon::new(IconName::Close)
                                            .size_3()
                                            .text_color(theme.muted_foreground),
                                    ),
                            ),
                    ),
            );
        }

        let top_bar = h_flex()
            .w_full()
            .h(px(38.))
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            .items_center()
            .child(tab_strip)
            .child(
                div().px_2().child(
                    btn_icon("nav-new-tab", AssetIcon::Plus)
                        .xs()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.active_page = ActivePage::Connections;
                            if let Some(cm) = &this.conn_manager {
                                cm.update(cx, |cm, cx| {
                                    cm.create_new_connection(
                                        crate::models::DbDriver::Postgres,
                                        None,
                                        window,
                                        cx,
                                    );
                                });
                            }
                            cx.notify();
                        })),
                ),
            );

        // Sleek Left Navigation Rail (Connections + Migrate on top, Settings at bottom)
        let left_rail = v_flex()
            .w(px(48.))
            .h_full()
            .py_2p5()
            .items_center()
            .justify_between()
            .bg(theme.tab_bar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        rail_nav_button(
                            "rail-connections",
                            AssetIcon::LayoutDashboard,
                            "Connections",
                            self.active_page == ActivePage::Connections,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_page = ActivePage::Connections;
                            cx.notify();
                        })),
                    )
                    .child(
                        rail_nav_button(
                            "rail-migrate",
                            AssetIcon::HardDrive,
                            "Migrate Database",
                            self.active_page == ActivePage::Migration,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_page = ActivePage::Migration;
                            cx.notify();
                        })),
                    )
                    .child(
                        rail_nav_button(
                            "rail-backup",
                            AssetIcon::FolderOpen,
                            "Backup & Restore",
                            self.active_page == ActivePage::Backup,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_page = ActivePage::Backup;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                v_flex().gap_2().items_center().child(
                    rail_nav_button(
                        "rail-settings",
                        AssetIcon::Settings,
                        "Settings & MCP",
                        self.active_page == ActivePage::Settings,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_page = ActivePage::Settings;
                        cx.notify();
                    })),
                ),
            );

        let body: gpui_kit::AnyElement = match &self.active_page {
            ActivePage::Connections => self
                .conn_manager
                .clone()
                .map(|v| v.into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            ActivePage::Workspace(tid) => self
                .open_tabs
                .iter()
                .find(|t| &t.tab_id == tid)
                .map(|t| t.workspace.clone().into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            ActivePage::Migration => self
                .migration_view
                .clone()
                .map(|v| v.into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            ActivePage::Backup => self
                .backup_view
                .clone()
                .map(|v| v.into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            ActivePage::Settings => self
                .settings_view
                .clone()
                .map(|v| v.into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
        };

        let vault_label = self
            .vault_header
            .as_ref()
            .map(|h| h.method.short_label())
            .unwrap_or("Encrypted");
        let mcp_label = if let Some(h) = &self.mcp_handle {
            format!("MCP: http://{}/mcp", h.bound_addr)
        } else if let Some(err) = &self.mcp_error {
            format!("MCP Err: {err}")
        } else {
            "MCP: Off".to_string()
        };

        let active_conn_label = match &self.active_page {
            ActivePage::Workspace(tid) => self
                .open_tabs
                .iter()
                .find(|t| &t.tab_id == tid)
                .map(|t| {
                    format!(
                        "{} · {} ({})",
                        t.connection.driver.display_name(),
                        t.connection.subtitle(),
                        if t.connection.read_only { "RO" } else { "RW" }
                    )
                })
                .unwrap_or_default(),
            _ => format!("{} saved connections", self.vault_data.connections.len()),
        };

        let palette_overlay = if self.palette_open {
            let entries = self.palette_entries();

            Some(
                div()
                    .id("command-palette-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(gpui_kit::black().opacity(0.55))
                    .flex()
                    .items_start()
                    .justify_center()
                    .pt(px(72.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.palette_open = false;
                        cx.notify();
                    }))
                    .child(
                        v_flex()
                            .id("command-palette-modal")
                            .w(px(560.))
                            .max_h(px(460.))
                            .bg(theme.popover)
                            .border_1()
                            .border_color(theme.border)
                            .rounded(px(8.))
                            .overflow_hidden()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                h_flex()
                                    .px_3()
                                    .py_2p5()
                                    .gap_2()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        Icon::new(AssetIcon::Search)
                                            .size_4()
                                            .text_color(theme.muted_foreground),
                                    )
                                    .child(div().flex_1().child(Input::new(&self.palette_input)))
                                    .child(shadcn_badge("ESC", BadgeTone::Neutral, cx)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .overflow_y_scrollbar()
                                    .p_2()
                                    .gap_1()
                                    .when(entries.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .p_6()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .text_center()
                                                .child("No matching connections or views."),
                                        )
                                    })
                                    .children(entries.into_iter().enumerate().map(
                                        |(idx, (title, sub, tag, action))| {
                                            h_flex()
                                                .id(("palette-item", idx))
                                                .w_full()
                                                .px_3()
                                                .py_2()
                                                .gap_3()
                                                .items_center()
                                                .rounded(px(6.))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(theme.accent))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.execute_palette_action(
                                                            action.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(shadcn_badge(tag, BadgeTone::Custom(theme.primary), cx))
                                                .child(
                                                    v_flex()
                                                        .flex_1()
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(theme.foreground)
                                                                .truncate()
                                                                .child(title),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .truncate()
                                                                .child(sub),
                                                        ),
                                                )
                                        },
                                    )),
                            ),
                    ),
            )
        } else {
            None
        };

        v_flex()
            .id("app-shell-root")
            .size_full()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "k"
                    && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                {
                    this.toggle_palette(window, cx);
                } else if this.palette_open && ev.keystroke.key == "escape" {
                    this.palette_open = false;
                    cx.notify();
                }
            }))
            .child(top_bar)
            .when_some(self.vault_error.clone(), |this, err| {
                this.child(
                    div()
                        .px_3()
                        .py_1()
                        .bg(theme.danger.opacity(0.15))
                        .text_xs()
                        .text_color(theme.danger)
                        .child(err),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(left_rail)
                    .child(div().flex_1().h_full().overflow_hidden().child(body)),
            )
            .child(
                h_flex()
                    .h(px(26.))
                    .px_3()
                    .items_center()
                    .justify_between()
                    .bg(theme.title_bar)
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        h_flex()
                            .gap_4()
                            .items_center()
                            .child(format!("Vault: {vault_label}"))
                            .child(mcp_label)
                            .child(
                                btn_outline(
                                    "status-palette-btn",
                                    format!(
                                        "Quick Jump ({})",
                                        keybindings::format_shortcut_display(
                                            &self.settings.keybindings.command_palette
                                        )
                                    ),
                                )
                                .xs()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_palette(window, cx);
                                })),
                            ),
                    )
                    .child(active_conn_label),
            )
            .when_some(palette_overlay, |this, overlay| this.child(overlay))
            .into_any_element()
    }
}
