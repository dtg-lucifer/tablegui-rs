use crate::models::TableStructure;
use crate::ui::components::{BadgeTone, btn_outline, empty_state, shadcn_badge};
use crate::ui::theme::mono_text_size;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClipboardItem, InteractiveElement as _, IntoElement, ParentElement as _,
    PathBuilder, SharedString, StatefulInteractiveElement as _, Styled as _, canvas, div, point,
    prelude::FluentBuilder as _, px,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct ErEdge {
    pub from_table: String,
    pub from_col: String,
    pub to_table: String,
}

#[derive(Debug, Clone, Default)]
pub struct ErDiagramState {
    pub loading: bool,
    pub error: Option<String>,
    pub structures: Vec<TableStructure>,
    pub positions: HashMap<String, (f32, f32)>,
    pub edges: Vec<ErEdge>,
    pub selected_table: Option<String>,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl ErDiagramState {
    pub fn build_from_structures(structures: Vec<TableStructure>) -> Self {
        let mut edges = Vec::new();
        let mut incoming: HashMap<String, usize> = HashMap::new();
        let mut outgoing: HashMap<String, Vec<String>> = HashMap::new();

        for st in &structures {
            incoming.entry(st.object_name.clone()).or_insert(0);
            for fk in &st.foreign_keys {
                edges.push(ErEdge {
                    from_table: st.object_name.clone(),
                    from_col: fk.column_name.clone(),
                    to_table: fk.target_table.clone(),
                });
                *incoming.entry(fk.target_table.clone()).or_insert(0) += 1;
                outgoing
                    .entry(st.object_name.clone())
                    .or_default()
                    .push(fk.target_table.clone());
            }
        }

        // Order root/referenced tables earlier so parent-child layout flows left-to-right in a clean grid
        let mut sorted = structures.clone();
        sorted.sort_by(|a, b| {
            let a_in = incoming.get(&a.object_name).copied().unwrap_or(0);
            let b_in = incoming.get(&b.object_name).copied().unwrap_or(0);
            b_in.cmp(&a_in).then(a.object_name.cmp(&b.object_name))
        });

        let card_w = 240.0_f32;
        let gap_x = 80.0_f32;
        let gap_y = 48.0_f32;
        let cols_per_row = (sorted.len() as f32).sqrt().ceil().max(2.0).min(4.0) as usize;

        let mut positions = HashMap::new();
        let mut cur_y = 32.0_f32;
        let mut row_max_h = 0.0_f32;

        for (i, st) in sorted.iter().enumerate() {
            let col = i % cols_per_row;
            if col == 0 && i > 0 {
                cur_y += row_max_h + gap_y;
                row_max_h = 0.0;
            }
            let x = 32.0 + col as f32 * (card_w + gap_x);
            let est_h = node_height(st);
            if est_h > row_max_h {
                row_max_h = est_h;
            }
            positions.insert(st.object_name.clone(), (x, cur_y));
        }

        Self {
            loading: false,
            error: None,
            structures: sorted,
            positions,
            edges,
            selected_table: None,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }

    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("erDiagram\n");
        for st in &self.structures {
            let safe_tbl = st.object_name.replace(' ', "_");
            out.push_str(&format!("  {safe_tbl} {{\n"));
            for col in &st.columns {
                let ty = col.data_type.split('(').next().unwrap_or("text").replace(' ', "_");
                let key_tag = if col.is_primary_key {
                    " PK"
                } else if st.foreign_keys.iter().any(|f| f.column_name == col.name) {
                    " FK"
                } else {
                    ""
                };
                out.push_str(&format!("    {ty} {}{key_tag}\n", col.name.replace(' ', "_")));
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
}

fn node_height(st: &TableStructure) -> f32 {
    let visible_cols = st.columns.len().min(12);
    38.0 + visible_cols as f32 * 22.0 + 14.0
}

pub fn render_er_diagram<FReload, FSelect, FOpenTable, FZoom>(
    state: &ErDiagramState,
    on_reload: FReload,
    on_select_table: FSelect,
    on_open_table: FOpenTable,
    on_zoom: FZoom,
    cx: &App,
) -> AnyElement
where
    FReload: Fn(&mut gpui_kit::Window, &mut App) + Clone + 'static,
    FSelect: Fn(Option<String>, &mut App) + Clone + 'static,
    FOpenTable: Fn(String, &mut gpui_kit::Window, &mut App) + Clone + 'static,
    FZoom: Fn(f32, &mut App) + Clone + 'static,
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
            .child(empty_state(AssetIcon::CircleAlert, "ER Diagram Error", err.clone(), cx))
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
                "Click Refresh Schema Graph to inspect tables and foreign keys.",
                cx,
            ))
            .into_any_element();
    }

