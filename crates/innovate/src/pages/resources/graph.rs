//! Interactive layered topology graph drawn with Rune's canvas.

use innovate_core::aspire::{Condition, Resource};
use rune::{
    Color, Cursor, Drag, El, Key, LineCap, MagnifyEvent, Path, Phase, Shape, StrokeStyle, Tx, WheelEvent, canvas, canvas_with, col, el,
    icon, row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

use super::layout::{self, Camera, EdgeKind, GraphLayout, LayoutEdge, LayoutNode, fit_camera, zoom_at};
use super::{condition_label, resource_icon};
use crate::app::App;
use crate::icons;
use crate::theme::Tone;
use crate::ui::{Ui, widgets};

const FIT_MARGIN: f32 = 32.0;

pub fn view(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.resources;
    let layout = &page.graph_layout;

    if layout.nodes.is_empty() {
        return widgets::empty(k, &icons::GRAPH, "Nothing to graph", "Adjust the filters to show resources.", None);
    }

    // Estimate initial viewport from shell metrics until `on_layout` reports the exact size.
    let est_w = ui.room(app, page.open.is_some()).max(320.0);
    let est_h = 560.0;
    let view_size = if page.graph_viewport[0] > 0.0 && page.graph_viewport[1] > 0.0 { page.graph_viewport } else { [est_w, est_h] };

    let cam = if page.graph_auto_fit {
        fit_camera(layout.width, layout.height, view_size[0], view_size[1], FIT_MARGIN)
    } else {
        page.graph_camera
    };

    let grid_dot_color = k.c.border_weak.alpha(if k.dark { 0.7 } else { 0.9 });
    let grid_bg = canvas_with(move |[w, h], _| dot_grid_shape(w, h, cam, grid_dot_color))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden();

    let focus_idx = page.hovered.as_deref().or(page.open.as_deref()).and_then(|name| layout.nodes.iter().position(|n| n.id == name));

    let edge_shape = build_edges_shape(layout, focus_idx, k);
    let edges_canvas = canvas(edge_shape).absolute(0.0, 0.0).size(layout.width, layout.height).a11y_hidden();

    let mut world = el()
        .key("graph-world")
        .absolute(cam.pan_x, cam.pan_y)
        .size(layout.width, layout.height)
        .origin(0.0, 0.0)
        .scale(cam.zoom)
        .child(edges_canvas);

    for (idx, node) in layout.nodes.iter().enumerate() {
        if let Some(res) = app.aspire.resource(&node.id) {
            let selected = page.open.as_deref() == Some(node.id.as_str());
            let connected = focus_idx.is_none_or(|fi| fi == idx || is_adjacent(layout, fi, idx));
            world = world.child(node_card(node, res, selected, connected, k));
        }
    }

    let cursor = if page.graph_panning { Cursor::Grabbing } else { Cursor::Grab };
    let show_legend = view_size[0] >= 520.0;

    let mut stage = el()
        .key("resource-graph")
        .role("region")
        .label("Resource dependency graph")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(k.c.bg_deep)
        .clip_soft(0.0)
        .focusable(true)
        .cursor(cursor)
        .on_layout(|s: &mut App, rect: [f32; 4]| {
            let size = [rect[2], rect[3]];
            if (s.pages.resources.graph_viewport[0] - size[0]).abs() > 1.0 || (s.pages.resources.graph_viewport[1] - size[1]).abs() > 1.0 {
                s.pages.resources.graph_viewport = size;
                if s.pages.resources.graph_auto_fit {
                    s.pages.resources.graph_camera = fit_camera(
                        s.pages.resources.graph_layout.width,
                        s.pages.resources.graph_layout.height,
                        size[0],
                        size[1],
                        FIT_MARGIN,
                    );
                }
            }
        })
        .on_drag(|s: &mut App, d: &mut Drag, tx: &mut Tx| {
            let page = &mut s.pages.resources;
            match d.phase {
                Phase::Down => {
                    tx.focus("resource-graph", false);
                    if page.graph_auto_fit {
                        let vp = page.graph_viewport;
                        page.graph_camera = fit_camera(page.graph_layout.width, page.graph_layout.height, vp[0], vp[1], FIT_MARGIN);
                    }
                    d.set_data_xy([page.graph_camera.pan_x, page.graph_camera.pan_y]);
                    page.graph_panning = true;
                }
                Phase::Move => {
                    let [sx, sy] = d.data_xy();
                    page.graph_auto_fit = false;
                    page.graph_camera.pan_x = sx + d.dx;
                    page.graph_camera.pan_y = sy + d.dy;
                    tx.instant();
                }
                Phase::Up => {
                    page.graph_panning = false;
                    if d.cancelled() {
                        let [sx, sy] = d.data_xy();
                        page.graph_camera.pan_x = sx;
                        page.graph_camera.pan_y = sy;
                    }
                }
            }
        })
        .on_wheel(|s: &mut App, ev: WheelEvent, tx: &mut Tx| {
            let page = &mut s.pages.resources;
            if page.graph_auto_fit {
                let vp = page.graph_viewport;
                page.graph_camera = fit_camera(page.graph_layout.width, page.graph_layout.height, vp[0], vp[1], FIT_MARGIN);
                page.graph_auto_fit = false;
            }
            if ev.mods.ctrl || ev.mods.cmd || !ev.precise {
                let delta = (-ev.dy * 0.0025).clamp(-0.35, 0.35);
                let factor = (1.0 + delta).max(0.5);
                page.graph_camera = zoom_at(page.graph_camera, factor, [ev.x, ev.y]);
            } else {
                page.graph_camera.pan_x += ev.dx;
                page.graph_camera.pan_y += ev.dy;
            }
            tx.instant();
            true
        })
        .on_magnify(|s: &mut App, ev: MagnifyEvent, tx: &mut Tx| {
            let page = &mut s.pages.resources;
            if page.graph_auto_fit {
                let vp = page.graph_viewport;
                page.graph_camera = fit_camera(page.graph_layout.width, page.graph_layout.height, vp[0], vp[1], FIT_MARGIN);
                page.graph_auto_fit = false;
            }
            let factor = (1.0 + ev.delta).clamp(0.5, 2.0);
            page.graph_camera = zoom_at(page.graph_camera, factor, [ev.x, ev.y]);
            tx.instant();
            true
        })
        .on_key(|s: &mut App, ev, tx| match ev.key {
            Key::Text(ref ch) if ch == "+" || ch == "=" => {
                step_zoom(s, 1.25);
                tx.instant();
                true
            }
            Key::Text(ref ch) if ch == "-" => {
                step_zoom(s, 0.8);
                tx.instant();
                true
            }
            Key::Text(ref ch) if ch == "0" => {
                fit_now(s);
                tx.instant();
                true
            }
            _ => false,
        })
        .on_press(|s: &mut App| {
            if s.pages.resources.open.is_some() {
                s.pages.resources.open = None;
                s.changed();
            }
        })
        .child(grid_bg)
        .child(world);

    if show_legend {
        stage = stage.child(legend(k));
    }
    stage.child(controls_hud(cam, k))
}

fn is_adjacent(layout: &GraphLayout, focus: usize, idx: usize) -> bool {
    layout.edges.iter().any(|e| (e.from == focus && e.to == idx) || (e.to == focus && e.from == idx))
}

fn step_zoom(app: &mut App, factor: f32) {
    let page = &mut app.pages.resources;
    let vp = if page.graph_viewport[0] > 0.0 { page.graph_viewport } else { [800.0, 500.0] };
    if page.graph_auto_fit {
        page.graph_camera = fit_camera(page.graph_layout.width, page.graph_layout.height, vp[0], vp[1], FIT_MARGIN);
        page.graph_auto_fit = false;
    }
    page.graph_camera = zoom_at(page.graph_camera, factor, [vp[0] * 0.5, vp[1] * 0.5]);
}

pub fn fit_now(app: &mut App) {
    let page = &mut app.pages.resources;
    page.graph_auto_fit = true;
    let vp = page.graph_viewport;
    if vp[0] > 0.0 && vp[1] > 0.0 {
        page.graph_camera = fit_camera(page.graph_layout.width, page.graph_layout.height, vp[0], vp[1], FIT_MARGIN);
    }
}

fn reset_100(app: &mut App) {
    let page = &mut app.pages.resources;
    let vp = if page.graph_viewport[0] > 0.0 { page.graph_viewport } else { [800.0, 500.0] };
    page.graph_auto_fit = false;
    let pan_x = (vp[0] - page.graph_layout.width) * 0.5;
    let pan_y = (vp[1] - page.graph_layout.height) * 0.5;
    page.graph_camera = Camera { pan_x, pan_y, zoom: 1.0 };
}

fn dot_grid_shape(w: f32, h: f32, cam: Camera, color: Color) -> Shape {
    let step = (24.0 * cam.zoom).clamp(12.0, 48.0);
    let ox = cam.pan_x.rem_euclid(step);
    let oy = cam.pan_y.rem_euclid(step);
    let mut shape = Shape::new();
    let r = if cam.zoom < 0.55 { 1.0 } else { 1.25 };
    let mut y = oy;
    while y < h {
        let mut x = ox;
        while x < w {
            shape = shape.rounded_rect([x - r * 0.5, y - r * 0.5, r, r], r * 0.5, color);
            x += step;
        }
        y += step;
    }
    shape
}

fn build_edges_shape(layout: &GraphLayout, focus_idx: Option<usize>, k: &Kit) -> Shape {
    let mut shape = Shape::new();
    // Draw dimmed / normal edges first, then highlighted edges on top so focus paths pop.
    for pass in [false, true] {
        for edge in &layout.edges {
            let highlighted = focus_idx.is_some_and(|fi| edge.from == fi || edge.to == fi);
            if highlighted != pass {
                continue;
            }
            let (color, width) = if highlighted {
                (k.c.text_accent, 2.2)
            } else if focus_idx.is_some() {
                (k.c.border_base.alpha(0.4), 1.35)
            } else if edge.reversed {
                (k.c.warning.icon.alpha(0.85), 1.6)
            } else if edge.kind == EdgeKind::Parent {
                (k.c.text_muted.alpha(0.82), 1.5)
            } else {
                (k.c.icon_muted.alpha(if k.dark { 0.82 } else { 0.72 }), 1.6)
            };
            shape = draw_edge(shape, edge, color, width);
        }
    }
    shape
}

fn draw_edge(mut shape: Shape, edge: &LayoutEdge, color: Color, width: f32) -> Shape {
    if edge.points.len() < 2 {
        return shape;
    }
    // Pull the stroke slightly back from the arrowhead tip so the line doesn't poke past the point.
    let mut line_pts = edge.points.clone();
    if let Some(last) = line_pts.last_mut() {
        last[0] -= edge.tangent[0] * 5.0;
        last[1] -= edge.tangent[1] * 5.0;
    }

    if edge.kind == EdgeKind::Parent || edge.reversed {
        let dash = if edge.reversed { [6.0, 4.0] } else { [4.5, 4.0] };
        let style = StrokeStyle::new().with_cap(LineCap::Round).with_dash_array(dash);
        shape = shape.stroke_styled(line_pts, false, width, style, color);
    } else {
        shape = shape.stroke_with(line_pts, false, width, LineCap::Round, color);
    }

    // Source anchor dot.
    if let Some(&start) = edge.points.first() {
        let r = 2.5;
        shape = shape.rounded_rect([start[0] - r, start[1] - r, r * 2.0, r * 2.0], r, color);
    }

    // Crisp filled arrowhead oriented along `edge.tangent`.
    let [tx, ty] = edge.tangent;
    let [px, py] = [-ty, tx];
    let len = 8.5;
    let half_w = 4.2;
    let tip = edge.tip;
    let left = [tip[0] - tx * len + px * half_w, tip[1] - ty * len + py * half_w];
    let right = [tip[0] - tx * len - px * half_w, tip[1] - ty * len - py * half_w];
    let arrow = Path::new().move_to(tip).line_to(left).line_to(right).close();
    shape.fill_path(&arrow, color)
}

fn node_card(node: &LayoutNode, res: &Resource, selected: bool, connected: bool, k: &Kit) -> El {
    let condition = res.condition();
    let tone: Tone = condition.into();
    let accent = tone.colour(k);

    let border_color = if selected {
        k.c.border_focus
    } else if condition == Condition::Failed {
        k.c.danger.icon.alpha(0.65)
    } else if condition == Condition::Degraded {
        k.c.warning.icon.alpha(0.65)
    } else {
        k.c.border_base
    };
    let bg = if selected { k.c.layer_02 } else { k.c.bg_base };
    let state_ink = match condition {
        Condition::Failed => k.c.danger.fg,
        Condition::Degraded => k.c.warning.fg,
        Condition::Idle => k.c.text_muted,
        Condition::Healthy | Condition::Pending => k.c.text_muted,
    };

    let name_for_press = res.name.clone();
    let name_for_hover = res.name.clone();
    let stripe = el().w(4.0).h_full().fill(accent).a11y_hidden();

    let top_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .min_w(0.0)
        .child(icon(resource_icon(res), 13.0).color(k.c.icon_muted))
        .child(text(res.display_name.clone()).font(k.ty.ui_medium).color(k.c.text_base).truncate().grow(1.0).min_w(0.0))
        .child(widgets::dot(k, tone));

    let kind_short = short_kind(&res.kind);
    let bottom_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .min_w(0.0)
        .child(text(kind_short).font(k.ty.small).color(k.c.text_muted).truncate().grow(1.0).min_w(0.0))
        .child(text(condition_label(res)).font(k.ty.small_medium).color(state_ink).truncate());

    let content = col().grow(1.0).min_w(0.0).h_full().px(10.0).py(9.0).justify_between().child(top_row).child(bottom_row);

    let mut card = row()
        .key(format!("node-{}", res.name))
        .absolute(node.x, node.y)
        .size(node.w, node.h)
        .radius(k.radius.lg)
        .clip_rounded(k.radius.lg)
        .fill(bg)
        .hover_fill(k.c.layer_02)
        .border(if selected { 1.5 } else { 1.0 }, border_color)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(format!("{}, {}", res.display_name, condition_label(res)))
        .on_press(move |s: &mut App| {
            s.pages.resources.open = Some(name_for_press.clone());
            s.pages.resources.table.select(name_for_press.clone());
            s.changed();
        })
        .on_hover_change(move |s: &mut App, hovered, _| {
            if hovered {
                s.pages.resources.hovered = Some(name_for_hover.clone());
            } else if s.pages.resources.hovered.as_deref() == Some(name_for_hover.as_str()) {
                s.pages.resources.hovered = None;
            }
        })
        .child(stripe)
        .child(content);

    if !connected {
        card = card.opacity(0.45);
    }
    card
}

fn short_kind(kind: &str) -> String {
    kind.strip_suffix("Resource").unwrap_or(kind).to_owned()
}

fn controls_hud(cam: Camera, k: &Kit) -> El {
    let pct = format!("{}%", (cam.zoom * 100.0).round() as i32);
    row()
        .key("graph-controls")
        .pin(None, None, Some(14.0), Some(14.0))
        .px(6.0)
        .py(4.0)
        .gap(2.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_base)
        .child(widgets::icon_button(k, &icons::MINUS, "Zoom out", |s: &mut App, tx: &mut Tx| {
            step_zoom(s, 0.8);
            tx.instant();
        }))
        .child(
            Button::new(pct)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut App, tx: &mut Tx| {
                    reset_100(s);
                    tx.instant();
                })
                .build(k)
                .key("graph-zoom-reset"),
        )
        .child(widgets::icon_button(k, &icons::PLUS, "Zoom in", |s: &mut App, tx: &mut Tx| {
            step_zoom(s, 1.25);
            tx.instant();
        }))
        .child(el().w(1.0).h(14.0).mx(2.0).fill(k.c.border_weak))
        .child(
            Button::new("Fit")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .leading_with(|c| icon(&icons::FIT, 13.0).color(c))
                .on_press(|s: &mut App, tx: &mut Tx| {
                    fit_now(s);
                    tx.instant();
                })
                .build(k)
                .key("graph-fit"),
        )
}

