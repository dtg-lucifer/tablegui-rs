use crate::backup::{self, BackupDirection, BackupRequest, PgBackupFormat};
use crate::models::{ConnectionConfig, DbDriver};
use crate::ui::components::{
    AppButton, BadgeTone, btn_primary, card_header, form_field, section_heading, segmented_bar,
    segmented_tab, shadcn_badge, status_banner, ui_card,
};
use crate::ui::theme::mono_text_size;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};

pub struct BackupView {
    pub connections: Vec<ConnectionConfig>,
    pub selected_conn_id: Option<String>,
    pub direction: BackupDirection,
    pub pg_format: PgBackupFormat,
    pub schema_only: bool,
    pub data_only: bool,
    pub clean_drop: bool,
    pub no_owner: bool,
    pub mongo_gzip: bool,
    pub path_input: Entity<InputState>,
    pub custom_bin_input: Entity<InputState>,
    pub running: bool,
    pub status: Option<(bool, String)>,
}

impl BackupView {
    pub fn new(connections: Vec<ConnectionConfig>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let supported_first = connections
            .iter()
            .find(|c| {
                matches!(
                    c.driver,
                    DbDriver::Postgres | DbDriver::CockroachDb | DbDriver::MongoDb | DbDriver::Sqlite
                )
            })
            .or_else(|| connections.first())
            .cloned();

        let default_path = Self::suggested_path(supported_first.as_ref(), PgBackupFormat::Custom);
        let path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("/path/to/backup.dump (or .sql / .db / .archive)")
                .default_value(&default_path)
        });
        let custom_bin_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional override binary path (e.g. /usr/bin/pg_dump)")
        });

        Self {
            selected_conn_id: supported_first.map(|c| c.id),
            connections,
            direction: BackupDirection::Backup,
            pg_format: PgBackupFormat::Custom,
            schema_only: false,
            data_only: false,
            clean_drop: false,
            no_owner: true,
            mongo_gzip: true,
            path_input,
            custom_bin_input,
            running: false,
            status: None,
        }
    }

    pub fn update_connections(&mut self, connections: Vec<ConnectionConfig>, cx: &mut Context<Self>) {
        self.connections = connections;
        cx.notify();
    }

    fn suggested_path(conn: Option<&ConnectionConfig>, fmt: PgBackupFormat) -> String {
        let dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let Some(c) = conn else {
            return dir.join("backup.dump").to_string_lossy().to_string();
        };
        let safe: String = c
            .name
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect();
        let ext = match c.driver {
            DbDriver::Sqlite => "db",
            DbDriver::MongoDb => "archive.gz",
            _ => fmt.default_ext(),
        };
        dir.join(format!("rstablegui_{safe}.{ext}"))
            .to_string_lossy()
            .to_string()
    }

    fn current_request(&self, cx: &Context<Self>) -> BackupRequest {
        BackupRequest {
            direction: self.direction,
            path: self.path_input.read(cx).value().to_string(),
            pg_format: self.pg_format,
            schema_only: self.schema_only,
            data_only: self.data_only,
            clean_drop: self.clean_drop,
            no_owner: self.no_owner,
            mongo_gzip: self.mongo_gzip,
            custom_binary: self.custom_bin_input.read(cx).value().to_string(),
        }
    }

    fn execute(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self
            .selected_conn_id
            .as_ref()
            .and_then(|id| self.connections.iter().find(|c| &c.id == id))
            .cloned()
        else {
            self.status = Some((false, "Select a database connection first.".into()));
            cx.notify();
            return;
        };
        let req = self.current_request(cx);
        self.running = true;
        self.status = Some((
            true,
            match req.direction {
                BackupDirection::Backup => format!("Running backup for '{}'...", conn.name),
                BackupDirection::Restore => format!("Running restore into '{}'...", conn.name),
            },
        ));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = backup::run_backup_or_restore(conn, req).await;
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                this.status = match res {
                    Ok(msg) => Some((true, msg)),
                    Err(e) => Some((false, format!("{e:#}"))),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for BackupView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mono_font = theme.mono_font_family.clone();
        let mono_size = mono_text_size(&theme);

        let selected_conn = self
            .selected_conn_id
            .as_ref()
            .and_then(|id| self.connections.iter().find(|c| &c.id == id))
            .cloned();

        let req = self.current_request(cx);
        let cmd_preview = selected_conn
            .as_ref()
            .map(|c| match backup::build_command_preview(c, &req) {
                Ok((bin, args, _)) => format!("{bin} {}", args.join(" ")),
                Err(e) => format!("({e})"),
            })
            .unwrap_or_else(|| "Select a connection to preview command.".into());

        let is_pg = selected_conn
            .as_ref()
            .is_some_and(|c| matches!(c.driver, DbDriver::Postgres | DbDriver::CockroachDb));
        let is_mongo = selected_conn
            .as_ref()
            .is_some_and(|c| c.driver == DbDriver::MongoDb);

        div()
            .size_full()
            .overflow_y_scrollbar()
            .bg(theme.background)
            .p_8()
            .child(
                v_flex()
                    .max_w(px(860.))
                    .gap_6()
                    .child(section_heading(
                        "Database Backup & Restore",
                        "Integrated pg_dump / pg_restore, mongodump / mongorestore, and SQLite .backup workflows.",
                        cx,
                    ))
                    .child(
                        ui_card(cx)
                            .child(card_header(
                                "Target Connection & Operation",
                                Some("Pick a PostgreSQL, MongoDB, or SQLite connection.".into()),
                                Some(
                                    segmented_bar(cx)
                                        .child(
                                            segmented_tab(
                                                "bkp-dir-backup",
                                                "Backup",
                                                self.direction == BackupDirection::Backup,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.direction = BackupDirection::Backup;
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            segmented_tab(
                                                "bkp-dir-restore",
                                                "Restore",
                                                self.direction == BackupDirection::Restore,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.direction = BackupDirection::Restore;
                                                cx.notify();
                                            })),
                                        )
                                        .into_any_element(),
                                ),
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .p_6()
                                    .gap_5()
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .gap_2()
                                            .children(self.connections.iter().enumerate().map(|(i, c)| {
                                                let active = self.selected_conn_id.as_deref() == Some(&c.id);
                                                let supported = matches!(
                                                    c.driver,
                                                    DbDriver::Postgres
                                                        | DbDriver::CockroachDb
                                                        | DbDriver::MongoDb
                                                        | DbDriver::Sqlite
                                                );
                                                let cid = c.id.clone();
                                                let c_clone = c.clone();
                                                AppButton::new(("bkp-conn", i))
                                                    .sm()
                                                    .outline()
                                                    .when(active, |b| b.primary())
                                                    .disabled(!supported)
                                                    .label(format!(
                                                        "{} · {}",
                                                        c.driver.short_badge(),
                                                        c.name
                                                    ))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.selected_conn_id = Some(cid.clone());
                                                        let sug = Self::suggested_path(
                                                            Some(&c_clone),
                                                            this.pg_format,
                                                        );
                                                        this.path_input.update(cx, |s, cx| {
                                                            s.set_value(&sug, window, cx);
                                                        });
                                                        cx.notify();
                                                    }))
                                            })),
                                    )
                                    .child(form_field(
                                        if self.direction == BackupDirection::Backup {
                                            "Output Backup File / Directory Path"
                                        } else {
                                            "Input Backup File / Directory Path"
                                        },
                                        Input::new(&self.path_input),
                                        None,
                                        cx,
                                    ))
                                    .when(is_pg, |this| {
                                        this.child(
                                            v_flex()
                                                .gap_3()
                                                .child(form_field(
                                                    "PostgreSQL Format",
                                                    h_flex().gap_2().flex_wrap().children(
                                                        PgBackupFormat::ALL.into_iter().enumerate().map(
                                                            |(i, fmt)| {
                                                                let active = self.pg_format == fmt;
                                                                AppButton::new(("pg-fmt", i))
                                                                    .xs()
                                                                    .outline()
                                                                    .when(active, |b| b.primary())
                                                                    .label(fmt.label())
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.pg_format = fmt;
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                            },
                                                        ),
                                                    ),
                                                    None,
                                                    cx,
                                                ))
                                                .child(
                                                    h_flex()
                                                        .gap_4()
                                                        .flex_wrap()
                                                        .child(
                                                            Switch::new("bkp-schema-only")
                                                                .checked(self.schema_only)
                                                                .label("Schema Only")
                                                                .on_click(cx.listener(|this, v, _, cx| {
                                                                    this.schema_only = *v;
                                                                    if *v {
                                                                        this.data_only = false;
                                                                    }
                                                                    cx.notify();
                                                                })),
                                                        )
                                                        .child(
                                                            Switch::new("bkp-data-only")
                                                                .checked(self.data_only)
                                                                .label("Data Only")
                                                                .on_click(cx.listener(|this, v, _, cx| {
                                                                    this.data_only = *v;
                                                                    if *v {
                                                                        this.schema_only = false;
                                                                    }
                                                                    cx.notify();
                                                                })),
                                                        )
                                                        .child(
                                                            Switch::new("bkp-clean")
                                                                .checked(self.clean_drop)
                                                                .label("Clean / Drop Objects")
                                                                .on_click(cx.listener(|this, v, _, cx| {
                                                                    this.clean_drop = *v;
                                                                    cx.notify();
                                                                })),
                                                        )
                                                        .child(
                                                            Switch::new("bkp-no-owner")
                                                                .checked(self.no_owner)
                                                                .label("No Owner")
                                                                .on_click(cx.listener(|this, v, _, cx| {
                                                                    this.no_owner = *v;
                                                                    cx.notify();
                                                                })),
                                                        ),
                                                ),
                                        )
                                    })
                                    .when(is_mongo, |this| {
                                        this.child(
                                            h_flex()
                                                .gap_4()
                                                .child(
                                                    Switch::new("bkp-mongo-gzip")
                                                        .checked(self.mongo_gzip)
                                                        .label("Gzip Archive")
                                                        .on_click(cx.listener(|this, v, _, cx| {
                                                            this.mongo_gzip = *v;
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Switch::new("bkp-mongo-drop")
                                                        .checked(self.clean_drop)
                                                        .label("Drop Collections on Restore")
                                                        .on_click(cx.listener(|this, v, _, cx| {
                                                            this.clean_drop = *v;
                                                            cx.notify();
                                                        })),
                                                ),
                                        )
                                    })
                                    .child(form_field(
                                        "Custom Tool Binary (Optional)",
                                        Input::new(&self.custom_bin_input),
                                        None,
                                        cx,
                                    ))
                                    .child(
                                        v_flex()
                                            .gap_1p5()
                                            .child(
                                                h_flex()
                                                    .justify_between()
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                            .child("Command / Workflow Preview"),
                                                    )
                                                    .child(shadcn_badge(
                                                        if self.direction == BackupDirection::Backup {
                                                            "BACKUP"
                                                        } else {
                                                            "RESTORE"
                                                        },
                                                        BadgeTone::Neutral,
                                                        cx,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .p_3()
                                                    .rounded(px(5.))
                                                    .bg(theme.background)
                                                    .border_1()
                                                    .border_color(theme.border)
                                                    .font_family(mono_font)
                                                    .text_size(mono_size)
                                                    .child(cmd_preview),
                                            ),
                                    )
                                    .when_some(self.status.clone(), |this, (ok, msg)| {
                                        this.child(status_banner(ok, msg, cx))
                                    })
                                    .child(
                                        h_flex()
                                            .justify_end()
                                            .pt_2()
                                            .border_t_1()
                                            .border_color(theme.border)
                                            .child(
                                                btn_primary(
                                                    "run-backup-btn",
                                                    if self.running {
                                                        "Running..."
                                                    } else if self.direction == BackupDirection::Backup {
                                                        "Start Backup"
                                                    } else {
                                                        "Start Restore"
                                                    },
                                                )
                                                .icon(AssetIcon::Play)
                                                .disabled(self.running)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.execute(cx);
                                                })),
                                            ),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}
