use crate::mcp::McpSharedState;
use crate::models::{ConnectionConfig, McpSettings};
use crate::ui::components::{
    BadgeTone, btn_outline, btn_primary, card_header, form_field, section_heading, setting_row,
    shadcn_badge, status_banner, ui_card,
};
use crate::ui::theme::mono_text_size;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, IntoElement,
    ParentElement as _, Render, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use uuid::Uuid;

pub enum McpViewEvent {
    ApplySettings(McpSettings),
}

pub struct McpView {
    pub settings: McpSettings,
    pub connections: Vec<ConnectionConfig>,
    pub shared: McpSharedState,
    pub server_running: bool,
    pub status_msg: Option<String>,

    pub host_input: Entity<InputState>,
    pub port_input: Entity<InputState>,
    pub max_rows_input: Entity<InputState>,
    pub token_input: Entity<InputState>,
}

impl EventEmitter<McpViewEvent> for McpView {}

impl McpView {
    pub fn new(
        settings: McpSettings,
        connections: Vec<ConnectionConfig>,
        shared: McpSharedState,
        server_running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("127.0.0.1")
                .default_value(&settings.host)
        });
        let port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("7432")
                .default_value(&settings.port.to_string())
        });
        let max_rows_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("200")
                .default_value(&settings.max_rows.to_string())
        });
        let token_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Bearer token")
                .default_value(&settings.auth_token)
        });

        Self {
            settings,
            connections,
            shared,
            server_running,
            status_msg: None,
            host_input,
            port_input,
            max_rows_input,
            token_input,
        }
    }

    pub fn sync_state(
        &mut self,
        connections: Vec<ConnectionConfig>,
        server_running: bool,
        status_msg: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.connections = connections;
        self.server_running = server_running;
        if status_msg.is_some() {
            self.status_msg = status_msg;
        }
        cx.notify();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let host = self.host_input.read(cx).value().trim().to_string();
        if !host.is_empty() {
            self.settings.host = host;
        }
        if let Ok(port) = self.port_input.read(cx).value().trim().parse::<u16>() {
            if port > 0 {
                self.settings.port = port;
            }
        }
        if let Ok(mr) = self.max_rows_input.read(cx).value().trim().parse::<usize>() {
            self.settings.max_rows = mr.clamp(1, 5000);
        }
        let tok = self.token_input.read(cx).value().trim().to_string();
        if !tok.is_empty() {
            self.settings.auth_token = tok;
        }
        cx.emit(McpViewEvent::ApplySettings(self.settings.clone()));
    }

    fn regenerate_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tok = Uuid::new_v4().to_string().replace('-', "");
        self.settings.auth_token = tok.clone();
        self.token_input
            .update(cx, |s, cx| s.set_value(&tok, window, cx));
        self.apply(cx);
    }

    fn client_config_json(&self) -> String {
        let url = format!("http://{}:{}/mcp", self.settings.host, self.settings.port);
        if self.settings.require_auth {
            serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "rstablegui": {
                        "url": url,
                        "headers": {
                            "Authorization": format!("Bearer {}", self.settings.auth_token)
                        }
                    }
                }
            }))
            .unwrap_or_default()
        } else {
            serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "rstablegui": {
                        "url": url
                    }
                }
            }))
            .unwrap_or_default()
        }
    }

    fn stdio_config_json(&self) -> String {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(|s| s.to_string()))
            .unwrap_or_else(|| "rstablegui".to_string());
        let mut args = vec!["--mcp-stdio"];
        if self.settings.read_only {
            args.push("--read-only");
        }
        serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": {
                "rstablegui": {
                    "command": exe,
                    "args": args
                }
            }
        }))
        .unwrap_or_default()
    }
}

