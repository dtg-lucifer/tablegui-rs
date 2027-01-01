use crate::models::TableStructure;
use crate::ui::components::{BadgeTone, btn_outline, empty_state, shadcn_badge};
use crate::ui::theme::mono_text_size;
use anyhow::Context as _;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClipboardItem, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, PathBuilder, SharedString, StatefulInteractiveElement as _, Styled as _,
    canvas, div, point, prelude::FluentBuilder as _, px,
};
use std::collections::{HashMap, HashSet};

const CARD_WIDTH: f32 = 250.0;
const COLLAPSED_COL_LIMIT: usize = 12;
const GRID_GAP_X: f32 = 80.0;
const GRID_GAP_Y: f32 = 44.0;

#[derive(Debug, Clone)]
pub struct ErEdge {
    pub from_table: String,
    pub from_col: String,
    pub to_table: String,
}

#[derive(Debug, Clone)]
pub struct ErDragState {
    pub table: String,
    pub start_mouse: (f32, f32),
    pub orig_pos: (f32, f32),
    pub moved: bool,
}

#[derive(Clone)]
pub enum ErAction {
    Reload,
    SelectTable(Option<String>),
    OpenTableData(String),
    SetZoom(f32),
    StartDrag {
        table: String,
        mouse_x: f32,
        mouse_y: f32,
    },
    DragMove {
        mouse_x: f32,
        mouse_y: f32,
    },
    EndDrag,
    ResetLayout,
    ToggleExpandAll,
    ExportPng,
    ExportMarkdown,
    CopyMermaid,
}

#[derive(Debug, Clone, Default)]
pub struct ErDiagramState {
    pub loading: bool,
    pub error: Option<String>,
    pub structures: Vec<TableStructure>,
    pub positions: HashMap<String, (f32, f32)>,
    pub edges: Vec<ErEdge>,
    pub selected_table: Option<String>,
    pub expanded_tables: HashSet<String>,
    pub dragging: Option<ErDragState>,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub status_message: Option<(bool, String)>,
}

impl ErDiagramState {
    pub fn build_from_structures(structures: Vec<TableStructure>) -> Self {
        let mut edges = Vec::new();
        let mut incoming: HashMap<String, usize> = HashMap::new();

        for st in &structures {
            incoming.entry(st.object_name.clone()).or_insert(0);
            for fk in &st.foreign_keys {
                edges.push(ErEdge {
                    from_table: st.object_name.clone(),
                    from_col: fk.column_name.clone(),
                    to_table: fk.target_table.clone(),
                });
                *incoming.entry(fk.target_table.clone()).or_insert(0) += 1;
            }
        }

        // Order root/referenced tables earlier so parent-child layout flows left-to-right in a clean grid
        let mut sorted = structures;
        sorted.sort_by(|a, b| {
            let a_in = incoming.get(&a.object_name).copied().unwrap_or(0);
            let b_in = incoming.get(&b.object_name).copied().unwrap_or(0);
            b_in.cmp(&a_in).then(a.object_name.cmp(&b.object_name))
        });

        let mut state = Self {
            loading: false,
            error: None,
            structures: sorted,
            positions: HashMap::new(),
            edges,
            selected_table: None,
            expanded_tables: HashSet::new(),
            dragging: None,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            status_message: None,
        };
        state.reset_layout();
        state
    }

    pub fn is_expanded(&self, table_name: &str) -> bool {
        self.expanded_tables.contains(table_name)
    }

    pub fn has_expandable_tables(&self) -> bool {
        self.structures
            .iter()
            .any(|st| st.columns.len() > COLLAPSED_COL_LIMIT)
    }

    pub fn all_expanded(&self) -> bool {
        self.structures
            .iter()
            .filter(|st| st.columns.len() > COLLAPSED_COL_LIMIT)
            .all(|st| self.expanded_tables.contains(&st.object_name))
    }

    pub fn reset_layout(&mut self) {
        let cols_per_row = (self.structures.len() as f32)
            .sqrt()
            .ceil()
            .clamp(2.0, 4.0) as usize;
        let mut positions = HashMap::with_capacity(self.structures.len());
        let mut cur_y = 32.0_f32;
        let mut row_max_h = 0.0_f32;

        for (i, st) in self.structures.iter().enumerate() {
            let col = i % cols_per_row;
            if col == 0 && i > 0 {
                cur_y += row_max_h + GRID_GAP_Y;
                row_max_h = 0.0;
            }
            let x = 32.0 + col as f32 * (CARD_WIDTH + GRID_GAP_X);
            let h = node_height(st, self.expanded_tables.contains(&st.object_name));
            if h > row_max_h {
                row_max_h = h;
            }
            positions.insert(st.object_name.clone(), (x, cur_y));
        }
        self.positions = positions;
    }

