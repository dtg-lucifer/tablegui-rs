use crate::crypto::{self, EncryptedVaultFile};
use crate::keybindings::{self, KeyAction};
use crate::models::{AppSettings, EncryptionMethod, KeybindingsConfig, ThemePreset};
use crate::ui::components::{
    AppButton, BadgeTone, btn_danger, btn_outline, card_header, section_heading, setting_row,
    shadcn_badge, sidebar_nav_item, ui_card,
};
use crate::ui::mcp_view::McpView;
use crate::ui::theme::{apply_settings_to_theme, system_font_families};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, prelude::FluentBuilder as _, px,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Typography,
    EditorGrid,
    Keybindings,
    McpServer,
    Security,
}

pub enum SettingsEvent {
    Updated(AppSettings),
    LockVault,
    ReconfigureEncryption,
}

pub struct SettingsView {
    pub active_section: SettingsSection,
    pub settings: AppSettings,
    pub vault_header: Option<EncryptedVaultFile>,
    pub mcp_view: Entity<McpView>,

    pub system_fonts: Vec<String>,
    pub ui_font_filter_input: Entity<InputState>,
    pub mono_font_filter_input: Entity<InputState>,
    pub ui_font_filter: String,
    pub mono_font_filter: String,
    pub show_ui_font_picker: bool,
    pub show_mono_font_picker: bool,
    pub recording_action: Option<KeyAction>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        settings: AppSettings,
        vault_header: Option<EncryptedVaultFile>,
        mcp_view: Entity<McpView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let system_fonts = system_font_families(cx);
        let ui_font_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter system fonts..."));
        let mono_font_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter monospace fonts..."));