impl Render for McpView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let logs = self.shared.get_logs();
        let config_json = self.client_config_json();
        let stdio_json = self.stdio_config_json();

        v_flex()
            .w_full()
            .max_w(px(760.))
            .min_w_0()
            .gap_6()
            .child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .flex_wrap()
                    .justify_between()
                    .items_start()
                    .child(
                        div().flex_1().min_w_0().child(section_heading(
                            "MCP Server",
                            "Expose schema inspection and guarded query tools to AI agents over HTTP JSON-RPC 2.0 or --mcp-stdio.",
                            cx,
                        )),
                    )
                    .child(
                        div().flex_shrink_0().child(if self.server_running {
                            shadcn_badge(
                                format!(
                                    "Listening · http://{}:{}/mcp",
                                    self.settings.host, self.settings.port
                                ),
                                BadgeTone::Success,
                                cx,
                            )
                        } else {
                            shadcn_badge("Stopped", BadgeTone::Neutral, cx)
                        }),
                    ),
            )
            .child(
                ui_card(cx)
                    .child(card_header("Server & Guardrails", None, None, cx))
                    .child(
                        v_flex()
                            .p_6()
                            .gap_4()
                            .child(setting_row(
                                "Enable Embedded MCP Server",
                                "Runs a local JSON-RPC 2.0 server while rstablegui is open.",
                                Switch::new("mcp-enabled-switch")
                                    .checked(self.settings.enabled)
                                    .on_click(cx.listener(|this, v, _, cx| {
                                        this.settings.enabled = *v;
                                        this.apply(cx);
                                    })),
                                cx,
                            ))
                            .child(div().h(px(1.)).bg(theme.border))
                            .child(setting_row(
                                "Read-Only Guard",
                                "Blocks mutating SQL, MongoDB, and Redis writes from AI agents.",
                                Switch::new("mcp-ro-switch")
                                    .checked(self.settings.read_only)
                                    .on_click(cx.listener(|this, v, _, cx| {
                                        this.settings.read_only = *v;
                                        this.apply(cx);
                                    })),
                                cx,
                            ))
                            .child(div().h(px(1.)).bg(theme.border))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_4()
                                    .child(div().flex_1().min_w_0().child(form_field(
                                        "Bind Host",
                                        Input::new(&self.host_input),
                                        None,
                                        cx,
                                    )))
                                    .child(div().w(px(130.)).child(form_field(
                                        "Port",
                                        Input::new(&self.port_input),
                                        None,
                                        cx,
                                    )))
                                    .child(div().w(px(150.)).child(form_field(
                                        "Max Rows / Query",
                                        Input::new(&self.max_rows_input),
                                        None,
                                        cx,
                                    ))),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_3()
                                    .items_end()
                                    .child(
                                        Switch::new("mcp-auth-switch")
                                            .checked(self.settings.require_auth)
                                            .label("Require Bearer Token")
                                            .on_click(cx.listener(|this, v, _, cx| {
                                                this.settings.require_auth = *v;
                                                this.apply(cx);
                                            })),
                                    )
                                    .child(div().flex_1().min_w_0().child(Input::new(&self.token_input)))
                                    .child(
                                        btn_outline("regen-mcp-token", "Regenerate").on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.regenerate_token(window, cx);
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                h_flex().justify_end().pt_1().child(
                                    btn_primary("apply-mcp-btn", "Save & Apply")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply(cx);
                                        })),
                                ),
                            ),
                    ),
            )
            .child(
                ui_card(cx)
                    .child(card_header(
                        "Allowed Connections",
                        Some("Leave all unchecked to expose every saved connection.".into()),
                        None,
                        cx,
                    ))
                    .child(
                        div().p_6().child(
                            h_flex()
                                .flex_wrap()
                                .gap_3()
                                .children(self.connections.iter().enumerate().map(|(i, conn)| {
                                    let cid = conn.id.clone();
                                    let checked =
                                        self.settings.allowed_connection_ids.contains(&cid);
                                    Checkbox::new(("mcp-allow-conn", i))
                                        .checked(checked)
                                        .label(format!(
                                            "{} ({})",
                                            conn.name,
                                            conn.driver.short_badge()
                                        ))
                                        .on_click(cx.listener(move |this, is_checked, _, cx| {
                                            if *is_checked {
                                                if !this
                                                    .settings
                                                    .allowed_connection_ids
                                                    .contains(&cid)
                                                {
                                                    this.settings
                                                        .allowed_connection_ids
                                                        .push(cid.clone());
                                                }
                                            } else {
                                                this.settings
                                                    .allowed_connection_ids
                                                    .retain(|x| x != &cid);
                                            }
                                            this.apply(cx);
                                        }))
                                })),
                        ),
                    ),
            )
            .child(
                ui_card(cx)
                    .child(card_header(
                        "MCP Client Configuration",
                        Some("Full parity tools: connections CRUD/test/groups, schema/ER/health/codegen/seed, query/explain/validate/format, edit/truncate/drop, export, filters, migration, backup/restore & UI control".into()),
                        Some(
                            btn_outline("copy-mcp-json", "Copy JSON")
                                .xs()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let txt = this.client_config_json();
                                    cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                    this.status_msg =
                                        Some("Copied MCP client config JSON to clipboard.".into());
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ),
                        cx,
                    ))
                    .child(
                        v_flex()
                            .p_6()
                            .gap_3()
                            .min_w_0()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_x_scrollbar()
                                    .p_3()
                                    .rounded_md()
                                    .bg(theme.background)
                                    .border_1()
                                    .border_color(theme.border)
                                    .font_family(theme.mono_font_family.clone())
                                    .text_size(mono_text_size(&theme))
                                    .child(config_json),
                            )
                            .child(
                                h_flex()
                                    .pt_2()
                                    .gap_3()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .child("Stdio Transport Mode (`--mcp-stdio`)"),
                                    )
                                    .child(
                                        btn_outline("copy-mcp-stdio-json", "Copy Stdio JSON")
                                            .xs()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let txt = this.stdio_config_json();
                                                cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                                this.status_msg = Some(
                                                    "Copied --mcp-stdio client config JSON to clipboard."
                                                        .into(),
                                                );
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_x_scrollbar()
                                    .p_3()
                                    .rounded_md()
                                    .bg(theme.background)
                                    .border_1()
                                    .border_color(theme.border)
                                    .font_family(theme.mono_font_family.clone())
                                    .text_size(mono_text_size(&theme))
                                    .child(stdio_json),
                            )
                            .when_some(self.status_msg.clone(), |this, m| {
                                this.child(status_banner(true, m, cx))
                            }),
                    ),
            )
            .child(
                ui_card(cx)
                    .child(card_header(
                        format!("Recent Agent Requests ({})", logs.len()),
                        None,
                        None,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .p_4()
                            .min_w_0()
                            .max_h(px(180.))
                            .overflow_y_scrollbar()
                            .gap_1()
                            .children(logs.into_iter().rev().map(|entry| {
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_2()
                                    .text_size(mono_text_size(&theme))
                                    .font_family(theme.mono_font_family.clone())
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(theme.muted_foreground)
                                            .child(entry.timestamp.format("%H:%M:%S").to_string()),
                                    )
                                    .child(div().flex_shrink_0().text_color(theme.primary).child(entry.method))
                                    .when_some(entry.tool, |this, t| this.child(div().flex_shrink_0().child(t)))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(theme.muted_foreground)
                                            .child(entry.status),
                                    )
                                    .child(div().flex_1().min_w_0().truncate().child(entry.detail))
                            })),
                    ),
            )
            .into_any_element()
    }
}