    pub fn toggle_expand_table(&mut self, table_name: &str) {
        let Some(st) = self
            .structures
            .iter()
            .find(|s| s.object_name == table_name)
            .cloned()
        else {
            return;
        };
        if st.columns.len() <= COLLAPSED_COL_LIMIT {
            return;
        }

        let was_expanded = self.expanded_tables.contains(table_name);
        let old_h = node_height(&st, was_expanded);
        let now_expanded = !was_expanded;
        if now_expanded {
            self.expanded_tables.insert(table_name.to_string());
        } else {
            self.expanded_tables.remove(table_name);
        }
        let new_h = node_height(&st, now_expanded);
        let delta = new_h - old_h;

        let Some(&(ax, ay)) = self.positions.get(table_name) else {
            return;
        };

        // Shift any tables positioned below this table in an overlapping X range so expanded columns don't overlap them.
        let mut below: Vec<(String, f32, f32)> = self
            .positions
            .iter()
            .filter_map(|(name, &(bx, by))| {
                if name == table_name {
                    return None;
                }
                let overlaps_x = bx < ax + CARD_WIDTH + 16.0 && bx + CARD_WIDTH + 16.0 > ax;
                if overlaps_x && by > ay {
                    Some((name.clone(), bx, by))
                } else {
                    None
                }
            })
            .collect();
        below.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));

        for (name, _bx, by) in below {
            let shifted_y = if delta >= 0.0 {
                (by + delta).max(ay + new_h + GRID_GAP_Y)
            } else {
                (by + delta).max(ay + new_h + GRID_GAP_Y)
            };
            if let Some(pos) = self.positions.get_mut(&name) {
                pos.1 = shifted_y;
            }
        }
    }

    pub fn toggle_expand_all(&mut self) {
        if !self.has_expandable_tables() {
            return;
        }
        if self.all_expanded() {
            self.expanded_tables.clear();
        } else {
            for st in &self.structures {
                if st.columns.len() > COLLAPSED_COL_LIMIT {
                    self.expanded_tables.insert(st.object_name.clone());
                }
            }
        }
        self.reset_layout();
    }

    pub fn start_drag(&mut self, table: String, mouse_x: f32, mouse_y: f32) {
        self.selected_table = Some(table.clone());
        let orig_pos = self.positions.get(&table).copied().unwrap_or((32.0, 32.0));
        self.dragging = Some(ErDragState {
            table,
            start_mouse: (mouse_x, mouse_y),
            orig_pos,
            moved: false,
        });
    }

    pub fn move_drag(&mut self, mouse_x: f32, mouse_y: f32) {
        let Some(drag) = self.dragging.as_mut() else {
            return;
        };
        let zoom = self.zoom.clamp(0.5, 1.8);
        let dx = (mouse_x - drag.start_mouse.0) / zoom;
        let dy = (mouse_y - drag.start_mouse.1) / zoom;
        if dx.abs() > 3.0 || dy.abs() > 3.0 {
            drag.moved = true;
        }
        if drag.moved {
            let nx = (drag.orig_pos.0 + dx).max(16.0);
            let ny = (drag.orig_pos.1 + dy).max(16.0);
            self.positions.insert(drag.table.clone(), (nx, ny));
        }
    }

    pub fn end_drag(&mut self) {
        let Some(drag) = self.dragging.take() else {
            return;
        };
        if !drag.moved {
            self.selected_table = Some(drag.table.clone());
            self.toggle_expand_table(&drag.table);
        }
    }

    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("erDiagram\n");
        for st in &self.structures {
            let safe_tbl = st.object_name.replace(' ', "_");
            out.push_str(&format!("  {safe_tbl} {{\n"));
            for col in &st.columns {
                let ty = col
                    .data_type
                    .split('(')
                    .next()
                    .unwrap_or("text")
                    .replace(' ', "_");
                let key_tag = if col.is_primary_key {
                    " PK"
                } else if st.foreign_keys.iter().any(|f| f.column_name == col.name) {
                    " FK"
                } else {
                    ""
                };
                out.push_str(&format!(
                    "    {ty} {}{key_tag}\n",
                    col.name.replace(' ', "_")
                ));
            }
            out.push_str("  }\n");
        }
        for edge in &self.edges {
            out.push_str(&format!(
                "  {} ||--o{{ {} : \"{}\"\n",
                edge.to_table.replace(' ', "_"),
                edge.from_table.replace(' ', "_"),
                edge.from_col
            ));
        }
        out
    }

    pub fn to_markdown(&self, connection_name: Option<&str>) -> String {
        let title = match connection_name.filter(|s| !s.trim().is_empty()) {
            Some(name) => format!("# ER Diagram — {name}"),
            None => "# ER Diagram".to_string(),
        };
        format!("{title}\n\n```mermaid\n{}```\n", self.to_mermaid())
    }

    pub fn to_svg(&self) -> String {
        let pad = 36.0_f32;
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = 640.0_f32;
        let mut max_y = 420.0_f32;

        let mut rects: HashMap<&str, (f32, f32, f32, f32)> = HashMap::new();
        for st in &self.structures {
            let (x, y) = self
                .positions
                .get(&st.object_name)
                .copied()
                .unwrap_or((32.0, 32.0));
            let h = node_height(st, self.expanded_tables.contains(&st.object_name));
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + CARD_WIDTH);
            max_y = max_y.max(y + h);
            rects.insert(st.object_name.as_str(), (x, y, CARD_WIDTH, h));
        }
        if !min_x.is_finite() {
            min_x = 0.0;
            min_y = 0.0;
        }
        let off_x = pad - min_x.min(pad);
        let off_y = pad - min_y.min(pad);
        let width = (max_x + off_x + pad).ceil().max(640.0);
        let height = (max_y + off_y + pad).ceil().max(420.0);

        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\n\
             <rect width=\"100%\" height=\"100%\" fill=\"#0f172a\"/>\n"
        );

        // Draw FK relationship curves underneath cards
        for edge in &self.edges {
            let Some(&(fx0, fy0, fw, fh)) = rects.get(edge.from_table.as_str()) else {
                continue;
            };
            let Some(&(tx0, ty0, tw, th)) = rects.get(edge.to_table.as_str()) else {
                continue;
            };
            let fx = fx0 + off_x;
            let fy = fy0 + off_y;
            let tx = tx0 + off_x;
            let ty = ty0 + off_y;

            let (start_x, end_x, ctrl_dx) = if fx + fw < tx {
                (fx + fw, tx, ((tx - (fx + fw)) * 0.5).max(30.0))
            } else if tx + tw < fx {
                (fx, tx + tw, -((fx - (tx + tw)) * 0.5).max(30.0))
            } else {
                (fx + fw, tx + tw, 48.0)
            };
            let start_y = fy + fh * 0.45;
            let end_y = ty + th * 0.35;

            svg.push_str(&format!(
                "<path d=\"M {start_x:.1} {start_y:.1} C {:.1} {start_y:.1}, {:.1} {end_y:.1}, {end_x:.1} {end_y:.1}\" fill=\"none\" stroke=\"#64748b\" stroke-width=\"1.6\"/>\n\
                 <circle cx=\"{end_x:.1}\" cy=\"{end_y:.1}\" r=\"3.5\" fill=\"#3b82f6\"/>\n",
                start_x + ctrl_dx,
                end_x - ctrl_dx
            ));
        }

        // Draw table cards
        for st in &self.structures {
            let Some(&(x0, y0, w, h)) = rects.get(st.object_name.as_str()) else {
                continue;
            };
            let x = x0 + off_x;
            let y = y0 + off_y;
            let expanded = self.expanded_tables.contains(&st.object_name);
            let show_all = expanded || st.columns.len() <= COLLAPSED_COL_LIMIT;
            let visible_count = if show_all {
                st.columns.len()
            } else {
                COLLAPSED_COL_LIMIT
            };
            let fk_cols: HashSet<&str> = st
                .foreign_keys
                .iter()
                .map(|f| f.column_name.as_str())
                .collect();

            svg.push_str(&format!(
                "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"6\" fill=\"#1e293b\" stroke=\"#334155\" stroke-width=\"1.2\"/>\n\
                 <rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"32\" rx=\"6\" fill=\"#273549\"/>\n\
                 <line x1=\"{x:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#334155\" stroke-width=\"1\"/>\n\
                 <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"DejaVu Sans, Liberation Sans, sans-serif\" font-size=\"12\" font-weight=\"bold\" fill=\"#f8fafc\">{}</text>\n\
                 <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\" font-family=\"DejaVu Sans, Liberation Sans, sans-serif\" font-size=\"11\" fill=\"#94a3b8\">{}</text>\n",
                y + 32.0,
                x + w,
                y + 32.0,
                x + 10.0,
                y + 20.0,
                xml_escape(&truncate_svg_label(&st.object_name, 26)),
                x + w - 10.0,
                y + 20.0,
                st.columns.len()
            ));

            for (c_idx, col) in st.columns.iter().take(visible_count).enumerate() {
                let row_y = y + 38.0 + c_idx as f32 * 21.0 + 14.0;
                let is_fk = fk_cols.contains(col.name.as_str());
                let (badge, badge_color) = if col.is_primary_key {
                    ("PK", "#f59e0b")
                } else if is_fk {
                    ("FK", "#3b82f6")
                } else {
                    ("·", "#64748b")
                };
                let short_ty = col.data_type.split('(').next().unwrap_or(&col.data_type);
                svg.push_str(&format!(
                    "<text x=\"{:.1}\" y=\"{row_y:.1}\" font-family=\"DejaVu Sans Mono, Liberation Mono, monospace\" font-size=\"10.5\" font-weight=\"bold\" fill=\"{badge_color}\">{badge}</text>\n\
                     <text x=\"{:.1}\" y=\"{row_y:.1}\" font-family=\"DejaVu Sans Mono, Liberation Mono, monospace\" font-size=\"11\" fill=\"#e2e8f0\">{}</text>\n\
                     <text x=\"{:.1}\" y=\"{row_y:.1}\" text-anchor=\"end\" font-family=\"DejaVu Sans Mono, Liberation Mono, monospace\" font-size=\"10.5\" fill=\"#94a3b8\">{}</text>\n",
                    x + 10.0,
                    x + 32.0,
                    xml_escape(&truncate_svg_label(&col.name, 18)),
                    x + w - 10.0,
                    xml_escape(&truncate_svg_label(short_ty, 13))
                ));
            }

            if !show_all {
                let foot_y = y + 38.0 + visible_count as f32 * 21.0 + 14.0;
                svg.push_str(&format!(
                    "<text x=\"{:.1}\" y=\"{foot_y:.1}\" font-family=\"DejaVu Sans, Liberation Sans, sans-serif\" font-size=\"10.5\" fill=\"#94a3b8\">+ {} more columns</text>\n",
                    x + 10.0,
                    st.columns.len() - COLLAPSED_COL_LIMIT
                ));
            }
        }

        svg.push_str("</svg>\n");
        svg
    }

    pub fn export_png_bytes(&self) -> anyhow::Result<Vec<u8>> {
        let svg = self.to_svg();
        let mut opt = resvg::usvg::Options::default();
        opt.fontdb_mut().load_system_fonts();
        let tree = resvg::usvg::Tree::from_str(&svg, &opt)
            .context("Failed to parse generated ER diagram SVG")?;
        let size = tree.size().to_int_size();
        let scale = 2.0_f32;
        let w = ((size.width() as f32) * scale).ceil().max(1.0) as u32;
        let h = ((size.height() as f32) * scale).ceil().max(1.0) as u32;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)
            .ok_or_else(|| anyhow::anyhow!("Failed to allocate PNG canvas ({w}x{h})"))?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        pixmap.encode_png().context("Failed to encode PNG bytes")
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn truncate_svg_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars > 1 {
        let prefix: String = s.chars().take(max_chars - 1).collect();
        format!("{prefix}…")
    } else {
        "…".to_string()
    }
}