fn legend(k: &Kit) -> El {
    let item = |tone: Tone, label: &str| {
        row().gap(5.0).center_y().child(widgets::dot(k, tone)).child(text(label).font(k.ty.small).color(k.c.text_muted))
    };
    row()
        .key("graph-legend")
        .pin(Some(14.0), None, None, Some(14.0))
        .px(10.0)
        .py(6.0)
        .gap(12.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_base)
        .child(item(Tone::Good, "Healthy"))
        .child(item(Tone::Bad, "Failed"))
        .child(item(Tone::Warn, "Degraded"))
        .child(item(Tone::Busy, "Pending"))
        .child(item(Tone::Idle, "Idle"))
}

pub fn build_layout_for_resources(resources: &[&Resource]) -> layout::GraphLayout {
    let ids: Vec<String> = resources.iter().map(|r| r.name.clone()).collect();
    let mut edges = Vec::new();
    for (from_idx, res) in resources.iter().enumerate() {
        for rel in &res.relationships {
            let kind = if rel.kind.eq_ignore_ascii_case("Parent") { EdgeKind::Parent } else { EdgeKind::Reference };
            if let Some(to_idx) = super::resolve_resource_index(resources, &rel.resource) {
                edges.push(layout::GraphEdgeInput { from: from_idx, to: to_idx, kind });
            }
        }
    }
    layout::layout_graph(&ids, &edges)
}
