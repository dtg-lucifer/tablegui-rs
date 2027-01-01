use crate::codegen::{self, CodegenLang, SchemaHealthSeverity};
use crate::db;
use crate::keybindings;
use crate::models::{
    CellValue, ConnectionConfig, DbDriver, DbObject, ForeignKeyInfo, KeybindingsConfig,
    QueryHistoryEntry, QueryResult, SavedTableFilter, TableStructure,
};
use crate::sql_intel::{
    self, MongoCompletionProvider, RedisCompletionProvider, SqlCompletionProvider, SqlSchemaCache,
    SqlSyntaxError,
};
use crate::ui::cell_viewer::{self, CellViewerTab, RichCellViewerState};
use crate::ui::components::{
    BadgeTone, btn_danger, btn_icon, btn_outline, btn_primary, card_header, empty_state,
    segmented_bar, segmented_tab, shadcn_badge, status_banner, ui_card,
};
use crate::ui::er_diagram::{self, ErAction, ErDiagramState};
use crate::ui::theme::{mono_text_size, parse_hex_hsla};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::{
    ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Focusable as _, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceMode {
    Data,
    Structure,
    Diagram,
    Sql,
}

pub enum WorkspaceEvent {
    SaveFilter(SavedTableFilter),
    DeleteFilter(String),
}

#[derive(Clone)]
pub enum TableRowAction {
    FilterByCell(usize, usize),
    FollowForeignKey(ForeignKeyInfo, CellValue),
    InspectCellRich(usize, usize),
    DuplicateRow(usize),
    SetCellNull(usize, usize),
    DeleteRow(usize),
}

#[derive(Clone)]
pub struct LinkedRowEntry {
    pub fk: ForeignKeyInfo,
    pub lookup_value: CellValue,
    pub structure: TableStructure,
    pub row: Option<Vec<CellValue>>,
    pub columns: Vec<String>,
    pub error: Option<String>,
}

pub struct ResultTableDelegate {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<CellValue>>,
    pub row_ids: Vec<usize>,
    /// Precomputed `(display_text, is_null)` per cell for zero-allocation `render_td`.
    pub display_rows: Vec<Vec<(SharedString, bool)>>,
    pub null_color: Hsla,
    pub primary_color: Hsla,
    pub object_name: String,
    pub read_only: bool,
    pub allow_mutations: bool,
    pub right_clicked_col: usize,
    pub safe_mode: bool,
    pub masked_cols: Vec<bool>,
    pub fk_by_col_ix: Vec<Option<ForeignKeyInfo>>,
    pub editing_cell: Option<(usize, usize)>,
    pub inline_edit_input: Option<Entity<InputState>>,
    pub staged_edits: HashMap<(usize, usize), Option<String>>,
    pub staged_inserts: Vec<Vec<Option<String>>>,
    pub staged_deletes: BTreeSet<usize>,
    pub active_sorts: Vec<(String, ColumnSort)>,
    pub workspace: Option<WeakEntity<ConnectionWorkspace>>,
}

fn compare_cell_values(a: &CellValue, b: &CellValue) -> Ordering {
    match (a, b) {
        (CellValue::Null, CellValue::Null) => Ordering::Equal,
        (CellValue::Null, _) => Ordering::Greater,
        (_, CellValue::Null) => Ordering::Less,
        (CellValue::Int(x), CellValue::Int(y)) => x.cmp(y),
        (CellValue::Float(x), CellValue::Float(y)) => {
            x.partial_cmp(y).unwrap_or(Ordering::Equal)
        }
        (CellValue::Int(x), CellValue::Float(y)) => {
            (*x as f64).partial_cmp(y).unwrap_or(Ordering::Equal)
        }
        (CellValue::Float(x), CellValue::Int(y)) => {
            x.partial_cmp(&(*y as f64)).unwrap_or(Ordering::Equal)
        }
        (CellValue::Bool(x), CellValue::Bool(y)) => x.cmp(y),
        _ => a
            .display()
            .to_lowercase()
            .cmp(&b.display().to_lowercase()),
    }
}

impl ResultTableDelegate {
    fn build_display_row(row: &[CellValue], masked_cols: &[bool], safe_mode: bool) -> Vec<(SharedString, bool)> {
        row.iter()
            .enumerate()
            .map(|(i, c)| {
                let is_null = c.is_null();
                if safe_mode && !is_null && masked_cols.get(i).copied().unwrap_or(false) {
                    return (SharedString::from("••••••••"), false);
                }
                let s = c.display();
                let disp: SharedString = if s.len() > 140 {
                    let mut end = 140;
                    while !s.is_char_boundary(end) && end > 0 {
                        end -= 1;
                    }
                    format!("{}…", &s[..end]).into()
                } else {
                    s.into()
                };
                (disp, is_null)
            })
            .collect()
    }

    pub fn original_row_id(&self, display_row_ix: usize) -> Option<usize> {
        self.row_ids.get(display_row_ix).copied()
    }

    pub fn set_safe_mode(&mut self, safe_mode: bool) {
        if self.safe_mode == safe_mode {
            return;
        }
        self.safe_mode = safe_mode;
        self.display_rows = self
            .rows
            .iter()
            .map(|r| Self::build_display_row(r, &self.masked_cols, safe_mode))
            .collect();
    }

    pub fn set_foreign_keys(&mut self, map: &HashMap<String, ForeignKeyInfo>) {
        self.fk_by_col_ix = self
            .columns
            .iter()
            .map(|col| map.get(col.name.as_ref()).cloned())
            .collect();
    }

    pub fn from_result(
        res: &QueryResult,
        null_color: Hsla,
        primary_color: Hsla,
        object_name: String,
        read_only: bool,
        allow_mutations: bool,
        safe_mode: bool,
        foreign_keys_by_col: HashMap<String, ForeignKeyInfo>,
        workspace: Option<WeakEntity<ConnectionWorkspace>>,
    ) -> Self {
        let masked_cols: Vec<bool> = res
            .columns
            .iter()
            .map(|name| codegen::is_sensitive_column(name))
            .collect();
        let columns: Vec<Column> = res
            .columns
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut col = Column::new(format!("col_{i}"), name.clone()).sortable();
                col.width = px(180.0);
                col.min_width = px(80.0);
                col
            })
            .collect();
        let display_rows = res
            .rows
            .iter()
            .map(|r| Self::build_display_row(r, &masked_cols, safe_mode))
            .collect();
        let fk_by_col_ix = columns
            .iter()
            .map(|col| foreign_keys_by_col.get(col.name.as_ref()).cloned())
            .collect();
        let row_ids = (0..res.rows.len()).collect();
        Self {
            columns,
            rows: res.rows.clone(),
            row_ids,
            display_rows,
            null_color,
            primary_color,
            object_name,
            read_only,
            allow_mutations,
            right_clicked_col: 0,
            safe_mode,
            masked_cols,
            fk_by_col_ix,
            editing_cell: None,
            inline_edit_input: None,
            staged_edits: HashMap::new(),
            staged_inserts: Vec::new(),
            staged_deletes: BTreeSet::new(),
            active_sorts: Vec::new(),
            workspace,
        }
    }

    pub fn empty(null_color: Hsla, primary_color: Hsla) -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            row_ids: Vec::new(),
            display_rows: Vec::new(),
            null_color,
            primary_color,
            object_name: String::new(),
            read_only: true,
            allow_mutations: false,
            right_clicked_col: 0,
            safe_mode: false,
            masked_cols: Vec::new(),
            fk_by_col_ix: Vec::new(),
            editing_cell: None,
            inline_edit_input: None,
            staged_edits: HashMap::new(),
            staged_inserts: Vec::new(),
            staged_deletes: BTreeSet::new(),
            active_sorts: Vec::new(),
            workspace: None,
        }
    }

    fn row_as_json(&self, row_ix: usize) -> String {
        let mut map = serde_json::Map::new();
        if let Some(row) = self.rows.get(row_ix) {
            for (i, col) in self.columns.iter().enumerate() {
                let val = match row.get(i) {
                    Some(CellValue::Null) | None => serde_json::Value::Null,
                    Some(CellValue::Bool(b)) => serde_json::Value::Bool(*b),
                    Some(CellValue::Int(n)) => serde_json::json!(n),
                    Some(CellValue::Float(f)) => serde_json::json!(f),
                    Some(CellValue::Text(s)) | Some(CellValue::Json(s)) => {
                        serde_json::Value::String(s.clone())
                    }
                    Some(CellValue::Bytes(b)) => serde_json::Value::String(hex::encode(b)),
                };
                map.insert(col.name.to_string(), val);
            }
        }
        serde_json::to_string_pretty(&map).unwrap_or_default()
    }

    fn row_as_sql_insert(&self, row_ix: usize) -> String {
        let table = if self.object_name.is_empty() {
            "table_name"
        } else {
            &self.object_name
        };
        let cols: Vec<String> = self
            .columns
            .iter()
            .map(|c| format!("\"{}\"", c.name))
            .collect();
        let vals: Vec<String> = self
            .rows
            .get(row_ix)
            .map(|r| r.iter().map(|c| c.as_sql_literal()).collect())
            .unwrap_or_default();
        format!(
            "INSERT INTO \"{table}\" ({}) VALUES ({});",
            cols.join(", "),
            vals.join(", ")
        )
    }
}