fn node_height(st: &TableStructure, expanded: bool) -> f32 {
    let expandable = st.columns.len() > COLLAPSED_COL_LIMIT;
    let visible_cols = if expanded || !expandable {
        st.columns.len()
    } else {
        COLLAPSED_COL_LIMIT
    };
    let footer_h = if expandable { 22.0 } else { 0.0 };
    36.0 + visible_cols as f32 * 21.0 + footer_h + 14.0
}

pub fn render_er_diagram<FAction>(
    state: &ErDiagramState,
    on_action: FAction,
    cx: &App,
) -> AnyElement
where
    FAction: Fn(ErAction, &mut gpui_kit::Window, &mut App) + Clone + 'static,
{
    let theme = cx.theme().clone();
    let mono_font = theme.mono_font_family.clone();
    let mono_size = mono_text_size(&theme);

    if state.loading {
        return div()
            .flex_1()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(empty_state(
                AssetIcon::RefreshCw,
                "Building ER Diagram...",
                "Inspecting tables, columns, and foreign-key relationships.",
                cx,
            ))
            .into_any_element();
    }

    if let Some(err) = &state.error {
        return div()
            .flex_1()
            .p_6()
            .child(empty_state(
                AssetIcon::CircleAlert,
                "ER Diagram Error",
                err.clone(),
                cx,
            ))
            .into_any_element();
    }

    if state.structures.is_empty() {
        return div()
            .flex_1()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(empty_state(
                AssetIcon::LayoutDashboard,
                "No Schema Loaded",
                "Click Refresh to inspect tables and foreign keys.",
                cx,
            ))
            .into_any_element();
    }

    let zoom = state.zoom.clamp(0.5, 1.8);
    let card_w = CARD_WIDTH * zoom;
    let mut max_x = 900.0_f32;
    let mut max_y = 600.0_f32;

    let mut nodes = Vec::with_capacity(state.structures.len());
    for st in &state.structures {
        let (bx, by) = state
            .positions
            .get(&st.object_name)
            .copied()
            .unwrap_or((32.0, 32.0));
        let x = bx * zoom + state.pan_x;
        let y = by * zoom + state.pan_y;
        let expanded = state.is_expanded(&st.object_name);
        let h = node_height(st, expanded) * zoom;
        if x + card_w + 80.0 > max_x {
            max_x = x + card_w + 80.0;
        }
        if y + h + 80.0 > max_y {
            max_y = y + h + 80.0;
        }
        nodes.push((st, x, y, h, expanded));
    }

    let node_rects: HashMap<String, (f32, f32, f32, f32)> = nodes
        .iter()
        .map(|(st, x, y, h, _)| (st.object_name.clone(), (*x, *y, card_w, *h)))
        .collect();

    let selected = state.selected_table.clone();
    let mut highlighted_tables: HashSet<String> = HashSet::new();
    if let Some(sel) = &selected {
        highlighted_tables.insert(sel.clone());
        for edge in &state.edges {
            if &edge.from_table == sel {
                highlighted_tables.insert(edge.to_table.clone());
            } else if &edge.to_table == sel {
                highlighted_tables.insert(edge.from_table.clone());
            }
        }
    }

    let edges_for_canvas = state.edges.clone();
    let selected_for_canvas = selected.clone();
    let edge_color = theme.muted_foreground.opacity(0.6);
    let active_edge_color = theme.primary;
    let mermaid_txt = state.to_mermaid();

    let act_z_out = on_action.clone();
    let act_z_in = on_action.clone();
    let act_z_reset = on_action.clone();
    let act_layout = on_action.clone();
    let act_expand_all = on_action.clone();
    let act_exp_png = on_action.clone();
    let act_exp_md = on_action.clone();
    let act_copy_mermaid = on_action.clone();
    let act_reload = on_action.clone();
    let act_bg = on_action.clone();
    let act_move = on_action.clone();
    let act_up = on_action.clone();

    let has_expandable = state.has_expandable_tables();
    let all_expanded = state.all_expanded();

    v_flex()
        .flex_1()
        .size_full()
        .min_w_0()
        .overflow_hidden()
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                // Row 1: Schema summary & fixed-height selection bar (no layout shift on select/deselect)
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .h(px(36.))
                        .px_4()
                        .gap_3()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme.border.opacity(0.6))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(shadcn_badge(
                                    format!("{} Tables", state.structures.len()),
                                    BadgeTone::Neutral,
                                    cx,
                                ))
                                .child(shadcn_badge(
                                    format!("{} Foreign Keys", state.edges.len()),
                                    BadgeTone::Custom(theme.primary),
                                    cx,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Drag tables to arrange · Click table to expand columns"),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_2()
                                .items_center()
                                .map(|bar| {
                                    if let Some(sel) = selected.clone() {
                                        let act_open = on_action.clone();
                                        let sel_open = sel.clone();
                                        bar.child(shadcn_badge(
                                            format!("Selected: {sel}"),
                                            BadgeTone::Success,
                                            cx,
                                        ))
                                        .child(
                                            btn_outline("er-open-selected", "Open Data")
                                                .xs()
                                                .on_click(move |_, window, cx| {
                                                    act_open(
                                                        ErAction::OpenTableData(sel_open.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                        )
                                    } else {
                                        bar.child(shadcn_badge(
                                            "No table selected",
                                            BadgeTone::Neutral,
                                            cx,
                                        ))
                                    }
                                }),
                        ),
                )
                // Row 2: Canvas & Export controls
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .h(px(36.))
                        .px_4()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .child(
                                    btn_outline("er-zoom-out", "-")
                                        .xs()
                                        .on_click(move |_, window, cx| {
                                            act_z_out(
                                                ErAction::SetZoom((zoom - 0.15).max(0.5)),
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{:.0}%", zoom * 100.0)),
                                )
                                .child(
                                    btn_outline("er-zoom-in", "+")
                                        .xs()
                                        .on_click(move |_, window, cx| {
                                            act_z_in(
                                                ErAction::SetZoom((zoom + 0.15).min(1.8)),
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                                .child(
                                    btn_outline("er-zoom-reset", "100%")
                                        .xs()
                                        .on_click(move |_, window, cx| {
                                            act_z_reset(ErAction::SetZoom(1.0), window, cx);
                                        }),
                                )
                                .child(
                                    btn_outline("er-reset-layout", "Auto Layout")
                                        .xs()
                                        .on_click(move |_, window, cx| {
                                            act_layout(ErAction::ResetLayout, window, cx);
                                        }),
                                )
                                .when(has_expandable, |this| {
                                    this.child(
                                        btn_outline(
                                            "er-toggle-expand-all",
                                            if all_expanded {
                                                "Collapse All"
                                            } else {
                                                "Expand All"
                                            },
                                        )
                                        .xs()
                                        .on_click(move |_, window, cx| {
                                            act_expand_all(ErAction::ToggleExpandAll, window, cx);
                                        }),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .child(
                                    btn_outline("er-export-png", "Export PNG")
                                        .xs()
                                        .icon(AssetIcon::ExternalLink)
                                        .on_click(move |_, window, cx| {
                                            act_exp_png(ErAction::ExportPng, window, cx);
                                        }),
                                )
                                .child(
                                    btn_outline("er-export-md", "Export .md")
                                        .xs()
                                        .icon(AssetIcon::ExternalLink)
                                        .on_click(move |_, window, cx| {
                                            act_exp_md(ErAction::ExportMarkdown, window, cx);
                                        }),
                                )
                                .child(
                                    btn_outline("er-copy-mermaid", "Copy Mermaid")
                                        .xs()
                                        .icon(AssetIcon::Copy)
                                        .on_click(move |_, window, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                mermaid_txt.clone(),
                                            ));
                                            act_copy_mermaid(ErAction::CopyMermaid, window, cx);
                                        }),
                                )
                                .child(
                                    btn_outline("er-reload", "Refresh")
                                        .xs()
                                        .icon(AssetIcon::RefreshCw)
                                        .on_click(move |_, window, cx| {
                                            act_reload(ErAction::Reload, window, cx);
                                        }),
                                ),
                        ),
                ),
        )
        .when_some(state.status_message.clone(), |this, (ok, msg)| {
            this.child(
                div()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.sidebar)
                    .child(crate::ui::components::status_banner(ok, msg, cx)),
            )
        })
        .child(
            div()
                .id("er-scroll-viewport")
                .flex_1()
                .overflow_scroll()
                .bg(theme.background)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    act_bg(ErAction::SelectTable(None), window, cx);
                })
                .on_mouse_move(move |ev, window, cx| {
                    if ev.dragging() {
                        act_move(
                            ErAction::DragMove {
                                mouse_x: f32::from(ev.position.x),
                                mouse_y: f32::from(ev.position.y),
                            },
                            window,
                            cx,
                        );
                    }
                })
                .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                    act_up(ErAction::EndDrag, window, cx);
                })
                .child(
                    div()
                        .relative()
                        .w(px(max_x))
                        .h(px(max_y))
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| {
                                    let ox = f32::from(bounds.origin.x);
                                    let oy = f32::from(bounds.origin.y);
                                    for edge in &edges_for_canvas {
                                        let Some(&(fx, fy, fw, fh)) =
                                            node_rects.get(&edge.from_table)
                                        else {
                                            continue;
                                        };
                                        let Some(&(tx, ty, tw, th)) =
                                            node_rects.get(&edge.to_table)
                                        else {
                                            continue;
                                        };
                                        let is_active = selected_for_canvas.as_ref().is_some_and(
                                            |s| s == &edge.from_table || s == &edge.to_table,
                                        );
                                        let color = if is_active {
                                            active_edge_color
                                        } else {
                                            edge_color
                                        };

                                        let (start_x, end_x, ctrl_dx) = if fx + fw < tx {
                                            (fx + fw, tx, ((tx - (fx + fw)) * 0.5).max(30.0))
                                        } else if tx + tw < fx {
                                            (fx, tx + tw, -((fx - (tx + tw)) * 0.5).max(30.0))
                                        } else {
                                            (fx + fw, tx + tw, 48.0)
                                        };
                                        let start_y = fy + fh * 0.45;
                                        let end_y = ty + th * 0.35;

                                        let p0 = point(px(ox + start_x), px(oy + start_y));
                                        let p1 = point(px(ox + end_x), px(oy + end_y));
                                        let c0 =
                                            point(px(ox + start_x + ctrl_dx), px(oy + start_y));
                                        let c1 = point(px(ox + end_x - ctrl_dx), px(oy + end_y));

                                        let mut pb = PathBuilder::stroke(px(if is_active {
                                            2.4
                                        } else {
                                            1.5
                                        }));
                                        pb.move_to(p0);
                                        pb.cubic_bezier_to(p1, c0, c1);
                                        if let Ok(path) = pb.build() {
                                            window.paint_path(path, color);
                                        }

                                        let mut dot = PathBuilder::fill();
                                        let r = px(3.5);
                                        dot.add_polygon(
                                            &[
                                                point(p1.x - r, p1.y),
                                                point(p1.x, p1.y - r),
                                                point(p1.x + r, p1.y),
                                                point(p1.x, p1.y + r),
                                            ],
                                            true,
                                        );
                                        if let Ok(path) = dot.build() {
                                            window.paint_path(path, color);
                                        }
                                    }
                                },
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .children(nodes.into_iter().enumerate().map(
                            |(idx, (st, x, y, _h, expanded))| {
                                let is_sel = selected.as_ref() == Some(&st.object_name);
                                let is_related = highlighted_tables.contains(&st.object_name);
                                let tbl_drag = st.object_name.clone();
                                let act_drag = on_action.clone();
                                let expandable = st.columns.len() > COLLAPSED_COL_LIMIT;
                                let visible_limit = if expanded || !expandable {
                                    st.columns.len()
                                } else {
                                    COLLAPSED_COL_LIMIT
                                };
                                let fk_cols: HashSet<&str> = st
                                    .foreign_keys
                                    .iter()
                                    .map(|f| f.column_name.as_str())
                                    .collect();

                                v_flex()
                                    .id(("er-node", idx))
                                    .absolute()
                                    .left(px(x))
                                    .top(px(y))
                                    .w(px(card_w))
                                    .rounded(px(6.))
                                    .bg(theme.sidebar)
                                    .border_1()
                                    .border_color(if is_sel {
                                        theme.primary
                                    } else if is_related {
                                        theme.primary.opacity(0.55)
                                    } else {
                                        theme.border
                                    })
                                    .shadow_sm()
                                    .cursor_grab()
                                    .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                                        cx.stop_propagation();
                                        act_drag(
                                            ErAction::StartDrag {
                                                table: tbl_drag.clone(),
                                                mouse_x: f32::from(ev.position.x),
                                                mouse_y: f32::from(ev.position.y),
                                            },
                                            window,
                                            cx,
                                        );
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .px_2p5()
                                            .py_1p5()
                                            .gap_1p5()
                                            .items_center()
                                            .justify_between()
                                            .border_b_1()
                                            .border_color(theme.border)
                                            .bg(if is_sel {
                                                theme.primary.opacity(0.18)
                                            } else {
                                                theme.table_head
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .truncate()
                                                    .child(st.object_name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(if expandable {
                                                        format!(
                                                            "{} {}",
                                                            st.columns.len(),
                                                            if expanded { "▾" } else { "▸" }
                                                        )
                                                    } else {
                                                        format!("{}", st.columns.len())
                                                    }),
                                            ),
                                    )
                                    .child(
                                        v_flex()
                                            .p_1p5()
                                            .gap_0p5()
                                            .children(st.columns.iter().take(visible_limit).map(
                                                |col| {
                                                    let is_fk = fk_cols.contains(col.name.as_str());
                                                    let key_badge: SharedString =
                                                        if col.is_primary_key {
                                                            "PK".into()
                                                        } else if is_fk {
                                                            "FK".into()
                                                        } else {
                                                            "·".into()
                                                        };
                                                    h_flex()
                                                        .w_full()
                                                        .min_w_0()
                                                        .px_1p5()
                                                        .py(px(1.))
                                                        .gap_1p5()
                                                        .items_center()
                                                        .text_size(mono_size)
                                                        .font_family(mono_font.clone())
                                                        .child(
                                                            div()
                                                                .w(px(20.))
                                                                .flex_shrink_0()
                                                                .text_xs()
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::BOLD,
                                                                )
                                                                .text_color(if col.is_primary_key {
                                                                    gpui_kit::rgb(0xf59e0b).into()
                                                                } else if is_fk {
                                                                    theme.primary
                                                                } else {
                                                                    theme.muted_foreground
                                                                })
                                                                .child(key_badge),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .child(col.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .truncate()
                                                                .child(
                                                                    col.data_type
                                                                        .split('(')
                                                                        .next()
                                                                        .unwrap_or(&col.data_type)
                                                                        .to_string(),
                                                                ),
                                                        )
                                                },
                                            ))
                                            .when(expandable, |b| {
                                                b.child(
                                                    div()
                                                        .px_1p5()
                                                        .pt_0p5()
                                                        .text_xs()
                                                        .text_color(theme.primary)
                                                        .child(if expanded {
                                                            "Show fewer columns".to_string()
                                                        } else {
                                                            format!(
                                                                "+ {} more columns (click to expand)",
                                                                st.columns.len() - COLLAPSED_COL_LIMIT
                                                            )
                                                        }),
                                                )
                                            }),
                                    )
                            },
                        )),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ForeignKeyInfo, TableColumnInfo};

    fn make_table(name: &str, col_count: usize) -> TableStructure {
        let cols = (0..col_count)
            .map(|i| TableColumnInfo {
                name: format!("col_{i}"),
                data_type: "integer".into(),
                nullable: i > 0,
                default_value: None,
                is_primary_key: i == 0,
            })
            .collect();
        TableStructure {
            object_name: name.into(),
            columns: cols,
            indexes: vec![],
            foreign_keys: vec![],
        }
    }

    #[test]
    fn builds_er_layout_mermaid_markdown_and_png() {
        let users = make_table("users", 2);
        let mut orders = make_table("orders", 16);
        orders.foreign_keys.push(ForeignKeyInfo {
            constraint_name: "orders_user_id_fkey".into(),
            column_name: "col_1".into(),
            target_schema: Some("public".into()),
            target_table: "users".into(),
            target_column: "col_0".into(),
        });
        let below_orders = make_table("order_items", 3);

        let mut er = ErDiagramState::build_from_structures(vec![orders, users, below_orders]);
        assert_eq!(er.edges.len(), 1);
        assert_eq!(er.positions.len(), 3);

        // Place order_items directly below orders and verify expanding orders shifts order_items down
        er.positions.insert("orders".into(), (32.0, 32.0));
        er.positions.insert("order_items".into(), (32.0, 380.0));
        er.toggle_expand_table("orders");
        assert!(er.is_expanded("orders"));
        let shifted_y = er.positions["order_items"].1;
        assert!(shifted_y > 380.0, "expected order_items to shift down, got {shifted_y}");

        // Verify dragging moves the table position cleanly
        er.start_drag("users".into(), 100.0, 100.0);
        er.move_drag(180.0, 160.0);
        er.end_drag();
        assert_eq!(er.selected_table.as_deref(), Some("users"));
        assert!(er.positions["users"].0 > 100.0);

        // Verify Mermaid, Markdown, SVG, and PNG exports
        let mermaid = er.to_mermaid();
        assert!(mermaid.contains("erDiagram"));
        assert!(mermaid.contains("users ||--o{ orders : \"col_1\""));

        let md = er.to_markdown(Some("TestDB"));
        assert!(md.starts_with("# ER Diagram — TestDB"));
        assert!(md.contains("```mermaid\nerDiagram"));

        let png = er.export_png_bytes().unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
