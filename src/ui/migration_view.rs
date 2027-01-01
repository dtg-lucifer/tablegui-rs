use crate::db;
use crate::migrate::{self, MigrationOptions};
use crate::models::{ConnectionConfig, DbObject};
use crate::ui::components::{
    BadgeTone, btn_outline, btn_primary, card_header, driver_badge, empty_state, section_heading,
    shadcn_badge, status_banner, ui_card,
};
use crate::ui::theme::{mono_text_size, parse_hex_hsla};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use std::collections::BTreeSet;

pub struct MigrationView {
    pub connections: Vec<ConnectionConfig>,
    pub source_id: Option<String>,
    pub target_id: Option<String>,
    pub source_objects: Vec<DbObject>,
    pub selected_objects: BTreeSet<String>,
    pub options: MigrationOptions,
    pub inspecting: bool,
    pub migrating: bool,
    pub progress_pct: f32,
    pub current_object: String,
    pub rows_migrated: u64,
    pub logs: Vec<String>,
    pub last_status: Option<(bool, String)>,
}

impl MigrationView {
    pub fn new(connections: Vec<ConnectionConfig>) -> Self {
        let source_id = connections.first().map(|c| c.id.clone());
        let target_id = connections.get(1).map(|c| c.id.clone());
        Self {
            connections,
            source_id,
            target_id,
            source_objects: Vec::new(),
            selected_objects: BTreeSet::new(),
            options: MigrationOptions::default(),
            inspecting: false,
            migrating: false,
            progress_pct: 0.0,
            current_object: String::new(),
            rows_migrated: 0,
            logs: Vec::new(),
            last_status: None,
        }
    }

    pub fn update_connections(&mut self, connections: Vec<ConnectionConfig>, cx: &mut Context<Self>) {
        self.connections = connections;
        cx.notify();
    }

