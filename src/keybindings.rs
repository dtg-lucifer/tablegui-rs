use crate::models::KeybindingsConfig;
use gpui_kit::Keystroke;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    CommandPalette,
    RunQuery,
    CommitEdits,
    RefreshData,
    ExplainQuery,
    FormatSql,
    ToggleSafeMode,
    NewConnection,
    CloseTab,
}

impl KeyAction {
    pub const ALL: [KeyAction; 9] = [
        KeyAction::CommandPalette,
        KeyAction::RunQuery,
        KeyAction::CommitEdits,
        KeyAction::RefreshData,
        KeyAction::ExplainQuery,
        KeyAction::FormatSql,
        KeyAction::ToggleSafeMode,
        KeyAction::NewConnection,
        KeyAction::CloseTab,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            KeyAction::CommandPalette => "Command Palette (Quick Jump)",
            KeyAction::RunQuery => "Run SQL / Query",
            KeyAction::CommitEdits => "Commit Staged Grid Edits",
            KeyAction::RefreshData => "Refresh Table Data",
            KeyAction::ExplainQuery => "Explain Query Plan",
            KeyAction::FormatSql => "Format SQL",
            KeyAction::ToggleSafeMode => "Toggle PII Safe Mode",
            KeyAction::NewConnection => "New Connection",
            KeyAction::CloseTab => "Close Active Tab",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            KeyAction::CommandPalette => "Open global quick switcher for tabs, connections, and views.",
            KeyAction::RunQuery => "Execute the SQL or query editor contents.",
            KeyAction::CommitEdits => "Commit all pending staged cell edits, inserts, and deletes.",
            KeyAction::RefreshData => "Reload the active table's rows from the database.",
            KeyAction::ExplainQuery => "Run EXPLAIN on the current SQL statement.",
            KeyAction::FormatSql => "Format clauses in the SQL editor.",
            KeyAction::ToggleSafeMode => "Mask or unmask sensitive PII columns in the grid.",
            KeyAction::NewConnection => "Switch to Connections and start a new configuration.",
            KeyAction::CloseTab => "Close the currently active database tab.",
        }
    }

    pub fn get<'a>(&self, cfg: &'a KeybindingsConfig) -> &'a str {
        match self {
            KeyAction::CommandPalette => &cfg.command_palette,
            KeyAction::RunQuery => &cfg.run_query,
            KeyAction::CommitEdits => &cfg.commit_edits,
            KeyAction::RefreshData => &cfg.refresh_data,
            KeyAction::ExplainQuery => &cfg.explain_query,
            KeyAction::FormatSql => &cfg.format_sql,
            KeyAction::ToggleSafeMode => &cfg.toggle_safe_mode,
            KeyAction::NewConnection => &cfg.new_connection,
            KeyAction::CloseTab => &cfg.close_tab,
        }
    }

    pub fn set(&self, cfg: &mut KeybindingsConfig, binding: String) {
        match self {
            KeyAction::CommandPalette => cfg.command_palette = binding,
            KeyAction::RunQuery => cfg.run_query = binding,
            KeyAction::CommitEdits => cfg.commit_edits = binding,
            KeyAction::RefreshData => cfg.refresh_data = binding,
            KeyAction::ExplainQuery => cfg.explain_query = binding,
            KeyAction::FormatSql => cfg.format_sql = binding,
            KeyAction::ToggleSafeMode => cfg.toggle_safe_mode = binding,
            KeyAction::NewConnection => cfg.new_connection = binding,
            KeyAction::CloseTab => cfg.close_tab = binding,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedShortcut {
    pub ctrl: bool,
    pub cmd: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

pub fn parse_shortcut(spec: &str) -> Option<ParsedShortcut> {
    let mut ctrl = false;
    let mut cmd = false;
    let mut alt = false;
    let mut shift = false;
    let mut key: Option<String> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim().to_ascii_lowercase();
        if part.is_empty() {
            continue;
        }
        match part.as_str() {
            "ctrl" | "control" => ctrl = true,
            "cmd" | "super" | "meta" | "platform" => cmd = true,
            "mod" | "primary" => {
                if cfg!(target_os = "macos") {
                    cmd = true;
                } else {
                    ctrl = true;
                }
            }
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "return" => key = Some("enter".to_string()),
            "esc" => key = Some("escape".to_string()),
            "space" => key = Some("space".to_string()),
            other => key = Some(other.to_string()),
        }
    }

    Some(ParsedShortcut {
        ctrl,
        cmd,
        alt,
        shift,
        key: key?,
    })
}

pub fn matches_shortcut(keystroke: &Keystroke, spec: &str) -> bool {
    let Some(parsed) = parse_shortcut(spec) else {
        return false;
    };
    let mods = &keystroke.modifiers;
    mods.control == parsed.ctrl
        && mods.platform == parsed.cmd
        && mods.alt == parsed.alt
        && mods.shift == parsed.shift
        && keystroke.key.eq_ignore_ascii_case(&parsed.key)
}

pub fn keystroke_to_spec(keystroke: &Keystroke) -> Option<String> {
    let k = keystroke.key.trim().to_ascii_lowercase();
    if k.is_empty()
        || matches!(
            k.as_str(),
            "control" | "ctrl" | "shift" | "alt" | "super" | "meta" | "capslock"
        )
    {
        return None;
    }

    let mut parts = Vec::new();
    if keystroke.modifiers.control {
        parts.push("ctrl".to_string());
    }
    if keystroke.modifiers.platform {
        parts.push("cmd".to_string());
    }
    if keystroke.modifiers.alt {
        parts.push("alt".to_string());
    }
    if keystroke.modifiers.shift {
        parts.push("shift".to_string());
    }
    parts.push(k);
    Some(parts.join("+"))
}

pub fn format_shortcut_display(spec: &str) -> String {
    let Some(parsed) = parse_shortcut(spec) else {
        return spec.to_string();
    };
    let mut parts = Vec::new();
    if parsed.ctrl {
        parts.push("Ctrl".to_string());
    }
    if parsed.cmd {
        parts.push("Cmd".to_string());
    }
    if parsed.alt {
        parts.push("Alt".to_string());
    }
    if parsed.shift {
        parts.push("Shift".to_string());
    }
    let key_disp = match parsed.key.as_str() {
        "enter" => "Enter".to_string(),
        "escape" => "Esc".to_string(),
        "space" => "Space".to_string(),
        k if k.len() == 1 => k.to_ascii_uppercase(),
        k => {
            let mut chars = k.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    };
    parts.push(key_disp);
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Modifiers;

    #[test]
    fn shortcut_parsing_and_matching_works() {
        let parsed = parse_shortcut("ctrl+shift+f").unwrap();
        assert!(parsed.ctrl);
        assert!(parsed.shift);
        assert!(!parsed.alt);
        assert_eq!(parsed.key, "f");

        let ks = Keystroke {
            modifiers: Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            key: "f".to_string(),
            key_char: None,
        };
        assert!(matches_shortcut(&ks, "ctrl+shift+f"));
        assert!(!matches_shortcut(&ks, "ctrl+f"));
        assert_eq!(format_shortcut_display("ctrl+enter"), "Ctrl+Enter");
    }
}
