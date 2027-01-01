use crate::models::CellValue;
use crate::ui::components::{BadgeTone, btn_outline, card_header, segmented_bar, segmented_tab, shadcn_badge, ui_card};
use crate::ui::theme::mono_text_size;
use base64::Engine as _;
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Hsla, Image, ImageFormat, InteractiveElement as _,
    IntoElement, ParentElement as _, PathBuilder, Point, StatefulInteractiveElement as _,
    Styled as _, canvas, div, img, point, prelude::FluentBuilder as _, px, rgb,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellViewerTab {
    JsonTree,
    HexDump,
    ImagePreview,
    GeometryGis,
    RawText,
}

impl CellViewerTab {
    pub const ALL: [CellViewerTab; 5] = [
        CellViewerTab::JsonTree,
        CellViewerTab::HexDump,
        CellViewerTab::ImagePreview,
        CellViewerTab::GeometryGis,
        CellViewerTab::RawText,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            CellViewerTab::JsonTree => "JSON Tree",
            CellViewerTab::HexDump => "Hex / Binary",
            CellViewerTab::ImagePreview => "Image",
            CellViewerTab::GeometryGis => "Geometry / GIS",
            CellViewerTab::RawText => "Raw",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedGeometry {
    Points(Vec<(f64, f64)>),
    LineStrings(Vec<Vec<(f64, f64)>>),
    Polygons(Vec<Vec<Vec<(f64, f64)>>>),
}

impl ParsedGeometry {
    pub fn kind_name(&self) -> &'static str {
        match self {
            ParsedGeometry::Points(v) if v.len() == 1 => "Point",
            ParsedGeometry::Points(_) => "MultiPoint",
            ParsedGeometry::LineStrings(v) if v.len() == 1 => "LineString",
            ParsedGeometry::LineStrings(_) => "MultiLineString",
            ParsedGeometry::Polygons(v) if v.len() == 1 => "Polygon",
            ParsedGeometry::Polygons(_) => "MultiPolygon",
        }
    }

    pub fn all_coords(&self) -> Vec<(f64, f64)> {
        match self {
            ParsedGeometry::Points(pts) => pts.clone(),
            ParsedGeometry::LineStrings(lines) => lines.iter().flatten().copied().collect(),
            ParsedGeometry::Polygons(polys) => {
                polys.iter().flatten().flatten().copied().collect()
            }
        }
    }

    pub fn bbox(&self) -> Option<(f64, f64, f64, f64)> {
        let coords = self.all_coords();
        let first = coords.first().copied()?;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.0, first.1, first.0, first.1);
        for (x, y) in coords {
            if x < min_x {
                min_x = x;
            }
            if x > max_x {
                max_x = x;
            }
            if y < min_y {
                min_y = y;
            }
            if y > max_y {
                max_y = y;
            }
        }
        Some((min_x, min_y, max_x, max_y))
    }
}

#[derive(Clone)]
pub struct RichCellViewerState {
    pub column_name: String,
    pub row_ix: usize,
    pub value: CellValue,
    pub active_tab: CellViewerTab,
    pub collapsed_json_paths: BTreeSet<String>,
    pub detected_image: Option<(ImageFormat, Arc<Image>, String)>,
    pub parsed_json: Option<Value>,
    pub parsed_geometry: Option<(String, ParsedGeometry)>,
}

impl RichCellViewerState {
    pub fn new(column_name: String, row_ix: usize, value: CellValue) -> Self {
        let raw_bytes = cell_raw_bytes(&value);
        let text = value.display();

        let detected_image = detect_image(&raw_bytes, &text);
        let parsed_json = parse_json_value(&value, &text);
        let parsed_geometry = parse_geometry(&text, parsed_json.as_ref());

        let active_tab = if detected_image.is_some() {
            CellViewerTab::ImagePreview
        } else if parsed_geometry.is_some() {
            CellViewerTab::GeometryGis
        } else if parsed_json.is_some() {
            CellViewerTab::JsonTree
        } else if matches!(value, CellValue::Bytes(_)) {
            CellViewerTab::HexDump
        } else {
            CellViewerTab::RawText
        };

        Self {
            column_name,
            row_ix,
            value,
            active_tab,
            collapsed_json_paths: BTreeSet::new(),
            detected_image,
            parsed_json,
            parsed_geometry,
        }
    }
}