    let zoom = state.zoom.clamp(0.5, 1.8);
    let card_w = 240.0 * zoom;
    let mut max_x = 900.0_f32;
    let mut max_y = 600.0_f32;

    let mut nodes = Vec::with_capacity(state.structures.len());
    for st in &state.structures {
        let (bx, by) = state.positions.get(&st.object_name).copied().unwrap_or((32.0, 32.0));
        let x = bx * zoom + state.pan_x;
        let y = by * zoom + state.pan_y;
        let h = node_height(st) * zoom;
        if x + card_w + 64.0 > max_x {
            max_x = x + card_w + 64.0;
        }
        if y + h + 64.0 > max_y {
            max_y = y + h + 64.0;
        }
        nodes.push((st, x, y, h));
    }

    let node_rects: HashMap<String, (f32, f32, f32, f32)> = nodes
        .iter()
        .map(|(st, x, y, h)| (st.object_name.clone(), (*x, *y, card_w, *h)))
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
    let on_z_minus = on_zoom.clone();
    let on_z_reset = on_zoom.clone();
    let on_z_plus = on_zoom;
    let on_bg_clear = on_select_table.clone();

    v_flex()
        .flex_1()
        .size_full()
        .overflow_hidden()
        .child(
            h_flex()
                .px_4()
                .py_2()
                .gap_2()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(
                    h_flex()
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
                        .when_some(selected.clone(), |b, sel| {
                            let on_open = on_open_table.clone();
                            let sel_open = sel.clone();
                            b.child(shadcn_badge(format!("Selected: {sel}"), BadgeTone::Success, cx))
                                .child(
                                    btn_outline("er-open-selected", "Open Data")
                                        .xs()
                                        .on_click(move |_, window, cx| {
                                            on_open(sel_open.clone(), window, cx);
                                        }),
                                )
                        }),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(
                            btn_outline("er-zoom-out", "-")
                                .xs()
                                .on_click(move |_, _, cx| on_z_minus((zoom - 0.15).max(0.5), cx)),
                        )
                        .child(
                            div()
                                .px_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{:.0}%", zoom * 100.0)),
                        )
                        .child(
                            btn_outline("er-zoom-in", "+")
                                .xs()
                                .on_click(move |_, _, cx| on_z_plus((zoom + 0.15).min(1.8), cx)),
                        )
                        .child(
                            btn_outline("er-zoom-reset", "Reset")
                                .xs()
                                .on_click(move |_, _, cx| on_z_reset(1.0, cx)),
                        )
                        .child(
                            btn_outline("er-copy-mermaid", "Copy Mermaid")
                                .xs()
                                .icon(AssetIcon::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        mermaid_txt.clone(),
                                    ));
                                }),
                        )
                        .child(
                            btn_outline("er-reload", "Refresh")
                                .xs()
                                .icon(AssetIcon::RefreshCw)
                                .on_click(move |_, window, cx| on_reload(window, cx)),
                        ),
                ),
        )
        .child(
            div()
                .id("er-scroll-viewport")
                .flex_1()
                .overflow_scroll()
                .bg(theme.background)
                .on_click(move |_, _, cx| on_bg_clear(None, cx))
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
                                        let Some(&(fx, fy, fw, fh)) = node_rects.get(&edge.from_table) else {
                                            continue;
                                        };
                                        let Some(&(tx, ty, tw, th)) = node_rects.get(&edge.to_table) else {
                                            continue;
                                        };
                                        let is_active = selected_for_canvas.as_ref().is_some_and(|s| {
                                            s == &edge.from_table || s == &edge.to_table
                                        });
                                        let color = if is_active {
                                            active_edge_color
                                        } else {
                                            edge_color
                                        };

                                        // Connect closest horizontal sides with a smooth cubic bezier curve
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
                                        let c0 = point(px(ox + start_x + ctrl_dx), px(oy + start_y));
                                        let c1 = point(px(ox + end_x - ctrl_dx), px(oy + end_y));

                                        let mut pb = PathBuilder::stroke(px(if is_active { 2.4 } else { 1.5 }));
                                        pb.move_to(p0);
                                        pb.cubic_bezier_to(p1, c0, c1);
                                        if let Ok(path) = pb.build() {
                                            window.paint_path(path, color);
                                        }

                                        // Target dot marker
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
                        .children(nodes.into_iter().enumerate().map(|(idx, (st, x, y, _h))| {
                            let is_sel = selected.as_ref() == Some(&st.object_name);
                            let is_related = highlighted_tables.contains(&st.object_name);
                            let tbl_click = st.object_name.clone();
                            let on_sel = on_select_table.clone();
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
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    on_sel(Some(tbl_click.clone()), cx);
                                })
                                .child(
                                    h_flex()
                                        .px_2p5()
                                        .py_1p5()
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
                                                .text_xs()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .truncate()
                                                .child(st.object_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(format!("{}", st.columns.len())),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .p_1p5()
                                        .gap_0p5()
                                        .children(st.columns.iter().take(12).map(|col| {
                                            let is_fk = fk_cols.contains(col.name.as_str());
                                            let key_badge: SharedString = if col.is_primary_key {
                                                "PK".into()
                                            } else if is_fk {
                                                "FK".into()
                                            } else {
                                                "·".into()
                                            };
                                            h_flex()
                                                .px_1p5()
                                                .py(px(1.))
                                                .gap_1p5()
                                                .items_center()
                                                .text_size(mono_size)
                                                .font_family(mono_font.clone())
                                                .child(
                                                    div()
                                                        .w(px(20.))
                                                        .text_xs()
                                                        .font_weight(gpui_kit::FontWeight::BOLD)
                                                        .text_color(if col.is_primary_key {
                                                            gpui_kit::rgb(0xf59e0b).into()
                                                        } else if is_fk {
                                                            theme.primary
                                                        } else {
                                                            theme.muted_foreground
                                                        })
                                                        .child(key_badge),
                                                )
                                                .child(div().flex_1().truncate().child(col.name.clone()))
                                                .child(
                                                    div()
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
                                        }))
                                        .when(st.columns.len() > 12, |b| {
                                            b.child(
                                                div()
                                                    .px_1p5()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!(
                                                        "+ {} more columns",
                                                        st.columns.len() - 12
                                                    )),
                                            )
                                        }),
                                )
                        })),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ForeignKeyInfo, TableColumnInfo};

    #[test]
    fn builds_er_layout_and_mermaid_export() {
        let users = TableStructure {
            object_name: "users".into(),
            columns: vec![TableColumnInfo {
                name: "id".into(),
                data_type: "integer".into(),
                nullable: false,
                default_value: None,
                is_primary_key: true,
            }],
            indexes: vec![],
            foreign_keys: vec![],
        };
        let orders = TableStructure {
            object_name: "orders".into(),
            columns: vec![
                TableColumnInfo {
                    name: "id".into(),
                    data_type: "integer".into(),
                    nullable: false,
                    default_value: None,
                    is_primary_key: true,
                },
                TableColumnInfo {
                    name: "user_id".into(),
                    data_type: "integer".into(),
                    nullable: false,
                    default_value: None,
                    is_primary_key: false,
                },
            ],
            indexes: vec![],
            foreign_keys: vec![ForeignKeyInfo {
                constraint_name: "orders_user_id_fkey".into(),
                column_name: "user_id".into(),
                target_schema: Some("public".into()),
                target_table: "users".into(),
                target_column: "id".into(),
            }],
        };

        let er = ErDiagramState::build_from_structures(vec![orders, users]);
        assert_eq!(er.edges.len(), 1);
        assert_eq!(er.positions.len(), 2);
        let mermaid = er.to_mermaid();
        assert!(mermaid.contains("erDiagram"));
        assert!(mermaid.contains("users ||--o{ orders : \"user_id\""));
    }
}
