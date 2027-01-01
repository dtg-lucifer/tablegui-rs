use crate::models::{AppSettings, ThemePreset};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Pixels, SharedString, px, rgb};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Monospace text size scaled to match the app's `text_xs()` tier (`0.75 * mono_font_size`).
pub fn mono_text_size(theme: &Theme) -> Pixels {
    px((f32::from(theme.mono_font_size) * 0.75).max(8.0))
}

pub fn parse_hex_hsla(hex: &str) -> Hsla {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        if let Ok(val) = u32::from_str_radix(clean, 16) {
            return rgb(val).into();
        }
    }
    rgb(0x2563eb).into()
}

pub fn system_font_families(cx: &App) -> Vec<String> {
    let mut set = BTreeSet::new();
    set.insert(".SystemUIFont".to_string());
    for name in cx.text_system().all_font_names() {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            set.insert(trimmed.to_string());
        }
    }
    set.into_iter().collect()
}

struct Palette {
    bg: u32,
    fg: u32,
    muted: u32,
    muted_fg: u32,
    border: u32,
    input_border: u32,
    sidebar: u32,
    sidebar_border: u32,
    sidebar_accent: u32,
    title_bar: u32,
    tab_bar: u32,
    tab_active: u32,
    table_bg: u32,
    table_head: u32,
    table_head_fg: u32,
    table_even: u32,
    table_hover: u32,
    table_active: u32,
    table_row_border: u32,
    popover: u32,
    primary: u32,
    primary_hover: u32,
    primary_active: u32,
    primary_fg: u32,
    btn_bg: u32,
    btn_hover: u32,
    btn_active: u32,
    btn_fg: u32,
    danger: u32,
    danger_hover: u32,
    editor_bg: u32,
    editor_line: u32,
    editor_gutter: u32,
    editor_fg: u32,
    editor_ln: u32,
    editor_ln_active: u32,
}