        let s1 = cx.subscribe_in(&ui_font_filter_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.ui_font_filter = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        let s2 = cx.subscribe_in(&mono_font_filter_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.mono_font_filter = state.read(cx).value().to_string();
                cx.notify();
            }
        });

        Self {
            active_section: SettingsSection::Appearance,
            settings,
            vault_header,
            mcp_view,
            system_fonts,
            ui_font_filter_input,
            mono_font_filter_input,
            ui_font_filter: String::new(),
            mono_font_filter: String::new(),
            show_ui_font_picker: false,
            show_mono_font_picker: false,
            recording_action: None,
            _subs: vec![s1, s2],
        }
    }

    pub fn capture_recorded_keystroke(
        &mut self,
        keystroke: &gpui_kit::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(action) = self.recording_action else {
            return false;
        };
        if keystroke.key.eq_ignore_ascii_case("escape")
            && !keystroke.modifiers.control
            && !keystroke.modifiers.platform
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift
        {
            self.recording_action = None;
            cx.notify();
            return true;
        }
        if let Some(spec) = keybindings::keystroke_to_spec(keystroke) {
            action.set(&mut self.settings.keybindings, spec);
            self.recording_action = None;
            self.commit(cx);
        }
        true
    }

    pub fn refresh_vault_header(
        &mut self,
        header: Option<EncryptedVaultFile>,
        cx: &mut Context<Self>,
    ) {
        self.vault_header = header;
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        apply_settings_to_theme(&self.settings, cx);
        let _ = crate::settings::save_settings(&self.settings);
        cx.emit(SettingsEvent::Updated(self.settings.clone()));
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mcp_running = self.mcp_view.read(cx).server_running;

        // Left Settings Navigation Sidebar (shadcn style)
        let nav_sidebar = v_flex()
            .w(px(240.))
            .h_full()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .p_4()
            .gap_1p5()
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("SETTINGS"),
            )
            .child(
                sidebar_nav_item(
                    "set-nav-appearance",
                    AssetIcon::Palette,
                    "Appearance",
                    self.active_section == SettingsSection::Appearance,
                    None,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_section = SettingsSection::Appearance;
                    cx.notify();
                })),
            )
            .child(
                sidebar_nav_item(
                    "set-nav-typography",
                    AssetIcon::ALargeSmall,
                    "Typography",
                    self.active_section == SettingsSection::Typography,
                    Some(format!("{} fonts", self.system_fonts.len()).into()),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_section = SettingsSection::Typography;
                    cx.notify();
                })),
            )
            .child(
                sidebar_nav_item(
                    "set-nav-editor",
                    AssetIcon::SquareTerminal,
                    "Editor & Data Grid",
                    self.active_section == SettingsSection::EditorGrid,
                    None,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_section = SettingsSection::EditorGrid;
                    cx.notify();
                })),
            )
            .child(
                sidebar_nav_item(
                    "set-nav-keybindings",
                    AssetIcon::Settings2,
                    "Keybindings",
                    self.active_section == SettingsSection::Keybindings,
                    None,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_section = SettingsSection::Keybindings;
                    cx.notify();
                })),
            )
            .child(
                sidebar_nav_item(
                    "set-nav-mcp",
                    AssetIcon::Bot,
                    "MCP Server",
                    self.active_section == SettingsSection::McpServer,
                    Some(if mcp_running { "ON" } else { "OFF" }.into()),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_section = SettingsSection::McpServer;
                    cx.notify();
                })),
            )
            .child(
                sidebar_nav_item(
                    "set-nav-security",
                    AssetIcon::Settings2,
                    "Vault & Encryption",
                    self.active_section == SettingsSection::Security,
                    None,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_section = SettingsSection::Security;
                    cx.notify();
                })),
            );

        let content: gpui_kit::AnyElement = match self.active_section {
            SettingsSection::Appearance => v_flex()
                .max_w(px(740.))
                .gap_6()
                .child(section_heading(
                    "Appearance",
                    "Select a sleek surface theme for workspaces, data grids, and editors.",
                    cx,
                ))
                .child(
                    ui_card(cx)
                        .child(card_header(
                            "Theme Preset",
                            Some("Instantly updates surfaces, borders, buttons, and SQL syntax colors.".into()),
                            None,
                            cx,
                        ))
                        .child(
                            div().p_6().child(
                                h_flex()
                                    .gap_3()
                                    .flex_wrap()
                                    .children(ThemePreset::ALL.iter().enumerate().map(|(i, preset)| {
                                        let p = *preset;
                                        let active = self.settings.theme_preset == p;
                                        AppButton::new(("theme-preset", i))
                                            .outline()
                                            .when(active, |b| b.primary())
                                            .label(p.label())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.theme_preset = p;
                                                this.commit(cx);
                                            }))
                                    })),
                            ),
                        ),
                )
                .into_any_element(),

            SettingsSection::Typography => {
                let ui_q = self.ui_font_filter.trim().to_lowercase();
                let mono_q = self.mono_font_filter.trim().to_lowercase();
                let filtered_ui_fonts: Vec<String> = self
                    .system_fonts
                    .iter()
                    .filter(|f| ui_q.is_empty() || f.to_lowercase().contains(&ui_q))
                    .take(80)
                    .cloned()
                    .collect();
                let filtered_mono_fonts: Vec<String> = self
                    .system_fonts
                    .iter()
                    .filter(|f| mono_q.is_empty() || f.to_lowercase().contains(&mono_q))
                    .take(80)
                    .cloned()
                    .collect();

                v_flex()
                    .max_w(px(740.))
                    .gap_6()
                    .child(section_heading(
                        "Typography",
                        "Choose any font installed on your system for the interface and SQL/data tables.",
                        cx,
                    ))
                    .child(
                        ui_card(cx)
                            .child(card_header(
                                "System Font Configuration",
                                Some(format!("{} font families detected on your OS.", self.system_fonts.len()).into()),
                                None,
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .p_6()
                                    .gap_4()
                                    .child(setting_row(
                                        "Interface Font",
                                        "Used across sidebars, forms, tabs, and dialogs.",
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                btn_outline("toggle-ui-font-picker", self.settings.ui_font_family.clone())
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.show_ui_font_picker = !this.show_ui_font_picker;
                                                        this.show_mono_font_picker = false;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                btn_outline("ui-font-dec", "-")
                                                    .xs()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings.ui_font_size =
                                                            (this.settings.ui_font_size - 1.0).max(10.0);
                                                        this.commit(cx);
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .w(px(38.))
                                                    .text_center()
                                                    .text_xs()
                                                    .child(format!("{:.0}px", self.settings.ui_font_size)),
                                            )
                                            .child(
                                                btn_outline("ui-font-inc", "+")
                                                    .xs()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings.ui_font_size =
                                                            (this.settings.ui_font_size + 1.0).min(22.0);
                                                        this.commit(cx);
                                                    })),
                                            ),
                                        cx,
                                    ))
                                    .when(self.show_ui_font_picker, |this| {
                                        this.child(
                                            v_flex()
                                                .p_2()
                                                .gap_2()
                                                .rounded_md()
                                                .bg(theme.background)
                                                .border_1()
                                                .border_color(theme.border)
                                                .child(Input::new(&self.ui_font_filter_input).small())
                                                .child(
                                                    div().max_h(px(180.)).overflow_y_scrollbar().child(
                                                        v_flex().gap_0p5().children(
                                                            filtered_ui_fonts.into_iter().enumerate().map(|(i, fname)| {
                                                                let active = fname == self.settings.ui_font_family;
                                                                let fc = fname.clone();
                                                                div()
                                                                    .id(("ui-font-opt", i))
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_sm()
                                                                    .cursor_pointer()
                                                                    .bg(if active { theme.primary.opacity(0.2) } else { gpui_kit::transparent_black() })
                                                                    .hover(|s| s.bg(theme.accent))
                                                                    .text_xs()
                                                                    .font_family(fname.clone())
                                                                    .child(fname)
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        this.settings.ui_font_family = fc.clone();
                                                                        this.show_ui_font_picker = false;
                                                                        this.commit(cx);
                                                                    }))
                                                            }),
                                                        ),
                                                    ),
                                                ),
                                        )
                                    })
                                    .child(div().h(px(1.)).bg(theme.border))
                                    .child(setting_row(
                                        "Monospace / Code Font",
                                        "Used inside the SQL editor, structure view, and data cells.",
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                btn_outline("toggle-mono-font-picker", self.settings.mono_font_family.clone())
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.show_mono_font_picker = !this.show_mono_font_picker;
                                                        this.show_ui_font_picker = false;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                btn_outline("mono-font-dec", "-")
                                                    .xs()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings.mono_font_size =
                                                            (this.settings.mono_font_size - 1.0).max(10.0);
                                                        this.commit(cx);
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .w(px(38.))
                                                    .text_center()
                                                    .text_xs()
                                                    .child(format!("{:.0}px", self.settings.mono_font_size)),
                                            )
                                            .child(
                                                btn_outline("mono-font-inc", "+")
                                                    .xs()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings.mono_font_size =
                                                            (this.settings.mono_font_size + 1.0).min(24.0);
                                                        this.commit(cx);
                                                    })),
                                            ),
                                        cx,
                                    ))
                                    .when(self.show_mono_font_picker, |this| {
                                        this.child(
                                            v_flex()
                                                .p_2()
                                                .gap_2()
                                                .rounded_md()
                                                .bg(theme.background)
                                                .border_1()
                                                .border_color(theme.border)
                                                .child(Input::new(&self.mono_font_filter_input).small())
                                                .child(
                                                    div().max_h(px(180.)).overflow_y_scrollbar().child(
                                                        v_flex().gap_0p5().children(
                                                            filtered_mono_fonts.into_iter().enumerate().map(|(i, fname)| {
                                                                let active = fname == self.settings.mono_font_family;
                                                                let fc = fname.clone();
                                                                div()
                                                                    .id(("mono-font-opt", i))
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_sm()
                                                                    .cursor_pointer()
                                                                    .bg(if active { theme.primary.opacity(0.2) } else { gpui_kit::transparent_black() })
                                                                    .hover(|s| s.bg(theme.accent))
                                                                    .text_xs()
                                                                    .font_family(fname.clone())
                                                                    .child(fname)
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        this.settings.mono_font_family = fc.clone();
                                                                        this.show_mono_font_picker = false;
                                                                        this.commit(cx);
                                                                    }))
                                                            }),
                                                        ),
                                                    ),
                                                ),
                                        )
                                    }),
                            ),
                    )
                    .into_any_element()
            }

            SettingsSection::EditorGrid => v_flex()
                .max_w(px(740.))
                .gap_6()
                .child(section_heading(
                    "Editor & Data Grid",
                    "Configure pagination size, line numbers, and safety confirmations.",
                    cx,
                ))
                .child(
                    ui_card(cx)
                        .child(card_header("Query & Table Defaults", None, None, cx))
                        .child(
                            v_flex()
                                .p_6()
                                .gap_4()
                                .child(setting_row(
                                    "Rows per Page",
                                    "Number of rows fetched per page in the Data browser.",
                                    h_flex().gap_1p5().children(
                                        [50usize, 100, 200, 500, 1000].into_iter().map(|sz| {
                                            let active = self.settings.page_size == sz;
                                            AppButton::new(gpui_kit::SharedString::from(format!("page-sz-{sz}")))
                                                .xs()
                                                .outline()
                                                .when(active, |b| b.primary())
                                                .label(format!("{sz}"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings.page_size = sz;
                                                    this.commit(cx);
                                                }))
                                        }),
                                    ),
                                    cx,
                                ))
                                .child(div().h(px(1.)).bg(theme.border))
                                .child(setting_row(
                                    "Show Line Numbers",
                                    "Display gutter line numbers in the SQL / Query editor.",
                                    Switch::new("setting-line-nums")
                                        .checked(self.settings.show_line_numbers)
                                        .on_click(cx.listener(|this, v, _, cx| {
                                            this.settings.show_line_numbers = *v;
                                            this.commit(cx);
                                        })),
                                    cx,
                                ))
                                .child(div().h(px(1.)).bg(theme.border))
                                .child(setting_row(
                                    "Confirm Destructive Queries",
                                    "Ask for confirmation before truncating or dropping objects.",
                                    Switch::new("setting-confirm-destr")
                                        .checked(self.settings.confirm_destructive_queries)
                                        .on_click(cx.listener(|this, v, _, cx| {
                                            this.settings.confirm_destructive_queries = *v;
                                            this.commit(cx);
                                        })),
                                    cx,
                                )),
                        ),
                )
                .into_any_element(),

            SettingsSection::Keybindings => {
                let defaults = KeybindingsConfig::default();
                v_flex()
                    .max_w(px(760.))
                    .gap_6()
                    .child(section_heading(
                        "Keyboard Shortcuts",
                        "Customize keybindings for global navigation, query execution, and staged grid commits.",
                        cx,
                    ))
                    .child(
                        ui_card(cx)
                            .child(card_header(
                                "Remappable Keybindings",
                                Some("Click Record and press any key combination (Esc cancels recording).".into()),
                                Some(
                                    btn_outline("reset-all-kb-btn", "Reset All Defaults")
                                        .xs()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.settings.keybindings = KeybindingsConfig::default();
                                            this.recording_action = None;
                                            this.commit(cx);
                                        }))
                                        .into_any_element(),
                                ),
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .p_6()
                                    .gap_3()
                                    .children(KeyAction::ALL.into_iter().enumerate().map(|(i, act)| {
                                        let is_rec = self.recording_action == Some(act);
                                        let current = act.get(&self.settings.keybindings).to_string();
                                        let default_val = act.get(&defaults).to_string();
                                        let disp = keybindings::format_shortcut_display(&current);
                                        let is_custom = current != default_val;

                                        v_flex()
                                            .gap_3()
                                            .when(i > 0, |this| {
                                                this.child(div().h(px(1.)).bg(theme.border))
                                            })
                                            .child(setting_row(
                                                act.label(),
                                                act.description(),
                                                h_flex()
                                                    .gap_2()
                                                    .items_center()
                                                    .child(shadcn_badge(
                                                        if is_rec {
                                                            "Press keys...".to_string()
                                                        } else {
                                                            disp
                                                        },
                                                        if is_rec {
                                                            BadgeTone::Warning
                                                        } else if is_custom {
                                                            BadgeTone::Custom(theme.primary)
                                                        } else {
                                                            BadgeTone::Neutral
                                                        },
                                                        cx,
                                                    ))
                                                    .child(
                                                        AppButton::new(("rec-kb", i))
                                                            .xs()
                                                            .outline()
                                                            .when(is_rec, |b| b.primary())
                                                            .label(if is_rec { "Cancel" } else { "Record" })
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                this.recording_action = if is_rec {
                                                                    None
                                                                } else {
                                                                    Some(act)
                                                                };
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .when(is_custom, |b| {
                                                        b.child(
                                                            btn_outline(("rst-kb", i), "Reset")
                                                                .xs()
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    act.set(&mut this.settings.keybindings, default_val.clone());
                                                                    this.recording_action = None;
                                                                    this.commit(cx);
                                                                })),
                                                        )
                                                    }),
                                                cx,
                                            ))
                                    })),
                            ),
                    )
                    .into_any_element()
            }

            SettingsSection::McpServer => div()
                .w_full()
                .min_w_0()
                .child(self.mcp_view.clone())
                .into_any_element(),

            SettingsSection::Security => {
                let (method_badge, vault_desc) = match self.vault_header.as_ref().map(|h| &h.method) {
                    Some(EncryptionMethod::Ssh {
                        private_key_path, ..
                    }) => ("SSH Ed25519", format!("Key: {private_key_path}")),
                    Some(EncryptionMethod::Gpg {
                        recipient,
                        symmetric: false,
                        ..
                    }) => ("GPG Key", format!("Recipient: {recipient}")),
                    Some(EncryptionMethod::Gpg {
                        symmetric: true, ..
                    }) => ("GPG Symmetric", "AES256 Passphrase Protected".to_string()),
                    Some(EncryptionMethod::Ed25519Manual {
                        public_key_hex,
                        store_private_locally,
                        ..
                    }) => (
                        "Manual Ed25519",
                        format!(
                            "PubKey: {}… (local keyfile: {})",
                            &public_key_hex[..public_key_hex.len().min(16)],
                            store_private_locally
                        ),
                    ),
                    None => ("Unconfigured", "No vault file found".to_string()),
                };

                v_flex()
                    .max_w(px(740.))
                    .gap_6()
                    .child(section_heading(
                        "Vault & Encryption",
                        "Manage the cryptographic protection of your saved database credentials.",
                        cx,
                    ))
                    .child(
                        ui_card(cx)
                            .child(card_header(
                                "Encrypted Connections Vault",
                                Some(format!("{}", crypto::vault_path().display()).into()),
                                Some(
                                    shadcn_badge(method_badge, BadgeTone::Success, cx)
                                        .into_any_element(),
                                ),
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .p_6()
                                    .gap_5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(vault_desc),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2p5()
                                            .child(
                                                btn_outline("lock-vault-btn", "Lock Vault Now")
                                                    .on_click(cx.listener(|_, _, _, cx| {
                                                        cx.emit(SettingsEvent::LockVault);
                                                    })),
                                            )
                                            .child(
                                                btn_danger(
                                                    "rekey-vault-btn",
                                                    "Reconfigure Encryption Method",
                                                )
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    cx.emit(SettingsEvent::ReconfigureEncryption);
                                                })),
                                            ),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
        };

        h_flex()
            .size_full()
            .bg(theme.background)
            .child(nav_sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scrollbar()
                    .p_8()
                    .child(content),
            )
            .into_any_element()
    }
}