fn cell_raw_bytes(val: &CellValue) -> Vec<u8> {
    match val {
        CellValue::Bytes(b) => b.clone(),
        CellValue::Null => Vec::new(),
        other => other.display().into_bytes(),
    }
}

fn parse_json_value(val: &CellValue, _text: &str) -> Option<Value> {
    match val {
        CellValue::Json(j) => serde_json::from_str(j).ok(),
        CellValue::Text(t) => {
            let s = t.trim();
            if (s.starts_with('{') && s.ends_with('}'))
                || (s.starts_with('[') && s.ends_with(']'))
            {
                serde_json::from_str(s).ok()
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn detect_image_format_from_bytes(bytes: &[u8]) -> Option<(ImageFormat, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some((ImageFormat::Png, "PNG"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some((ImageFormat::Jpeg, "JPEG"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some((ImageFormat::Gif, "GIF"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some((ImageFormat::Webp, "WebP"))
    } else if bytes
        .iter()
        .take(64)
        .copied()
        .collect::<Vec<_>>()
        .windows(4)
        .any(|w| w.eq_ignore_ascii_case(b"<svg"))
    {
        Some((ImageFormat::Svg, "SVG"))
    } else {
        None
    }
}

fn detect_image(raw_bytes: &[u8], text: &str) -> Option<(ImageFormat, Arc<Image>, String)> {
    if let Some((fmt, label)) = detect_image_format_from_bytes(raw_bytes) {
        let img = Arc::new(Image::from_bytes(fmt, raw_bytes.to_vec()));
        return Some((fmt, img, format!("{label} · {} bytes", raw_bytes.len())));
    }
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("data:image/") {
        if let Some((meta, b64)) = rest.split_once(";base64,") {
            if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                let fmt = match meta.to_ascii_lowercase().as_str() {
                    "png" => Some(ImageFormat::Png),
                    "jpeg" | "jpg" => Some(ImageFormat::Jpeg),
                    "webp" => Some(ImageFormat::Webp),
                    "gif" => Some(ImageFormat::Gif),
                    "svg+xml" | "svg" => Some(ImageFormat::Svg),
                    _ => detect_image_format_from_bytes(&decoded).map(|(f, _)| f),
                };
                if let Some(fmt) = fmt {
                    let len = decoded.len();
                    let img = Arc::new(Image::from_bytes(fmt, decoded));
                    return Some((fmt, img, format!("Data URI ({meta}) · {len} bytes")));
                }
            }
        }
    }
    if trimmed.len() >= 32 && trimmed.len() % 4 == 0 && !trimmed.contains(' ') {
        if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
            if let Some((fmt, label)) = detect_image_format_from_bytes(&decoded) {
                let len = decoded.len();
                let img = Arc::new(Image::from_bytes(fmt, decoded));
                return Some((fmt, img, format!("Base64 {label} · {len} bytes")));
            }
        }
    }
    None
}

pub fn parse_geometry(text: &str, json_val: Option<&Value>) -> Option<(String, ParsedGeometry)> {
    // 1. GeoJSON check
    if let Some(v) = json_val {
        if let Some(geom) = parse_geojson(v) {
            return Some(("GeoJSON".to_string(), geom));
        }
    }
    // 2. WKT / EWKT check
    let mut wkt = text.trim();
    if let Some((srid, rest)) = wkt.split_once(';') {
        if srid.to_ascii_uppercase().starts_with("SRID=") {
            wkt = rest.trim();
        }
    }
    if let Some(geom) = parse_wkt(wkt) {
        return Some(("WKT / GIS".to_string(), geom));
    }
    None
}

fn parse_geojson(v: &Value) -> Option<ParsedGeometry> {
    let ty = v.get("type")?.as_str()?;
    if ty == "Feature" {
        return parse_geojson(v.get("geometry")?);
    }
    if ty == "FeatureCollection" {
        let feats = v.get("features")?.as_array()?;
        for f in feats {
            if let Some(g) = parse_geojson(f) {
                return Some(g);
            }
        }
        return None;
    }
    let coords = v.get("coordinates")?;
    let to_pt = |a: &Value| -> Option<(f64, f64)> {
        let arr = a.as_array()?;
        Some((arr.first()?.as_f64()?, arr.get(1)?.as_f64()?))
    };
    let to_ring = |a: &Value| -> Option<Vec<(f64, f64)>> {
        let arr = a.as_array()?;
        Some(arr.iter().filter_map(to_pt).collect())
    };
    match ty {
        "Point" => Some(ParsedGeometry::Points(vec![to_pt(coords)?])),
        "MultiPoint" => Some(ParsedGeometry::Points(to_ring(coords)?)),
        "LineString" => Some(ParsedGeometry::LineStrings(vec![to_ring(coords)?])),
        "MultiLineString" => {
            let lines = coords
                .as_array()?
                .iter()
                .filter_map(to_ring)
                .collect();
            Some(ParsedGeometry::LineStrings(lines))
        }
        "Polygon" => {
            let rings = coords
                .as_array()?
                .iter()
                .filter_map(to_ring)
                .collect();
            Some(ParsedGeometry::Polygons(vec![rings]))
        }
        "MultiPolygon" => {
            let polys = coords
                .as_array()?
                .iter()
                .filter_map(|p| {
                    Some(
                        p.as_array()?
                            .iter()
                            .filter_map(to_ring)
                            .collect(),
                    )
                })
                .collect();
            Some(ParsedGeometry::Polygons(polys))
        }
        _ => None,
    }
}

fn parse_wkt_coord_list(s: &str) -> Vec<(f64, f64)> {
    s.split(',')
        .filter_map(|pair| {
            let mut nums = pair
                .replace(['(', ')'], " ")
                .split_whitespace()
                .filter_map(|n| n.parse::<f64>().ok())
                .collect::<Vec<_>>();
            if nums.len() >= 2 {
                Some((nums.remove(0), nums.remove(0)))
            } else {
                None
            }
        })
        .collect()
}

pub fn parse_wkt(raw: &str) -> Option<ParsedGeometry> {
    let trimmed = raw.trim();
    let open = trimmed.find('(')?;
    let close = trimmed.rfind(')')?;
    if close <= open {
        return None;
    }
    let kind = trimmed[..open].trim().to_ascii_uppercase();
    let inner = &trimmed[open + 1..close];

    if kind.starts_with("POINT") {
        let pts = parse_wkt_coord_list(inner);
        return (!pts.is_empty()).then_some(ParsedGeometry::Points(pts));
    }
    if kind.starts_with("MULTIPOINT") {
        let pts = parse_wkt_coord_list(inner);
        return (!pts.is_empty()).then_some(ParsedGeometry::Points(pts));
    }
    if kind.starts_with("LINESTRING") {
        let pts = parse_wkt_coord_list(inner);
        return (!pts.is_empty()).then_some(ParsedGeometry::LineStrings(vec![pts]));
    }
    if kind.starts_with("MULTILINESTRING") {
        let lines: Vec<Vec<(f64, f64)>> = inner
            .split("),")
            .map(parse_wkt_coord_list)
            .filter(|l| !l.is_empty())
            .collect();
        return (!lines.is_empty()).then_some(ParsedGeometry::LineStrings(lines));
    }
    if kind.starts_with("POLYGON") {
        let rings: Vec<Vec<(f64, f64)>> = inner
            .split("),")
            .map(parse_wkt_coord_list)
            .filter(|r| !r.is_empty())
            .collect();
        return (!rings.is_empty()).then_some(ParsedGeometry::Polygons(vec![rings]));
    }
    if kind.starts_with("MULTIPOLYGON") {
        let rings: Vec<Vec<(f64, f64)>> = inner
            .split("),")
            .map(parse_wkt_coord_list)
            .filter(|r| !r.is_empty())
            .collect();
        return (!rings.is_empty()).then_some(ParsedGeometry::Polygons(vec![rings]));
    }
    None
}

pub fn format_hex_dump(bytes: &[u8], max_bytes: usize) -> Vec<(String, String, String)> {
    let slice = &bytes[..bytes.len().min(max_bytes)];
    slice
        .chunks(16)
        .enumerate()
        .map(|(chunk_idx, chunk)| {
            let offset = format!("{:08X}", chunk_idx * 16);
            let mut hex_str = String::with_capacity(50);
            let mut ascii_str = String::with_capacity(16);
            for (i, b) in chunk.iter().enumerate() {
                if i == 8 {
                    hex_str.push(' ');
                }
                hex_str.push_str(&format!("{b:02X} "));
                let ch = if b.is_ascii_graphic() || *b == b' ' {
                    *b as char
                } else {
                    '.'
                };
                ascii_str.push(ch);
            }
            (offset, hex_str, ascii_str)
        })
        .collect()
}

pub fn render_rich_cell_viewer<FClose, FTab, FToggleJson>(
    viewer: &RichCellViewerState,
    on_close: FClose,
    on_select_tab: FTab,
    on_toggle_json_path: FToggleJson,
    cx: &App,
) -> AnyElement
where
    FClose: Fn(&mut gpui_kit::Window, &mut App) + Clone + 'static,
    FTab: Fn(CellViewerTab, &mut App) + Clone + 'static,
    FToggleJson: Fn(String, &mut App) + Clone + 'static,
{
    let theme = cx.theme().clone();
    let mono_font = theme.mono_font_family.clone();
    let mono_size = mono_text_size(&theme);
    let raw_display = viewer.value.display();
    let copy_val = raw_display.clone();

    let tabs = segmented_bar(cx).children(CellViewerTab::ALL.into_iter().map(|tab| {
        let on_tab = on_select_tab.clone();
        segmented_tab(
            format!("rich-tab-{}", tab.label()),
            tab.label(),
            viewer.active_tab == tab,
        )
        .on_click(move |_, _, cx| on_tab(tab, cx))
    }));

    let body: AnyElement = match viewer.active_tab {
        CellViewerTab::JsonTree => {
            if let Some(json) = &viewer.parsed_json {
                let mut rows = Vec::new();
                collect_json_tree_rows(
                    "$",
                    "root",
                    json,
                    0,
                    &viewer.collapsed_json_paths,
                    &mut rows,
                );
                v_flex()
                    .gap_1()
                    .children(rows.into_iter().enumerate().map(|(idx, row)| {
                        let indent = (row.depth * 16) as f32;
                        let path_toggle = row.path.clone();
                        let on_tog = on_toggle_json_path.clone();
                        h_flex()
                            .id(("json-tree-row", idx))
                            .pl(px(indent))
                            .py(px(2.))
                            .gap_1p5()
                            .items_center()
                            .rounded(px(3.))
                            .hover(|s| s.bg(theme.sidebar_accent.opacity(0.6)))
                            .when(row.expandable, |b| {
                                b.cursor_pointer().on_click(move |_, _, cx| {
                                    on_tog(path_toggle.clone(), cx);
                                })
                            })
                            .font_family(mono_font.clone())
                            .text_size(mono_size)
                            .child(
                                div()
                                    .w(px(14.))
                                    .text_color(theme.muted_foreground)
                                    .child(if row.expandable {
                                        if row.collapsed { "▶" } else { "▼" }
                                    } else {
                                        " "
                                    }),
                            )
                            .child(
                                div()
                                    .text_color(theme.primary)
                                    .child(format!("{}:", row.key)),
                            )
                            .child(
                                div()
                                    .text_color(row.value_color(theme.foreground, theme.muted_foreground))
                                    .child(row.value_preview),
                            )
                    }))
                    .into_any_element()
            } else {
                div()
                    .p_4()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Cell content is not valid JSON.")
                    .into_any_element()
            }
        }

        CellViewerTab::HexDump => {
            let bytes = cell_raw_bytes(&viewer.value);
            let rows = format_hex_dump(&bytes, 8192);
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .pb_2()
                        .child(format!(
                            "Showing {} of {} bytes (16 bytes/row)",
                            bytes.len().min(8192),
                            bytes.len()
                        )),
                )
                .children(rows.into_iter().map(|(offset, hex_col, ascii_col)| {
                    h_flex()
                        .gap_4()
                        .font_family(mono_font.clone())
                        .text_size(mono_size)
                        .child(div().text_color(theme.muted_foreground).child(offset))
                        .child(div().w(px(360.)).text_color(theme.foreground).child(hex_col))
                        .child(div().text_color(theme.primary).child(ascii_col))
                }))
                .into_any_element()
        }

        CellViewerTab::ImagePreview => {
            if let Some((_fmt, image, meta)) = &viewer.detected_image {
                v_flex()
                    .gap_3()
                    .items_center()
                    .child(shadcn_badge(meta.clone(), BadgeTone::Success, cx))
                    .child(
                        div()
                            .p_3()
                            .rounded(px(6.))
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .child(img(image.clone()).max_w(px(560.)).max_h(px(340.))),
                    )
                    .into_any_element()
            } else {
                div()
                    .p_4()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No PNG, JPEG, GIF, WebP, or SVG image signature detected in this cell.")
                    .into_any_element()
            }
        }

        CellViewerTab::GeometryGis => {
            if let Some((fmt_name, geom)) = &viewer.parsed_geometry {
                let bbox = geom.bbox().unwrap_or((0.0, 0.0, 1.0, 1.0));
                let geom_clone = geom.clone();
                let stroke_c = theme.primary;
                let fill_c = theme.primary.opacity(0.22);
                let grid_c = theme.border;
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(shadcn_badge(fmt_name.clone(), BadgeTone::Custom(theme.primary), cx))
                            .child(shadcn_badge(geom.kind_name(), BadgeTone::Neutral, cx))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "BBox: [{:.4}, {:.4}] → [{:.4}, {:.4}] · {} vertices",
                                        bbox.0,
                                        bbox.1,
                                        bbox.2,
                                        bbox.3,
                                        geom.all_coords().len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(280.))
                            .rounded(px(6.))
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        paint_geometry_canvas(
                                            bounds,
                                            &geom_clone,
                                            bbox,
                                            stroke_c,
                                            fill_c,
                                            grid_c,
                                            window,
                                        );
                                    },
                                )
                                .size_full(),
                            ),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded(px(4.))
                            .bg(theme.background)
                            .font_family(mono_font.clone())
                            .text_size(mono_size)
                            .child(raw_display.clone()),
                    )
                    .into_any_element()
            } else {
                div()
                    .p_4()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No WKT (POINT/LINESTRING/POLYGON) or GeoJSON geometry detected in this cell.")
                    .into_any_element()
            }
        }

        CellViewerTab::RawText => div()
            .p_3()
            .rounded(px(5.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .font_family(mono_font)
            .text_size(mono_size)
            .child(raw_display)
            .into_any_element(),
    };

    let on_close_bg = on_close.clone();
    let on_close_btn = on_close;

    div()
        .id("rich-cell-viewer-backdrop")
        .absolute()
        .inset_0()
        .bg(gpui_kit::black().opacity(0.55))
        .flex()
        .items_center()
        .justify_center()
        .on_click(move |_, window, cx| on_close_bg(window, cx))
        .child(
            ui_card(cx)
                .id("rich-cell-viewer-modal")
                .w(px(720.))
                .max_h(px(580.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(card_header(
                    format!("Cell Inspector — R{}: {}", viewer.row_ix + 1, viewer.column_name),
                    None,
                    Some(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                btn_outline("rich-viewer-copy", "Copy Raw")
                                    .xs()
                                    .icon(AssetIcon::Copy)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_val.clone(),
                                        ));
                                    }),
                            )
                            .child(
                                btn_outline("rich-viewer-close", "Close")
                                    .xs()
                                    .on_click(move |_, window, cx| on_close_btn(window, cx)),
                            )
                            .into_any_element(),
                    ),
                    cx,
                ))
                .child(
                    div()
                        .px_6()
                        .py_3()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(tabs),
                )
                .child(
                    div()
                        .flex_1()
                        .overflow_y_scrollbar()
                        .p_6()
                        .child(body),
                ),
        )
        .into_any_element()
}

