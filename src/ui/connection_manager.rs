use crate::db;
use crate::models::{ConnectionConfig, DbDriver, SslMode, TAB_COLOR_PRESETS, VaultData};
use crate::ui::components::{
    AppButton, BadgeTone, btn_danger, btn_icon, btn_outline, btn_primary, card_header,
    driver_badge, form_field, shadcn_badge, status_banner, ui_card,
};
use crate::ui::theme::parse_hex_hsla;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Point, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use std::cell::Cell;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
struct DraggedConnections {
    ids: Vec<String>,
    label: String,
    accent: gpui_kit::Hsla,
}

struct DragConnectionsGhost {
    ids: Vec<String>,
    label: String,
    accent: gpui_kit::Hsla,
}

impl Render for DragConnectionsGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .px_3()
            .py_1p5()
            .gap_2()
            .items_center()
            .rounded(px(6.))
            .bg(theme.popover)
            .border_1()
            .border_color(self.accent)
            .shadow_md()
            .text_xs()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(theme.foreground)
            .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(self.accent))
            .child(self.label.clone())
            .when(self.ids.len() > 1, |this| {
                this.child(shadcn_badge(
                    format!("{} selected", self.ids.len()),
                    BadgeTone::Custom(self.accent),
                    cx,
                ))
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineSelectItem {
    pub driver: DbDriver,
    pub label: SharedString,
}

impl SelectItem for EngineSelectItem {
    type Value = DbDriver;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.driver
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverVariantItem {
    pub id: String,
    pub label: SharedString,
}

impl SelectItem for DriverVariantItem {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

fn engine_select_items() -> Vec<EngineSelectItem> {
    DbDriver::ALL
        .iter()
        .map(|d| EngineSelectItem {
            driver: *d,
            label: SharedString::from(format!("{} · {}", d.short_badge(), d.display_name())),
        })
        .collect()
}

fn driver_variant_items(driver: DbDriver) -> Vec<DriverVariantItem> {
    driver
        .available_drivers()
        .iter()
        .map(|(id, lbl)| DriverVariantItem {
            id: (*id).to_string(),
            label: SharedString::from(*lbl),
        })
        .collect()
}

pub enum ConnectionManagerEvent {
    SaveVault(VaultData),
    ConnectTo(ConnectionConfig),
}

pub struct ConnectionManagerView {
    pub vault: VaultData,
    pub selected_id: Option<String>,
    pub selected_ids: BTreeSet<String>,
    pub selection_anchor: Option<String>,
    pub collapsed_groups: BTreeSet<String>,

    // Search
    pub search_input: Entity<InputState>,
    pub search_query: String,

    // Form inputs for selected / draft connection
    pub draft: ConnectionConfig,
    pub engine_select: Entity<SelectState<Vec<EngineSelectItem>>>,
    pub driver_variant_select: Entity<SelectState<Vec<DriverVariantItem>>>,
    pub name_input: Entity<InputState>,
    pub group_input: Entity<InputState>,
    pub tags_input: Entity<InputState>,
    pub host_input: Entity<InputState>,
    pub port_input: Entity<InputState>,
    pub username_input: Entity<InputState>,
    pub password_input: Entity<InputState>,
    pub password_visible: bool,
    pub database_input: Entity<InputState>,
    pub bootstrap_input: Entity<InputState>,

    pub test_status: Option<(bool, String)>,
    pub testing: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ConnectionManagerEvent> for ConnectionManagerView {}

impl ConnectionManagerView {
    pub fn new(vault: VaultData, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first_conn = vault.connections.first().cloned();
        let selected_id = first_conn.as_ref().map(|c| c.id.clone());
        let mut selected_ids = BTreeSet::new();
        if let Some(id) = &selected_id {
            selected_ids.insert(id.clone());
        }
        let selection_anchor = selected_id.clone();
        let draft = first_conn.unwrap_or_else(|| ConnectionConfig::new(DbDriver::Postgres));

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search for connection..."));
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Connection Name"));
        let group_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Folder (optional — leave empty for none)")
        });
        let tags_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("Tags (comma separated: production, ro)"));
        let host_input = cx.new(|cx| InputState::new(window, cx).placeholder("127.0.0.1"));
        let port_input = cx.new(|cx| InputState::new(window, cx).placeholder("5432"));
        let username_input = cx.new(|cx| InputState::new(window, cx).placeholder("Username"));
        let password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Password")
                .masked(true)
        });
        let database_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Database / File path"));
        let bootstrap_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Optional startup SQL / bootstrap command")
        });

        let engine_items = engine_select_items();
        let init_engine_ix = DbDriver::ALL
            .iter()
            .position(|d| *d == draft.driver)
            .map(gpui_kit::component::IndexPath::new);
        let engine_select = cx.new(|cx| {
            SelectState::new(engine_items, init_engine_ix, window, cx).searchable(true)
        });

        let variant_items = driver_variant_items(draft.driver);
        let eff_variant = draft.effective_driver_variant().to_string();
        let init_var_ix = variant_items
            .iter()
            .position(|v| v.id == eff_variant)
            .or(Some(0))
            .map(gpui_kit::component::IndexPath::new);
        let driver_variant_select =
            cx.new(|cx| SelectState::new(variant_items, init_var_ix, window, cx));

        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        let engine_sub = cx.subscribe_in(
            &engine_select,
            window,
            |this, _, ev: &SelectEvent<Vec<EngineSelectItem>>, window, cx| {
                if let SelectEvent::Confirm(Some(drv)) = ev {
                    this.switch_driver(*drv, window, cx);
                }
            },
        );
        let variant_sub = cx.subscribe_in(
            &driver_variant_select,
            window,
            |this, _, ev: &SelectEvent<Vec<DriverVariantItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(var_id)) = ev {
                    this.draft.driver_variant = var_id.clone();
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            vault,
            selected_id,
            selected_ids,
            selection_anchor,
            collapsed_groups: BTreeSet::new(),
            search_input,
            search_query: String::new(),
            draft: draft.clone(),
            engine_select,
            driver_variant_select,
            name_input,
            group_input,
            tags_input,
            host_input,
            port_input,
            username_input,
            password_input,
            password_visible: false,
            database_input,
            bootstrap_input,
            test_status: None,
            testing: false,
            _subs: vec![sub, engine_sub, variant_sub],
        };
        view.load_draft_into_inputs(&draft, window, cx);
        view
    }

    fn select_connection_with_modifiers(
        &mut self,
        conn: &ConnectionConfig,
        visible_order: &[String],
        shift: bool,
        ctrl_or_cmd: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if shift {
            let anchor = self
                .selection_anchor
                .as_ref()
                .or(self.selected_id.as_ref())
                .cloned()
                .unwrap_or_else(|| conn.id.clone());
            if let (Some(a_ix), Some(b_ix)) = (
                visible_order.iter().position(|id| id == &anchor),
                visible_order.iter().position(|id| id == &conn.id),
            ) {
                let (start, end) = if a_ix <= b_ix {
                    (a_ix, b_ix)
                } else {
                    (b_ix, a_ix)
                };
                self.selected_ids.clear();
                for id in &visible_order[start..=end] {
                    self.selected_ids.insert(id.clone());
                }
            } else {
                self.selected_ids.insert(conn.id.clone());
            }
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(anchor);
            }
        } else if ctrl_or_cmd {
            if self.selected_ids.contains(&conn.id) && self.selected_ids.len() > 1 {
                self.selected_ids.remove(&conn.id);
            } else {
                self.selected_ids.insert(conn.id.clone());
            }
            self.selection_anchor = Some(conn.id.clone());
        } else {
            self.selected_ids.clear();
            self.selected_ids.insert(conn.id.clone());
            self.selection_anchor = Some(conn.id.clone());
        }

        self.selected_id = Some(conn.id.clone());
        self.load_draft_into_inputs(conn, window, cx);
    }

    fn move_connections_to_group(
        &mut self,
        ids: &[String],
        target_group: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        let target = target_group.trim().to_string();
        if !target.is_empty() && !self.vault.groups.iter().any(|g| g == &target) {
            self.vault.groups.push(target.clone());
        }
        let mut moved = 0usize;
        for c in &mut self.vault.connections {
            if ids.iter().any(|id| id == &c.id) && c.group != target {
                c.group = target.clone();
                moved += 1;
            }
        }
        if !target.is_empty() {
            self.collapsed_groups.remove(&target);
        }
        if let Some(sel) = &self.selected_id {
            if ids.iter().any(|id| id == sel) {
                self.draft.group = target.clone();
                self.group_input
                    .update(cx, |s, cx| s.set_value(&target, window, cx));
            }
        }
        if moved > 0 {
            cx.emit(ConnectionManagerEvent::SaveVault(self.vault.clone()));
            let dest = if target.is_empty() {
                "Ungrouped".to_string()
            } else {
                format!("'{target}'")
            };
            self.test_status = Some((
                true,
                format!("Moved {moved} connection(s) to {dest}."),
            ));
        }
        cx.notify();
    }

    fn load_draft_into_inputs(
        &mut self,
        conn: &ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft = conn.clone();
        self.engine_select.update(cx, |sel, cx| {
            sel.set_selected_value(&conn.driver, window, cx);
        });
        let variant_items = driver_variant_items(conn.driver);
        let eff_variant = conn.effective_driver_variant().to_string();
        self.driver_variant_select.update(cx, |sel, cx| {
            sel.set_items(variant_items, window, cx);
            sel.set_selected_value(&eff_variant, window, cx);
        });
        self.name_input
            .update(cx, |s, cx| s.set_value(&conn.name, window, cx));
        self.group_input
            .update(cx, |s, cx| s.set_value(&conn.group, window, cx));
        let tags_str = conn.tags.join(", ");
        self.tags_input
            .update(cx, |s, cx| s.set_value(&tags_str, window, cx));
        self.host_input
            .update(cx, |s, cx| s.set_value(&conn.host, window, cx));
        let port_str = if conn.port == 0 {
            String::new()
        } else {
            conn.port.to_string()
        };
        self.port_input
            .update(cx, |s, cx| s.set_value(&port_str, window, cx));
        self.username_input
            .update(cx, |s, cx| s.set_value(&conn.username, window, cx));
        self.password_input
            .update(cx, |s, cx| s.set_value(&conn.password, window, cx));
        self.database_input
            .update(cx, |s, cx| s.set_value(&conn.database, window, cx));
        self.bootstrap_input
            .update(cx, |s, cx| s.set_value(&conn.bootstrap_commands, window, cx));
        self.test_status = None;
        cx.notify();
    }

    fn sync_inputs_to_draft(&mut self, cx: &App) -> ConnectionConfig {
        let mut c = self.draft.clone();
        let name = self.name_input.read(cx).value().trim().to_string();
        c.name = if name.is_empty() {
            format!("{} Connection", c.driver.display_name())
        } else {
            name
        };
        c.group = self.group_input.read(cx).value().trim().to_string();
        c.tags = self
            .tags_input
            .read(cx)
            .value()
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        c.host = self.host_input.read(cx).value().trim().to_string();
        c.port = self
            .port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or_else(|_| c.driver.default_port());
        c.username = self.username_input.read(cx).value().trim().to_string();
        c.password = self.password_input.read(cx).value().to_string();
        c.database = self.database_input.read(cx).value().trim().to_string();
        c.bootstrap_commands = self.bootstrap_input.read(cx).value().to_string();
        c.updated_at = chrono::Utc::now();
        c
    }

    fn begin_new_draft(
        &mut self,
        conn: ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_id = None;
        self.selected_ids.clear();
        self.selection_anchor = None;
        self.password_visible = false;
        self.password_input
            .update(cx, |state, cx| state.set_masked(true, window, cx));
        self.load_draft_into_inputs(&conn, window, cx);
    }

    pub fn create_new_connection(
        &mut self,
        driver: DbDriver,
        group_override: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut conn = ConnectionConfig::new(driver);
        if let Some(g) = group_override {
            conn.group = g;
        }
        self.begin_new_draft(conn, window, cx);
    }

    fn duplicate_connection(
        &mut self,
        conn: ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut copy = conn;
        copy.id = uuid::Uuid::new_v4().to_string();
        copy.name = format!("{} (Copy)", copy.name);
        copy.created_at = chrono::Utc::now();
        copy.updated_at = chrono::Utc::now();
        self.vault.connections.push(copy.clone());
        self.selected_id = Some(copy.id.clone());
        cx.emit(ConnectionManagerEvent::SaveVault(self.vault.clone()));
        self.load_draft_into_inputs(&copy, window, cx);
    }

    fn delete_connection_by_id(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.vault.connections.retain(|c| c.id != id);
        cx.emit(ConnectionManagerEvent::SaveVault(self.vault.clone()));
        if self.selected_id.as_deref() == Some(id) {
            let next = self
                .vault
                .connections
                .first()
                .cloned()
                .unwrap_or_else(|| ConnectionConfig::new(DbDriver::Postgres));
            self.selected_id = self.vault.connections.first().map(|c| c.id.clone());
            self.load_draft_into_inputs(&next, window, cx);
        } else {
            cx.notify();
        }
    }

    fn save_current(&mut self, cx: &mut Context<Self>) -> ConnectionConfig {
        let mut conn = self.sync_inputs_to_draft(cx);
        if !conn.group.trim().is_empty() && !self.vault.groups.iter().any(|g| g == &conn.group) {
            self.vault.groups.push(conn.group.clone());
        }
        if let Some(existing_idx) = self
            .vault
            .connections
            .iter()
            .position(|x| x.id == conn.id)
        {
            self.vault.connections[existing_idx] = conn.clone();
        } else {
            conn.created_at = chrono::Utc::now();
            self.vault.connections.push(conn.clone());
        }
        self.selected_id = Some(conn.id.clone());
        self.draft = conn.clone();
        cx.emit(ConnectionManagerEvent::SaveVault(self.vault.clone()));
        self.test_status = Some((true, "Saved to encrypted vault.".to_string()));
        cx.notify();
        conn
    }

    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sel_id) = self.selected_id.clone() {
            self.delete_connection_by_id(&sel_id, window, cx);
        }
    }

    fn test_current(&mut self, cx: &mut Context<Self>) {
        let conn = self.sync_inputs_to_draft(cx);
        self.testing = true;
        self.test_status = Some((true, "Testing connection...".to_string()));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::test_connection(conn).await;
            let _ = this.update(cx, |this, cx| {
                this.testing = false;
                this.test_status = match res {
                    Ok(msg) => Some((true, msg)),
                    Err(e) => Some((false, format!("{e:#}"))),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_vault(&mut self, vault: VaultData, window: &mut Window, cx: &mut Context<Self>) {
        self.vault = vault;
        if let Some(sel) = self.selected_id.clone() {
            if let Some(updated) = self.vault.connections.iter().find(|c| c.id == sel).cloned() {
                if !updated.same_endpoint(&self.draft) || updated.name != self.draft.name {
                    self.load_draft_into_inputs(&updated, window, cx);
                    return;
                }
            } else {
                self.selected_id = self.vault.connections.first().map(|c| c.id.clone());
                if let Some(first) = self.vault.connections.first().cloned() {
                    self.load_draft_into_inputs(&first, window, cx);
                    return;
                }
            }
        } else if let Some(first) = self.vault.connections.first().cloned() {
            self.selected_id = Some(first.id.clone());
            self.load_draft_into_inputs(&first, window, cx);
            return;
        }
        cx.notify();
    }

    fn connect_current(&mut self, cx: &mut Context<Self>) {
        let conn = self.save_current(cx);
        cx.emit(ConnectionManagerEvent::ConnectTo(conn));
    }

    fn switch_driver(&mut self, driver: DbDriver, window: &mut Window, cx: &mut Context<Self>) {
        // When switching engines on an existing saved connection, detach into a fresh draft
        // so we never silently overwrite the previous engine's saved config.
        if self.selected_id.is_some() && self.draft.driver != driver {
            self.begin_new_draft(ConnectionConfig::new(driver), window, cx);
            return;
        }
        let mut conn = self.sync_inputs_to_draft(cx);
        conn.driver = driver;
        conn.driver_variant = driver.default_driver_id().to_string();
        conn.port = driver.default_port();
        if conn.database.is_empty()
            || DbDriver::ALL
                .iter()
                .any(|d| d.default_database() == conn.database)
        {
            conn.database = driver.default_database().to_string();
        }
        if driver.is_file_based() {
            conn.host.clear();
            conn.username.clear();
            conn.password.clear();
        } else if conn.host.is_empty() {
            conn.host = match driver {
                DbDriver::BigQuery => "bigquery.googleapis.com".to_string(),
                DbDriver::Snowflake => "myorg-myaccount.snowflakecomputing.com".to_string(),
                _ => "127.0.0.1".to_string(),
            };
        }
        self.load_draft_into_inputs(&conn, window, cx);
    }

    fn toggle_password_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.password_visible = !self.password_visible;
        let visible = self.password_visible;
        self.password_input.update(cx, |state, cx| {
            state.set_masked(!visible, window, cx);
        });
        cx.notify();
    }

    fn open_url_import_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("postgres://user:pass@localhost:5432/mydb (or sqlite://, mongodb://, redis://)")
        });
        let view_entity = cx.entity();
        let initial_focus = Cell::new(true);

        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                url_input.read(cx).focus_handle(cx).focus(window, cx);
            }
            let url_input_ok = url_input.clone();
            let view_ok = view_entity.clone();
            dialog
                .title("Import Connection from URL")
                .w(px(520.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Paste a PostgreSQL, SQLite, MongoDB, or Redis connection URI:"),
                        )
                        .child(Input::new(&url_input)),
                )
                .on_ok(move |_, window, cx| {
                    let raw = url_input_ok.read(cx).value().to_string();
                    match db::parse_connection_url(&raw) {
                        Ok(cfg) => {
                            view_ok.update(cx, |this, cx| {
                                this.begin_new_draft(cfg, window, cx);
                                this.test_status = Some((
                                    true,
                                    "Imported URL into form. Review and click Save or Connect.".into(),
                                ));
                            });
                            true
                        }
                        Err(e) => {
                            view_ok.update(cx, |this, cx| {
                                this.test_status = Some((false, e.to_string()));
                                cx.notify();
                            });
                            true
                        }
                    }
                })
                .footer({
                    let url_input_btn = url_input.clone();
                    let view_btn = view_entity.clone();
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(btn_outline("cancel-url-dlg", "Cancel").on_click(
                            |_, window, cx| {
                                window.close_dialog(cx);
                            },
                        ))
                        .child(btn_primary("import-url-dlg", "Import").on_click(
                            move |_, window, cx| {
                                let raw = url_input_btn.read(cx).value().to_string();
                                match db::parse_connection_url(&raw) {
                                    Ok(cfg) => {
                                        view_btn.update(cx, |this, cx| {
                                            this.begin_new_draft(cfg, window, cx);
                                            this.test_status = Some((
                                                true,
                                                "Imported URL into form. Review and click Save or Connect.".into(),
                                            ));
                                        });
                                    }
                                    Err(e) => {
                                        view_btn.update(cx, |this, cx| {
                                            this.test_status = Some((false, e.to_string()));
                                            cx.notify();
                                        });
                                    }
                                }
                                window.close_dialog(cx);
                            },
                        ))
                })
        });
    }

    fn open_new_folder_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Folder name (e.g. Staging, Analytics)")
        });
        let view_entity = cx.entity();
        let initial_focus = Cell::new(true);

        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                folder_input.read(cx).focus_handle(cx).focus(window, cx);
            }
            let input_ok = folder_input.clone();
            let view_ok = view_entity.clone();
            dialog
                .title("Create Connection Folder")
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Group connections into folders in the sidebar:"),
                        )
                        .child(Input::new(&folder_input)),
                )
                .on_ok(move |_, window, cx| {
                    let name = input_ok.read(cx).value().trim().to_string();
                    if !name.is_empty() {
                        view_ok.update(cx, |this, cx| {
                            if !this.vault.groups.contains(&name) {
                                this.vault.groups.push(name.clone());
                            }
                            this.group_input.update(cx, |s, cx| s.set_value(&name, window, cx));
                            this.draft.group = name;
                            cx.emit(ConnectionManagerEvent::SaveVault(this.vault.clone()));
                            cx.notify();
                        });
                    }
                    true
                })
                .footer({
                    let input_btn = folder_input.clone();
                    let view_btn = view_entity.clone();
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(btn_outline("cancel-folder-dlg", "Cancel").on_click(
                            |_, window, cx| {
                                window.close_dialog(cx);
                            },
                        ))
                        .child(btn_primary("create-folder-dlg", "Create Folder").on_click(
                            move |_, window, cx| {
                                let name = input_btn.read(cx).value().trim().to_string();
                                if !name.is_empty() {
                                    view_btn.update(cx, |this, cx| {
                                        if !this.vault.groups.contains(&name) {
                                            this.vault.groups.push(name.clone());
                                        }
                                        this.group_input
                                            .update(cx, |s, cx| s.set_value(&name, window, cx));
                                        this.draft.group = name;
                                        cx.emit(ConnectionManagerEvent::SaveVault(
                                            this.vault.clone(),
                                        ));
                                        cx.notify();
                                    });
                                }
                                window.close_dialog(cx);
                            },
                        ))
                })
        });
    }

    fn open_rename_folder_dialog(
        &mut self,
        old_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder_input = cx.new(|cx| InputState::new(window, cx).default_value(&old_name));
        let view_entity = cx.entity();
        let initial_focus = Cell::new(true);

        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                folder_input.read(cx).focus_handle(cx).focus(window, cx);
            }
            let input_ok = folder_input.clone();
            let view_ok = view_entity.clone();
            let old = old_name.clone();
            dialog
                .title(format!("Rename Folder '{old_name}'"))
                .w(px(400.))
                .child(Input::new(&folder_input))
                .on_ok(move |_, window, cx| {
                    let new_name = input_ok.read(cx).value().trim().to_string();
                    if !new_name.is_empty() && new_name != old {
                        view_ok.update(cx, |this, cx| {
                            for g in &mut this.vault.groups {
                                if *g == old {
                                    *g = new_name.clone();
                                }
                            }
                            for c in &mut this.vault.connections {
                                if c.group == old {
                                    c.group = new_name.clone();
                                }
                            }
                            if this.draft.group == old {
                                this.draft.group = new_name.clone();
                                this.group_input
                                    .update(cx, |s, cx| s.set_value(&new_name, window, cx));
                            }
                            cx.emit(ConnectionManagerEvent::SaveVault(this.vault.clone()));
                            cx.notify();
                        });
                    }
                    true
                })
                .footer({
                    let input_btn = folder_input.clone();
                    let view_btn = view_entity.clone();
                    let old_btn = old_name.clone();
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(btn_outline("cancel-rename-dlg", "Cancel").on_click(
                            |_, window, cx| {
                                window.close_dialog(cx);
                            },
                        ))
                        .child(btn_primary("confirm-rename-dlg", "Rename").on_click(
                            move |_, window, cx| {
                                let new_name = input_btn.read(cx).value().trim().to_string();
                                if !new_name.is_empty() && new_name != old_btn {
                                    view_btn.update(cx, |this, cx| {
                                        for g in &mut this.vault.groups {
                                            if *g == old_btn {
                                                *g = new_name.clone();
                                            }
                                        }
                                        for c in &mut this.vault.connections {
                                            if c.group == old_btn {
                                                c.group = new_name.clone();
                                            }
                                        }
                                        if this.draft.group == old_btn {
                                            this.draft.group = new_name.clone();
                                            this.group_input.update(cx, |s, cx| {
                                                s.set_value(&new_name, window, cx)
                                            });
                                        }
                                        cx.emit(ConnectionManagerEvent::SaveVault(
                                            this.vault.clone(),
                                        ));
                                        cx.notify();
                                    });
                                }
                                window.close_dialog(cx);
                            },
                        ))
                })
        });
    }

    fn open_tag_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_tags = self.tags_input.read(cx).value().to_string();
        let tag_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Comma separated tags: production, local, analytics")
                .default_value(&current_tags)
        });
        let view_entity = cx.entity();
        let initial_focus = Cell::new(true);

        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                tag_input.read(cx).focus_handle(cx).focus(window, cx);
            }
            let input_ok = tag_input.clone();
            let input_chips = tag_input.clone();
            let view_ok = view_entity.clone();

            dialog
                .title("Assign Connection Tags")
                .w(px(460.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Enter comma-separated tags or click a quick preset:"),
                        )
                        .child(Input::new(&tag_input))
                        .child(
                            h_flex().gap_1p5().flex_wrap().children(
                                ["production", "staging", "local", "read-only", "analytics"]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, preset)| {
                                        let inp = input_chips.clone();
                                        AppButton::new(("quick-tag", i))
                                            .xs()
                                            .outline()
                                            .label(preset)
                                            .on_click(move |_, window, cx| {
                                                inp.update(cx, |s, cx| {
                                                    let cur = s.value().trim().to_string();
                                                    let next = if cur.is_empty() {
                                                        preset.to_string()
                                                    } else if cur
                                                        .split(',')
                                                        .any(|t| t.trim().eq_ignore_ascii_case(preset))
                                                    {
                                                        cur
                                                    } else {
                                                        format!("{cur}, {preset}")
                                                    };
                                                    s.set_value(&next, window, cx);
                                                });
                                            })
                                    }),
                            ),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let val = input_ok.read(cx).value().to_string();
                    view_ok.update(cx, |this, cx| {
                        this.tags_input.update(cx, |s, cx| s.set_value(&val, window, cx));
                        if this.selected_id.is_some() {
                            this.save_current(cx);
                        } else {
                            cx.notify();
                        }
                    });
                    true
                })
                .footer({
                    let input_btn = tag_input.clone();
                    let view_btn = view_entity.clone();
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(btn_outline("cancel-tags-dlg", "Cancel").on_click(
                            |_, window, cx| {
                                window.close_dialog(cx);
                            },
                        ))
                        .child(btn_primary("apply-tags-dlg", "Apply Tags").on_click(
                            move |_, window, cx| {
                                let val = input_btn.read(cx).value().to_string();
                                view_btn.update(cx, |this, cx| {
                                    this.tags_input
                                        .update(cx, |s, cx| s.set_value(&val, window, cx));
                                    if this.selected_id.is_some() {
                                        this.save_current(cx);
                                    } else {
                                        cx.notify();
                                    }
                                });
                                window.close_dialog(cx);
                            },
                        ))
                })
        });
    }
    fn build_plus_menu(menu: PopupMenu, ent_plus: Entity<Self>) -> PopupMenu {
        let e_any = ent_plus.clone();
        let e_pg = ent_plus.clone();
        let e_sq = ent_plus.clone();
        let e_my = ent_plus.clone();
        let e_mg = ent_plus.clone();
        let e_rd = ent_plus.clone();
        let e_url = ent_plus.clone();
        let e_fld = ent_plus.clone();
        let e_tag = ent_plus.clone();
        menu.item(
            PopupMenuItem::new("New Connection (Choose Engine & Driver)...")
                .icon(IconName::Plus)
                .on_click(move |_, window, cx| {
                    e_any.update(cx, |this, cx| {
                        this.create_new_connection(DbDriver::Postgres, None, window, cx);
                    });
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new("New PostgreSQL").on_click(move |_, window, cx| {
                e_pg.update(cx, |this, cx| {
                    this.create_new_connection(DbDriver::Postgres, None, window, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new("New SQLite").on_click(move |_, window, cx| {
                e_sq.update(cx, |this, cx| {
                    this.create_new_connection(DbDriver::Sqlite, None, window, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new("New MySQL").on_click(move |_, window, cx| {
                e_my.update(cx, |this, cx| {
                    this.create_new_connection(DbDriver::MySql, None, window, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new("New MongoDB").on_click(move |_, window, cx| {
                e_mg.update(cx, |this, cx| {
                    this.create_new_connection(DbDriver::MongoDb, None, window, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new("New Redis").on_click(move |_, window, cx| {
                e_rd.update(cx, |this, cx| {
                    this.create_new_connection(DbDriver::Redis, None, window, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new("New DynamoDB").on_click({
                let e_dy = ent_plus.clone();
                move |_, window, cx| {
                    e_dy.update(cx, |this, cx| {
                        this.create_new_connection(DbDriver::DynamoDb, None, window, cx);
                    });
                }
            }),
        )
        .separator()
        .item(
            PopupMenuItem::new("Import from URL...")
                .icon(IconName::ExternalLink)
                .on_click(move |_, window, cx| {
                    e_url.update(cx, |this, cx| {
                        this.open_url_import_dialog(window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Create Folder / Group...")
                .icon(IconName::Folder)
                .on_click(move |_, window, cx| {
                    e_fld.update(cx, |this, cx| {
                        this.open_new_folder_dialog(window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("Manage Tags...")
                .icon(IconName::Settings2)
                .on_click(move |_, window, cx| {
                    e_tag.update(cx, |this, cx| {
                        this.open_tag_dialog(window, cx);
                    });
                }),
        )
    }

    fn matches_query(conn: &ConnectionConfig, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        conn.name.to_lowercase().contains(query)
            || conn.host.to_lowercase().contains(query)
            || conn.database.to_lowercase().contains(query)
            || conn.tags.iter().any(|t| t.to_lowercase().contains(query))
    }

    fn render_connection_row(
        &self,
        conn: ConnectionConfig,
        indented: bool,
        visible_order: &[String],
        self_entity: &Entity<Self>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = cx.theme().clone();
        let is_primary = self.selected_id.as_deref() == Some(&conn.id);
        let is_multi_selected = self.selected_ids.contains(&conn.id);
        let is_selected = is_primary || is_multi_selected;
        let badge_color = parse_hex_hsla(conn.driver.badge_hex());
        let tab_color = parse_hex_hsla(&conn.color);
        let conn_for_click = conn.clone();
        let conn_for_dbl = conn.clone();
        let conn_for_menu = conn.clone();
        let visible_order_click = visible_order.to_vec();
        let ent_row = self_entity.clone();

        let drag_ids = if is_multi_selected && self.selected_ids.len() > 1 {
            self.selected_ids.iter().cloned().collect::<Vec<_>>()
        } else {
            vec![conn.id.clone()]
        };
        let drag_payload = DraggedConnections {
            label: if drag_ids.len() > 1 {
                format!("Move {} connections", drag_ids.len())
            } else {
                conn.name.clone()
            },
            ids: drag_ids,
            accent: if is_multi_selected && self.selected_ids.len() > 1 {
                theme.primary
            } else {
                tab_color
            },
        };

        let tag_pill = conn.primary_tag().map(|t| {
            let is_prod = t.eq_ignore_ascii_case("production") || t.eq_ignore_ascii_case("prod");
            let tone = if is_prod {
                BadgeTone::Danger
            } else if t.eq_ignore_ascii_case("local") {
                BadgeTone::Success
            } else {
                BadgeTone::Custom(tab_color)
            };
            shadcn_badge(t.to_string(), tone, cx)
        });

        div()
            .id(SharedString::from(format!("conn-row-{}", conn.id)))
            .when(indented, |b| b.ml_2())
            .px_3()
            .py_2p5()
            .rounded(px(5.))
            .cursor_pointer()
            .border_1()
            .border_color(if is_multi_selected && self.selected_ids.len() > 1 {
                theme.primary.opacity(0.85)
            } else if is_selected {
                tab_color.opacity(0.75)
            } else {
                gpui_kit::transparent_black()
            })
            .bg(if is_multi_selected && self.selected_ids.len() > 1 {
                theme.primary.opacity(0.14)
            } else if is_selected {
                theme.sidebar_accent
            } else {
                gpui_kit::transparent_black()
            })
            .hover(|s| {
                if is_selected {
                    s
                } else {
                    s.bg(theme.sidebar_accent.opacity(0.6))
                        .border_color(theme.border)
                }
            })
            .on_drag(
                drag_payload,
                |drag: &DraggedConnections, _pos: Point<_>, _win, cx| {
                    cx.new(|_| DragConnectionsGhost {
                        ids: drag.ids.clone(),
                        label: drag.label.clone(),
                        accent: drag.accent,
                    })
                },
            )
            .on_click(cx.listener(move |this, ev: &gpui_kit::ClickEvent, window, cx| {
                let mods = ev.modifiers();
                if ev.click_count() >= 2 && !mods.shift && !mods.control && !mods.platform {
                    this.select_connection_with_modifiers(
                        &conn_for_dbl,
                        &visible_order_click,
                        false,
                        false,
                        window,
                        cx,
                    );
                    cx.emit(ConnectionManagerEvent::ConnectTo(conn_for_dbl.clone()));
                } else {
                    this.select_connection_with_modifiers(
                        &conn_for_click,
                        &visible_order_click,
                        mods.shift,
                        mods.control || mods.platform,
                        window,
                        cx,
                    );
                }
            }))
            .context_menu(move |menu, _window, _cx| {
                let c1 = conn_for_menu.clone();
                let c2 = conn_for_menu.clone();
                let c3 = conn_for_menu.clone();
                let c4 = conn_for_menu.clone();
                let e1 = ent_row.clone();
                let e2 = ent_row.clone();
                let e3 = ent_row.clone();
                let e4 = ent_row.clone();
                menu.item(
                    PopupMenuItem::new("Connect")
                        .icon(IconName::Play)
                        .on_click(move |_, _, cx| {
                            e1.update(cx, |_, cx| {
                                cx.emit(ConnectionManagerEvent::ConnectTo(c1.clone()));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Duplicate Connection")
                        .icon(IconName::Copy)
                        .on_click(move |_, window, cx| {
                            e2.update(cx, |this, cx| {
                                this.duplicate_connection(c2.clone(), window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Copy Connection URL")
                        .icon(IconName::ExternalLink)
                        .on_click(move |_, _, cx| {
                            let url = db::format_connection_url(&c3);
                            cx.write_to_clipboard(ClipboardItem::new_string(url));
                            e3.update(cx, |this, cx| {
                                this.test_status =
                                    Some((true, "Copied connection URL to clipboard.".into()));
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Copy CLI Command")
                        .icon(IconName::SquareTerminal)
                        .on_click({
                            let c_cli = conn_for_menu.clone();
                            let e_cli = ent_row.clone();
                            move |_, _, cx| {
                                let cmd = db::format_cli_command(&c_cli);
                                cx.write_to_clipboard(ClipboardItem::new_string(cmd));
                                e_cli.update(cx, |this, cx| {
                                    this.test_status = Some((
                                        true,
                                        "Copied CLI command to clipboard.".into(),
                                    ));
                                    cx.notify();
                                });
                            }
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Delete Connection")
                        .icon(IconName::Delete)
                        .danger()
                        .on_click(move |_, window, cx| {
                            e4.update(cx, |this, cx| {
                                this.delete_connection_by_id(&c4.id, window, cx);
                            });
                        }),
                )
            })
            .child(
                h_flex()
                    .gap_2p5()
                    .items_center()
                    .child(
                        div()
                            .w(px(30.))
                            .h(px(30.))
                            .rounded_full()
                            .bg(badge_color)
                            .border_2()
                            .border_color(tab_color)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .text_color(gpui_kit::rgb(0xffffff))
                            .child(conn.driver.short_badge()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .truncate()
                                            .child(conn.name.clone()),
                                    )
                                    .when_some(tag_pill, |this, pill| this.child(pill)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(conn.subtitle()),
                            ),
                    )
                    .when(is_multi_selected && self.selected_ids.len() > 1, |this| {
                        this.child(
                            div()
                                .w(px(18.))
                                .h(px(18.))
                                .rounded_full()
                                .bg(theme.primary)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(AssetIcon::Check)
                                        .size(px(11.))
                                        .text_color(theme.primary_foreground),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

use gpui_kit::Focusable as _;

impl Render for ConnectionManagerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let query = self.search_query.trim().to_lowercase();
        let self_entity = cx.entity();

        let mut group_names: Vec<String> = self
            .vault
            .groups
            .iter()
            .filter(|g| !g.trim().is_empty())
            .cloned()
            .collect();
        for c in &self.vault.connections {
            if !c.group.trim().is_empty() && !group_names.contains(&c.group) {
                group_names.push(c.group.clone());
            }
        }

        let ungrouped_conns: Vec<ConnectionConfig> = self
            .vault
            .connections
            .iter()
            .filter(|c| c.group.trim().is_empty())
            .filter(|c| Self::matches_query(c, &query))
            .cloned()
            .collect();

        let mut visible_order: Vec<String> = ungrouped_conns.iter().map(|c| c.id.clone()).collect();
        for g in &group_names {
            if self.collapsed_groups.contains(g) {
                continue;
            }
            for c in &self.vault.connections {
                if &c.group == g && Self::matches_query(c, &query) {
                    visible_order.push(c.id.clone());
                }
            }
        }

        let mut sidebar_list = v_flex().gap_1p5().p_2();

        // Top-level Ungrouped connections + drop target to un-folder connections
        if !ungrouped_conns.is_empty() || !group_names.is_empty() {
            let mut ungrouped_zone = v_flex()
                .id("ungrouped-drop-zone")
                .w_full()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .drag_over::<DraggedConnections>(|style, _, _, cx| {
                    let p = cx.theme().primary;
                    style.bg(p.opacity(0.1)).border_color(p)
                })
                .on_drop(cx.listener(|this, drag: &DraggedConnections, window, cx| {
                    this.move_connections_to_group(&drag.ids, "", window, cx);
                }));

            if ungrouped_conns.is_empty() && !group_names.is_empty() {
                ungrouped_zone = ungrouped_zone.child(
                    div()
                        .px_2p5()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground.opacity(0.75))
                        .child("Drop here to remove from folder"),
                );
            } else {
                for conn in ungrouped_conns {
                    ungrouped_zone = ungrouped_zone.child(self.render_connection_row(
                        conn,
                        false,
                        &visible_order,
                        &self_entity,
                        cx,
                    ));
                }
            }
            sidebar_list = sidebar_list.child(ungrouped_zone);
        }

        for group in &group_names {
            let group_conns: Vec<ConnectionConfig> = self
                .vault
                .connections
                .iter()
                .filter(|c| &c.group == group && Self::matches_query(c, &query))
                .cloned()
                .collect();

            if !query.is_empty() && group_conns.is_empty() {
                continue;
            }

            let collapsed = self.collapsed_groups.contains(group);
            let group_click = group.clone();
            let group_menu = group.clone();
            let group_drop = group.clone();
            let ent_grp = self_entity.clone();

            let mut folder_zone = v_flex()
                .id(SharedString::from(format!("group-drop-zone-{group}")))
                .w_full()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .drag_over::<DraggedConnections>(|style, _, _, cx| {
                    let p = cx.theme().primary;
                    style.bg(p.opacity(0.12)).border_color(p)
                })
                .on_drop(cx.listener(move |this, drag: &DraggedConnections, window, cx| {
                    this.move_connections_to_group(&drag.ids, &group_drop, window, cx);
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("group-hdr-{group}")))
                        .px_2()
                        .py_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.sidebar_accent.opacity(0.65)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.collapsed_groups.contains(&group_click) {
                                this.collapsed_groups.remove(&group_click);
                            } else {
                                this.collapsed_groups.insert(group_click.clone());
                            }
                            cx.notify();
                        }))
                        .context_menu(move |menu, _window, _cx| {
                            let g1 = group_menu.clone();
                            let g2 = group_menu.clone();
                            let g3 = group_menu.clone();
                            let e1 = ent_grp.clone();
                            let e2 = ent_grp.clone();
                            let e3 = ent_grp.clone();
                            menu.item(
                                PopupMenuItem::new(format!("New Connection in \"{g1}\""))
                                    .icon(IconName::Plus)
                                    .on_click(move |_, window, cx| {
                                        e1.update(cx, |this, cx| {
                                            this.create_new_connection(
                                                DbDriver::Postgres,
                                                Some(g1.clone()),
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Rename Folder...").on_click(
                                    move |_, window, cx| {
                                        e2.update(cx, |this, cx| {
                                            this.open_rename_folder_dialog(g2.clone(), window, cx);
                                        });
                                    },
                                ),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new("Delete Folder")
                                    .icon(IconName::Delete)
                                    .danger()
                                    .on_click(move |_, _, cx| {
                                        e3.update(cx, |this, cx| {
                                            this.vault.groups.retain(|x| x != &g3);
                                            for c in &mut this.vault.connections {
                                                if c.group == g3 {
                                                    c.group.clear();
                                                }
                                            }
                                            cx.emit(ConnectionManagerEvent::SaveVault(
                                                this.vault.clone(),
                                            ));
                                            cx.notify();
                                        });
                                    }),
                            )
                        })
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Icon::new(if collapsed {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .size_3p5()
                                    .text_color(theme.muted_foreground),
                                )
                                .child(
                                    Icon::new(if collapsed {
                                        IconName::FolderClosed
                                    } else {
                                        IconName::FolderOpen
                                    })
                                    .size_3p5()
                                    .text_color(gpui_kit::rgb(0xf59e0b)),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .child(group.clone()),
                                )
                                .child(
                                    div()
                                        .ml_auto()
                                        .px_2()
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(theme.muted)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{}", group_conns.len())),
                                ),
                        ),
                );

            if !collapsed {
                for conn in group_conns {
                    folder_zone = folder_zone.child(self.render_connection_row(
                        conn,
                        true,
                        &visible_order,
                        &self_entity,
                        cx,
                    ));
                }
            }

            sidebar_list = sidebar_list.child(folder_zone);
        }

        if self.vault.connections.is_empty() {
            sidebar_list = sidebar_list.child(
                div()
                    .p_4()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No saved connections yet. Click '+' above or fill the form to add one."),
            );
        }

        let active_tab_color = parse_hex_hsla(&self.draft.color);
        let is_file_db = self.draft.driver.is_file_based();

        let form_pane = v_flex()
            .flex_1()
            .h_full()
            .bg(theme.background)
            .items_center()
            .justify_center()
            .p_8()
            .overflow_y_scrollbar()
            .child(
                ui_card(cx)
                    .w_full()
                    .max_w(px(680.))
                    .child(card_header(
                        if self.draft.name.is_empty() {
                            "New Connection".to_string()
                        } else {
                            self.draft.name.clone()
                        },
                        Some(self.draft.driver.display_name().into()),
                        Some(
                            driver_badge(
                                self.draft.driver.short_badge(),
                                parse_hex_hsla(self.draft.driver.badge_hex()),
                                active_tab_color,
                                30.0,
                            )
                            .into_any_element(),
                        ),
                        cx,
                    ))
                    .child(
                        v_flex()
                            .p_6()
                            .gap_5()
                            .child(form_field(
                                "Connection Name",
                                Input::new(&self.name_input),
                                None,
                                cx,
                            ))
                            // Color swatches + Folder input
                            .child(
                                h_flex()
                                    .gap_4()
                                    .items_end()
                                    .child(
                                        v_flex()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(theme.foreground.opacity(0.9))
                                                    .child("Tab Color"),
                                            )
                                            .child(
                                                h_flex()
                                                    .h(px(32.))
                                                    .gap_1p5()
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "color-pill-{}",
                                                                self.draft.id
                                                            )))
                                                            .w(px(32.))
                                                            .h(px(26.))
                                                            .rounded(px(4.))
                                                            .bg(active_tab_color)
                                                            .border_1()
                                                            .border_color(theme.border),
                                                    )
                                                    .children(TAB_COLOR_PRESETS.iter().enumerate().map(
                                                        |(i, (_label, hex))| {
                                                            let swatch_hsla = parse_hex_hsla(hex);
                                                            let hex_str = (*hex).to_string();
                                                            let selected = self
                                                                .draft
                                                                .color
                                                                .eq_ignore_ascii_case(hex);
                                                            let border_c: gpui_kit::Hsla = if selected
                                                            {
                                                                gpui_kit::rgb(0xffffff).into()
                                                            } else {
                                                                gpui_kit::transparent_black()
                                                            };
                                                            div()
                                                                .id(("color-swatch", i))
                                                                .w(px(24.))
                                                                .h(px(24.))
                                                                .rounded(px(4.))
                                                                .bg(swatch_hsla)
                                                                .cursor_pointer()
                                                                .border_2()
                                                                .border_color(border_c)
                                                                .hover(|s| s.opacity(0.85))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.draft.color =
                                                                            hex_str.clone();
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                        },
                                                    )),
                                            ),
                                    )
                                    .child(div().flex_1().child(form_field(
                                        "Folder / Group",
                                        Input::new(&self.group_input),
                                        None,
                                        cx,
                                    ))),
                            )
                            // Tags
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_end()
                                    .child(div().flex_1().child(form_field(
                                        "Tags",
                                        Input::new(&self.tags_input),
                                        None,
                                        cx,
                                    )))
                                    .child(btn_outline("open-tags-dlg", "Manage Tags...").on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.open_tag_dialog(window, cx);
                                        }),
                                    )),
                            )
                            // Database Engine & Driver Dropdowns
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(div().flex_1().child(form_field(
                                        "Database Engine",
                                        Select::new(&self.engine_select)
                                            .placeholder("Select database engine..."),
                                        None,
                                        cx,
                                    )))
                                    .child(div().flex_1().child(form_field(
                                        "Driver",
                                        Select::new(&self.driver_variant_select)
                                            .placeholder("Select driver..."),
                                        None,
                                        cx,
                                    ))),
                            )
                            // Host & Port
                            .when(!is_file_db, |this| {
                                let is_ddb = self.draft.driver == DbDriver::DynamoDb;
                                this.child(
                                    h_flex()
                                        .gap_3()
                                        .child(div().flex_1().child(form_field(
                                            if is_ddb { "Endpoint / Host" } else { "Host" },
                                            Input::new(&self.host_input),
                                            None,
                                            cx,
                                        )))
                                        .child(div().w(px(140.)).child(form_field(
                                            "Port",
                                            Input::new(&self.port_input),
                                            None,
                                            cx,
                                        ))),
                                )
                            })
                            // Username & Password
                            .when(!is_file_db, |this| {
                                let is_ddb = self.draft.driver == DbDriver::DynamoDb;
                                this.child(
                                    h_flex()
                                        .gap_3()
                                        .items_end()
                                        .child(div().flex_1().child(form_field(
                                            if is_ddb { "AWS Access Key ID" } else { "Username" },
                                            Input::new(&self.username_input),
                                            None,
                                            cx,
                                        )))
                                        .child(div().flex_1().child(form_field(
                                            if is_ddb { "AWS Secret Access Key" } else { "Password" },
                                            Input::new(&self.password_input),
                                            None,
                                            cx,
                                        )))
                                        .child(
                                            btn_icon(
                                                "toggle-pw-vis",
                                                if self.password_visible {
                                                    AssetIcon::EyeOff
                                                } else {
                                                    AssetIcon::Eye
                                                },
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_password_visibility(window, cx);
                                            })),
                                        ),
                                )
                            })
                            // Database / File path
                            .child(form_field(
                                if is_file_db {
                                    "Database File Path"
                                } else if self.draft.driver == DbDriver::DynamoDb {
                                    "AWS Region"
                                } else {
                                    "Database / Keyspace / Project"
                                },
                                Input::new(&self.database_input),
                                None,
                                cx,
                            ))
                            // Bootstrap command
                            .child(form_field(
                                "Startup Command (Optional)",
                                Input::new(&self.bootstrap_input),
                                None,
                                cx,
                            ))
                            // SSL & Read-only
                            .child(
                                h_flex()
                                    .gap_3()
                                    .pt_1()
                                    .items_center()
                                    .justify_between()
                                    .child(h_flex().gap_2().children(
                                        SslMode::ALL.iter().enumerate().map(|(i, mode)| {
                                            let active = self.draft.ssl_mode == *mode;
                                            let m = *mode;
                                            AppButton::new(("ssl-mode", i))
                                                .sm()
                                                .outline()
                                                .when(active, |b| b.primary())
                                                .label(m.label())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.draft.ssl_mode = m;
                                                    cx.notify();
                                                }))
                                        }),
                                    ))
                                    .child(
                                        Switch::new("conn-readonly-switch")
                                            .checked(self.draft.read_only)
                                            .label("Read-Only")
                                            .on_click(cx.listener(|this, checked, _, cx| {
                                                this.draft.read_only = *checked;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            // Status message
                            .when_some(self.test_status.clone(), |this, (ok, msg)| {
                                this.child(status_banner(ok, msg, cx))
                            })
                            // Footer Actions
                            .child(
                                h_flex()
                                    .pt_4()
                                    .border_t_1()
                                    .border_color(theme.border)
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .gap_2p5()
                                            .child(btn_outline("save-conn-btn", "Save").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.save_current(cx);
                                                }),
                                            ))
                                            .child(
                                                btn_outline(
                                                    "test-conn-btn",
                                                    if self.testing { "Testing..." } else { "Test" },
                                                )
                                                .disabled(self.testing)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.test_current(cx);
                                                })),
                                            )
                                            .when(self.selected_id.is_some(), |this| {
                                                this.child(
                                                    btn_danger("delete-conn-btn", "Delete").on_click(
                                                        cx.listener(|this, _, window, cx| {
                                                            this.delete_selected(window, cx);
                                                        }),
                                                    ),
                                                )
                                            }),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                btn_icon("copy-form-url-btn", AssetIcon::Copy)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let cfg = this.sync_inputs_to_draft(cx);
                                                        let url = db::format_connection_url(&cfg);
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(url),
                                                        );
                                                        this.test_status = Some((
                                                            true,
                                                            "Copied connection URL to clipboard."
                                                                .into(),
                                                        ));
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                btn_outline("copy-form-cli-btn", "CLI")
                                                    .sm()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let cfg = this.sync_inputs_to_draft(cx);
                                                        let cmd = db::format_cli_command(&cfg);
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(cmd),
                                                        );
                                                        this.test_status = Some((
                                                            true,
                                                            "Copied CLI command to clipboard."
                                                                .into(),
                                                        ));
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                btn_primary("connect-conn-btn", "Connect")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.connect_current(cx);
                                                    })),
                                            ),
                                    ),
                            ),
                    ),
            );

        let ent_plus = self_entity.clone();
        let ent_blank_left = self_entity.clone();
        let ent_blank_right = self_entity.clone();
        let bulk_count = self.selected_ids.len();
        let bulk_groups = group_names.clone();
        let ent_bulk = self_entity.clone();

        h_flex()
            .size_full()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key.eq_ignore_ascii_case("escape") && this.selected_ids.len() > 1 {
                    this.selected_ids.clear();
                    if let Some(id) = &this.selected_id {
                        this.selected_ids.insert(id.clone());
                    }
                    cx.notify();
                }
            }))
            .child(
                v_flex()
                    .w(px(320.))
                    .h_full()
                    .bg(theme.sidebar)
                    .border_r_1()
                    .border_color(theme.sidebar_border)
                    .child(
                        h_flex()
                            .p_3()
                            .gap_2p5()
                            .items_center()
                            .border_b_1()
                            .border_color(theme.sidebar_border)
                            .child(
                                // `+` Popup Menu: New Config, Import URL, New Folder, Manage Tags
                                btn_icon("new-conn-plus-menu", AssetIcon::Plus)
                                    .dropdown_menu(move |menu, _, _| {
                                        Self::build_plus_menu(menu, ent_plus.clone())
                                    }),
                            )
                            .child(div().flex_1().child(Input::new(&self.search_input))),
                    )
                    .when(bulk_count > 1, |this| {
                        this.child(
                            h_flex()
                                .px_3()
                                .py_2()
                                .gap_2()
                                .items_center()
                                .justify_between()
                                .bg(theme.primary.opacity(0.12))
                                .border_b_1()
                                .border_color(theme.primary.opacity(0.3))
                                .child(shadcn_badge(
                                    format!("{bulk_count} selected"),
                                    BadgeTone::Custom(theme.primary),
                                    cx,
                                ))
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .items_center()
                                        .child(
                                            btn_outline("bulk-move-btn", "Move to...")
                                                .xs()
                                                .dropdown_menu(move |mut menu, _, _| {
                                                    for g in &bulk_groups {
                                                        let g_move = g.clone();
                                                        let ent = ent_bulk.clone();
                                                        menu = menu.item(
                                                            PopupMenuItem::new(g.clone())
                                                                .icon(IconName::Folder)
                                                                .on_click(move |_, window, cx| {
                                                                    ent.update(cx, |this, cx| {
                                                                        let ids: Vec<String> = this
                                                                            .selected_ids
                                                                            .iter()
                                                                            .cloned()
                                                                            .collect();
                                                                        this.move_connections_to_group(
                                                                            &ids,
                                                                            &g_move,
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    });
                                                                }),
                                                        );
                                                    }
                                                    let ent_ungroup = ent_bulk.clone();
                                                    menu.separator().item(
                                                        PopupMenuItem::new("No Folder (Ungrouped)")
                                                            .on_click(move |_, window, cx| {
                                                                ent_ungroup.update(cx, |this, cx| {
                                                                    let ids: Vec<String> = this
                                                                        .selected_ids
                                                                        .iter()
                                                                        .cloned()
                                                                        .collect();
                                                                    this.move_connections_to_group(
                                                                        &ids,
                                                                        "",
                                                                        window,
                                                                        cx,
                                                                    );
                                                                });
                                                            }),
                                                    )
                                                }),
                                        )
                                        .child(
                                            btn_outline("bulk-clear-btn", "Clear")
                                                .xs()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selected_ids.clear();
                                                    if let Some(id) = &this.selected_id {
                                                        this.selected_ids.insert(id.clone());
                                                    }
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("sidebar-scroll-area")
                            .flex_1()
                            .overflow_y_scrollbar()
                            .context_menu(move |menu, _, _| {
                                Self::build_plus_menu(menu, ent_blank_right.clone())
                            })
                            .child(
                                v_flex()
                                    .min_h_full()
                                    .child(sidebar_list)
                                    .child(
                                        div().flex_1().min_h(px(160.)).p_2().child(
                                            AppButton::new("sidebar-blank-plus-trigger")
                                                .ghost()
                                                .w_full()
                                                .h(px(140.))
                                                .label("Click blank space to add connection or folder")
                                                .dropdown_menu(move |menu, _, _| {
                                                    Self::build_plus_menu(
                                                        menu,
                                                        ent_blank_left.clone(),
                                                    )
                                                }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .px_3()
                            .py_1p5()
                            .border_t_1()
                            .border_color(theme.sidebar_border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Shift+Click multi-select · Drag to folder"),
                    ),
            )
            .child(form_pane)
            .into_any_element()
    }
}