    fn inspect_source(&mut self, cx: &mut Context<Self>) {
        let Some(src) = self
            .source_id
            .as_ref()
            .and_then(|id| self.connections.iter().find(|c| &c.id == id))
            .cloned()
        else {
            self.logs.push("Select a source connection first.".into());
            cx.notify();
            return;
        };

        self.inspecting = true;
        self.logs.push(format!("Inspecting objects in '{}'...", src.name));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::list_objects(src).await;
            let _ = this.update(cx, |this, cx| {
                this.inspecting = false;
                match res {
                    Ok(objs) => {
                        this.selected_objects = objs.iter().map(|o| o.name.clone()).collect();
                        this.logs.push(format!("Found {} object(s).", objs.len()));
                        this.source_objects = objs;
                    }
                    Err(e) => {
                        this.logs.push(format!("Inspect failed: {e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_migration(&mut self, cx: &mut Context<Self>) {
        let Some(src) = self
            .source_id
            .as_ref()
            .and_then(|id| self.connections.iter().find(|c| &c.id == id))
            .cloned()
        else {
            return;
        };
        let Some(dst) = self
            .target_id
            .as_ref()
            .and_then(|id| self.connections.iter().find(|c| &c.id == id))
            .cloned()
        else {
            self.logs.push("Select a target connection first.".into());
            cx.notify();
            return;
        };
        if src.id == dst.id {
            self.logs.push("Source and target connections must be different.".into());
            cx.notify();
            return;
        }

        let chosen: Vec<DbObject> = self
            .source_objects
            .iter()
            .filter(|o| self.selected_objects.contains(&o.name))
            .cloned()
            .collect();
        if chosen.is_empty() {
            self.logs.push("Select at least one object to migrate.".into());
            cx.notify();
            return;
        }

        self.migrating = true;
        self.progress_pct = 0.05;
        self.rows_migrated = 0;
        self.last_status = None;
        self.current_object = if self.options.wipe_target {
            "Wiping target database...".to_string()
        } else {
            String::new()
        };
        self.logs.push(format!(
            "Starting migration: '{}' ({}) -> '{}' ({}){}",
            src.name,
            src.driver.display_name(),
            dst.name,
            dst.driver.display_name(),
            if self.options.wipe_target { " [Wipe Target DB First: ON]" } else { "" }
        ));
        let opts = self.options.clone();
        cx.notify();

        let (tx, mut rx) = futures::channel::mpsc::unbounded();

        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            let handle = db::rt().spawn(async move {
                migrate::run_migration(src, dst, chosen, opts, |p| {
                    let _ = tx.unbounded_send(p);
                })
                .await
            });

            while let Some(prog) = rx.next().await {
                let _ = this.update(cx, |this, cx| {
                    this.current_object = prog.current_object;
                    this.rows_migrated = prog.total_rows_migrated;
                    if prog.total_objects > 0 {
                        this.progress_pct =
                            (prog.completed_objects as f32 / prog.total_objects as f32).clamp(0.05, 1.0);
                    }
                    if prog.finished {
                        this.progress_pct = 1.0;
                    }
                    if let Some(err) = prog.error {
                        this.logs.push(format!("ERROR: {err}"));
                    }
                    if let Some(line) = prog.log_line {
                        this.logs.push(line);
                    }
                    cx.notify();
                });
            }

            let final_res = handle.await;
            let _ = this.update(cx, |this, cx| {
                this.migrating = false;
                this.current_object.clear();
                match final_res {
                    Ok(Ok(rows)) => {
                        this.progress_pct = 1.0;
                        let msg = format!("Completed successfully! Migrated {rows} row(s).");
                        this.last_status = Some((true, msg.clone()));
                        this.logs.push(msg);
                    }
                    Ok(Err(e)) => {
                        let msg = format!("Migration failed: {e:#}");
                        this.last_status = Some((false, msg.clone()));
                        this.logs.push(msg);
                    }
                    Err(e) => {
                        let msg = format!("Migration task error: {e}");
                        this.last_status = Some((false, msg.clone()));
                        this.logs.push(msg);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for MigrationView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();

        div()
            .size_full()
            .bg(theme.background)
            .overflow_y_scrollbar()
            .p_8()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(900.))
                    .min_w_0()
                    .mx_auto()
                    .gap_6()
                    .child(section_heading(
                        "Database Migration",
                        "Migrate tables, collections, or keys with automatic DDL type mapping and batched row transfer.",
                        cx,
                    ))
                    // Source & Target Pickers
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_4()
                            .items_stretch()
                            .child(
                                ui_card(cx)
                                    .flex_1()
                                    .min_w_0()
                                    .child(card_header("Source Database", None, None, cx))
                                    .child(
                                        v_flex()
                                            .p_4()
                                            .gap_2()
                                            .when(self.connections.is_empty(), |this| {
                                                this.child(empty_state(
                                                    AssetIcon::HardDrive,
                                                    "No connections",
                                                    "Save a connection first.",
                                                    cx,
                                                ))
                                            })
                                            .children(self.connections.iter().enumerate().map(|(i, c)| {
                                                let active = self.source_id.as_deref() == Some(&c.id);
                                                let cid = c.id.clone();
                                                div()
                                                    .id(("mig-src", i))
                                                    .px_3p5()
                                                    .py_2p5()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2p5()
                                                    .bg(if active { theme.primary.opacity(0.14) } else { theme.background })
                                                    .border_1()
                                                    .border_color(if active { theme.primary.opacity(0.6) } else { theme.border })
                                                    .hover(|s| s.bg(theme.sidebar_accent.opacity(0.6)))
                                                    .child(driver_badge(
                                                        c.driver.short_badge(),
                                                        parse_hex_hsla(c.driver.badge_hex()),
                                                        parse_hex_hsla(&c.color),
                                                        22.0,
                                                    ))
                                                    .child(
                                                        v_flex()
                                                            .flex_1()
                                                            .overflow_hidden()
                                                            .child(div().text_xs().font_weight(gpui_kit::FontWeight::MEDIUM).truncate().child(c.name.clone()))
                                                            .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(c.subtitle())),
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.source_id = Some(cid.clone());
                                                        this.source_objects.clear();
                                                        this.selected_objects.clear();
                                                        cx.notify();
                                                    }))
                                            })),
                                    ),
                            )
                            .child(
                                ui_card(cx)
                                    .flex_1()
                                    .min_w_0()
                                    .child(card_header("Target Database", None, None, cx))
                                    .child(
                                        v_flex()
                                            .p_4()
                                            .gap_2()
                                            .when(self.connections.is_empty(), |this| {
                                                this.child(empty_state(
                                                    AssetIcon::HardDrive,
                                                    "No connections",
                                                    "Save a target connection first.",
                                                    cx,
                                                ))
                                            })
                                            .children(self.connections.iter().enumerate().map(|(i, c)| {
                                                let active = self.target_id.as_deref() == Some(&c.id);
                                                let cid = c.id.clone();
                                                div()
                                                    .id(("mig-dst", i))
                                                    .px_3p5()
                                                    .py_2p5()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2p5()
                                                    .bg(if active { theme.primary.opacity(0.14) } else { theme.background })
                                                    .border_1()
                                                    .border_color(if active { theme.primary.opacity(0.6) } else { theme.border })
                                                    .hover(|s| s.bg(theme.sidebar_accent.opacity(0.6)))
                                                    .child(driver_badge(
                                                        c.driver.short_badge(),
                                                        parse_hex_hsla(c.driver.badge_hex()),
                                                        parse_hex_hsla(&c.color),
                                                        22.0,
                                                    ))
                                                    .child(
                                                        v_flex()
                                                            .flex_1()
                                                            .overflow_hidden()
                                                            .child(div().text_xs().font_weight(gpui_kit::FontWeight::MEDIUM).truncate().child(c.name.clone()))
                                                            .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(c.subtitle())),
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.target_id = Some(cid.clone());
                                                        cx.notify();
                                                    }))
                                            })),
                                    ),
                            ),
                    )
                    // Options & Actions
                    .child(
                        ui_card(cx).child(
                            v_flex()
                                .p_5()
                                .gap_3()
                                .child(
                                    h_flex()
                                        .gap_5()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            h_flex()
                                                .gap_4()
                                                .flex_wrap()
                                                .child(
                                                    Switch::new("mig-wipe-db")
                                                        .checked(self.options.wipe_target)
                                                        .label("Wipe Target DB First")
                                                        .on_click(cx.listener(|this, v, _, cx| {
                                                            this.options.wipe_target = *v;
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Switch::new("mig-create-tbl")
                                                        .checked(self.options.create_tables)
                                                        .label("Create Tables")
                                                        .on_click(cx.listener(|this, v, _, cx| {
                                                            this.options.create_tables = *v;
                                                            cx.notify();
                                                        })),
                                                )
                                                .when(!self.options.wipe_target, |this| {
                                                    this.child(
                                                        Switch::new("mig-trunc-tbl")
                                                            .checked(self.options.truncate_target)
                                                            .label("Truncate Target")
                                                            .on_click(cx.listener(|this, v, _, cx| {
                                                                this.options.truncate_target = *v;
                                                                cx.notify();
                                                            })),
                                                    )
                                                })
                                                .child(
                                                    Switch::new("mig-data")
                                                        .checked(self.options.migrate_data)
                                                        .label("Copy Rows")
                                                        .on_click(cx.listener(|this, v, _, cx| {
                                                            this.options.migrate_data = *v;
                                                            cx.notify();
                                                        })),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .child(
                                                    btn_outline(
                                                        "inspect-src-btn",
                                                        if self.inspecting { "Inspecting..." } else { "1. Load Objects" },
                                                    )
                                                    .disabled(self.inspecting || self.migrating)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.inspect_source(cx);
                                                    })),
                                                )
                                                .child(
                                                    btn_primary(
                                                        "start-mig-btn",
                                                        if self.migrating { "Migrating..." } else { "2. Migrate Data" },
                                                    )
                                                    .disabled(self.migrating || self.selected_objects.is_empty())
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.start_migration(cx);
                                                    })),
                                                ),
                                        ),
                                )
                                .when(self.options.wipe_target, |this| {
                                    let target_name = self
                                        .target_id
                                        .as_ref()
                                        .and_then(|id| self.connections.iter().find(|c| &c.id == id))
                                        .map(|c| format!("'{}' ({})", c.name, c.driver.display_name()))
                                        .unwrap_or_else(|| "the selected target database".to_string());
                                    this.child(
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .gap_2()
                                            .items_center()
                                            .px_3()
                                            .py_2()
                                            .rounded_md()
                                            .bg(theme.warning.opacity(0.12))
                                            .border_1()
                                            .border_color(theme.warning.opacity(0.4))
                                            .child(shadcn_badge("WIPE FIRST", BadgeTone::Warning, cx))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .text_color(theme.foreground)
                                                    .child(format!(
                                                        "Target database {target_name} will be wiped clean (all existing tables, views, sequences, custom types, collections, or keys dropped) before migration starts."
                                                    )),
                                            ),
                                    )
                                }),
                        ),
                    )
                    // Objects checklist
                    .when(!self.source_objects.is_empty(), |this| {
                        this.child(
                            ui_card(cx)
                                .child(card_header(
                                    format!("Objects to Migrate ({}/{})", self.selected_objects.len(), self.source_objects.len()),
                                    None,
                                    Some(
                                        h_flex()
                                            .gap_1p5()
                                            .child(
                                                btn_outline("mig-sel-all", "All")
                                                    .xs()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.selected_objects = this.source_objects.iter().map(|o| o.name.clone()).collect();
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                btn_outline("mig-sel-none", "None")
                                                    .xs()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.selected_objects.clear();
                                                        cx.notify();
                                                    })),
                                            )
                                            .into_any_element(),
                                    ),
                                    cx,
                                ))
                                .child(
                                    div().p_5().child(
                                        h_flex()
                                            .flex_wrap()
                                            .gap_3()
                                            .children(self.source_objects.iter().enumerate().map(|(i, obj)| {
                                                let name = obj.name.clone();
                                                let checked = self.selected_objects.contains(&name);
                                                let count = obj.row_estimate.map(|n| format!(" ({n})")).unwrap_or_default();
                                                Checkbox::new(("mig-obj", i))
                                                    .checked(checked)
                                                    .label(format!("{name}{count}"))
                                                    .on_click(cx.listener(move |this, is_checked, _, cx| {
                                                        if *is_checked {
                                                            this.selected_objects.insert(name.clone());
                                                        } else {
                                                            this.selected_objects.remove(&name);
                                                        }
                                                        cx.notify();
                                                    }))
                                            })),
                                    ),
                                ),
                        )
                    })
                    // Progress & Logs
                    .child(
                        ui_card(cx)
                            .child(card_header(
                                if self.current_object.is_empty() {
                                    "Transfer Log".to_string()
                                } else if self.current_object.starts_with("Wiping")
                                    || self.current_object.starts_with("Inspecting")
                                    || self.current_object.starts_with("Finalizing")
                                {
                                    self.current_object.clone()
                                } else {
                                    format!("Migrating: {}", self.current_object)
                                },
                                None,
                                Some(
                                    shadcn_badge(
                                        format!("{} rows", self.rows_migrated),
                                        if self.migrating {
                                            BadgeTone::Warning
                                        } else if let Some((ok, _)) = &self.last_status {
                                            if *ok { BadgeTone::Success } else { BadgeTone::Danger }
                                        } else {
                                            BadgeTone::Neutral
                                        },
                                        cx,
                                    )
                                    .into_any_element(),
                                ),
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .p_5()
                                    .gap_4()
                                    .when_some(self.last_status.clone(), |this, (ok, msg)| {
                                        this.child(status_banner(ok, msg, cx))
                                    })
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(6.))
                                            .rounded_full()
                                            .bg(theme.muted)
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(gpui_kit::relative(self.progress_pct))
                                                    .rounded_full()
                                                    .bg(theme.primary),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .max_h(px(240.))
                                            .overflow_y_scrollbar()
                                            .p_3()
                                            .rounded_md()
                                            .bg(theme.background)
                                            .border_1()
                                            .border_color(theme.border)
                                            .font_family(theme.mono_font_family.clone())
                                            .text_size(mono_text_size(&theme))
                                            .child(if self.logs.is_empty() {
                                                "Ready. Select source & target connections and click '1. Load Objects'.".to_string()
                                            } else {
                                                self.logs.join("\n")
                                            }),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}