fn palette_for(preset: ThemePreset) -> Palette {
    match preset {
        ThemePreset::TablePlusDark => Palette {
            // Sleek shadcn/ui Zinc Dark + TablePlus contrast
            bg: 0x0f1013,
            fg: 0xfafafa,
            muted: 0x1c1d22,
            muted_fg: 0xa1a1aa,
            border: 0x27272e,
            input_border: 0x2e2f37,
            sidebar: 0x141519,
            sidebar_border: 0x24252c,
            sidebar_accent: 0x22232a,
            title_bar: 0x121317,
            tab_bar: 0x0e0f12,
            tab_active: 0x18191f,
            table_bg: 0x101114,
            table_head: 0x17181d,
            table_head_fg: 0xa1a1aa,
            table_even: 0x14151a,
            table_hover: 0x1e2028,
            table_active: 0x1d3153,
            table_row_border: 0x1f2027,
            popover: 0x17181d,
            primary: 0x3b82f6,
            primary_hover: 0x2563eb,
            primary_active: 0x1d4ed8,
            primary_fg: 0xffffff,
            btn_bg: 0x1c1d23,
            btn_hover: 0x272830,
            btn_active: 0x16171c,
            btn_fg: 0xf4f4f5,
            danger: 0xef4444,
            danger_hover: 0xdc2626,
            editor_bg: 0x0d0e11,
            editor_line: 0x17181e,
            editor_gutter: 0x101115,
            editor_fg: 0xe4e4e7,
            editor_ln: 0x52525b,
            editor_ln_active: 0xd4d4d8,
        },
        ThemePreset::ZedOneDark => Palette {
            bg: 0x282c34,
            fg: 0xabb2bf,
            muted: 0x303540,
            muted_fg: 0x7f848e,
            border: 0x3b404d,
            input_border: 0x454b5a,
            sidebar: 0x21252b,
            sidebar_border: 0x323641,
            sidebar_accent: 0x2f343f,
            title_bar: 0x21252b,
            tab_bar: 0x1e2228,
            tab_active: 0x282c34,
            table_bg: 0x262a32,
            table_head: 0x21252b,
            table_head_fg: 0xc8ccd4,
            table_even: 0x2a2f38,
            table_hover: 0x323844,
            table_active: 0x2c4061,
            table_row_border: 0x333843,
            popover: 0x242830,
            primary: 0x4d78cc,
            primary_hover: 0x5c8ae6,
            primary_active: 0x3b63b3,
            primary_fg: 0xffffff,
            btn_bg: 0x313641,
            btn_hover: 0x3d4351,
            btn_active: 0x2a2e38,
            btn_fg: 0xd7dae0,
            danger: 0xe06c75,
            danger_hover: 0xe8838b,
            editor_bg: 0x23272e,
            editor_line: 0x2c313c,
            editor_gutter: 0x23272e,
            editor_fg: 0xc8ccd4,
            editor_ln: 0x636d83,
            editor_ln_active: 0xabb2bf,
        },
        ThemePreset::MidnightSlate => Palette {
            bg: 0x0f172a,
            fg: 0xe2e8f0,
            muted: 0x1e293b,
            muted_fg: 0x94a3b8,
            border: 0x293548,
            input_border: 0x334155,
            sidebar: 0x0b1222,
            sidebar_border: 0x1e293b,
            sidebar_accent: 0x1a263d,
            title_bar: 0x0d1526,
            tab_bar: 0x0a101e,
            tab_active: 0x162238,
            table_bg: 0x0e1628,
            table_head: 0x17233a,
            table_head_fg: 0xcbd5e1,
            table_even: 0x131d33,
            table_hover: 0x1e2c48,
            table_active: 0x1d406b,
            table_row_border: 0x1e293b,
            popover: 0x131c31,
            primary: 0x0284c7,
            primary_hover: 0x0ea5e9,
            primary_active: 0x0369a1,
            primary_fg: 0xffffff,
            btn_bg: 0x1b273e,
            btn_hover: 0x263552,
            btn_active: 0x162033,
            btn_fg: 0xe2e8f0,
            danger: 0xe11d48,
            danger_hover: 0xf43f5e,
            editor_bg: 0x0b1120,
            editor_line: 0x152038,
            editor_gutter: 0x0d1426,
            editor_fg: 0xe2e8f0,
            editor_ln: 0x64748b,
            editor_ln_active: 0xcbd5e1,
        },
        ThemePreset::TablePlusLight => Palette {
            bg: 0xf8f9fb,
            fg: 0x18181b,
            muted: 0xedeff3,
            muted_fg: 0x6b7280,
            border: 0xd8dce3,
            input_border: 0xcbd2dc,
            sidebar: 0xf1f3f6,
            sidebar_border: 0xe0e3ea,
            sidebar_accent: 0xe2e6ee,
            title_bar: 0xedeff3,
            tab_bar: 0xe6e9ef,
            tab_active: 0xf8f9fb,
            table_bg: 0xffffff,
            table_head: 0xf3f5f8,
            table_head_fg: 0x374151,
            table_even: 0xf9fafc,
            table_hover: 0xeff4fb,
            table_active: 0xdbeafe,
            table_row_border: 0xe5e7eb,
            popover: 0xffffff,
            primary: 0x2563eb,
            primary_hover: 0x1d4ed8,
            primary_active: 0x1e40af,
            primary_fg: 0xffffff,
            btn_bg: 0xffffff,
            btn_hover: 0xf3f4f6,
            btn_active: 0xe5e7eb,
            btn_fg: 0x18181b,
            danger: 0xdc2626,
            danger_hover: 0xb91c1c,
            editor_bg: 0xffffff,
            editor_line: 0xf3f6fb,
            editor_gutter: 0xf7f8fa,
            editor_fg: 0x18181b,
            editor_ln: 0x9ca3af,
            editor_ln_active: 0x18181b,
        },
    }
}