impl TableDelegate for ResultTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len() + self.staged_inserts.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns.get(col_ix).cloned().unwrap_or_default()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(col) = self.columns.get(col_ix) else {
            return;
        };
        let list = if sort == ColumnSort::Default {
            Vec::new()
        } else {
            vec![(col.key.clone(), sort)]
        };
        self.perform_multi_sort(&list, window, cx);
    }

    fn perform_multi_sort(
        &mut self,
        columns: &[(SharedString, ColumnSort)],
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        for col in &mut self.columns {
            col.sort = columns
                .iter()
                .find(|(k, _)| k == &col.key)
                .map(|(_, s)| *s);
        }

        let specs: Vec<(usize, String, ColumnSort)> = columns
            .iter()
            .filter(|(_, s)| *s != ColumnSort::Default)
            .filter_map(|(key, s)| {
                self.columns
                    .iter()
                    .position(|c| &c.key == key)
                    .map(|ix| (ix, self.columns[ix].name.to_string(), *s))
            })
            .collect();

        self.active_sorts = specs
            .iter()
            .map(|(_, name, s)| (name.clone(), *s))
            .collect();

        let mut perm: Vec<usize> = (0..self.rows.len()).collect();
        if specs.is_empty() {
            // Restore original fetch order by row_ids
            perm.sort_by_key(|&i| self.row_ids.get(i).copied().unwrap_or(i));
        } else {
            perm.sort_by(|&ia, &ib| {
                for (col_ix, _, dir) in &specs {
                    let va = self.rows[ia].get(*col_ix).unwrap_or(&CellValue::Null);
                    let vb = self.rows[ib].get(*col_ix).unwrap_or(&CellValue::Null);
                    let ord = compare_cell_values(va, vb);
                    if ord != Ordering::Equal {
                        return match dir {
                            ColumnSort::Ascending => ord,
                            ColumnSort::Descending => ord.reverse(),
                            ColumnSort::Default => Ordering::Equal,
                        };
                    }
                }
                Ordering::Equal
            });
        }

        let old_rows = std::mem::take(&mut self.rows);
        let old_disp = std::mem::take(&mut self.display_rows);
        let old_ids = std::mem::take(&mut self.row_ids);
        self.rows = perm.iter().map(|&i| old_rows[i].clone()).collect();
        self.display_rows = perm.iter().map(|&i| old_disp[i].clone()).collect();
        self.row_ids = perm.iter().map(|&i| old_ids[i]).collect();

        if let Some(ws) = &self.workspace {
            let sorts_clone = self.active_sorts.clone();
            if let Some(ent) = ws.upgrade() {
                cx.defer(move |cx| {
                    ent.update(cx, |this, cx| {
                        this.active_sorts = sorts_clone;
                        cx.notify();
                    });
                });
            }
        }
        cx.notify();
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        mut menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let col_ix = self
            .right_clicked_col
            .min(self.columns.len().saturating_sub(1));
        let cell_val = self
            .rows
            .get(row_ix)
            .and_then(|r| r.get(col_ix))
            .cloned()
            .unwrap_or(CellValue::Null);
        let cell_text = cell_val.display();
        let row_json = self.row_as_json(row_ix);
        let row_sql = self.row_as_sql_insert(row_ix);
        let col_name = self
            .columns
            .get(col_ix)
            .map(|c| c.name.to_string())
            .unwrap_or_else(|| "value".to_string());

        if let (Some(Some(fk)), Some(ws)) = (
            self.fk_by_col_ix.get(col_ix).cloned(),
            self.workspace.clone(),
        ) {
            if !cell_val.is_null() {
                let target_tbl = fk.target_table.clone();
                let val_clone = cell_val.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(format!("Inspect Linked Row → {target_tbl}"))
                            .icon(IconName::ExternalLink)
                            .on_click(move |_, window, cx| {
                                if let Some(ent) = ws.upgrade() {
                                    ent.update(cx, |this, cx| {
                                        this.handle_table_action(
                                            TableRowAction::FollowForeignKey(
                                                fk.clone(),
                                                val_clone.clone(),
                                            ),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .separator();
            }
        }

        if let Some(ws) = self.workspace.clone() {
            menu = menu.item(
                PopupMenuItem::new("Inspect Cell (JSON / Hex / Image / GIS)")
                    .icon(IconName::Eye)
                    .on_click(move |_, window, cx| {
                        if let Some(ent) = ws.upgrade() {
                            ent.update(cx, |this, cx| {
                                this.handle_table_action(
                                    TableRowAction::InspectCellRich(row_ix, col_ix),
                                    window,
                                    cx,
                                );
                            });
                        }
                    }),
            );
        }

        menu = menu
            .item(
                PopupMenuItem::new(format!("Copy Cell ({col_name})"))
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(cell_text.clone()));
                    }),
            )
            .item(
                PopupMenuItem::new("Copy Row as JSON")
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(row_json.clone()));
                    }),
            )
            .item(
                PopupMenuItem::new("Copy Row as SQL INSERT")
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(row_sql.clone()));
                    }),
            );

        if let Some(ws) = self.workspace.clone() {
            let ws_filter = ws.clone();
            menu = menu.item(
                PopupMenuItem::new(format!("Filter by {col_name}"))
                    .icon(IconName::Search)
                    .on_click(move |_, window, cx| {
                        if let Some(ent) = ws_filter.upgrade() {
                            ent.update(cx, |this, cx| {
                                this.handle_table_action(
                                    TableRowAction::FilterByCell(row_ix, col_ix),
                                    window,
                                    cx,
                                );
                            });
                        }
                    }),
            );

            if self.allow_mutations && !self.read_only && row_ix < self.rows.len() {
                let ws_dup = ws.clone();
                let ws_null = ws.clone();
                let ws_del = ws;
                menu = menu
                    .separator()
                    .item(
                        PopupMenuItem::new("Duplicate Row into Composer")
                            .icon(IconName::Plus)
                            .on_click(move |_, window, cx| {
                                if let Some(ent) = ws_dup.upgrade() {
                                    ent.update(cx, |this, cx| {
                                        this.handle_table_action(
                                            TableRowAction::DuplicateRow(row_ix),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new(format!("Stage {col_name} = NULL")).on_click(
                            move |_, window, cx| {
                                if let Some(ent) = ws_null.upgrade() {
                                    ent.update(cx, |this, cx| {
                                        this.handle_table_action(
                                            TableRowAction::SetCellNull(row_ix, col_ix),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            },
                        ),
                    )
                    .item(
                        PopupMenuItem::new("Stage Delete Row")
                            .icon(IconName::Delete)
                            .danger()
                            .on_click(move |_, window, cx| {
                                if let Some(ent) = ws_del.upgrade() {
                                    ent.update(cx, |this, cx| {
                                        this.handle_table_action(
                                            TableRowAction::DeleteRow(row_ix),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            }),
                    );
            }
        }

        menu
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if self.editing_cell == Some((row_ix, col_ix)) {
            if let Some(inp) = &self.inline_edit_input {
                return div()
                    .id(("inline-cell-edit", row_ix * 1000 + col_ix))
                    .w_full()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(Input::new(inp).xsmall())
                    .into_any_element();
            }
        }

        // Staged newly inserted row from Grid Row Composer
        if row_ix >= self.rows.len() {
            let ins_ix = row_ix - self.rows.len();
            let val_opt = self
                .staged_inserts
                .get(ins_ix)
                .and_then(|r| r.get(col_ix))
                .cloned()
                .flatten();
            let (disp, is_null): (SharedString, bool) = match val_opt {
                Some(v) => (v.into(), false),
                None => (SharedString::from("DEFAULT"), true),
            };
            let green = Hsla::from(rgb(0x16a34a));
            return h_flex()
                .w_full()
                .px_1p5()
                .py(px(1.))
                .rounded(px(3.))
                .bg(green.opacity(0.18))
                .border_l_2()
                .border_color(green)
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(mono_text_size(cx.theme()))
                .when(is_null, |this| this.text_color(self.null_color).italic())
                .child(disp)
                .into_any_element();
        }

        let orig_id = self.row_ids.get(row_ix).copied().unwrap_or(row_ix);
        let is_deleted = self.staged_deletes.contains(&orig_id);
        let staged_edit = self.staged_edits.get(&(orig_id, col_ix));

        let (display, is_null) = match staged_edit {
            Some(Some(new_val)) => (SharedString::from(new_val.clone()), false),
            Some(None) => (SharedString::from("NULL"), true),
            None => self
                .display_rows
                .get(row_ix)
                .and_then(|r| r.get(col_ix))
                .cloned()
                .unwrap_or_else(|| (SharedString::from("NULL"), true)),
        };

        let fk_opt = if !is_null && staged_edit.is_none() {
            self.fk_by_col_ix.get(col_ix).and_then(|f| f.as_ref())
        } else {
            None
        };

        let amber = Hsla::from(rgb(0xf59e0b));
        let red = Hsla::from(rgb(0xdc2626));

        let mut row_el = h_flex()
            .w_full()
            .gap_1p5()
            .items_center()
            .overflow_hidden()
            .when(is_deleted, |this| {
                this.px_1().rounded(px(3.)).bg(red.opacity(0.18))
            })
            .when(!is_deleted && staged_edit.is_some(), |this| {
                this.px_1()
                    .rounded(px(3.))
                    .bg(amber.opacity(0.22))
                    .border_1()
                    .border_color(amber.opacity(0.6))
            })
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(mono_text_size(cx.theme()))
                    .when(is_null, |this| this.text_color(self.null_color).italic())
                    .when(is_deleted, |this| this.text_color(red))
                    .child(display),
            );

        if let (Some(fk), Some(ws), Some(cell_val)) = (
            fk_opt,
            self.workspace.as_ref(),
            self.rows.get(row_ix).and_then(|r| r.get(col_ix)),
        ) {
            let fk = fk.clone();
            let ws = ws.clone();
            let cell_val = cell_val.clone();
            row_el = row_el.child(
                div()
                    .id(("fk-jmp", row_ix * 1000 + col_ix))
                    .px_1()
                    .py(px(1.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .bg(self.primary_color.opacity(0.16))
                    .border_1()
                    .border_color(self.primary_color.opacity(0.35))
                    .hover(|s| s.bg(self.primary_color.opacity(0.3)))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        if let Some(ent) = ws.upgrade() {
                            ent.update(cx, |this, cx| {
                                this.handle_table_action(
                                    TableRowAction::FollowForeignKey(fk.clone(), cell_val.clone()),
                                    window,
                                    cx,
                                );
                            });
                        }
                    })
                    .child(
                        Icon::new(AssetIcon::ExternalLink)
                            .size(px(11.))
                            .text_color(self.primary_color),
                    ),
            );
        }

        row_el.into_any_element()
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _cx: &App) -> String {
        if row_ix >= self.rows.len() {
            return self
                .staged_inserts
                .get(row_ix - self.rows.len())
                .and_then(|r| r.get(col_ix))
                .and_then(|v| v.clone())
                .unwrap_or_default();
        }
        let orig_id = self.row_ids.get(row_ix).copied().unwrap_or(row_ix);
        if let Some(staged) = self.staged_edits.get(&(orig_id, col_ix)) {
            return staged.clone().unwrap_or_else(|| "NULL".to_string());
        }
        self.rows
            .get(row_ix)
            .and_then(|r| r.get(col_ix))
            .map(|c| c.display())
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaFilter {
    All,
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaSelectItem {
    pub filter: SchemaFilter,
    pub label: SharedString,
}

impl SelectItem for SchemaSelectItem {
    type Value = SchemaFilter;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.filter
    }
}

/// Choose the initial or preserved schema selection for a schema-capable database.
fn resolve_schema_selection(
    driver: DbDriver,
    schemas: &[String],
    objects: &[DbObject],
    current: Option<&str>,
    has_initialized: bool,
) -> Option<String> {
    if !driver.supports_schemas() || schemas.is_empty() {
        return None;
    }
    if has_initialized {
        return match current {
            Some(prev) if schemas.iter().any(|s| s == prev) => Some(prev.to_string()),
            Some(_) => driver
                .default_schema()
                .filter(|d| schemas.iter().any(|s| s == d))
                .map(str::to_string),
            None => None,
        };
    }

    if let Some(def) = driver.default_schema() {
        if schemas.iter().any(|s| s == def) {
            let def_has_objs = objects.iter().any(|o| o.schema.as_deref() == Some(def));
            if def_has_objs || objects.is_empty() {
                return Some(def.to_string());
            }
        }
    }

    if schemas.len() == 1 {
        return Some(schemas[0].clone());
    }

    let mut obj_schemas: BTreeSet<&str> = BTreeSet::new();
    for obj in objects {
        if let Some(s) = obj.schema.as_deref().filter(|s| !s.is_empty()) {
            obj_schemas.insert(s);
        }
    }
    if obj_schemas.len() == 1 {
        return obj_schemas.into_iter().next().map(str::to_string);
    }

    if objects.is_empty() {
        return schemas.first().cloned();
    }

    None
}

fn filter_objects(
    objects: &[DbObject],
    selected_schema: Option<&str>,
    query: &str,
) -> Vec<DbObject> {
    let q = query.trim().to_lowercase();
    objects
        .iter()
        .filter(|o| {
            let schema_ok = match selected_schema {
                Some(s) => o.schema.as_deref() == Some(s),
                None => true,
            };
            let query_ok = q.is_empty()
                || o.name.to_lowercase().contains(&q)
                || (selected_schema.is_none()
                    && o.schema
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(&q)));
            schema_ok && query_ok
        })
        .cloned()
        .collect()
}

fn format_sidebar_object_label(obj: &DbObject, selected_schema: Option<&str>) -> String {
    if selected_schema.is_some() {
        return obj.name.clone();
    }
    match &obj.schema {
        Some(s) if s != "public" && s != "main" && !s.starts_with("db") => {
            format!("{s}.{}", obj.name)
        }
        _ => obj.name.clone(),
    }
}

pub struct ConnectionWorkspace {
    pub config: ConnectionConfig,
    pub mode: WorkspaceMode,
    pub page_size: usize,
    pub keybindings: KeybindingsConfig,
    pub saved_filters: Vec<SavedTableFilter>,

    // Objects & schema sidebar (cached filtered view for snappy uniform_list rendering)
    pub schemas: Vec<String>,
    pub selected_schema: Option<String>,
    pub has_initialized_schema: bool,
    pub schema_select: Entity<SelectState<Vec<SchemaSelectItem>>>,
    pub schema_select_dirty: bool,
    pub objects: Vec<DbObject>,
    pub filtered_objects: Vec<DbObject>,
    pub object_filter_input: Entity<InputState>,
    pub object_filter: String,
    pub selected_object: Option<DbObject>,
    pub loading_objects: bool,

    // Data browser state
    pub where_input: Entity<InputState>,
    pub page: usize,
    pub data_result: Option<QueryResult>,
    pub data_table: Entity<TableState<ResultTableDelegate>>,
    pub loading_data: bool,
    pub selected_cell: Option<(usize, usize)>,
    pub cell_editor_input: Entity<InputState>,

    // Inline grid editing & staging queue (TablePlus-style)
    pub inline_edit: Option<(usize, usize)>,
    pub inline_edit_input: Entity<InputState>,
    pub staged_edits: HashMap<(usize, usize), Option<String>>,
    pub staged_inserts: Vec<Vec<Option<String>>>,
    pub staged_deletes: BTreeSet<usize>,
    pub show_row_composer: bool,
    pub row_composer_inputs: Vec<(String, Entity<InputState>)>,
    pub active_sorts: Vec<(String, ColumnSort)>,
    pub committing_staged: bool,
    pub auto_refresh: bool,
    pub auto_refresh_gen: u64,

    // Rich Cell Viewer modal & ER Diagram state
    pub cell_viewer: Option<RichCellViewerState>,
    pub er_diagram: ErDiagramState,

    // Foreign Key right sidebar stack
    pub fk_stack: Vec<LinkedRowEntry>,
    pub fk_loading: bool,

    // Structure & SQL Schema Cache (shared with SqlCompletionProvider)
    pub structure: Option<TableStructure>,
    pub loading_structure: bool,
    pub schema_cache: Arc<RwLock<SqlSchemaCache>>,
    pub codegen_lang: CodegenLang,
    pub codegen_editor: Entity<EditorState>,
    pub codegen_cache_key: Option<(String, CodegenLang, usize)>,
    pub safe_mode: bool,

    // SQL / Query Editor state
    pub sql_editor: Entity<EditorState>,
    pub sql_syntax_errors: Vec<SqlSyntaxError>,
    pub sql_result: Option<QueryResult>,
    pub sql_table: Entity<TableState<ResultTableDelegate>>,
    pub running_sql: bool,
    pub query_history: Vec<QueryHistoryEntry>,
    pub show_history: bool,

    pub status_banner: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<WorkspaceEvent> for ConnectionWorkspace {}

impl ConnectionWorkspace {
    pub fn new(
        _tab_id: String,
        config: ConnectionConfig,
        page_size: usize,
        keybindings: KeybindingsConfig,
        saved_filters: Vec<SavedTableFilter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let null_color = cx.theme().muted_foreground;
        let primary_color = cx.theme().primary;
        let object_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(format!("Filter {}...", config.driver.object_noun()))
        });
        let schema_select = cx.new(|cx| {
            SelectState::new(Vec::<SchemaSelectItem>::new(), None, window, cx).searchable(true)
        });
        let where_placeholder = if config.driver == DbDriver::MongoDb {
            "Filter JSON e.g. {\"active\": true}"
        } else {
            "WHERE clause e.g. id > 10"
        };
        let where_input = cx.new(|cx| InputState::new(window, cx).placeholder(where_placeholder));
        let cell_editor_input = cx.new(|cx| InputState::new(window, cx).placeholder("Cell value"));

        let schema_cache = Arc::new(RwLock::new(SqlSchemaCache::default()));
        let completion_provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
            match config.driver {
                DbDriver::Redis => Rc::new(RedisCompletionProvider::new(Arc::clone(&schema_cache))),
                DbDriver::MongoDb => Rc::new(MongoCompletionProvider::new(Arc::clone(&schema_cache))),
                _ => Rc::new(SqlCompletionProvider::new(Arc::clone(&schema_cache))),
            };

        let lang = if config.driver.is_sql() {
            "sql"
        } else if config.driver == DbDriver::MongoDb {
            "javascript"
        } else {
            "text"
        };
        let default_sql = config.driver.query_placeholder().to_string();
        let sql_editor = cx.new(|cx| {
            let mut ed = EditorState::new(window, cx)
                .language(lang)
                .default_value(&default_sql);
            ed.lsp_mut().completion_provider = Some(completion_provider);
            ed
        });

        let codegen_editor = cx.new(|cx| EditorState::new(window, cx).language("rust"));

        let data_table = cx.new(|cx| {
            TableState::new(
                ResultTableDelegate::empty(null_color, primary_color),
                window,
                cx,
            )
            .cell_selectable(true)
            .multi_sort(true)
        });
        let sql_table = cx.new(|cx| {
            TableState::new(
                ResultTableDelegate::empty(null_color, primary_color),
                window,
                cx,
            )
            .cell_selectable(true)
            .multi_sort(true)
        });
        let inline_edit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Edit cell value (Enter to stage, Esc to cancel)"));

        let inline_sub = cx.subscribe_in(&inline_edit_input, window, |this, _, ev, window, cx| {
            match ev {
                InputEvent::PressEnter { .. } => {
                    this.commit_inline_edit(window, cx);
                }
                InputEvent::Blur => {
                    if this.inline_edit.is_some() {
                        this.commit_inline_edit(window, cx);
                    }
                }
                _ => {}
            }
        });

        let filter_sub = cx.subscribe_in(&object_filter_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.object_filter = state.read(cx).value().to_string();
                this.rebuild_filtered_objects();
                cx.notify();
            }
        });

        let schema_sub = cx.subscribe_in(
            &schema_select,
            window,
            |this, _, ev: &SelectEvent<Vec<SchemaSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(filter)) = ev {
                    this.select_schema(filter.clone(), cx);
                }
            },
        );

        let sql_sub = cx.subscribe_in(&sql_editor, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.validate_current_sql(state, cx);
            }
        });

        let data_sub = cx.subscribe_in(&data_table, window, |this, table, ev, window, cx| {
            match ev {
                TableEvent::SelectCell(r, c) => {
                    this.selected_cell = Some((*r, *c));
                    let val = table.read(cx).delegate().cell_text(*r, *c, cx);
                    this.cell_editor_input
                        .update(cx, |s, cx| s.set_value(&val, window, cx));
                    cx.notify();
                }
                TableEvent::DoubleClickedCell(r, c) => {
                    this.selected_cell = Some((*r, *c));
                    let val = table.read(cx).delegate().cell_text(*r, *c, cx);
                    this.cell_editor_input
                        .update(cx, |s, cx| s.set_value(&val, window, cx));
                    this.begin_inline_edit(*r, *c, window, cx);
                }
                TableEvent::RightClickedCell(r, c) => {
                    this.selected_cell = Some((*r, *c));
                    table.update(cx, |t, _| {
                        t.delegate_mut().right_clicked_col = *c;
                    });
                }
                TableEvent::SelectRow(r) => {
                    this.selected_cell = Some((*r, 0));
                    cx.notify();
                }
                _ => {}
            }
        });

        let sql_tbl_sub = cx.subscribe_in(&sql_table, window, |_, table, ev, _, cx| {
            if let TableEvent::RightClickedCell(_, c) = ev {
                table.update(cx, |t, _| {
                    t.delegate_mut().right_clicked_col = *c;
                });
            }
        });

        let mut ws = Self {
            config,
            mode: WorkspaceMode::Data,
            page_size: page_size.max(25),
            keybindings,
            saved_filters,
            schemas: Vec::new(),
            selected_schema: None,
            has_initialized_schema: false,
            schema_select,
            schema_select_dirty: false,
            objects: Vec::new(),
            filtered_objects: Vec::new(),
            object_filter_input,
            object_filter: String::new(),
            selected_object: None,
            loading_objects: false,
            where_input,
            page: 0,
            data_result: None,
            data_table,
            loading_data: false,
            selected_cell: None,
            cell_editor_input,
            inline_edit: None,
            inline_edit_input,
            staged_edits: HashMap::new(),
            staged_inserts: Vec::new(),
            staged_deletes: BTreeSet::new(),
            show_row_composer: false,
            row_composer_inputs: Vec::new(),
            active_sorts: Vec::new(),
            committing_staged: false,
            auto_refresh: false,
            auto_refresh_gen: 0,
            cell_viewer: None,
            er_diagram: ErDiagramState::default(),
            fk_stack: Vec::new(),
            fk_loading: false,
            structure: None,
            loading_structure: false,
            schema_cache,
            codegen_lang: CodegenLang::Rust,
            codegen_editor,
            codegen_cache_key: None,
            safe_mode: false,
            sql_editor,
            sql_syntax_errors: Vec::new(),
            sql_result: None,
            sql_table,
            running_sql: false,
            query_history: Vec::new(),
            show_history: false,
            status_banner: None,
            _subs: vec![inline_sub, filter_sub, schema_sub, sql_sub, data_sub, sql_tbl_sub],
        };
        ws.refresh_objects(cx);
        ws
    }

    fn rebuild_filtered_objects(&mut self) {
        self.filtered_objects = filter_objects(
            &self.objects,
            self.selected_schema.as_deref(),
            &self.object_filter,
        );
    }

    fn build_schema_select_items(&self) -> Vec<SchemaSelectItem> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for obj in &self.objects {
            if let Some(s) = obj.schema.as_deref() {
                *counts.entry(s).or_insert(0) += 1;
            }
        }
        let mut items = Vec::with_capacity(self.schemas.len() + 1);
        if self.schemas.len() > 1 {
            items.push(SchemaSelectItem {
                filter: SchemaFilter::All,
                label: SharedString::from(format!("All Schemas ({})", self.objects.len())),
            });
        }
        for schema in &self.schemas {
            let cnt = counts.get(schema.as_str()).copied().unwrap_or(0);
            items.push(SchemaSelectItem {
                filter: SchemaFilter::Named(schema.clone()),
                label: SharedString::from(format!("{schema} ({cnt})")),
            });
        }
        items
    }

    fn sync_schema_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.schema_select_dirty {
            return;
        }
        self.schema_select_dirty = false;
        if !self.config.driver.supports_schemas() {
            return;
        }
        let items = self.build_schema_select_items();
        let target = match &self.selected_schema {
            Some(s) => SchemaFilter::Named(s.clone()),
            None => SchemaFilter::All,
        };
        self.schema_select.update(cx, |sel, cx| {
            sel.set_items(items, window, cx);
            sel.set_selected_value(&target, window, cx);
        });
    }

    fn clear_selected_object(&mut self, cx: &mut Context<Self>) {
        self.selected_object = None;
        self.page = 0;
        self.selected_cell = None;
        self.inline_edit = None;
        self.staged_edits.clear();
        self.staged_inserts.clear();
        self.staged_deletes.clear();
        self.active_sorts.clear();
        self.show_row_composer = false;
        self.row_composer_inputs.clear();
        self.fk_stack.clear();
        self.data_result = None;
        self.structure = None;
        self.codegen_cache_key = None;
        let null_color = cx.theme().muted_foreground;
        let primary_color = cx.theme().primary;
        self.data_table.update(cx, |table, cx| {
            *table.delegate_mut() = ResultTableDelegate::empty(null_color, primary_color);
            table.refresh(cx);
        });
    }

    pub fn select_schema(&mut self, filter: SchemaFilter, cx: &mut Context<Self>) {
        let new_schema = match filter {
            SchemaFilter::All => None,
            SchemaFilter::Named(name) => Some(name),
        };
        if self.selected_schema == new_schema {
            return;
        }
        self.selected_schema = new_schema;
        self.has_initialized_schema = true;
        self.rebuild_filtered_objects();

        let keep_current = self.selected_object.as_ref().is_some_and(|obj| {
            self.selected_schema
                .as_deref()
                .is_none_or(|s| obj.schema.as_deref() == Some(s))
        });
        if !keep_current {
            let next_obj = self
                .filtered_objects
                .first()
                .cloned()
                .or_else(|| {
                    self.objects
                        .iter()
                        .find(|o| {
                            self.selected_schema
                                .as_deref()
                                .is_none_or(|s| o.schema.as_deref() == Some(s))
                        })
                        .cloned()
                });
            if let Some(obj) = next_obj {
                self.select_object(obj, cx);
            } else {
                self.clear_selected_object(cx);
            }
        }

        if self.mode == WorkspaceMode::Diagram {
            self.load_er_diagram(cx);
        }
        cx.notify();
    }

    fn fk_map(&self) -> HashMap<String, ForeignKeyInfo> {
        let mut map = HashMap::new();
        if let Some(st) = &self.structure {
            for fk in &st.foreign_keys {
                map.insert(fk.column_name.clone(), fk.clone());
            }
        }
        map
    }

    fn validate_current_sql(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if !self.config.driver.is_sql() {
            self.sql_syntax_errors.clear();
            return;
        }
        let driver = self.config.driver;
        let sql = state.read(cx).value().to_string();
        let errs = sql_intel::validate_sql(&sql, driver);
        self.sql_syntax_errors = errs.clone();

        state.update(cx, |ed, cx| {
            let rope = ed.text().clone();
            let diags = sql_intel::to_editor_diagnostics(&errs, &rope);
            if let Some(diag_set) = ed.diagnostics_mut() {
                diag_set.reset(&rope);
                for d in diags {
                    diag_set.push(d);
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    pub fn refresh_objects(&mut self, cx: &mut Context<Self>) {
        self.loading_objects = true;
        self.status_banner = None;
        let cfg = self.config.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::list_objects_and_schemas(cfg).await;
            let _ = this.update(cx, |this, cx| {
                this.loading_objects = false;
                match res {
                    Ok((objs, schemas)) => {
                        if let Ok(mut cache) = this.schema_cache.write() {
                            cache.objects = objs.clone();
                        }
                        this.schemas = schemas;
                        this.selected_schema = resolve_schema_selection(
                            this.config.driver,
                            &this.schemas,
                            &objs,
                            this.selected_schema.as_deref(),
                            this.has_initialized_schema,
                        );
                        if this.config.driver.supports_schemas() && !this.schemas.is_empty() {
                            this.has_initialized_schema = true;
                        }
                        this.schema_select_dirty = true;
                        this.objects = objs;
                        this.rebuild_filtered_objects();

                        let selected_valid = this.selected_object.as_ref().is_some_and(|sel| {
                            this.selected_schema
                                .as_deref()
                                .is_none_or(|s| sel.schema.as_deref() == Some(s))
                                && this
                                    .objects
                                    .iter()
                                    .any(|o| o.name == sel.name && o.schema == sel.schema)
                        });
                        if !selected_valid {
                            let next_obj = this
                                .filtered_objects
                                .first()
                                .cloned()
                                .or_else(|| {
                                    this.objects
                                        .iter()
                                        .find(|o| {
                                            this.selected_schema
                                                .as_deref()
                                                .is_none_or(|s| o.schema.as_deref() == Some(s))
                                        })
                                        .cloned()
                                });
                            if let Some(obj) = next_obj {
                                this.select_object(obj, cx);
                            } else if this.selected_object.is_some() {
                                this.clear_selected_object(cx);
                            }
                        }
                    }
                    Err(e) => {
                        this.status_banner = Some((false, format!("Failed to load objects: {e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_object(&mut self, obj: DbObject, cx: &mut Context<Self>) {
        self.selected_object = Some(obj);
        self.page = 0;
        self.selected_cell = None;
        self.inline_edit = None;
        self.staged_edits.clear();
        self.staged_inserts.clear();
        self.staged_deletes.clear();
        self.active_sorts.clear();
        self.show_row_composer = false;
        self.row_composer_inputs.clear();
        self.fk_stack.clear();
        self.load_structure(cx);
        self.load_data(cx);
    }

    pub fn load_data(&mut self, cx: &mut Context<Self>) {
        let Some(obj) = self.selected_object.clone() else {
            return;
        };
        self.loading_data = true;
        self.inline_edit = None;
        self.staged_edits.clear();
        self.staged_inserts.clear();
        self.staged_deletes.clear();
        self.active_sorts.clear();
        let cfg = self.config.clone();
        let where_txt = self.where_input.read(cx).value().trim().to_string();
        let where_opt = (!where_txt.is_empty()).then_some(where_txt);
        let limit = self.page_size;
        let offset = self.page * limit;
        let obj_name = obj.name.clone();
        let read_only = self.config.read_only;
        let weak_self = cx.entity().downgrade();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::fetch_rows(cfg, obj, where_opt, None, limit, offset).await;
            let _ = this.update(cx, |this, cx| {
                this.loading_data = false;
                let null_color = cx.theme().muted_foreground;
                let primary_color = cx.theme().primary;
                let fks = this.fk_map();
                match res {
                    Ok(qr) => {
                        let delegate = ResultTableDelegate::from_result(
                            &qr,
                            null_color,
                            primary_color,
                            obj_name,
                            read_only,
                            true,
                            this.safe_mode,
                            fks,
                            Some(weak_self),
                        );
                        this.data_table.update(cx, |table, cx| {
                            *table.delegate_mut() = delegate;
                            table.refresh(cx);
                        });
                        this.data_result = Some(qr);
                        this.status_banner = None;
                    }
                    Err(e) => {
                        this.status_banner = Some((false, format!("Query error: {e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load_structure(&mut self, cx: &mut Context<Self>) {
        let Some(obj) = self.selected_object.clone() else {
            return;
        };
        self.loading_structure = true;
        let cfg = self.config.clone();
        let tbl_name = obj.name.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::describe_object(cfg, obj).await;
            let _ = this.update(cx, |this, cx| {
                this.loading_structure = false;
                match res {
                    Ok(st) => {
                        if let Ok(mut cache) = this.schema_cache.write() {
                            cache.columns_by_table.insert(tbl_name, st.columns.clone());
                        }
                        this.structure = Some(st);
                        let fks = this.fk_map();
                        this.data_table.update(cx, |table, cx| {
                            table.delegate_mut().set_foreign_keys(&fks);
                            table.refresh(cx);
                        });
                    }
                    Err(e) => {
                        this.status_banner = Some((false, format!("Describe error: {e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_foreign_key_sidebar(
        &mut self,
        fk: ForeignKeyInfo,
        value: CellValue,
        reset_stack: bool,
        cx: &mut Context<Self>,
    ) {
        if reset_stack {
            self.fk_stack.clear();
        }
        self.fk_loading = true;
        let cfg = self.config.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::fetch_linked_row(
                cfg,
                fk.target_schema.clone(),
                fk.target_table.clone(),
                fk.target_column.clone(),
                value.clone(),
            )
            .await;
            let _ = this.update(cx, |this, cx| {
                this.fk_loading = false;
                match res {
                    Ok((structure, qr)) => {
                        this.fk_stack.push(LinkedRowEntry {
                            fk,
                            lookup_value: value,
                            structure,
                            row: qr.rows.into_iter().next(),
                            columns: qr.columns,
                            error: None,
                        });
                    }
                    Err(e) => {
                        this.fk_stack.push(LinkedRowEntry {
                            fk,
                            lookup_value: value,
                            structure: TableStructure {
                                object_name: String::new(),
                                columns: Vec::new(),
                                indexes: Vec::new(),
                                foreign_keys: Vec::new(),
                            },
                            row: None,
                            columns: Vec::new(),
                            error: Some(format!("{e:#}")),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_object_in_sql(
        &mut self,
        obj: &DbObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sql = match self.config.driver {
            DbDriver::MySql | DbDriver::MariaDb => match &obj.schema {
                Some(s) if !s.is_empty() => format!("SELECT * FROM `{s}`.`{}` LIMIT 100;", obj.name),
                _ => format!("SELECT * FROM `{}` LIMIT 100;", obj.name),
            },
            DbDriver::SqlServer => match &obj.schema {
                Some(s) if !s.is_empty() => format!("SELECT TOP 100 * FROM [{s}].[{}];", obj.name),
                _ => format!("SELECT TOP 100 * FROM [{}];", obj.name),
            },
            DbDriver::Oracle => format!("SELECT * FROM \"{}\" FETCH FIRST 100 ROWS ONLY;", obj.name),
            DbDriver::MongoDb => format!("db.{}.find({{}})", obj.name),
            DbDriver::Redis => format!("TYPE \"{}\"", obj.name),
            DbDriver::DynamoDb => format!("SELECT * FROM \"{}\"", obj.name),
            _ => match &obj.schema {
                Some(s) if !s.is_empty() && s != "main" => {
                    format!("SELECT * FROM \"{s}\".\"{}\" LIMIT 100;", obj.name)
                }
                _ => format!("SELECT * FROM \"{}\" LIMIT 100;", obj.name),
            },
        };
        self.mode = WorkspaceMode::Sql;
        self.sql_editor.update(cx, |ed, cx| {
            ed.set_value(&sql, window, cx);
        });
        self.run_sql_query(cx);
    }

    pub fn confirm_truncate_object(
        &mut self,
        obj: DbObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ent = cx.entity();
        let name = obj.name.clone();
        let ent_btn = ent.clone();
        let obj_btn = obj.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let ent_ok = ent.clone();
            let obj_ok = obj.clone();
            let ent_foot = ent_btn.clone();
            let obj_foot = obj_btn.clone();
            dialog
                .title(format!("Truncate '{name}'?"))
                .w(px(420.))
                .child(div().text_sm().child(format!(
                    "This will delete all rows/documents inside '{name}'. This action cannot be undone."
                )))
                .on_ok(move |_, _, cx| {
                    let o = obj_ok.clone();
                    ent_ok.update(cx, |this, cx| {
                        this.run_truncate_object(o, cx);
                    });
                    true
                })
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(btn_outline("cancel-truncate-dlg", "Cancel").on_click(
                            |_, window, cx| {
                                window.close_dialog(cx);
                            },
                        ))
                        .child(btn_danger("confirm-truncate-dlg", "Truncate").on_click(
                            move |_, window, cx| {
                                let o = obj_foot.clone();
                                ent_foot.update(cx, |this, cx| {
                                    this.run_truncate_object(o, cx);
                                });
                                window.close_dialog(cx);
                            },
                        )),
                )
        });
    }

    fn run_truncate_object(&mut self, o: DbObject, cx: &mut Context<Self>) {
        let cfg = self.config.clone();
        cx.spawn(async move |this, cx| {
            let res = db::truncate_object(cfg, o.clone()).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.status_banner = Some((true, format!("Truncated '{}'.", o.name)));
                        this.refresh_objects(cx);
                        this.load_data(cx);
                    }
                    Err(e) => {
                        this.status_banner = Some((false, format!("Truncate failed: {e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_drop_object(
        &mut self,
        obj: DbObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ent = cx.entity();
        let name = obj.name.clone();
        let is_redis = self.config.driver == DbDriver::Redis;
        let action_word = if is_redis { "Delete Key" } else { "Drop" };
        let title_str = if is_redis {
            format!("Delete Redis key '{name}'?")
        } else {
            format!("Drop '{name}'?")
        };
        let body_str = if is_redis {
            format!("This will run DEL on key '{name}' and permanently remove it from Redis.")
        } else {
            format!("This will permanently DROP '{name}' and all its data.")
        };
        let ent_btn = ent.clone();
        let obj_btn = obj.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let ent_ok = ent.clone();
            let obj_ok = obj.clone();
            let ent_foot = ent_btn.clone();
            let obj_foot = obj_btn.clone();
            dialog
                .title(title_str.clone())
                .w(px(420.))
                .child(div().text_sm().child(body_str.clone()))
                .on_ok(move |_, _, cx| {
                    let o = obj_ok.clone();
                    ent_ok.update(cx, |this, cx| {
                        this.run_drop_object(o, cx);
                    });
                    true
                })
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(btn_outline("cancel-drop-dlg", "Cancel").on_click(
                            |_, window, cx| {
                                window.close_dialog(cx);
                            },
                        ))
                        .child(btn_danger("confirm-drop-dlg", action_word).on_click(
                            move |_, window, cx| {
                                let o = obj_foot.clone();
                                ent_foot.update(cx, |this, cx| {
                                    this.run_drop_object(o, cx);
                                });
                                window.close_dialog(cx);
                            },
                        )),
                )
        });
    }

    fn run_drop_object(&mut self, o: DbObject, cx: &mut Context<Self>) {
        let cfg = self.config.clone();
        cx.spawn(async move |this, cx| {
            let res = db::drop_object(cfg, o.clone()).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        if this
                            .selected_object
                            .as_ref()
                            .is_some_and(|s| s.name == o.name && s.schema == o.schema)
                        {
                            this.clear_selected_object(cx);
                        }
                        this.status_banner = Some((true, format!("Dropped '{}'.", o.name)));
                        this.refresh_objects(cx);
                    }
                    Err(e) => {
                        this.status_banner = Some((false, format!("Drop failed: {e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn handle_table_action(
        &mut self,
        action: TableRowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            TableRowAction::FilterByCell(row_ix, col_ix) => {
                let active_res = match self.mode {
                    WorkspaceMode::Sql => self.sql_result.as_ref(),
                    _ => self.data_result.as_ref(),
                };
                if let Some(res) = active_res {
                    if let (Some(col), Some(cell)) = (
                        res.columns.get(col_ix),
                        res.rows.get(row_ix).and_then(|r| r.get(col_ix)),
                    ) {
                        let filter_str = if self.config.driver == DbDriver::MongoDb {
                            format!("{{\"{}\": \"{}\"}}", col, cell.display())
                        } else if cell.is_null() {
                            format!("\"{col}\" IS NULL")
                        } else {
                            format!("\"{col}\" = {}", cell.as_sql_literal())
                        };
                        self.mode = WorkspaceMode::Data;
                        self.page = 0;
                        self.where_input
                            .update(cx, |s, cx| s.set_value(&filter_str, window, cx));
                        self.load_data(cx);
                    }
                }
            }
            TableRowAction::FollowForeignKey(fk, val) => {
                self.open_foreign_key_sidebar(fk, val, true, cx);
            }
            TableRowAction::InspectCellRich(row_ix, col_ix) => {
                self.open_rich_cell_viewer(row_ix, col_ix, cx);
            }
            TableRowAction::DuplicateRow(row_ix) => {
                self.duplicate_row_into_composer(row_ix, window, cx);
            }
            TableRowAction::SetCellNull(row_ix, col_ix) => {
                self.selected_cell = Some((row_ix, col_ix));
                self.stage_cell_edit(row_ix, col_ix, None, cx);
            }
            TableRowAction::DeleteRow(row_ix) => {
                self.selected_cell = Some((row_ix, 0));
                self.stage_toggle_delete_row(row_ix, cx);
            }
        }
    }

    pub fn run_sql_query(&mut self, cx: &mut Context<Self>) {
        let query = self.sql_editor.read(cx).value().to_string();
        if query.trim().is_empty() {
            return;
        }
        self.running_sql = true;
        self.status_banner = None;
        let cfg = self.config.clone();
        let conn_name = cfg.name.clone();
        let query_clone = query.clone();
        let weak_self = cx.entity().downgrade();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::execute_query(cfg, query_clone.clone(), false, Some(2000)).await;
            let _ = this.update(cx, |this, cx| {
                this.running_sql = false;
                let null_color = cx.theme().muted_foreground;
                let primary_color = cx.theme().primary;
                match res {
                    Ok(qr) => {
                        this.query_history.insert(
                            0,
                            QueryHistoryEntry {
                                timestamp: chrono::Utc::now(),
                                connection_name: conn_name,
                                query: query_clone,
                                elapsed_ms: qr.elapsed_ms,
                                success: true,
                            },
                        );
                        if this.query_history.len() > 50 {
                            this.query_history.truncate(50);
                        }
                        let msg = qr.message.clone().unwrap_or_else(|| {
                            format!("{} row(s) in {} ms", qr.rows.len(), qr.elapsed_ms)
                        });
                        let delegate = ResultTableDelegate::from_result(
                            &qr,
                            null_color,
                            primary_color,
                            String::new(),
                            true,
                            false,
                            this.safe_mode,
                            HashMap::new(),
                            Some(weak_self),
                        );
                        this.sql_table.update(cx, |table, cx| {
                            *table.delegate_mut() = delegate;
                            table.refresh(cx);
                        });
                        this.sql_result = Some(qr);
                        this.status_banner = Some((true, msg));
                    }
                    Err(e) => {
                        this.query_history.insert(
                            0,
                            QueryHistoryEntry {
                                timestamp: chrono::Utc::now(),
                                connection_name: conn_name,
                                query: query_clone,
                                elapsed_ms: 0,
                                success: false,
                            },
                        );
                        this.status_banner = Some((false, format!("{e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_explain_query(&mut self, cx: &mut Context<Self>) {
        if !self.config.driver.is_sql() {
            return;
        }
        let raw = self.sql_editor.read(cx).value().to_string();
        let trimmed = raw.trim().trim_end_matches(';').trim();
        if trimmed.is_empty() {
            return;
        }
        let explain_sql = match self.config.driver {
            DbDriver::Postgres => format!("EXPLAIN (COSTS true, FORMAT TEXT) {trimmed};"),
            DbDriver::Sqlite => format!("EXPLAIN QUERY PLAN {trimmed};"),
            _ => return,
        };
        self.running_sql = true;
        self.status_banner = None;
        let cfg = self.config.clone();
        let weak_self = cx.entity().downgrade();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = db::execute_query(cfg, explain_sql, false, Some(2000)).await;
            let _ = this.update(cx, |this, cx| {
                this.running_sql = false;
                let null_color = cx.theme().muted_foreground;
                let primary_color = cx.theme().primary;
                match res {
                    Ok(qr) => {
                        let msg = format!(
                            "Query plan ({} step(s)) in {} ms",
                            qr.rows.len(),
                            qr.elapsed_ms
                        );
                        let delegate = ResultTableDelegate::from_result(
                            &qr,
                            null_color,
                            primary_color,
                            String::new(),
                            true,
                            false,
                            this.safe_mode,
                            HashMap::new(),
                            Some(weak_self),
                        );
                        this.sql_table.update(cx, |table, cx| {
                            *table.delegate_mut() = delegate;
                            table.refresh(cx);
                        });
                        this.sql_result = Some(qr);
                        this.status_banner = Some((true, msg));
                    }
                    Err(e) => {
                        this.status_banner = Some((false, format!("Explain failed: {e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_safe_mode(&mut self, cx: &mut Context<Self>) {
        self.safe_mode = !self.safe_mode;
        let sm = self.safe_mode;
        self.data_table.update(cx, |table, cx| {
            table.delegate_mut().set_safe_mode(sm);
            table.refresh(cx);
        });
        self.sql_table.update(cx, |table, cx| {
            table.delegate_mut().set_safe_mode(sm);
            table.refresh(cx);
        });
        self.status_banner = Some((
            true,
            if sm {
                "Safe Mode ON: sensitive columns (password, secret, token, key, ssn...) are masked.".into()
            } else {
                "Safe Mode OFF: showing raw cell values.".into()
            },
        ));
        cx.notify();
    }

    pub fn export_active_result(&mut self, format: &str, cx: &mut Context<Self>) {
        let res = match self.mode {
            WorkspaceMode::Sql => self.sql_result.as_ref(),
            _ => self.data_result.as_ref(),
        };
        let Some(raw_qr) = res else {
            self.status_banner = Some((false, "No rows available to export.".into()));
            cx.notify();
            return;
        };
        let owned_masked;
        let qr = if self.safe_mode {
            let masked_cols: Vec<bool> = raw_qr
                .columns
                .iter()
                .map(|c| codegen::is_sensitive_column(c))
                .collect();
            let mut copy = raw_qr.clone();
            for row in &mut copy.rows {
                for (i, cell) in row.iter_mut().enumerate() {
                    if !cell.is_null() && masked_cols.get(i).copied().unwrap_or(false) {
                        *cell = CellValue::Text("********".into());
                    }
                }
            }
            owned_masked = copy;
            &owned_masked
        } else {
            raw_qr
        };
        let table_name = self
            .selected_object
            .as_ref()
            .map(|o| o.name.as_str())
            .unwrap_or("query_result");
        let (content, ext) = match format {
            "json" => (codegen::export_result_json(qr), "json"),
            "sql" => (codegen::export_result_sql_inserts(qr, table_name), "sql"),
            _ => (codegen::export_result_csv(qr), "csv"),
        };

        cx.write_to_clipboard(ClipboardItem::new_string(content.clone()));

        let safe_name: String = table_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
            .collect();
        let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let base_dir = dirs::download_dir().or_else(dirs::home_dir);
        let msg = if let Some(dir) = base_dir {
            let path = dir.join(format!("rstablegui_{safe_name}_{ts}.{ext}"));
            match std::fs::write(&path, &content) {
                Ok(()) => format!(
                    "Exported {} row(s) as {} to {} and copied to clipboard.",
                    qr.rows.len(),
                    ext.to_uppercase(),
                    path.display()
                ),
                Err(_) => format!(
                    "Copied {} row(s) as {} to clipboard.",
                    qr.rows.len(),
                    ext.to_uppercase()
                ),
            }
        } else {
            format!(
                "Copied {} row(s) as {} to clipboard.",
                qr.rows.len(),
                ext.to_uppercase()
            )
        };
        self.status_banner = Some((true, msg));
        cx.notify();
    }

    fn sync_codegen_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.structure.as_ref() else {
            return;
        };
        if st.columns.is_empty() {
            return;
        }
        let key = Some((st.object_name.clone(), self.codegen_lang, st.columns.len()));
        if self.codegen_cache_key == key {
            return;
        }
        self.codegen_cache_key = key;
        let code = codegen::generate_code(st, self.codegen_lang);
        let lang_id = self.codegen_lang.highlighter_id();
        self.codegen_editor.update(cx, |ed, cx| {
            ed.set_highlighter(lang_id, cx);
            ed.set_value(&code, window, cx);
        });
    }

    pub fn generate_seed_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(obj), Some(st)) = (self.selected_object.clone(), self.structure.clone()) else {
            return;
        };
        let cfg = self.config.clone();
        self.status_banner = Some((true, "Generating schema-aware seed SQL...".into()));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = db::generate_seed_sql(cfg, obj, st, 5).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(sql) => {
                        this.mode = WorkspaceMode::Sql;
                        this.sql_editor.update(cx, |ed, cx| {
                            ed.set_value(&sql, window, cx);
                        });
                        this.status_banner = Some((
                            true,
                            "Generated schema-aware INSERT rows using live constraints & parent keys.".into(),
                        ));
                    }
                    Err(e) => {
                        this.status_banner = Some((false, format!("Seed SQL failed: {e:#}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn pending_changes_count(&self) -> usize {
        self.staged_edits.len() + self.staged_inserts.len() + self.staged_deletes.len()
    }

    fn sync_staged_to_table(&mut self, cx: &mut Context<Self>) {
        let inline_edit = self.inline_edit;
        let inp = self.inline_edit_input.clone();
        let edits = self.staged_edits.clone();
        let inserts = self.staged_inserts.clone();
        let deletes = self.staged_deletes.clone();
        self.data_table.update(cx, |table, cx| {
            let d = table.delegate_mut();
            d.editing_cell = inline_edit;
            d.inline_edit_input = inline_edit.map(|_| inp);
            d.staged_edits = edits;
            d.staged_inserts = inserts;
            d.staged_deletes = deletes;
            table.refresh(cx);
        });
    }

    pub fn begin_inline_edit(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.config.read_only || self.config.driver == DbDriver::Redis {
            return;
        }
        let row_count = self.data_table.read(cx).delegate().rows.len();
        if row_ix >= row_count {
            return;
        }
        let current = self.data_table.read(cx).delegate().cell_text(row_ix, col_ix, cx);
        let init_val = if current == "NULL" { String::new() } else { current };
        self.inline_edit = Some((row_ix, col_ix));
        self.inline_edit_input.update(cx, |inp, cx| {
            inp.set_value(&init_val, window, cx);
            inp.focus(window, cx);
        });
        self.sync_staged_to_table(cx);
        cx.notify();
    }

    pub fn commit_inline_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row_ix, col_ix)) = self.inline_edit.take() else {
            return;
        };
        let new_val = self.inline_edit_input.read(cx).value().to_string();
        let new_opt = if new_val == "NULL" { None } else { Some(new_val) };
        self.cell_editor_input.update(cx, |inp, cx| {
            inp.set_value(new_opt.as_deref().unwrap_or("NULL"), window, cx);
        });
        self.stage_cell_edit(row_ix, col_ix, new_opt, cx);
    }

    pub fn cancel_inline_edit(&mut self, cx: &mut Context<Self>) {
        if self.inline_edit.take().is_some() {
            self.sync_staged_to_table(cx);
            cx.notify();
        }
    }

    pub fn stage_cell_edit(
        &mut self,
        display_row_ix: usize,
        col_ix: usize,
        new_val: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.config.read_only {
            return;
        }
        let (orig_id, orig_val) = {
            let tbl = self.data_table.read(cx);
            let d = tbl.delegate();
            let orig_id = d.original_row_id(display_row_ix);
            let orig_val = d
                .rows
                .get(display_row_ix)
                .and_then(|r| r.get(col_ix))
                .cloned();
            (orig_id, orig_val)
        };
        let Some(orig_id) = orig_id else {
            self.sync_staged_to_table(cx);
            return;
        };
        let unchanged = match (&orig_val, &new_val) {
            (Some(CellValue::Null), None) => true,
            (Some(v), Some(s)) if !v.is_null() && v.display() == *s => true,
            _ => false,
        };
        if unchanged {
            self.staged_edits.remove(&(orig_id, col_ix));
        } else {
            self.staged_edits.insert((orig_id, col_ix), new_val);
        }
        self.sync_staged_to_table(cx);
        cx.notify();
    }

    pub fn stage_toggle_delete_row(&mut self, display_row_ix: usize, cx: &mut Context<Self>) {
        if self.config.read_only {
            return;
        }
        let orig_id = self
            .data_table
            .read(cx)
            .delegate()
            .original_row_id(display_row_ix);
        if let Some(id) = orig_id {
            if self.staged_deletes.contains(&id) {
                self.staged_deletes.remove(&id);
            } else {
                self.staged_deletes.insert(id);
            }
            self.sync_staged_to_table(cx);
            cx.notify();
        }
    }

    pub fn open_row_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.config.read_only {
            return;
        }
        let cols: Vec<(String, String)> = if let Some(st) = &self.structure {
            if !st.columns.is_empty() {
                st.columns
                    .iter()
                    .map(|c| (c.name.clone(), c.data_type.clone()))
                    .collect()
            } else if let Some(qr) = &self.data_result {
                qr.columns
                    .iter()
                    .map(|c| (c.clone(), "text".to_string()))
                    .collect()
            } else {
                Vec::new()
            }
        } else if let Some(qr) = &self.data_result {
            qr.columns
                .iter()
                .map(|c| (c.clone(), "text".to_string()))
                .collect()
        } else {
            Vec::new()
        };

        if cols.is_empty() {
            self.status_banner = Some((false, "Select a table first before composing a new row.".into()));
            cx.notify();
            return;
        }

        self.row_composer_inputs = cols
            .into_iter()
            .map(|(name, ty)| {
                let inp = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(format!("{name} ({ty}) — empty=DEFAULT, NULL=null"))
                });
                (name, inp)
            })
            .collect();
        self.show_row_composer = true;
        cx.notify();
    }

    pub fn stage_composed_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.row_composer_inputs.is_empty() {
            return;
        }
        let data_cols = self
            .data_result
            .as_ref()
            .map(|r| r.columns.clone())
            .unwrap_or_else(|| {
                self.row_composer_inputs
                    .iter()
                    .map(|(n, _)| n.clone())
                    .collect()
            });

        let mut map: HashMap<String, Option<String>> = HashMap::new();
        for (col_name, inp) in &self.row_composer_inputs {
            let v = inp.read(cx).value().to_string();
            if v.trim().is_empty() {
                map.insert(col_name.clone(), None);
            } else {
                map.insert(col_name.clone(), Some(v));
            }
        }

        let ordered_row: Vec<Option<String>> = data_cols
            .iter()
            .map(|c| map.get(c).cloned().flatten())
            .collect();
        self.staged_inserts.push(ordered_row);
        for (_, inp) in &self.row_composer_inputs {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.show_row_composer = false;
        self.sync_staged_to_table(cx);
        cx.notify();
    }

    fn pk_col_name(&self) -> Option<String> {
        let res = self.data_result.as_ref()?;
        self.structure
            .as_ref()
            .and_then(|s| s.columns.iter().find(|c| c.is_primary_key).map(|c| c.name.clone()))
            .or_else(|| res.columns.first().cloned())
    }

    fn quote_table_for_sql(&self) -> String {
        let Some(obj) = &self.selected_object else {
            return "\"table\"".to_string();
        };
        if matches!(self.config.driver, DbDriver::MySql | DbDriver::MariaDb) {
            match &obj.schema {
                Some(s) if !s.is_empty() => format!("`{s}`.`{}`", obj.name),
                _ => format!("`{}`", obj.name),
            }
        } else if self.config.driver == DbDriver::SqlServer {
            match &obj.schema {
                Some(s) if !s.is_empty() => format!("[{s}].[{}]", obj.name),
                _ => format!("[{}]", obj.name),
            }
        } else {
            match &obj.schema {
                Some(s) if !s.is_empty() && s != "main" => format!("\"{s}\".\"{}\"", obj.name),
                _ => format!("\"{}\"", obj.name),
            }
        }
    }

    fn quote_col_for_sql(&self, col: &str) -> String {
        if matches!(self.config.driver, DbDriver::MySql | DbDriver::MariaDb) {
            format!("`{}`", col.replace('`', "``"))
        } else if self.config.driver == DbDriver::SqlServer {
            format!("[{}]", col.replace(']', "]]"))
        } else {
            format!("\"{}\"", col.replace('"', "\"\""))
        }
    }

    pub fn build_staged_sql_preview(&self) -> Vec<String> {
        let mut stmts = Vec::new();
        let Some(res) = &self.data_result else {
            return stmts;
        };
        let tbl = self.quote_table_for_sql();
        let pk_col = self.pk_col_name().unwrap_or_default();
        let pk_col_ix = res.columns.iter().position(|c| c == &pk_col).unwrap_or(0);

        // Staged cell updates
        let mut sorted_edits: Vec<_> = self.staged_edits.iter().collect();
        sorted_edits.sort_by_key(|((r, c), _)| (*r, *c));
        for ((orig_row_id, col_ix), val_opt) in sorted_edits {
            if self.staged_deletes.contains(orig_row_id) {
                continue;
            }
            let Some(row) = res.rows.get(*orig_row_id) else {
                continue;
            };
            let Some(target_col) = res.columns.get(*col_ix) else {
                continue;
            };
            let pk_val = row.get(pk_col_ix).cloned().unwrap_or(CellValue::Null);
            let val_lit = match val_opt {
                None => "NULL".to_string(),
                Some(s) if s.eq_ignore_ascii_case("NULL") => "NULL".to_string(),
                Some(s) => format!("'{}'", s.replace('\'', "''")),
            };
            stmts.push(format!(
                "UPDATE {tbl} SET {} = {val_lit} WHERE {} = {};",
                self.quote_col_for_sql(target_col),
                self.quote_col_for_sql(&pk_col),
                pk_val.as_sql_literal()
            ));
        }

        // Staged new row inserts
        for row_vals in &self.staged_inserts {
            let mut cols = Vec::new();
            let mut vals = Vec::new();
            for (i, col_name) in res.columns.iter().enumerate() {
                if let Some(Some(v)) = row_vals.get(i) {
                    cols.push(self.quote_col_for_sql(col_name));
                    if v.eq_ignore_ascii_case("NULL") {
                        vals.push("NULL".to_string());
                    } else {
                        vals.push(format!("'{}'", v.replace('\'', "''")));
                    }
                }
            }
            if cols.is_empty() {
                stmts.push(format!("INSERT INTO {tbl} DEFAULT VALUES;"));
            } else {
                stmts.push(format!(
                    "INSERT INTO {tbl} ({}) VALUES ({});",
                    cols.join(", "),
                    vals.join(", ")
                ));
            }
        }

        // Staged row deletes
        for orig_row_id in &self.staged_deletes {
            if let Some(row) = res.rows.get(*orig_row_id) {
                let pk_val = row.get(pk_col_ix).cloned().unwrap_or(CellValue::Null);
                stmts.push(format!(
                    "DELETE FROM {tbl} WHERE {} = {};",
                    self.quote_col_for_sql(&pk_col),
                    pk_val.as_sql_literal()
                ));
            }
        }

        stmts
    }

    pub fn open_staged_sql_preview_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stmts = self.build_staged_sql_preview();
        let preview_sql = if stmts.is_empty() {
            "-- No staged edits pending.".to_string()
        } else if self.config.driver.is_sql() {
            format!("BEGIN;\n{}\nCOMMIT;", stmts.join("\n"))
        } else {
            stmts.join("\n")
        };
        let ent = cx.entity();
        let sql_copy = preview_sql.clone();
        let mono_font = cx.theme().mono_font_family.clone();
        let mono_size = mono_text_size(cx.theme());

        window.open_dialog(cx, move |dialog, _, cx| {
            let ent_commit = ent.clone();
            let copy_txt = sql_copy.clone();
            let theme = cx.theme().clone();
            dialog
                .title(format!("Staged SQL Preview ({} statement(s))", stmts.len()))
                .w(px(640.))
                .child(
                    div()
                        .max_h(px(340.))
                        .overflow_y_scrollbar()
                        .p_3()
                        .rounded(px(5.))
                        .bg(theme.background)
                        .border_1()
                        .border_color(theme.border)
                        .font_family(mono_font.clone())
                        .text_size(mono_size)
                        .child(preview_sql.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(
                            btn_outline("copy-staged-sql", "Copy SQL")
                                .icon(AssetIcon::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy_txt.clone()));
                                }),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(btn_outline("close-staged-dlg", "Close").on_click(
                                    |_, window, cx| window.close_dialog(cx),
                                ))
                                .child(btn_primary("commit-staged-dlg", "Commit Changes").on_click(
                                    move |_, window, cx| {
                                        ent_commit.update(cx, |this, cx| {
                                            this.commit_staged_changes(cx);
                                        });
                                        window.close_dialog(cx);
                                    },
                                )),
                        ),
                )
        });
    }

    pub fn discard_staged_changes(&mut self, cx: &mut Context<Self>) {
        self.inline_edit = None;
        self.staged_edits.clear();
        self.staged_inserts.clear();
        self.staged_deletes.clear();
        self.sync_staged_to_table(cx);
        self.status_banner = Some((true, "Discarded all staged changes.".into()));
        cx.notify();
    }

    pub fn commit_staged_changes(&mut self, cx: &mut Context<Self>) {
        if self.pending_changes_count() == 0 || self.committing_staged {
            return;
        }
        let Some(obj) = self.selected_object.clone() else {
            return;
        };
        let Some(res) = self.data_result.clone() else {
            return;
        };
        let pk_col = self.pk_col_name().unwrap_or_default();
        let pk_col_ix = res.columns.iter().position(|c| c == &pk_col).unwrap_or(0);

        let edits: Vec<(String, CellValue, String, Option<String>)> = self
            .staged_edits
            .iter()
            .filter(|((r, _), _)| !self.staged_deletes.contains(r))
            .filter_map(|((orig_row_id, col_ix), val)| {
                let row = res.rows.get(*orig_row_id)?;
                let target_col = res.columns.get(*col_ix)?.clone();
                let pk_val = row.get(pk_col_ix)?.clone();
                let clean_val = val.as_ref().and_then(|s| {
                    if s.eq_ignore_ascii_case("NULL") {
                        None
                    } else {
                        Some(s.clone())
                    }
                });
                Some((pk_col.clone(), pk_val, target_col, clean_val))
            })
            .collect();

        let deletes: Vec<(String, CellValue)> = self
            .staged_deletes
            .iter()
            .filter_map(|orig_row_id| {
                let row = res.rows.get(*orig_row_id)?;
                let pk_val = row.get(pk_col_ix)?.clone();
                Some((pk_col.clone(), pk_val))
            })
            .collect();

        let insert_sqls: Vec<String> = if self.staged_inserts.is_empty() {
            Vec::new()
        } else {
            let tbl = self.quote_table_for_sql();
            self.staged_inserts
                .iter()
                .map(|row_vals| {
                    let mut cols = Vec::new();
                    let mut vals = Vec::new();
                    for (i, col_name) in res.columns.iter().enumerate() {
                        if let Some(Some(v)) = row_vals.get(i) {
                            cols.push(self.quote_col_for_sql(col_name));
                            if v.eq_ignore_ascii_case("NULL") {
                                vals.push("NULL".to_string());
                            } else {
                                vals.push(format!("'{}'", v.replace('\'', "''")));
                            }
                        }
                    }
                    if cols.is_empty() {
                        format!("INSERT INTO {tbl} DEFAULT VALUES;")
                    } else {
                        format!(
                            "INSERT INTO {tbl} ({}) VALUES ({});",
                            cols.join(", "),
                            vals.join(", ")
                        )
                    }
                })
                .collect()
        };

        let cfg = self.config.clone();
        self.committing_staged = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut applied = 0usize;
            let mut err_opt: Option<String> = None;

            for (pk_c, pk_v, target_c, new_v) in edits {
                if let Err(e) = db::update_cell(cfg.clone(), obj.clone(), pk_c, pk_v, target_c, new_v).await {
                    err_opt = Some(format!("Update failed: {e:#}"));
                    break;
                }
                applied += 1;
            }
            if err_opt.is_none() {
                for ins_sql in insert_sqls {
                    if let Err(e) = db::execute_query(cfg.clone(), ins_sql, false, None).await {
                        err_opt = Some(format!("Insert failed: {e:#}"));
                        break;
                    }
                    applied += 1;
                }
            }
            if err_opt.is_none() {
                for (pk_c, pk_v) in deletes {
                    if let Err(e) = db::delete_row(cfg.clone(), obj.clone(), pk_c, pk_v).await {
                        err_opt = Some(format!("Delete failed: {e:#}"));
                        break;
                    }
                    applied += 1;
                }
            }

            let _ = this.update(cx, |this, cx| {
                this.committing_staged = false;
                if let Some(err) = err_opt {
                    this.status_banner = Some((false, err));
                } else {
                    this.staged_edits.clear();
                    this.staged_inserts.clear();
                    this.staged_deletes.clear();
                    this.status_banner = Some((true, format!("Committed {applied} staged change(s).")));
                    this.load_data(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn clear_table_sorts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_sorts.clear();
        self.data_table.update(cx, |table, cx| {
            table.delegate_mut().perform_multi_sort(&[], window, cx);
            table.refresh(cx);
        });
        cx.notify();
    }

    pub fn open_save_filter_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur_where = self.where_input.read(cx).value().trim().to_string();
        let default_name = self
            .selected_object
            .as_ref()
            .map(|o| format!("{} filter", o.name))
            .unwrap_or_else(|| "Saved filter".to_string());
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Bookmark name (e.g. Active Users)")
                .default_value(&default_name)
        });
        let initial_focus = Cell::new(true);
        let ent = cx.entity();

        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                name_input.read(cx).focus_handle(cx).focus(window, cx);
            }
            let inp_ok = name_input.clone();
            let inp_btn = name_input.clone();
            let ent_ok = ent.clone();
            let ent_btn = ent.clone();
            let w_copy = cur_where.clone();
            let w_copy2 = cur_where.clone();

            dialog
                .title("Save Filter Bookmark")
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                            if cur_where.is_empty() {
                                "Saving current sort order (no WHERE filter)".to_string()
                            } else {
                                format!("Filter: {cur_where}")
                            },
                        ))
                        .child(Input::new(&name_input)),
                )
                .on_ok(move |_, _, cx| {
                    let name = inp_ok.read(cx).value().trim().to_string();
                    if !name.is_empty() {
                        ent_ok.update(cx, |this, cx| {
                            this.save_filter_preset(name, w_copy.clone(), cx);
                        });
                    }
                    true
                })
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(btn_outline("cancel-flt-dlg", "Cancel").on_click(|_, window, cx| {
                            window.close_dialog(cx);
                        }))
                        .child(btn_primary("save-flt-dlg", "Save Bookmark").on_click(
                            move |_, window, cx| {
                                let name = inp_btn.read(cx).value().trim().to_string();
                                if !name.is_empty() {
                                    ent_btn.update(cx, |this, cx| {
                                        this.save_filter_preset(name, w_copy2.clone(), cx);
                                    });
                                }
                                window.close_dialog(cx);
                            },
                        )),
                )
        });
    }

    fn save_filter_preset(&mut self, name: String, where_clause: String, cx: &mut Context<Self>) {
        let sort_columns = self
            .active_sorts
            .iter()
            .filter(|(_, s)| *s != ColumnSort::Default)
            .map(|(col, s)| (col.clone(), *s == ColumnSort::Ascending))
            .collect();
        let preset = SavedTableFilter {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.clone(),
            connection_id: Some(self.config.id.clone()),
            object_name: self.selected_object.as_ref().map(|o| o.name.clone()),
            where_clause,
            sort_columns,
        };
        self.saved_filters.push(preset.clone());
        cx.emit(WorkspaceEvent::SaveFilter(preset));
        self.status_banner = Some((true, format!("Saved filter bookmark '{name}'.")));
        cx.notify();
    }

    pub fn apply_saved_filter(
        &mut self,
        filter: SavedTableFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mode = WorkspaceMode::Data;
        self.page = 0;
        self.where_input.update(cx, |s, cx| {
            s.set_value(&filter.where_clause, window, cx);
        });
        self.load_data(cx);
        self.status_banner = Some((true, format!("Applied filter bookmark '{}'.", filter.name)));
        cx.notify();
    }

    pub fn open_rich_cell_viewer(&mut self, row_ix: usize, col_ix: usize, cx: &mut Context<Self>) {
        let (col_name, value) = {
            let tbl = self.data_table.read(cx);
            let d = tbl.delegate();
            let col_name = d
                .columns
                .get(col_ix)
                .map(|c| c.name.to_string())
                .unwrap_or_else(|| format!("col_{col_ix}"));
            let value = d
                .rows
                .get(row_ix)
                .and_then(|r| r.get(col_ix))
                .cloned()
                .unwrap_or(CellValue::Null);
            (col_name, value)
        };
        self.cell_viewer = Some(RichCellViewerState::new(col_name, row_ix, value));
        cx.notify();
    }

    pub fn load_er_diagram(&mut self, cx: &mut Context<Self>) {
        let table_objs: Vec<DbObject> = self
            .objects
            .iter()
            .filter(|o| o.kind == "table" || o.kind == "collection")
            .filter(|o| {
                self.selected_schema
                    .as_deref()
                    .is_none_or(|s| o.schema.as_deref() == Some(s))
            })
            .take(40)
            .cloned()
            .collect();
        if table_objs.is_empty() {
            self.er_diagram = ErDiagramState::default();
            cx.notify();
            return;
        }
        self.er_diagram.loading = true;
        self.er_diagram.error = None;
        let cfg = self.config.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut structures = Vec::with_capacity(table_objs.len());
            for obj in table_objs {
                if let Ok(st) = db::describe_object(cfg.clone(), obj).await {
                    structures.push(st);
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.er_diagram = ErDiagramState::build_from_structures(structures);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn export_er_diagram(&mut self, format: &str, cx: &mut Context<Self>) {
        if self.er_diagram.structures.is_empty() {
            self.status_banner = Some((false, "No ER diagram tables loaded.".into()));
            cx.notify();
            return;
        }
        let safe_conn: String = self
            .config
            .name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
            .collect();
        let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let base_dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);

        match format {
            "png" => {
                let path = base_dir.join(format!("rstablegui_er_{safe_conn}_{ts}.png"));
                match self.er_diagram.export_png_bytes() {
                    Ok(bytes) => match std::fs::write(&path, &bytes) {
                        Ok(()) => {
                            self.status_banner = Some((
                                true,
                                format!("Exported ER diagram PNG to {}", path.display()),
                            ));
                        }
                        Err(e) => {
                            self.status_banner =
                                Some((false, format!("Failed to write PNG: {e}")));
                        }
                    },
                    Err(e) => {
                        self.status_banner =
                            Some((false, format!("PNG export failed: {e:#}")));
                    }
                }
            }
            _ => {
                let md = self.er_diagram.to_markdown(Some(&self.config.name));
                cx.write_to_clipboard(ClipboardItem::new_string(md.clone()));
                let path = base_dir.join(format!("rstablegui_er_{safe_conn}_{ts}.md"));
                match std::fs::write(&path, &md) {
                    Ok(()) => {
                        self.status_banner = Some((
                            true,
                            format!(
                                "Exported ER diagram Markdown (.md) to {} and copied to clipboard.",
                                path.display()
                            ),
                        ));
                    }
                    Err(e) => {
                        self.status_banner = Some((
                            true,
                            format!("Copied ER Markdown to clipboard (file write skipped: {e})."),
                        ));
                    }
                }
            }
        }
        cx.notify();
    }

    pub fn handle_er_action(&mut self, action: ErAction, cx: &mut Context<Self>) {
        match action {
            ErAction::Reload => self.load_er_diagram(cx),
            ErAction::SelectTable(sel) => {
                self.er_diagram.selected_table = sel;
                self.er_diagram.dragging = None;
                cx.notify();
            }
            ErAction::OpenTableData(tbl) => {
                let target = self
                    .objects
                    .iter()
                    .find(|o| {
                        o.name == tbl
                            && self
                                .selected_schema
                                .as_deref()
                                .is_none_or(|s| o.schema.as_deref() == Some(s))
                    })
                    .or_else(|| self.objects.iter().find(|o| o.name == tbl))
                    .cloned();
                if let Some(obj) = target {
                    self.mode = WorkspaceMode::Data;
                    self.select_object(obj, cx);
                }
            }
            ErAction::SetZoom(z) => {
                self.er_diagram.zoom = z;
                cx.notify();
            }
            ErAction::StartDrag {
                table,
                mouse_x,
                mouse_y,
            } => {
                self.er_diagram.start_drag(table, mouse_x, mouse_y);
                cx.notify();
            }
            ErAction::DragMove { mouse_x, mouse_y } => {
                if self.er_diagram.dragging.is_some() {
                    self.er_diagram.move_drag(mouse_x, mouse_y);
                    cx.notify();
                }
            }
            ErAction::EndDrag => {
                if self.er_diagram.dragging.is_some() {
                    self.er_diagram.end_drag();
                    cx.notify();
                }
            }
            ErAction::ResetLayout => {
                self.er_diagram.reset_layout();
                self.status_banner = None;
                cx.notify();
            }
            ErAction::ToggleExpandAll => {
                self.er_diagram.toggle_expand_all();
                cx.notify();
            }
            ErAction::ExportPng => self.export_er_diagram("png", cx),
            ErAction::ExportMarkdown => self.export_er_diagram("md", cx),
            ErAction::CopyMermaid => {
                self.status_banner =
                    Some((true, "Copied Mermaid erDiagram code to clipboard.".into()));
                cx.notify();
            }
        }
    }

    pub fn duplicate_row_into_composer(
        &mut self,
        row_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_row_composer(window, cx);
        let row_vals = self
            .data_table
            .read(cx)
            .delegate()
            .rows
            .get(row_ix)
            .cloned();
        let Some(vals) = row_vals else {
            return;
        };
        let pk_col = self.pk_col_name();
        for (i, (col_name, inp)) in self.row_composer_inputs.iter().enumerate() {
            let is_pk = pk_col.as_deref() == Some(col_name.as_str());
            let txt = if is_pk {
                String::new()
            } else {
                vals.get(i)
                    .filter(|v| !v.is_null())
                    .map(|v| v.display())
                    .unwrap_or_default()
            };
            inp.update(cx, |s, cx| s.set_value(&txt, window, cx));
        }
        self.status_banner = Some((
            true,
            "Duplicated row into Grid Row Composer (primary key cleared).".into(),
        ));
        cx.notify();
    }

    pub fn toggle_auto_refresh(&mut self, cx: &mut Context<Self>) {
        self.auto_refresh = !self.auto_refresh;
        self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
        let epoch = self.auto_refresh_gen;
        if self.auto_refresh {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(5))
                        .await;
                    let keep_going = this
                        .update(cx, |this, cx| {
                            if !this.auto_refresh || this.auto_refresh_gen != epoch {
                                return false;
                            }
                            if this.mode == WorkspaceMode::Data
                                && this.inline_edit.is_none()
                                && this.pending_changes_count() == 0
                            {
                                this.load_data(cx);
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
            self.status_banner = Some((true, "Live 5s auto-refresh enabled.".into()));
        } else {
            self.status_banner = Some((true, "Live auto-refresh paused.".into()));
        }
        cx.notify();
    }

    fn sql_snippets_for_context(&self) -> Vec<(&'static str, String)> {
        let tbl = self.quote_table_for_sql();
        let first_col = self
            .structure
            .as_ref()
            .and_then(|s| s.columns.first().map(|c| c.name.as_str()))
            .unwrap_or("id");
        let second_col = self
            .structure
            .as_ref()
            .and_then(|s| s.columns.get(1).map(|c| c.name.as_str()))
            .unwrap_or(first_col);
        let q1 = self.quote_col_for_sql(first_col);
        let q2 = self.quote_col_for_sql(second_col);
        vec![
            ("SELECT * LIMIT 100", format!("SELECT * FROM {tbl} LIMIT 100;")),
            ("Row Count", format!("SELECT COUNT(*) AS total_rows FROM {tbl};")),
            (
                "Group & Count Top 20",
                format!("SELECT {q2}, COUNT(*) AS cnt\nFROM {tbl}\nGROUP BY {q2}\nORDER BY cnt DESC\nLIMIT 20;"),
            ),
            (
                "Find Duplicates",
                format!("SELECT {q2}, COUNT(*) AS dup_count\nFROM {tbl}\nGROUP BY {q2}\nHAVING COUNT(*) > 1;"),
            ),
            (
                "NULL Value Audit",
                format!("SELECT COUNT(*) AS null_count\nFROM {tbl}\nWHERE {q1} IS NULL;"),
            ),
        ]
    }
}

impl Render for ConnectionWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_schema_select(window, cx);
        if self.mode == WorkspaceMode::Structure {
            self.sync_codegen_editor(window, cx);
        }
        let theme = cx.theme().colors;
        let mono_font = cx.theme().mono_font_family.clone();
        let mono_size = mono_text_size(cx.theme());
        let self_entity = cx.entity();
        let obj_count = self.filtered_objects.len();

        // Virtualized 120-FPS uniform_list with full-width rows
        let object_list = uniform_list(
            "workspace-objects-list",
            obj_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let theme = cx.theme();
                let accent = parse_hex_hsla(&this.config.color);
                let ent = cx.entity();
                range
                    .map(|idx| {
                        let obj = &this.filtered_objects[idx];
                        let selected = this
                            .selected_object
                            .as_ref()
                            .is_some_and(|s| s.name == obj.name && s.schema == obj.schema);
                        let badge = match obj.kind.as_str() {
                            "view" => "V",
                            "collection" => "C",
                            "string" | "hash" | "list" | "set" | "zset" => "K",
                            _ => "T",
                        };
                        let label = format_sidebar_object_label(
                            obj,
                            this.selected_schema.as_deref(),
                        );
                        let count_label = obj
                            .row_estimate
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| obj.kind.clone());

                        let obj_click = obj.clone();
                        let obj_menu = obj.clone();
                        let ent_menu = ent.clone();
                        let read_only = this.config.read_only;
                        let is_redis_menu = this.config.driver == DbDriver::Redis;

                        // Full-width outer wrapper guarantees uniform_list rows span 100% width
                        div()
                            .w_full()
                            .px_2()
                            .py(px(1.))
                            .child(
                                div()
                                    .id(("db-obj", idx))
                                    .w_full()
                                    .h(px(30.))
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .bg(if selected {
                                        accent.opacity(0.18)
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .border_1()
                                    .border_color(if selected {
                                        accent.opacity(0.45)
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .hover(|s| {
                                        if selected {
                                            s
                                        } else {
                                            s.bg(theme.sidebar_accent.opacity(0.75))
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_object(obj_click.clone(), cx);
                                    }))
                                    .context_menu(move |menu, _window, _cx| {
                                        let o1 = obj_menu.clone();
                                        let o2 = obj_menu.clone();
                                        let o3 = obj_menu.clone();
                                        let o4 = obj_menu.clone();
                                        let o5 = obj_menu.clone();
                                        let o6 = obj_menu.clone();
                                        let e1 = ent_menu.clone();
                                        let e2 = ent_menu.clone();
                                        let e3 = ent_menu.clone();
                                        let e5 = ent_menu.clone();
                                        let e6 = ent_menu.clone();

                                        let mut m = menu
                                            .item(
                                                PopupMenuItem::new("Open Data")
                                                    .icon(IconName::FolderOpen)
                                                    .on_click(move |_, _, cx| {
                                                        e1.update(cx, |this, cx| {
                                                            this.mode = WorkspaceMode::Data;
                                                            this.select_object(o1.clone(), cx);
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("Inspect Structure").on_click(
                                                    move |_, _, cx| {
                                                        e2.update(cx, |this, cx| {
                                                            this.mode = WorkspaceMode::Structure;
                                                            this.select_object(o2.clone(), cx);
                                                        });
                                                    },
                                                ),
                                            )
                                            .item(
                                                PopupMenuItem::new("Query in SQL Editor")
                                                    .icon(IconName::SquareTerminal)
                                                    .on_click(move |_, window, cx| {
                                                        e3.update(cx, |this, cx| {
                                                            this.open_object_in_sql(
                                                                &o3, window, cx,
                                                            );
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("Copy Name")
                                                    .icon(IconName::Copy)
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                o4.name.clone(),
                                                            ),
                                                        );
                                                    }),
                                            );

                                        if !read_only {
                                            if !is_redis_menu {
                                                m = m.separator().item(
                                                    PopupMenuItem::new("Truncate...")
                                                        .danger()
                                                        .on_click(move |_, window, cx| {
                                                            e5.update(cx, |this, cx| {
                                                                this.confirm_truncate_object(
                                                                    o5.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                );
                                            } else {
                                                m = m.separator();
                                            }
                                            m = m.item(
                                                PopupMenuItem::new(if is_redis_menu {
                                                    "Delete Key..."
                                                } else {
                                                    "Drop..."
                                                })
                                                .icon(IconName::Delete)
                                                .danger()
                                                .on_click(move |_, window, cx| {
                                                    e6.update(cx, |this, cx| {
                                                        this.confirm_drop_object(
                                                            o6.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                            );
                                        }
                                        m
                                    })
                                    .child(
                                        div().w(px(3.)).h_full().bg(if selected {
                                            accent
                                        } else {
                                            gpui_kit::transparent_black()
                                        }),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .px_2()
                                            .gap_2()
                                            .items_center()
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .w(px(18.))
                                                    .h(px(18.))
                                                    .rounded(px(4.))
                                                    .bg(accent.opacity(if selected {
                                                        0.35
                                                    } else {
                                                        0.18
                                                    }))
                                                    .text_xs()
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(accent)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(badge),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .text_xs()
                                                    .font_weight(if selected {
                                                        gpui_kit::FontWeight::SEMIBOLD
                                                    } else {
                                                        gpui_kit::FontWeight::NORMAL
                                                    })
                                                    .text_color(if selected {
                                                        theme.foreground
                                                    } else {
                                                        theme.sidebar_foreground
                                                    })
                                                    .truncate()
                                                    .child(label),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(count_label),
                                            ),
                                    ),
                            )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();

        let toolbar = h_flex()
            .px_4()
            .py_2p5()
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.title_bar)
            .child(
                segmented_bar(cx)
                    .child(
                        segmented_tab("mode-data", "Data", self.mode == WorkspaceMode::Data)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mode = WorkspaceMode::Data;
                                cx.notify();
                            })),
                    )
                    .child(
                        segmented_tab(
                            "mode-structure",
                            "Structure",
                            self.mode == WorkspaceMode::Structure,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mode = WorkspaceMode::Structure;
                            cx.notify();
                        })),
                    )
                    .child(
                        segmented_tab(
                            "mode-diagram",
                            "ER Diagram",
                            self.mode == WorkspaceMode::Diagram,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mode = WorkspaceMode::Diagram;
                            if this.er_diagram.structures.is_empty() && !this.er_diagram.loading {
                                this.load_er_diagram(cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        segmented_tab(
                            "mode-sql",
                            if self.config.driver.is_sql() {
                                "SQL"
                            } else {
                                "Query"
                            },
                            self.mode == WorkspaceMode::Sql,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mode = WorkspaceMode::Sql;
                            cx.notify();
                        })),
                    ),
            )
            .when(self.mode == WorkspaceMode::Data, |this| {
                let row_count = self.data_result.as_ref().map(|r| r.rows.len()).unwrap_or(0);
                let ent_bkm = self_entity.clone();
                let filters_for_menu = self.saved_filters.clone();
                this.child(div().flex_1().child(Input::new(&self.where_input)))
                    .child(
                        btn_outline("apply-where-btn", "Filter").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.page = 0;
                                this.load_data(cx);
                            },
                        )),
                    )
                    .child(
                        btn_outline("save-filter-btn", "Save Filter")
                            .sm()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_save_filter_dialog(window, cx);
                            })),
                    )
                    .child(
                        btn_outline(
                            "filter-bookmarks-btn",
                            format!("Bookmarks ({})", filters_for_menu.len()),
                        )
                        .sm()
                        .dropdown_menu(move |mut menu, window, cx| {
                            if filters_for_menu.is_empty() {
                                return menu.item(
                                    PopupMenuItem::new("No saved filters yet").disabled(true),
                                );
                            }
                            for flt in &filters_for_menu {
                                let flt_apply = flt.clone();
                                let ent_apply = ent_bkm.clone();
                                let label = if let Some(tbl) = &flt.object_name {
                                    format!("{} ({tbl})", flt.name)
                                } else {
                                    flt.name.clone()
                                };
                                menu = menu.item(PopupMenuItem::new(label).on_click(
                                    move |_, window, cx| {
                                        ent_apply.update(cx, |this, cx| {
                                            this.apply_saved_filter(flt_apply.clone(), window, cx);
                                        });
                                    },
                                ));
                            }
                            let filters_del = filters_for_menu.clone();
                            let ent_del_sub = ent_bkm.clone();
                            menu.separator().submenu("Delete Bookmark", window, cx, move |mut sub, _, _| {
                                for flt in &filters_del {
                                    let fid = flt.id.clone();
                                    let fname = flt.name.clone();
                                    let ent = ent_del_sub.clone();
                                    sub = sub.item(
                                        PopupMenuItem::new(format!("Delete '{fname}'"))
                                            .danger()
                                            .on_click(move |_, _, cx| {
                                                ent.update(cx, |this, cx| {
                                                    this.saved_filters.retain(|f| f.id != fid);
                                                    cx.emit(WorkspaceEvent::DeleteFilter(fid.clone()));
                                                    cx.notify();
                                                });
                                            }),
                                    );
                                }
                                sub
                            })
                        }),
                    )
                    .when(!self.config.read_only && self.config.driver != DbDriver::Redis, |b| {
                        b.child(
                            btn_outline("add-row-composer-btn", "+ Row")
                                .sm()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.show_row_composer {
                                        this.show_row_composer = false;
                                        cx.notify();
                                    } else {
                                        this.open_row_composer(window, cx);
                                    }
                                })),
                        )
                    })
                    .child(
                        btn_icon("prev-page-btn", AssetIcon::ChevronLeft)
                            .disabled(self.page == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.page > 0 {
                                    this.page -= 1;
                                    this.load_data(cx);
                                }
                            })),
                    )
                    .child(shadcn_badge(
                        format!("Pg {} · {row_count} rows", self.page + 1),
                        BadgeTone::Neutral,
                        cx,
                    ))
                    .child(
                        btn_icon("next-page-btn", AssetIcon::ChevronRight)
                            .disabled(row_count < self.page_size)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.page += 1;
                                this.load_data(cx);
                            })),
                    )
                    .when(row_count > 0, |b| {
                        let ent_exp = self_entity.clone();
                        b.child(
                            btn_outline("export-data-menu-btn", "Export")
                                .icon(AssetIcon::ExternalLink)
                                .dropdown_menu(move |menu, _, _| {
                                    let e1 = ent_exp.clone();
                                    let e2 = ent_exp.clone();
                                    let e3 = ent_exp.clone();
                                    menu.item(PopupMenuItem::new("Export CSV").on_click(
                                        move |_, _, cx| {
                                            e1.update(cx, |this, cx| {
                                                this.export_active_result("csv", cx);
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Export JSON").on_click(
                                        move |_, _, cx| {
                                            e2.update(cx, |this, cx| {
                                                this.export_active_result("json", cx);
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Export SQL INSERTs").on_click(
                                        move |_, _, cx| {
                                            e3.update(cx, |this, cx| {
                                                this.export_active_result("sql", cx);
                                            });
                                        },
                                    ))
                                }),
                        )
                    })
                    .child(
                        btn_outline(
                            "safe-mode-data-btn",
                            if self.safe_mode { "PII Masked" } else { "Mask PII" },
                        )
                        .icon(if self.safe_mode {
                            AssetIcon::EyeOff
                        } else {
                            AssetIcon::Eye
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_safe_mode(cx);
                        })),
                    )
                    .child(
                        btn_outline(
                            "auto-refresh-data-btn",
                            if self.auto_refresh { "Live 5s: ON" } else { "Live 5s" },
                        )
                        .sm()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_auto_refresh(cx);
                        })),
                    )
                    .child(
                        btn_icon("refresh-data-btn", AssetIcon::RefreshCw).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.load_data(cx);
                            },
                        )),
                    )
            })
            .when(self.mode == WorkspaceMode::Sql, |this| {
                let err_count = self.sql_syntax_errors.len();
                let has_sql_rows = self
                    .sql_result
                    .as_ref()
                    .is_some_and(|r| !r.columns.is_empty());
                let run_kb = keybindings::format_shortcut_display(&self.keybindings.run_query);
                this.child(
                    btn_primary(
                        "run-sql-btn",
                        if self.running_sql {
                            "Running...".to_string()
                        } else {
                            format!("Run ({run_kb})")
                        },
                    )
                    .icon(AssetIcon::Play)
                    .disabled(self.running_sql)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run_sql_query(cx);
                    })),
                )
                .when(self.config.driver.is_sql(), |b| {
                    let snippets = self.sql_snippets_for_context();
                    let ent_snip = self_entity.clone();
                    b.child(btn_outline("explain-sql-btn", "Explain").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.run_explain_query(cx);
                        },
                    )))
                    .child(btn_outline("format-sql-btn", "Format").on_click(cx.listener(
                        |this, _, window, cx| {
                            let formatted =
                                sql_intel::format_sql_basic(&this.sql_editor.read(cx).value());
                            this.sql_editor
                                .update(cx, |ed, cx| ed.set_value(&formatted, window, cx));
                        },
                    )))
                    .child(
                        btn_outline("snippets-sql-btn", "Snippets").dropdown_menu(
                            move |mut menu, _, _| {
                                for (label, sql) in &snippets {
                                    let sql_c = sql.clone();
                                    let ent = ent_snip.clone();
                                    menu = menu.item(PopupMenuItem::new(*label).on_click(
                                        move |_, window, cx| {
                                            ent.update(cx, |this, cx| {
                                                this.sql_editor.update(cx, |ed, cx| {
                                                    ed.set_value(&sql_c, window, cx);
                                                });
                                            });
                                        },
                                    ));
                                }
                                menu
                            },
                        ),
                    )
                })
                .when(has_sql_rows, |b| {
                    let ent_exp = self_entity.clone();
                    b.child(
                        btn_outline("export-sql-menu-btn", "Export")
                            .icon(AssetIcon::ExternalLink)
                            .dropdown_menu(move |menu, _, _| {
                                let e1 = ent_exp.clone();
                                let e2 = ent_exp.clone();
                                let e3 = ent_exp.clone();
                                menu.item(PopupMenuItem::new("Export CSV").on_click(
                                    move |_, _, cx| {
                                        e1.update(cx, |this, cx| {
                                            this.export_active_result("csv", cx);
                                        });
                                    },
                                ))
                                .item(PopupMenuItem::new("Export JSON").on_click(
                                    move |_, _, cx| {
                                        e2.update(cx, |this, cx| {
                                            this.export_active_result("json", cx);
                                        });
                                    },
                                ))
                                .item(PopupMenuItem::new("Export SQL INSERTs").on_click(
                                    move |_, _, cx| {
                                        e3.update(cx, |this, cx| {
                                            this.export_active_result("sql", cx);
                                        });
                                    },
                                ))
                            }),
                    )
                })
                .child(btn_outline("clear-sql-btn", "Clear").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.sql_editor
                            .update(cx, |ed, cx| ed.set_value("", window, cx));
                    },
                )))
                .child(
                    btn_outline(
                        "history-sql-btn",
                        format!("History ({})", self.query_history.len()),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_history = !this.show_history;
                        cx.notify();
                    })),
                )
                .when(self.config.driver.is_sql(), |b| {
                    b.child(div().ml_auto().child(if err_count == 0 {
                        shadcn_badge(
                            "SQL Valid · Autocomplete Active",
                            BadgeTone::Success,
                            cx,
                        )
                    } else {
                        shadcn_badge(
                            format!(
                                "Syntax Ln {}: {}",
                                self.sql_syntax_errors[0].line + 1,
                                self.sql_syntax_errors[0].message
                            ),
                            BadgeTone::Danger,
                            cx,
                        )
                    }))
                })
            });

        // Foreign Key Linked-Record Right Sidebar
        let fk_sidebar = self.fk_stack.last().cloned().map(|entry| {
            let can_back = self.fk_stack.len() > 1;
            let fk_copy = entry.fk.clone();
            let val_copy = entry.lookup_value.clone();
            let nested_fks: HashMap<String, ForeignKeyInfo> = entry
                .structure
                .foreign_keys
                .iter()
                .map(|f| (f.column_name.clone(), f.clone()))
                .collect();

            v_flex()
                .w(px(360.))
                .h_full()
                .bg(theme.sidebar)
                .border_l_1()
                .border_color(theme.border)
                .child(
                    // Sidebar header
                    h_flex()
                        .px_4()
                        .py_3()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .when(can_back, |this| {
                                    this.child(
                                        btn_icon("fk-back-btn", AssetIcon::ArrowLeft)
                                            .xs()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.fk_stack.pop();
                                                cx.notify();
                                            })),
                                    )
                                })
                                .child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .child(entry.fk.target_table.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(format!(
                                                    "{} = {}",
                                                    entry.fk.target_column,
                                                    entry.lookup_value.display()
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1p5()
                                .child(
                                    btn_outline("fk-open-tbl-btn", "Open")
                                        .xs()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let target_obj = DbObject {
                                                name: fk_copy.target_table.clone(),
                                                schema: fk_copy.target_schema.clone(),
                                                kind: "table".to_string(),
                                                row_estimate: None,
                                            };
                                            let where_str = format!(
                                                "\"{}\" = {}",
                                                fk_copy.target_column.replace('"', "\"\""),
                                                val_copy.as_sql_literal()
                                            );
                                            this.where_input.update(cx, |s, cx| {
                                                s.set_value(&where_str, window, cx);
                                            });
                                            this.mode = WorkspaceMode::Data;
                                            this.select_object(target_obj, cx);
                                        })),
                                )
                                .child(
                                    btn_icon("fk-close-btn", AssetIcon::Close)
                                        .xs()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.fk_stack.clear();
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    div().flex_1().overflow_y_scrollbar().p_4().child(
                        if let Some(err) = entry.error {
                            status_banner(false, err, cx).into_any_element()
                        } else if let Some(row) = entry.row {
                            v_flex()
                                .gap_2p5()
                                .children(entry.columns.into_iter().enumerate().map(|(i, col)| {
                                    let val = row.get(i).cloned().unwrap_or(CellValue::Null);
                                    let val_str = val.display();
                                    let is_null = val.is_null();
                                    let nested_fk = if !is_null {
                                        nested_fks.get(&col).cloned()
                                    } else {
                                        None
                                    };
                                    let val_for_copy = val_str.clone();

                                    v_flex()
                                        .p_3()
                                        .gap_1()
                                        .rounded(px(4.))
                                        .bg(theme.background)
                                        .border_1()
                                        .border_color(theme.border)
                                        .child(
                                            h_flex()
                                                .justify_between()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(theme.muted_foreground)
                                                        .child(col.clone()),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap_1()
                                                        .when_some(nested_fk, |this, nfk| {
                                                            let v_jmp = val.clone();
                                                            this.child(
                                                                btn_outline(
                                                                    ("fk-nested", i),
                                                                    nfk.target_table.clone(),
                                                                )
                                                                .xs()
                                                                .icon(AssetIcon::ExternalLink)
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.open_foreign_key_sidebar(
                                                                            nfk.clone(),
                                                                            v_jmp.clone(),
                                                                            false,
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                        })
                                                        .child(
                                                            btn_icon(
                                                                ("fk-cp", i),
                                                                AssetIcon::Copy,
                                                            )
                                                            .xs()
                                                            .on_click(move |_, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        val_for_copy.clone(),
                                                                    ),
                                                                );
                                                            }),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(mono_size)
                                                .font_family(mono_font.clone())
                                                .when(is_null, |this| {
                                                    this.text_color(theme.muted_foreground).italic()
                                                })
                                                .child(val_str),
                                        )
                                }))
                                .into_any_element()
                        } else {
                            empty_state(
                                AssetIcon::Search,
                                "Record Not Found",
                                "No matching row exists in the target table.",
                                cx,
                            )
                            .into_any_element()
                        },
                    ),
                )
        });

        let ent_sql_menu = self_entity.clone();

        let main_body = match self.mode {
            WorkspaceMode::Data => {
                let pending_count = self.pending_changes_count();
                let commit_kb = keybindings::format_shortcut_display(&self.keybindings.commit_edits);
                let active_sorts = self.active_sorts.clone();

                h_flex()
                    .flex_1()
                    .size_full()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .flex_1()
                            .h_full()
                            .overflow_hidden()
                            .when(!active_sorts.is_empty(), |this| {
                                let sort_label = active_sorts
                                    .iter()
                                    .map(|(col, dir)| {
                                        let arrow = match dir {
                                            ColumnSort::Ascending => "↑",
                                            ColumnSort::Descending => "↓",
                                            ColumnSort::Default => "",
                                        };
                                        format!("{col} {arrow}")
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                this.child(
                                    h_flex()
                                        .px_4()
                                        .py_1()
                                        .gap_2()
                                        .items_center()
                                        .justify_between()
                                        .bg(theme.sidebar)
                                        .border_b_1()
                                        .border_color(theme.border)
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .items_center()
                                                .child(shadcn_badge(
                                                    format!("Multi-Sort: {sort_label}"),
                                                    BadgeTone::Custom(theme.primary),
                                                    cx,
                                                ))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child("Shift+Click headers to add/toggle sort columns"),
                                                ),
                                        )
                                        .child(
                                            btn_outline("clear-multi-sort-btn", "Clear Sort")
                                                .xs()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.clear_table_sorts(window, cx);
                                                })),
                                        ),
                                )
                            })
                            .when(pending_count > 0, |this| {
                                this.child(
                                    h_flex()
                                        .px_4()
                                        .py_1p5()
                                        .gap_2p5()
                                        .items_center()
                                        .justify_between()
                                        .bg(Hsla::from(rgb(0xf59e0b)).opacity(0.14))
                                        .border_b_1()
                                        .border_color(Hsla::from(rgb(0xf59e0b)).opacity(0.45))
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .items_center()
                                                .child(shadcn_badge(
                                                    format!("{pending_count} Staged Change(s)"),
                                                    BadgeTone::Warning,
                                                    cx,
                                                ))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.foreground)
                                                        .child(format!(
                                                            "{} edit(s) · {} new row(s) · {} delete(s)",
                                                            self.staged_edits.len(),
                                                            self.staged_inserts.len(),
                                                            self.staged_deletes.len()
                                                        )),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .child(
                                                    btn_outline("preview-staged-sql-btn", "Preview SQL")
                                                        .xs()
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.open_staged_sql_preview_dialog(window, cx);
                                                        })),
                                                )
                                                .child(
                                                    btn_danger("discard-staged-btn", "Discard")
                                                        .xs()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.discard_staged_changes(cx);
                                                        })),
                                                )
                                                .child(
                                                    btn_primary(
                                                        "commit-staged-btn",
                                                        if self.committing_staged {
                                                            "Committing...".to_string()
                                                        } else {
                                                            format!("Commit ({commit_kb})")
                                                        },
                                                    )
                                                    .xs()
                                                    .disabled(self.committing_staged)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.commit_staged_changes(cx);
                                                    })),
                                                ),
                                        ),
                                )
                            })
                            .when(self.show_row_composer && !self.row_composer_inputs.is_empty(), |this| {
                                this.child(
                                    v_flex()
                                        .p_3()
                                        .gap_2()
                                        .bg(theme.sidebar)
                                        .border_b_1()
                                        .border_color(theme.border)
                                        .child(
                                            h_flex()
                                                .justify_between()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                        .child("Grid Row Composer — New Row"),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap_2()
                                                        .child(
                                                            btn_outline("cancel-row-comp-btn", "Cancel")
                                                                .xs()
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.show_row_composer = false;
                                                                    cx.notify();
                                                                })),
                                                        )
                                                        .child(
                                                            btn_primary("stage-row-comp-btn", "Stage New Row")
                                                                .xs()
                                                                .on_click(cx.listener(|this, _, window, cx| {
                                                                    this.stage_composed_row(window, cx);
                                                                })),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .overflow_x_scrollbar()
                                                .children(self.row_composer_inputs.iter().map(|(col_name, inp)| {
                                                    v_flex()
                                                        .w(px(170.))
                                                        .flex_shrink_0()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .truncate()
                                                                .child(col_name.clone()),
                                                        )
                                                        .child(Input::new(inp).small())
                                                })),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .w_full()
                                    .overflow_hidden()
                                    .child(DataTable::new(&self.data_table).stripe(true).small()),
                            )
                            .when_some(self.selected_cell, |this, (r, c)| {
                                let col_name = self
                                    .data_result
                                    .as_ref()
                                    .and_then(|res| res.columns.get(c))
                                    .cloned()
                                    .unwrap_or_else(|| format!("col {c}"));
                                let fk_opt = self.fk_map().get(&col_name).cloned();
                                let cell_val = self
                                    .data_result
                                    .as_ref()
                                    .and_then(|res| res.rows.get(r))
                                    .and_then(|row| row.get(c))
                                    .cloned()
                                    .unwrap_or(CellValue::Null);

                                this.child(
                                    h_flex()
                                        .px_4()
                                        .py_2p5()
                                        .gap_2p5()
                                        .items_center()
                                        .border_t_1()
                                        .border_color(theme.border)
                                        .bg(theme.sidebar)
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .child(format!("R{}: {col_name}", r + 1)),
                                        )
                                        .child(
                                            btn_outline("rich-inspect-cell-btn", "Inspect")
                                                .sm()
                                                .icon(AssetIcon::Eye)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_rich_cell_viewer(r, c, cx);
                                                })),
                                        )
                                        .when_some(fk_opt, |b, fk| {
                                            let v = cell_val.clone();
                                            if v.is_null() {
                                                b
                                            } else {
                                                b.child(
                                                    btn_outline(
                                                        "inspect-fk-cell-btn",
                                                        format!("→ {}", fk.target_table),
                                                    )
                                                    .sm()
                                                    .icon(AssetIcon::ExternalLink)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.open_foreign_key_sidebar(
                                                            fk.clone(),
                                                            v.clone(),
                                                            true,
                                                            cx,
                                                        );
                                                    })),
                                                )
                                            }
                                        })
                                        .child(div().flex_1().child(Input::new(&self.cell_editor_input)))
                                        .when(!self.config.read_only, |b| {
                                            b.child(
                                                btn_primary("stage-cell-btn", "Stage Edit")
                                                    .sm()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let val = this
                                                            .cell_editor_input
                                                            .read(cx)
                                                            .value()
                                                            .to_string();
                                                        let val_opt = if val == "NULL" {
                                                            None
                                                        } else {
                                                            Some(val)
                                                        };
                                                        this.stage_cell_edit(r, c, val_opt, cx);
                                                    })),
                                            )
                                            .child(
                                                btn_outline("stage-null-cell-btn", "Stage NULL")
                                                    .sm()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.stage_cell_edit(r, c, None, cx);
                                                    })),
                                            )
                                            .child(
                                                btn_danger("stage-del-row-btn", "Stage Del Row")
                                                    .sm()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.stage_toggle_delete_row(r, cx);
                                                    })),
                                            )
                                        }),
                                )
                            }),
                    )
                    .when_some(fk_sidebar, |this, panel| this.child(panel))
                    .into_any_element()
            }

            WorkspaceMode::Diagram => {
                let ent_er = self_entity.clone();
                er_diagram::render_er_diagram(
                    &self.er_diagram,
                    move |action, _, cx| {
                        ent_er.update(cx, |this, cx| this.handle_er_action(action, cx));
                    },
                    cx,
                )
            }

            WorkspaceMode::Structure => {
                let content = match &self.structure {
                    Some(st) => v_flex()
                        .p_6()
                        .gap_6()
                        .child(
                            ui_card(cx)
                                .child(card_header(
                                    format!("Columns — {}", st.object_name),
                                    Some(format!("{} columns", st.columns.len()).into()),
                                    None,
                                    cx,
                                ))
                                .child(
                                    v_flex()
                                        .child(
                                            h_flex()
                                                .px_3()
                                                .py_2()
                                                .bg(theme.table_head)
                                                .border_b_1()
                                                .border_color(theme.border)
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .child(div().w(px(200.)).child("Column"))
                                                .child(div().w(px(180.)).child("Type"))
                                                .child(div().w(px(90.)).child("Nullable"))
                                                .child(div().w(px(70.)).child("PK"))
                                                .child(div().flex_1().child("Default")),
                                        )
                                        .children(st.columns.iter().enumerate().map(|(i, col)| {
                                            h_flex()
                                                .px_3()
                                                .py_2()
                                                .bg(if i % 2 == 1 {
                                                    theme.table_even
                                                } else {
                                                    theme.table
                                                })
                                                .hover(|s| s.bg(theme.table_hover))
                                                .border_b_1()
                                                .border_color(theme.table_row_border)
                                                .text_size(mono_size)
                                                .font_family(mono_font.clone())
                                                .child(div().w(px(200.)).child(col.name.clone()))
                                                .child(
                                                    div()
                                                        .w(px(180.))
                                                        .text_color(theme.primary)
                                                        .child(col.data_type.clone()),
                                                )
                                                .child(
                                                    div().w(px(90.)).child(if col.nullable {
                                                        "YES"
                                                    } else {
                                                        "NO"
                                                    }),
                                                )
                                                .child(div().w(px(70.)).child(
                                                    if col.is_primary_key { "PK" } else { "" },
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .text_color(theme.muted_foreground)
                                                        .child(
                                                            col.default_value
                                                                .clone()
                                                                .unwrap_or_else(|| "—".into()),
                                                        ),
                                                )
                                        })),
                                ),
                        )
                        .when(!st.foreign_keys.is_empty(), |this| {
                            this.child(
                                ui_card(cx)
                                    .child(card_header(
                                        "Foreign Keys",
                                        Some(
                                            format!("{} relations", st.foreign_keys.len()).into(),
                                        ),
                                        None,
                                        cx,
                                    ))
                                    .child(v_flex().children(st.foreign_keys.iter().enumerate().map(
                                        |(i, fk)| {
                                            h_flex()
                                                .px_3()
                                                .py_2()
                                                .gap_3()
                                                .bg(if i % 2 == 1 {
                                                    theme.table_even
                                                } else {
                                                    theme.table
                                                })
                                                .text_size(mono_size)
                                                .font_family(mono_font.clone())
                                                .child(
                                                    div()
                                                        .w(px(200.))
                                                        .child(fk.column_name.clone()),
                                                )
                                                .child(
                                                    div().text_color(theme.primary).child(
                                                        format!(
                                                            "→ {}.{}",
                                                            fk.target_table, fk.target_column
                                                        ),
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .ml_auto()
                                                        .text_color(theme.muted_foreground)
                                                        .child(fk.constraint_name.clone()),
                                                )
                                        },
                                    ))),
                            )
                        })
                        .when(!st.indexes.is_empty(), |this| {
                            this.child(
                                ui_card(cx)
                                    .child(card_header(
                                        "Indexes",
                                        Some(format!("{} indexes", st.indexes.len()).into()),
                                        None,
                                        cx,
                                    ))
                                    .child(v_flex().children(st.indexes.iter().enumerate().map(
                                        |(i, idx)| {
                                            h_flex()
                                                .px_3()
                                                .py_2()
                                                .gap_3()
                                                .bg(if i % 2 == 1 {
                                                    theme.table_even
                                                } else {
                                                    theme.table
                                                })
                                                .hover(|s| s.bg(theme.table_hover))
                                                .text_xs()
                                                .child(div().w(px(220.)).child(idx.name.clone()))
                                                .child(div().w(px(80.)).child(if idx.is_unique {
                                                    "UNIQUE"
                                                } else {
                                                    "INDEX"
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .text_size(mono_size)
                                                        .font_family(mono_font.clone())
                                                        .text_color(theme.muted_foreground)
                                                        .child(idx.columns.clone()),
                                                )
                                        },
                                    ))),
                            )
                        })
                        .when(!st.columns.is_empty() && self.config.driver != DbDriver::Redis, |this| {
                            let findings = codegen::lint_table_structure(st);
                            let generated = codegen::generate_code(st, self.codegen_lang);
                            let generated_copy = generated.clone();
                            let langs = segmented_bar(cx).children(CodegenLang::ALL.into_iter().map(
                                |lang| {
                                    segmented_tab(
                                        format!("codegen-lang-{}", lang.label()),
                                        lang.label(),
                                        self.codegen_lang == lang,
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.codegen_lang = lang;
                                        this.sync_codegen_editor(window, cx);
                                        cx.notify();
                                    }))
                                },
                            ));
                            let trailing = h_flex()
                                .gap_2()
                                .items_center()
                                .child(langs)
                                .when(self.config.driver.is_sql(), |b| {
                                    b.child(
                                        btn_outline("seed-sql-btn", "Seed SQL")
                                            .icon(AssetIcon::SquareTerminal)
                                            .sm()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.generate_seed_sql(window, cx);
                                            })),
                                    )
                                })
                                .child(
                                    btn_outline("copy-codegen-btn", "Copy Code")
                                        .icon(AssetIcon::Copy)
                                        .sm()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                generated_copy.clone(),
                                            ));
                                            this.status_banner = Some((
                                                true,
                                                format!(
                                                    "Copied {} schema code to clipboard.",
                                                    this.codegen_lang.label()
                                                ),
                                            ));
                                            cx.notify();
                                        })),
                                );
                            this.when(self.config.driver.is_sql(), |this| {
                                this.child(
                                    ui_card(cx)
                                        .child(card_header(
                                            "Schema Health Advisor",
                                            Some("Instant static analysis for primary keys & FK index coverage".into()),
                                            Some(
                                                if findings.is_empty() {
                                                    shadcn_badge("Healthy · 0 Warnings", BadgeTone::Success, cx)
                                                } else {
                                                    shadcn_badge(
                                                        format!("{} Finding(s)", findings.len()),
                                                        BadgeTone::Warning,
                                                        cx,
                                                    )
                                                }
                                                .into_any_element(),
                                            ),
                                            cx,
                                        ))
                                        .child(
                                            v_flex()
                                                .p_3()
                                                .gap_2()
                                                .when(findings.is_empty(), |b| {
                                                    b.child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .child("Primary key and foreign-key index coverage look solid."),
                                                    )
                                                })
                                                .children(findings.into_iter().enumerate().map(|(fi, f)| {
                                                    let tone = match f.severity {
                                                        SchemaHealthSeverity::Warning => BadgeTone::Warning,
                                                        SchemaHealthSeverity::Info => BadgeTone::Neutral,
                                                    };
                                                    h_flex()
                                                        .p_2p5()
                                                        .gap_3()
                                                        .items_center()
                                                        .justify_between()
                                                        .rounded(px(5.))
                                                        .bg(theme.tab_bar.opacity(0.5))
                                                        .border_1()
                                                        .border_color(theme.border)
                                                        .child(
                                                            v_flex()
                                                                .flex_1()
                                                                .gap_1()
                                                                .child(
                                                                    h_flex()
                                                                        .gap_2()
                                                                        .items_center()
                                                                        .child(shadcn_badge(
                                                                            match f.severity {
                                                                                SchemaHealthSeverity::Warning => "WARN",
                                                                                SchemaHealthSeverity::Info => "INFO",
                                                                            },
                                                                            tone,
                                                                            cx,
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .text_xs()
                                                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                                                .child(f.title),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(theme.muted_foreground)
                                                                        .child(f.detail),
                                                                ),
                                                        )
                                                        .when_some(f.fix_sql, |b, fix| {
                                                            b.child(
                                                                btn_outline(("copy-fix-sql", fi), "Copy Fix SQL")
                                                                    .icon(AssetIcon::Copy)
                                                                    .xs()
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        cx.write_to_clipboard(
                                                                            ClipboardItem::new_string(fix.clone()),
                                                                        );
                                                                        this.status_banner = Some((
                                                                            true,
                                                                            "Copied remediation SQL to clipboard.".into(),
                                                                        ));
                                                                        cx.notify();
                                                                    })),
                                                            )
                                                        })
                                                })),
                                        ),
                                )
                            })
                            .child(
                                ui_card(cx)
                                    .child(card_header(
                                        "Schema-to-Code Generator",
                                        Some("Syntax-highlighted typed models & DDL derived from live table metadata".into()),
                                        Some(trailing.into_any_element()),
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(320.))
                                            .p_2()
                                            .child(
                                                Editor::new(&self.codegen_editor)
                                                    .readonly(true)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .text_size(mono_size)
                                                    .h(px(304.)),
                                            ),
                                    ),
                            )
                        }),
                    None => v_flex().p_6().child(empty_state(
                        AssetIcon::SquareTerminal,
                        "No Table Selected",
                        "Select a table, collection, or key on the left to inspect its schema.",
                        cx,
                    )),
                };
                div().flex_1().overflow_y_scrollbar().child(content).into_any_element()
            }

            WorkspaceMode::Sql => v_flex()
                .flex_1()
                .size_full()
                .overflow_hidden()
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "enter"
                        && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                    {
                        this.run_sql_query(cx);
                    }
                }))
                .when(self.show_history, |this| {
                    this.child(
                        v_flex()
                            .max_h(px(160.))
                            .overflow_y_scrollbar()
                            .border_b_1()
                            .border_color(theme.border)
                            .bg(theme.sidebar)
                            .p_2()
                            .gap_1()
                            .children(self.query_history.iter().enumerate().map(|(i, h)| {
                                let q_clone = h.query.clone();
                                div()
                                    .id(("hist-item", i))
                                    .px_2()
                                    .py_1()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.sidebar_accent))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.sql_editor.update(cx, |ed, cx| {
                                            ed.set_value(&q_clone, window, cx);
                                        });
                                        this.show_history = false;
                                        cx.notify();
                                    }))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .text_xs()
                                            .child(
                                                div()
                                                    .text_color(if h.success {
                                                        gpui_kit::rgb(0x4ade80).into()
                                                    } else {
                                                        theme.danger
                                                    })
                                                    .child(if h.success { "OK" } else { "ERR" }),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_size(mono_size)
                                                    .font_family(mono_font.clone())
                                                    .child(h.query.replace('\n', " ")),
                                            )
                                            .child(
                                                div()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("{} ms", h.elapsed_ms)),
                                            ),
                                    )
                            })),
                    )
                })
                .child(
                    div()
                        .id("sql-editor-pane")
                        .h(px(230.))
                        .w_full()
                        .p_3()
                        .bg(theme.background)
                        .border_b_1()
                        .border_color(theme.border)
                        .context_menu(move |menu, _, _| {
                            let e1 = ent_sql_menu.clone();
                            let e2 = ent_sql_menu.clone();
                            let e3 = ent_sql_menu.clone();
                            menu.item(
                                PopupMenuItem::new("Run Query (Ctrl+Enter)")
                                    .icon(IconName::Play)
                                    .on_click(move |_, _, cx| {
                                        e1.update(cx, |this, cx| this.run_sql_query(cx));
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Format SQL").on_click(move |_, window, cx| {
                                    e2.update(cx, |this, cx| {
                                        let fmt = sql_intel::format_sql_basic(
                                            &this.sql_editor.read(cx).value(),
                                        );
                                        this.sql_editor
                                            .update(cx, |ed, cx| ed.set_value(&fmt, window, cx));
                                    });
                                }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new("Clear Editor").on_click(
                                    move |_, window, cx| {
                                        e3.update(cx, |this, cx| {
                                            this.sql_editor
                                                .update(cx, |ed, cx| ed.set_value("", window, cx));
                                        });
                                    },
                                ),
                            )
                        })
                        .child(
                            Editor::new(&self.sql_editor)
                                .h(px(206.))
                                .bordered(true)
                                .text_size(mono_size),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .overflow_hidden()
                        .child(DataTable::new(&self.sql_table).stripe(true).small()),
                )
                .into_any_element(),
        };

        let viewer_overlay = self.cell_viewer.as_ref().map(|viewer| {
            let e_close = self_entity.clone();
            let e_tab = self_entity.clone();
            let e_json = self_entity.clone();
            cell_viewer::render_rich_cell_viewer(
                viewer,
                move |_, cx| {
                    e_close.update(cx, |this, cx| {
                        this.cell_viewer = None;
                        cx.notify();
                    });
                },
                move |tab: CellViewerTab, cx| {
                    e_tab.update(cx, |this, cx| {
                        if let Some(v) = &mut this.cell_viewer {
                            v.active_tab = tab;
                        }
                        cx.notify();
                    });
                },
                move |path: String, cx| {
                    e_json.update(cx, |this, cx| {
                        if let Some(v) = &mut this.cell_viewer {
                            if v.collapsed_json_paths.contains(&path) {
                                v.collapsed_json_paths.remove(&path);
                            } else {
                                v.collapsed_json_paths.insert(path);
                            }
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });

        let sidebar_empty_hint = if obj_count == 0 {
            Some(if self.loading_objects {
                format!("Loading {}...", self.config.driver.object_noun().to_lowercase())
            } else if !self.object_filter.trim().is_empty() {
                format!(
                    "No matching {}",
                    self.config.driver.object_noun().to_lowercase()
                )
            } else if let Some(schema) = &self.selected_schema {
                format!(
                    "No {} in schema '{schema}'",
                    self.config.driver.object_noun().to_lowercase()
                )
            } else {
                format!(
                    "No {} found",
                    self.config.driver.object_noun().to_lowercase()
                )
            })
        } else {
            None
        };

        div()
            .size_full()
            .relative()
            .child(
                h_flex()
                    .size_full()
                    .child(
                        v_flex()
                            .w(px(265.))
                            .h_full()
                            .bg(theme.sidebar)
                            .border_r_1()
                            .border_color(theme.sidebar_border)
                            .when(self.config.driver.supports_schemas(), |this| {
                                this.child(
                                    v_flex()
                                        .px_3()
                                        .pt_3()
                                        .pb_2()
                                        .gap_1p5()
                                        .border_b_1()
                                        .border_color(theme.sidebar_border)
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                        .text_color(theme.muted_foreground)
                                                        .child("SCHEMA"),
                                                )
                                                .when(self.schemas.len() > 1, |d| {
                                                    d.child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .child(format!(
                                                                "{} schemas",
                                                                self.schemas.len()
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            Select::new(&self.schema_select)
                                                .small()
                                                .placeholder(if self.loading_objects {
                                                    "Loading schemas..."
                                                } else {
                                                    "Select schema..."
                                                })
                                                .search_placeholder("Search schemas...")
                                                .highlight_matches(true),
                                        ),
                                )
                            })
                            .child(
                                h_flex()
                                    .p_3()
                                    .gap_2()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(theme.sidebar_border)
                                    .child(div().flex_1().child(Input::new(&self.object_filter_input)))
                                    .child(
                                        btn_icon("refresh-objs", AssetIcon::RefreshCw).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.refresh_objects(cx);
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .map(|container| {
                                        if let Some(hint) = sidebar_empty_hint {
                                            container.child(
                                                div()
                                                    .size_full()
                                                    .px_4()
                                                    .py_6()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(hint),
                                            )
                                        } else {
                                            container.child(object_list)
                                        }
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .h_full()
                            .overflow_hidden()
                            .child(toolbar)
                            .when_some(self.status_banner.clone(), |this, (ok, msg)| {
                                this.child(div().px_3().py_1p5().child(status_banner(ok, msg, cx)))
                            })
                            .child(main_body),
                    ),
            )
            .when_some(viewer_overlay, |this, overlay| this.child(overlay))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(name: &str, schema: Option<&str>) -> DbObject {
        DbObject {
            name: name.to_string(),
            schema: schema.map(str::to_string),
            kind: "table".to_string(),
            row_estimate: None,
        }
    }

    #[test]
    fn schema_selection_defaults_and_preservation() {
        let schemas = vec!["public".into(), "analytics".into(), "empty_s".into()];
        let objs = vec![obj("users", Some("public")), obj("events", Some("analytics"))];

        // Initial load prefers default schema `public` when it has objects
        assert_eq!(
            resolve_schema_selection(DbDriver::Postgres, &schemas, &objs, None, false),
            Some("public".to_string())
        );

        // If `public` is empty and only `analytics` has objects, select `analytics`
        let objs_no_pub = vec![obj("events", Some("analytics"))];
        assert_eq!(
            resolve_schema_selection(DbDriver::Postgres, &schemas, &objs_no_pub, None, false),
            Some("analytics".to_string())
        );

        // If user explicitly picked `All Schemas` (None) after init, preserve None on refresh
        assert_eq!(
            resolve_schema_selection(DbDriver::Postgres, &schemas, &objs, None, true),
            None
        );

        // If user picked `empty_s` and it still exists, preserve it on refresh
        assert_eq!(
            resolve_schema_selection(
                DbDriver::Postgres,
                &schemas,
                &objs,
                Some("empty_s"),
                true
            ),
            Some("empty_s".to_string())
        );

        // Non-schema engines never select a schema filter
        assert_eq!(
            resolve_schema_selection(DbDriver::MySql, &schemas, &objs, None, false),
            None
        );

        // When system schemas like information_schema and pg_catalog have objects and public is empty,
        // initial selection defaults to All Schemas (None) and preserves explicit system schema picks.
        let sys_schemas = vec![
            "public".into(),
            "information_schema".into(),
            "pg_catalog".into(),
            "pg_toast".into(),
        ];
        let sys_objs = vec![
            obj("tables", Some("information_schema")),
            obj("pg_class", Some("pg_catalog")),
        ];
        assert_eq!(
            resolve_schema_selection(DbDriver::Postgres, &sys_schemas, &sys_objs, None, false),
            None
        );
        assert_eq!(
            resolve_schema_selection(
                DbDriver::Postgres,
                &sys_schemas,
                &sys_objs,
                Some("pg_catalog"),
                true
            ),
            Some("pg_catalog".to_string())
        );
    }

    #[test]
    fn filter_objects_and_label_formatting() {
        let objs = vec![
            obj("users", Some("public")),
            obj("events", Some("analytics")),
            obj("sessions", Some("analytics")),
        ];

        let only_analytics = filter_objects(&objs, Some("analytics"), "");
        assert_eq!(only_analytics.len(), 2);
        assert_eq!(
            format_sidebar_object_label(&only_analytics[0], Some("analytics")),
            "events"
        );

        let all_schemas = filter_objects(&objs, None, "analytics");
        assert_eq!(all_schemas.len(), 2);
        assert_eq!(
            format_sidebar_object_label(&objs[1], None),
            "analytics.events"
        );
        assert_eq!(format_sidebar_object_label(&objs[0], None), "users");
    }
}