struct JsonTreeRow {
    path: String,
    depth: usize,
    key: String,
    value_preview: String,
    expandable: bool,
    collapsed: bool,
    kind: JsonValueKind,
}

#[derive(Clone, Copy)]
enum JsonValueKind {
    Null,
    Bool,
    Number,
    String,
    Container,
}

impl JsonTreeRow {
    fn value_color(&self, fg: Hsla, muted: Hsla) -> Hsla {
        match self.kind {
            JsonValueKind::Null => muted,
            JsonValueKind::Bool => rgb(0xf59e0b).into(),
            JsonValueKind::Number => rgb(0x38bdf8).into(),
            JsonValueKind::String => rgb(0x4ade80).into(),
            JsonValueKind::Container => fg.opacity(0.75),
        }
    }
}

fn collect_json_tree_rows(
    path: &str,
    key: &str,
    val: &Value,
    depth: usize,
    collapsed_set: &BTreeSet<String>,
    out: &mut Vec<JsonTreeRow>,
) {
    let collapsed = collapsed_set.contains(path);
    match val {
        Value::Object(map) => {
            out.push(JsonTreeRow {
                path: path.to_string(),
                depth,
                key: key.to_string(),
                value_preview: if collapsed {
                    format!("{{... {} keys}}", map.len())
                } else {
                    format!("Object ({} keys)", map.len())
                },
                expandable: !map.is_empty(),
                collapsed,
                kind: JsonValueKind::Container,
            });
            if !collapsed {
                for (k, v) in map {
                    let child_path = format!("{path}.{k}");
                    collect_json_tree_rows(&child_path, k, v, depth + 1, collapsed_set, out);
                }
            }
        }
        Value::Array(arr) => {
            out.push(JsonTreeRow {
                path: path.to_string(),
                depth,
                key: key.to_string(),
                value_preview: if collapsed {
                    format!("[... {} items]", arr.len())
                } else {
                    format!("Array ({} items)", arr.len())
                },
                expandable: !arr.is_empty(),
                collapsed,
                kind: JsonValueKind::Container,
            });
            if !collapsed {
                for (i, v) in arr.iter().enumerate() {
                    let child_path = format!("{path}[{i}]");
                    collect_json_tree_rows(
                        &child_path,
                        &format!("[{i}]"),
                        v,
                        depth + 1,
                        collapsed_set,
                        out,
                    );
                }
            }
        }
        Value::Null => out.push(JsonTreeRow {
            path: path.to_string(),
            depth,
            key: key.to_string(),
            value_preview: "null".to_string(),
            expandable: false,
            collapsed: false,
            kind: JsonValueKind::Null,
        }),
        Value::Bool(b) => out.push(JsonTreeRow {
            path: path.to_string(),
            depth,
            key: key.to_string(),
            value_preview: b.to_string(),
            expandable: false,
            collapsed: false,
            kind: JsonValueKind::Bool,
        }),
        Value::Number(n) => out.push(JsonTreeRow {
            path: path.to_string(),
            depth,
            key: key.to_string(),
            value_preview: n.to_string(),
            expandable: false,
            collapsed: false,
            kind: JsonValueKind::Number,
        }),
        Value::String(s) => out.push(JsonTreeRow {
            path: path.to_string(),
            depth,
            key: key.to_string(),
            value_preview: format!("\"{s}\""),
            expandable: false,
            collapsed: false,
            kind: JsonValueKind::String,
        }),
    }
}