pub fn apply_settings_to_theme(settings: &AppSettings, cx: &mut App) {
    let mode = if settings.theme_preset.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };

    Theme::change(mode, None, cx);
    let p = palette_for(settings.theme_preset);
    let ui_font = SharedString::from(settings.ui_font_family.clone());
    let ui_size = px(settings.ui_font_size.clamp(10.0, 22.0));
    let mono_font = SharedString::from(settings.mono_font_family.clone());
    let mono_size = px(settings.mono_font_size.clamp(10.0, 24.0));

    Theme::update(cx, move |theme| {
        theme.font_family = ui_font;
        theme.font_size = ui_size;
        theme.mono_font_family = mono_font;
        theme.mono_font_size = mono_size;
        theme.radius = px(4.0);
        theme.radius_lg = px(6.0);
        theme.shadow = true;

        // Core surfaces
        theme.colors.background = rgb(p.bg).into();
        theme.colors.foreground = rgb(p.fg).into();
        theme.colors.muted = rgb(p.muted).into();
        theme.colors.muted_foreground = rgb(p.muted_fg).into();
        theme.colors.border = rgb(p.border).into();
        theme.colors.input = rgb(p.input_border).into();
        theme.colors.ring = rgb(p.primary).into();
        theme.colors.accent = rgb(p.sidebar_accent).into();
        theme.colors.accent_foreground = rgb(p.fg).into();
        theme.colors.popover = rgb(p.popover).into();
        theme.colors.popover_foreground = rgb(p.fg).into();

        // Sidebar & Chrome
        theme.colors.sidebar = rgb(p.sidebar).into();
        theme.colors.sidebar_foreground = rgb(p.fg).into();
        theme.colors.sidebar_border = rgb(p.sidebar_border).into();
        theme.colors.sidebar_accent = rgb(p.sidebar_accent).into();
        theme.colors.sidebar_accent_foreground = rgb(p.fg).into();
        theme.colors.title_bar = rgb(p.title_bar).into();
        theme.colors.title_bar_border = rgb(p.border).into();
        theme.colors.status_bar = rgb(p.title_bar).into();
        theme.colors.status_bar_border = rgb(p.border).into();
        theme.colors.tab_bar = rgb(p.tab_bar).into();
        theme.colors.tab = rgb(p.tab_bar).into();
        theme.colors.tab_active = rgb(p.tab_active).into();
        theme.colors.tab_foreground = rgb(p.muted_fg).into();
        theme.colors.tab_active_foreground = rgb(p.fg).into();

        // Primary / Secondary / Danger
        theme.colors.primary = rgb(p.primary).into();
        theme.colors.primary_hover = rgb(p.primary_hover).into();
        theme.colors.primary_active = rgb(p.primary_active).into();
        theme.colors.primary_foreground = rgb(p.primary_fg).into();

        theme.colors.secondary = rgb(p.btn_bg).into();
        theme.colors.secondary_hover = rgb(p.btn_hover).into();
        theme.colors.secondary_active = rgb(p.btn_active).into();
        theme.colors.secondary_foreground = rgb(p.btn_fg).into();

        theme.colors.danger = rgb(p.danger).into();
        theme.colors.danger_hover = rgb(p.danger_hover).into();
        theme.colors.danger_active = rgb(p.danger).into();
        theme.colors.danger_foreground = rgb(0xffffff).into();

        // Dedicated Button tokens so every button renders crisp, elevated, and tactile
        theme.colors.button = rgb(p.btn_bg).into();
        theme.colors.button_hover = rgb(p.btn_hover).into();
        theme.colors.button_active = rgb(p.btn_active).into();
        theme.colors.button_foreground = rgb(p.btn_fg).into();

        theme.colors.button_primary = rgb(p.primary).into();
        theme.colors.button_primary_hover = rgb(p.primary_hover).into();
        theme.colors.button_primary_active = rgb(p.primary_active).into();
        theme.colors.button_primary_foreground = rgb(p.primary_fg).into();

        theme.colors.button_secondary = rgb(p.btn_bg).into();
        theme.colors.button_secondary_hover = rgb(p.btn_hover).into();
        theme.colors.button_secondary_active = rgb(p.btn_active).into();
        theme.colors.button_secondary_foreground = rgb(p.btn_fg).into();

        theme.colors.button_danger = rgb(p.danger).into();
        theme.colors.button_danger_hover = rgb(p.danger_hover).into();
        theme.colors.button_danger_active = rgb(p.danger).into();
        theme.colors.button_danger_foreground = rgb(0xffffff).into();

        // Table & List tokens
        theme.colors.table = rgb(p.table_bg).into();
        theme.colors.table_head = rgb(p.table_head).into();
        theme.colors.table_head_foreground = rgb(p.table_head_fg).into();
        theme.colors.table_even = rgb(p.table_even).into();
        theme.colors.table_hover = rgb(p.table_hover).into();
        theme.colors.table_active = Hsla::from(rgb(p.table_active)).opacity(0.28);
        theme.colors.table_active_border = rgb(p.primary).into();
        theme.colors.table_row_border = rgb(p.table_row_border).into();

        theme.colors.list = rgb(p.sidebar).into();
        theme.colors.list_hover = rgb(p.sidebar_accent).into();
        theme.colors.list_active = rgb(p.table_active).into();
        theme.colors.list_active_border = rgb(p.primary).into();

        // SQL Editor HighlightTheme so editor blends cleanly instead of pitch black
        let hl = Arc::make_mut(&mut theme.highlight_theme);
        hl.style.editor_background = Some(rgb(p.editor_bg).into());
        hl.style.editor_foreground = Some(rgb(p.editor_fg).into());
        hl.style.editor_active_line = Some(rgb(p.editor_line).into());
        hl.style.editor_gutter_background = Some(rgb(p.editor_gutter).into());
        hl.style.editor_line_number = Some(rgb(p.editor_ln).into());
        hl.style.editor_active_line_number = Some(rgb(p.editor_ln_active).into());
    });
}