fn paint_geometry_canvas(
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    geom: &ParsedGeometry,
    bbox: (f64, f64, f64, f64),
    stroke_color: Hsla,
    fill_color: Hsla,
    grid_color: Hsla,
    window: &mut gpui_kit::Window,
) {
    let pad = 24.0_f32;
    let w = (f32::from(bounds.size.width) - pad * 2.0).max(10.0);
    let h = (f32::from(bounds.size.height) - pad * 2.0).max(10.0);
    let ox = f32::from(bounds.origin.x) + pad;
    let oy = f32::from(bounds.origin.y) + pad;

    let dx = (bbox.2 - bbox.0).abs().max(1e-6);
    let dy = (bbox.3 - bbox.1).abs().max(1e-6);
    let scale = (w as f64 / dx).min(h as f64 / dy);
    let x_extra = (w as f64 - dx * scale) * 0.5;
    let y_extra = (h as f64 - dy * scale) * 0.5;

    let map_pt = |x: f64, y: f64| -> Point<gpui_kit::Pixels> {
        let px_x = ox + ((x - bbox.0) * scale + x_extra) as f32;
        let px_y = oy + (h as f64 - ((y - bbox.1) * scale + y_extra)) as f32;
        point(px(px_x), px(px_y))
    };

    // Subtle crosshairs
    let mut grid = PathBuilder::stroke(px(1.0));
    grid.move_to(point(bounds.origin.x, bounds.origin.y + bounds.size.height * 0.5));
    grid.line_to(point(
        bounds.origin.x + bounds.size.width,
        bounds.origin.y + bounds.size.height * 0.5,
    ));
    grid.move_to(point(bounds.origin.x + bounds.size.width * 0.5, bounds.origin.y));
    grid.line_to(point(
        bounds.origin.x + bounds.size.width * 0.5,
        bounds.origin.y + bounds.size.height,
    ));
    if let Ok(path) = grid.build() {
        window.paint_path(path, grid_color.opacity(0.6));
    }

    match geom {
        ParsedGeometry::Points(pts) => {
            for (x, y) in pts {
                let p = map_pt(*x, *y);
                let r = px(5.0);
                let mut pb = PathBuilder::fill();
                pb.add_polygon(
                    &[
                        point(p.x - r, p.y),
                        point(p.x, p.y - r),
                        point(p.x + r, p.y),
                        point(p.x, p.y + r),
                    ],
                    true,
                );
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_color);
                }
            }
        }
        ParsedGeometry::LineStrings(lines) => {
            for line in lines {
                if line.len() < 2 {
                    continue;
                }
                let mut pb = PathBuilder::stroke(px(2.5));
                pb.move_to(map_pt(line[0].0, line[0].1));
                for (x, y) in &line[1..] {
                    pb.line_to(map_pt(*x, *y));
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_color);
                }
            }
        }
        ParsedGeometry::Polygons(polys) => {
            for rings in polys {
                for ring in rings {
                    if ring.len() < 3 {
                        continue;
                    }
                    let mapped: Vec<Point<gpui_kit::Pixels>> =
                        ring.iter().map(|(x, y)| map_pt(*x, *y)).collect();
                    let mut fill_pb = PathBuilder::fill();
                    fill_pb.add_polygon(&mapped, true);
                    if let Ok(path) = fill_pb.build() {
                        window.paint_path(path, fill_color);
                    }
                    let mut stroke_pb = PathBuilder::stroke(px(2.0));
                    stroke_pb.add_polygon(&mapped, true);
                    if let Ok(path) = stroke_pb.build() {
                        window.paint_path(path, stroke_color);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wkt_geojson_hex_and_image_signatures() {
        let (_, g1) = parse_geometry("POLYGON ((0 0, 10 0, 10 10, 0 10, 0 0))", None).unwrap();
        assert_eq!(g1.kind_name(), "Polygon");
        assert_eq!(g1.bbox(), Some((0.0, 0.0, 10.0, 10.0)));

        let gj = serde_json::json!({"type": "Point", "coordinates": [-122.4, 37.7]});
        let (_, g2) = parse_geometry("", Some(&gj)).unwrap();
        assert_eq!(g2.kind_name(), "Point");

        let dump = format_hex_dump(b"Hello\x00World", 64);
        assert_eq!(dump.len(), 1);
        assert!(dump[0].1.starts_with("48 65 6C 6C 6F 00"));
        assert_eq!(dump[0].2, "Hello.World");

        let png_sig = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        assert_eq!(
            detect_image_format_from_bytes(png_sig).map(|(_, l)| l),
            Some("PNG")
        );
    }
}
