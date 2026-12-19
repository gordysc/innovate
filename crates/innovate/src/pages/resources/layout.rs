//! Pure layered DAG layout for the resource topology graph.
//!
//! Uses a Sugiyama-style pipeline: DFS cycle breaking, longest-path layering with source
//! compaction, virtual waypoints for long edges, barycenter crossing minimisation with adjacent
//! swap polish, vertical alignment, and smooth cubic Bézier edge routing.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};

use rune_kit::natural_cmp;

pub const NODE_W: f32 = 196.0;
pub const NODE_H: f32 = 64.0;
pub const LAYER_GAP: f32 = 88.0;
pub const NODE_GAP: f32 = 22.0;
pub const PADDING: f32 = 48.0;
const DUMMY_H: f32 = 16.0;
pub const MIN_ZOOM: f32 = 0.2;
pub const MAX_ZOOM: f32 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EdgeKind {
    Reference,
    Parent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphEdgeInput {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutNode {
    pub id: String,
    pub index: usize,
    pub layer: usize,
    pub order: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutEdge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
    pub reversed: bool,
    pub self_loop: bool,
    /// Polyline points in world coordinates, ordered from `from` towards `to`.
    pub points: Vec<[f32; 2]>,
    /// Where the arrowhead tip meets the target node.
    pub tip: [f32; 2],
    /// Unit forward direction vector into `tip`.
    pub tangent: [f32; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphLayout {
    pub nodes: Vec<LayoutNode>,
    pub edges: Vec<LayoutEdge>,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self { pan_x: 0.0, pan_y: 0.0, zoom: 1.0 }
    }
}

/// Fits the layout neatly inside a viewport, never blowing tiny graphs up past 1.1x.
pub fn fit_camera(layout_w: f32, layout_h: f32, view_w: f32, view_h: f32, margin: f32) -> Camera {
    if layout_w <= 0.0 || layout_h <= 0.0 || view_w <= 0.0 || view_h <= 0.0 {
        return Camera::default();
    }
    let avail_w = (view_w - margin * 2.0).max(40.0);
    let avail_h = (view_h - margin * 2.0).max(40.0);
    let zoom = (avail_w / layout_w).min(avail_h / layout_h).clamp(MIN_ZOOM, 1.1);
    let pan_x = (view_w - layout_w * zoom) * 0.5;
    let pan_y = (view_h - layout_h * zoom) * 0.5;
    Camera { pan_x, pan_y, zoom }
}

/// Scales the camera around a viewport-space pivot point so what's under the cursor stays put.
pub fn zoom_at(cam: Camera, factor: f32, pivot: [f32; 2]) -> Camera {
    let next_zoom = (cam.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
    if (next_zoom - cam.zoom).abs() < f32::EPSILON {
        return cam;
    }
    let world_x = (pivot[0] - cam.pan_x) / cam.zoom;
    let world_y = (pivot[1] - cam.pan_y) / cam.zoom;
    Camera { pan_x: pivot[0] - world_x * next_zoom, pan_y: pivot[1] - world_y * next_zoom, zoom: next_zoom }
}

pub fn screen_to_world(cam: Camera, pt: [f32; 2]) -> [f32; 2] {
    [(pt[0] - cam.pan_x) / cam.zoom, (pt[1] - cam.pan_y) / cam.zoom]
}

pub fn hit_test_node(layout: &GraphLayout, world_pt: [f32; 2]) -> Option<&LayoutNode> {
    layout.nodes.iter().find(|n| world_pt[0] >= n.x && world_pt[0] <= n.x + n.w && world_pt[1] >= n.y && world_pt[1] <= n.y + n.h)
}

#[derive(Clone, Debug)]
struct CleanEdge {
    from: usize,
    to: usize,
    kind: EdgeKind,
    reversed: bool,
}

/// Computes a deterministic layered left-to-right layout for any directed graph, including cycles.
pub fn layout_graph(ids: &[String], raw_edges: &[GraphEdgeInput]) -> GraphLayout {
    let n = ids.len();
    if n == 0 {
        return GraphLayout::default();
    }

    // 1. Deduplicate edges and separate self-loops.
    let mut self_loops: Vec<GraphEdgeInput> = Vec::new();
    let mut seen_loops: HashSet<usize> = HashSet::new();
    let mut edge_map: HashMap<(usize, usize), EdgeKind> = HashMap::new();
    for e in raw_edges {
        if e.from >= n || e.to >= n {
            continue;
        }
        if e.from == e.to {
            if seen_loops.insert(e.from) {
                self_loops.push(e.clone());
            }
            continue;
        }
        edge_map
            .entry((e.from, e.to))
            .and_modify(|k| {
                if e.kind == EdgeKind::Reference {
                    *k = EdgeKind::Reference;
                }
            })
            .or_insert(e.kind);
    }

    let mut clean: Vec<CleanEdge> = edge_map.into_iter().map(|((from, to), kind)| CleanEdge { from, to, kind, reversed: false }).collect();
    clean.sort_by(|a, b| natural_cmp(&ids[a.from], &ids[b.from]).then_with(|| natural_cmp(&ids[a.to], &ids[b.to])));

    // 2. Break cycles via deterministic DFS so layering always sees a DAG.
    break_cycles(n, ids, &mut clean);

    // Build DAG adjacency (reversing back-edges temporarily for layering).
    let mut dag_out: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut dag_in: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut dag_pairs: HashSet<(usize, usize)> = HashSet::new();
    for e in &clean {
        let (u, v) = if e.reversed { (e.to, e.from) } else { (e.from, e.to) };
        if dag_pairs.insert((u, v)) {
            dag_out[u].push(v);
            dag_in[v].push(u);
        }
    }

    // 3. Longest-path layer assignment + source compaction.
    let layers_of = assign_layers(n, &dag_out, &dag_in);
    let num_layers = layers_of.iter().copied().max().unwrap_or(0) + 1;

    // 4. Insert virtual dummy nodes for edges spanning more than one layer.
    let mut total_nodes = n;
    let mut v_layer: Vec<usize> = layers_of.clone();
    // Each DAG edge expands to a chain of nodes `[u, d1, d2, ..., v]`.
    let mut edge_chains: Vec<(usize, Vec<usize>)> = Vec::with_capacity(clean.len());
    let mut step_out: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut step_in: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (ei, e) in clean.iter().enumerate() {
        let (u, v) = if e.reversed { (e.to, e.from) } else { (e.from, e.to) };
        let lu = layers_of[u];
        let lv = layers_of[v];
        if e.reversed {
            // Reversed back-edges arc around the outside so they don't need interior dummy lanes.
            edge_chains.push((ei, vec![u, v]));
            continue;
        }
        let mut chain = vec![u];
        if lv > lu + 1 {
            for layer in (lu + 1)..lv {
                let d = total_nodes;
                total_nodes += 1;
                v_layer.push(layer);
                step_out.push(Vec::new());
                step_in.push(Vec::new());
                chain.push(d);
            }
        }
        chain.push(v);
        for w in chain.windows(2) {
            step_out[w[0]].push(w[1]);
            step_in[w[1]].push(w[0]);
        }
        edge_chains.push((ei, chain));
    }

    // 5. Group nodes by layer and minimise crossings with barycenter sweeps + adjacent swaps.
    let mut by_layer: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (node, &l) in v_layer.iter().enumerate() {
        by_layer[l].push(node);
    }
    for layer_nodes in &mut by_layer {
        layer_nodes.sort_by(|&a, &b| match (a < n, b < n) {
            (true, true) => natural_cmp(&ids[a], &ids[b]),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => a.cmp(&b),
        });
    }
    minimise_crossings(&mut by_layer, &step_out, &step_in);

    // 6. Assign coordinates in world space, vertically centred and gently aligned.
    let (xs, ys, heights) = assign_coordinates(n, &by_layer, &step_out, &step_in);

    // Shift everything so top-left respects PADDING (leaving extra headroom if self-loops or back-edges exist).
    let has_back_edges = clean.iter().any(|e| e.reversed);
    let extra_top = if has_back_edges || !self_loops.is_empty() { 26.0 } else { 0.0 };
    let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let shift_y = if min_y.is_finite() { (PADDING + extra_top) - min_y } else { 0.0 };
    let ys: Vec<f32> = ys.into_iter().map(|y| y + shift_y).collect();

    let mut order_in_layer = vec![0usize; total_nodes];
    for layer_nodes in &by_layer {
        for (pos, &node) in layer_nodes.iter().enumerate() {
            order_in_layer[node] = pos;
        }
    }

    let nodes: Vec<LayoutNode> = (0..n)
        .map(|i| LayoutNode {
            id: ids[i].clone(),
            index: i,
            layer: layers_of[i],
            order: order_in_layer[i],
            x: xs[i],
            y: ys[i],
            w: NODE_W,
            h: NODE_H,
        })
        .collect();

    // 7. Compute smooth routed edges with separated port offsets.
    let edges = route_edges(n, &clean, &edge_chains, &self_loops, &xs, &ys, &heights, &nodes);

    // 8. Compute tight bounding box covering nodes and curved edge arcs.
    let mut max_x = nodes.iter().map(|node| node.x + node.w).fold(0.0_f32, f32::max);
    let mut max_y = nodes.iter().map(|node| node.y + node.h).fold(0.0_f32, f32::max);
    for edge in &edges {
        for &[px, py] in &edge.points {
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
    }

    GraphLayout { nodes, edges, width: max_x + PADDING, height: max_y + PADDING }
}

fn break_cycles(n: usize, ids: &[String], edges: &mut [CleanEdge]) {
    let mut in_deg = vec![0usize; n];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (idx, e) in edges.iter().enumerate() {
        adj[e.from].push(idx);
        in_deg[e.to] += 1;
    }

    // Visit zero-in-degree roots first so natural entry points keep forward orientation.
    let mut starts: Vec<usize> = (0..n).collect();
    starts.sort_by(|&a, &b| (in_deg[a] > 0).cmp(&(in_deg[b] > 0)).then_with(|| natural_cmp(&ids[a], &ids[b])));

    let mut state = vec![0u8; n]; // 0 = unvisited, 1 = active, 2 = done
    for start in starts {
        if state[start] != 0 {
            continue;
        }
        // Iterative DFS to avoid stack overflow on large chains.
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        state[start] = 1;
        while let Some((u, pos)) = stack.last_mut() {
            let u = *u;
            if *pos < adj[u].len() {
                let ei = adj[u][*pos];
                *pos += 1;
                let v = edges[ei].to;
                match state[v] {
                    0 => {
                        state[v] = 1;
                        stack.push((v, 0));
                    }
                    1 => {
                        edges[ei].reversed = true;
                    }
                    _ => {}
                }
            } else {
                state[u] = 2;
                stack.pop();
            }
        }
    }
}

fn assign_layers(n: usize, dag_out: &[Vec<usize>], dag_in: &[Vec<usize>]) -> Vec<usize> {
    let mut in_deg: Vec<usize> = dag_in.iter().map(Vec::len).collect();
    let mut queue: VecDeque<usize> = (0..n).filter(|&i| in_deg[i] == 0).collect();
    let mut topo = Vec::with_capacity(n);
    let mut layer = vec![0usize; n];

    while let Some(u) = queue.pop_front() {
        topo.push(u);
        for &v in &dag_out[u] {
            layer[v] = layer[v].max(layer[u] + 1);
            in_deg[v] -= 1;
            if in_deg[v] == 0 {
                queue.push_back(v);
            }
        }
    }

    // Pull root nodes closer to their earliest dependent so leaf-only callers don't span empty columns.
    for &u in topo.iter().rev() {
        if dag_in[u].is_empty()
            && !dag_out[u].is_empty()
            && let Some(min_child) = dag_out[u].iter().map(|&v| layer[v]).min()
        {
            layer[u] = min_child.saturating_sub(1);
        }
    }

    let min_layer = layer.iter().copied().min().unwrap_or(0);
    if min_layer > 0 {
        for l in &mut layer {
            *l -= min_layer;
        }
    }
    layer
}

fn minimise_crossings(by_layer: &mut [Vec<usize>], step_out: &[Vec<usize>], step_in: &[Vec<usize>]) {
    if by_layer.len() < 2 {
        return;
    }
    let total_nodes = step_out.len();
    let mut best = by_layer.to_vec();
    let mut best_crossings = count_all_crossings(by_layer, step_out, total_nodes);
    if best_crossings == 0 {
        return;
    }

    let mut pos = vec![0usize; total_nodes];
    for iter in 0..10 {
        if iter % 2 == 0 {
            for l in 1..by_layer.len() {
                index_layer(&by_layer[l - 1], &mut pos);
                sort_by_barycenter(&mut by_layer[l], step_in, &pos);
            }
        } else {
            for l in (0..by_layer.len() - 1).rev() {
                index_layer(&by_layer[l + 1], &mut pos);
                sort_by_barycenter(&mut by_layer[l], step_out, &pos);
            }
        }
        // Pairwise swap polish on each layer to escape barycenter local minima.
        for l in 0..by_layer.len() {
            let len = by_layer[l].len();
            if !(2..=14).contains(&len) {
                continue;
            }
            let mut improved = true;
            while improved {
                improved = false;
                for i in 0..len {
                    for j in (i + 1)..len {
                        let before = local_crossings(by_layer, l, step_out, total_nodes);
                        by_layer[l].swap(i, j);
                        let after = local_crossings(by_layer, l, step_out, total_nodes);
                        if after < before {
                            improved = true;
                        } else {
                            by_layer[l].swap(i, j);
                        }
                    }
                }
            }
        }
        let c = count_all_crossings(by_layer, step_out, total_nodes);
        if c < best_crossings {
            best_crossings = c;
            best = by_layer.to_vec();
            if best_crossings == 0 {
                break;
            }
        }
    }
    by_layer.clone_from_slice(&best);
}

fn index_layer(layer: &[usize], pos: &mut [usize]) {
    for (i, &node) in layer.iter().enumerate() {
        pos[node] = i;
    }
}

fn sort_by_barycenter(layer: &mut [usize], neighbors: &[Vec<usize>], prev_pos: &[usize]) {
    let mut scored: Vec<(usize, f32, usize)> = layer
        .iter()
        .enumerate()
        .map(|(old_idx, &node)| {
            let nbrs = &neighbors[node];
            let bc =
                if nbrs.is_empty() { old_idx as f32 } else { nbrs.iter().map(|&n| prev_pos[n] as f32).sum::<f32>() / nbrs.len() as f32 };
            (node, bc, old_idx)
        })
        .collect();
    scored.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
    for (slot, (node, _, _)) in layer.iter_mut().zip(scored) {
        *slot = node;
    }
}

fn local_crossings(by_layer: &[Vec<usize>], l: usize, step_out: &[Vec<usize>], total_nodes: usize) -> usize {
    let mut total = 0;
    if l > 0 {
        total += count_between(&by_layer[l - 1], &by_layer[l], step_out, total_nodes);
    }
    if l + 1 < by_layer.len() {
        total += count_between(&by_layer[l], &by_layer[l + 1], step_out, total_nodes);
    }
    total
}

fn count_all_crossings(by_layer: &[Vec<usize>], step_out: &[Vec<usize>], total_nodes: usize) -> usize {
    by_layer.windows(2).map(|pair| count_between(&pair[0], &pair[1], step_out, total_nodes)).sum()
}

fn count_between(left: &[usize], right: &[usize], step_out: &[Vec<usize>], total_nodes: usize) -> usize {
    let mut right_pos = vec![usize::MAX; total_nodes];
    for (i, &node) in right.iter().enumerate() {
        right_pos[node] = i;
    }
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for (li, &u) in left.iter().enumerate() {
        for &v in &step_out[u] {
            let ri = right_pos[v];
            if ri != usize::MAX {
                edges.push((li, ri));
            }
        }
    }
    let mut crossings = 0;
    for i in 0..edges.len() {
        for j in (i + 1)..edges.len() {
            let (l1, r1) = edges[i];
            let (l2, r2) = edges[j];
            if (l1 < l2 && r1 > r2) || (l1 > l2 && r1 < r2) {
                crossings += 1;
            }
        }
    }
    crossings
}

fn assign_coordinates(
    real_count: usize,
    by_layer: &[Vec<usize>],
    step_out: &[Vec<usize>],
    step_in: &[Vec<usize>],
) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let total = step_out.len();
    let heights: Vec<f32> = (0..total).map(|i| if i < real_count { NODE_H } else { DUMMY_H }).collect();
    let mut xs = vec![0.0_f32; total];
    let mut ys = vec![0.0_f32; total];

    let layer_heights: Vec<f32> = by_layer
        .iter()
        .map(
            |nodes| {
                if nodes.is_empty() { 0.0 } else { nodes.iter().map(|&i| heights[i]).sum::<f32>() + NODE_GAP * (nodes.len() - 1) as f32 }
            },
        )
        .collect();
    let max_h = layer_heights.iter().copied().fold(0.0_f32, f32::max);

    for (l, nodes) in by_layer.iter().enumerate() {
        let x = PADDING + l as f32 * (NODE_W + LAYER_GAP);
        let mut y = PADDING + (max_h - layer_heights[l]) * 0.5;
        for &node in nodes {
            xs[node] = x;
            ys[node] = y;
            y += heights[node] + NODE_GAP;
        }
    }

    // Gentle alignment passes so connected nodes sit horizontally level when space permits.
    for pass in 0..4 {
        let forward = pass % 2 == 0;
        let order: Vec<usize> = if forward { (1..by_layer.len()).collect() } else { (0..by_layer.len().saturating_sub(1)).rev().collect() };
        for l in order {
            let nodes = &by_layer[l];
            let mut desired: Vec<f32> = nodes
                .iter()
                .map(|&node| {
                    let nbrs = if forward { &step_in[node] } else { &step_out[node] };
                    if nbrs.is_empty() {
                        ys[node]
                    } else {
                        let mean_center = nbrs.iter().map(|&nb| ys[nb] + heights[nb] * 0.5).sum::<f32>() / nbrs.len() as f32;
                        mean_center - heights[node] * 0.5
                    }
                })
                .collect();
            // Enforce non-overlap top-to-bottom.
            for i in 1..nodes.len() {
                let floor = desired[i - 1] + heights[nodes[i - 1]] + NODE_GAP;
                if desired[i] < floor {
                    desired[i] = floor;
                }
            }
            // Gently re-center block if it drifted down too far.
            if let (Some(&first_old), Some(&last_old), Some(&first_new), Some(&last_new)) =
                (nodes.first().map(|&i| &ys[i]), nodes.last().map(|&i| &ys[i]), desired.first(), desired.last())
            {
                let old_mid = (first_old + last_old) * 0.5;
                let new_mid = (first_new + last_new) * 0.5;
                let nudge = (old_mid - new_mid) * 0.25;
                for y in &mut desired {
                    *y += nudge;
                }
            }
            for (&node, y) in nodes.iter().zip(desired) {
                ys[node] = y;
            }
        }
    }

    (xs, ys, heights)
}

#[allow(clippy::too_many_arguments)]
fn route_edges(
    real_count: usize,
    clean: &[CleanEdge],
    chains: &[(usize, Vec<usize>)],
    self_loops: &[GraphEdgeInput],
    xs: &[f32],
    ys: &[f32],
    heights: &[f32],
    nodes: &[LayoutNode],
) -> Vec<LayoutEdge> {
    // Separate attachment ports along each node's right (outgoing) and left (incoming) edges.
    let mut out_edges: Vec<Vec<usize>> = vec![Vec::new(); real_count];
    let mut in_edges: Vec<Vec<usize>> = vec![Vec::new(); real_count];
    for (ei, e) in clean.iter().enumerate() {
        if !e.reversed {
            out_edges[e.from].push(ei);
            in_edges[e.to].push(ei);
        }
    }
    for list in &mut out_edges {
        list.sort_by(|&a, &b| ys[clean[a].to].total_cmp(&ys[clean[b].to]));
    }
    for list in &mut in_edges {
        list.sort_by(|&a, &b| ys[clean[a].from].total_cmp(&ys[clean[b].from]));
    }

    let port_y = |node: usize, list: &[usize], ei: usize| -> f32 {
        let h = nodes[node].h;
        let base = nodes[node].y;
        let count = list.len();
        if count <= 1 {
            return base + h * 0.5;
        }
        let idx = list.iter().position(|&id| id == ei).unwrap_or(0);
        let spread = h * 0.48;
        let start = base + (h - spread) * 0.5;
        start + spread * (idx as f32 / (count - 1) as f32)
    };

    let top_clearance = nodes.iter().map(|n| n.y).fold(f32::INFINITY, f32::min).min(PADDING);
    let mut back_edge_rank = 0usize;
    let mut routed = Vec::with_capacity(clean.len() + self_loops.len());

    for (ei, chain) in chains {
        let e = &clean[*ei];
        if e.reversed {
            back_edge_rank += 1;
            let src = &nodes[e.from];
            let dst = &nodes[e.to];
            let start = [src.x + src.w * 0.5, src.y];
            let end = [dst.x + dst.w * 0.5, dst.y];
            let arch_y = (top_clearance - 18.0 - back_edge_rank as f32 * 16.0).max(12.0);
            let c1 = [start[0], arch_y];
            let c2 = [end[0], arch_y];
            let points = sample_cubic(start, c1, c2, end, 24);
            let tangent = end_tangent(&points);
            routed.push(LayoutEdge { from: e.from, to: e.to, kind: e.kind, reversed: true, self_loop: false, points, tip: end, tangent });
            continue;
        }

        let start = [nodes[e.from].x + nodes[e.from].w, port_y(e.from, &out_edges[e.from], *ei)];
        let end = [nodes[e.to].x, port_y(e.to, &in_edges[e.to], *ei)];

        let points = if chain.len() == 2 {
            let dx = (end[0] - start[0]).abs().max(24.0) * 0.45;
            sample_cubic(start, [start[0] + dx, start[1]], [end[0] - dx, end[1]], end, 20)
        } else {
            let mut waypoints = Vec::with_capacity(chain.len());
            waypoints.push(start);
            for &mid in &chain[1..chain.len() - 1] {
                waypoints.push([xs[mid] + NODE_W * 0.5, ys[mid] + heights[mid] * 0.5]);
            }
            waypoints.push(end);
            sample_chain(&waypoints)
        };
        let tangent = end_tangent(&points);
        routed.push(LayoutEdge { from: e.from, to: e.to, kind: e.kind, reversed: false, self_loop: false, points, tip: end, tangent });
    }

    for lp in self_loops {
        let node = &nodes[lp.from];
        let start = [node.x + node.w * 0.68, node.y];
        let end = [node.x + node.w * 0.32, node.y];
        let lift = node.y - 34.0;
        let points = sample_cubic(start, [node.x + node.w * 0.85, lift], [node.x + node.w * 0.15, lift], end, 20);
        let tangent = end_tangent(&points);
        routed.push(LayoutEdge { from: lp.from, to: lp.to, kind: lp.kind, reversed: false, self_loop: true, points, tip: end, tangent });
    }

    routed
}

fn sample_cubic(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], steps: usize) -> Vec<[f32; 2]> {
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let x = u * u * u * p0[0] + 3.0 * u * u * t * p1[0] + 3.0 * u * t * t * p2[0] + t * t * t * p3[0];
            let y = u * u * u * p0[1] + 3.0 * u * u * t * p1[1] + 3.0 * u * t * t * p2[1] + t * t * t * p3[1];
            [x, y]
        })
        .collect()
}

fn sample_chain(waypoints: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut out = Vec::new();
    for pair in waypoints.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let dx = (b[0] - a[0]).abs().max(20.0) * 0.45;
        let seg = sample_cubic(a, [a[0] + dx, a[1]], [b[0] - dx, b[1]], b, 14);
        if out.is_empty() {
            out.extend(seg);
        } else {
            out.extend(seg.into_iter().skip(1));
        }
    }
    out
}

fn end_tangent(points: &[[f32; 2]]) -> [f32; 2] {
    if points.len() < 2 {
        return [1.0, 0.0];
    }
    let last = points[points.len() - 1];
    for prev in points.iter().rev().skip(1) {
        let dx = last[0] - prev[0];
        let dy = last[1] - prev[1];
        let len = dx.hypot(dy);
        if len > 1e-4 {
            return [dx / len, dy / len];
        }
    }
    [1.0, 0.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    fn edge(from: usize, to: usize) -> GraphEdgeInput {
        GraphEdgeInput { from, to, kind: EdgeKind::Reference }
    }

    #[test]
    fn empty_graph_produces_empty_layout() {
        let layout = layout_graph(&[], &[]);
        assert!(layout.nodes.is_empty());
        assert!(layout.edges.is_empty());
        assert_eq!(layout.width, 0.0);
        assert_eq!(layout.height, 0.0);
    }

    #[test]
    fn linear_chain_places_nodes_in_increasing_layers() {
        let layout = layout_graph(&ids(&["web", "api", "db", "postgres"]), &[edge(0, 1), edge(1, 2), edge(2, 3)]);
        assert_eq!(layout.nodes.iter().map(|n| n.layer).collect::<Vec<_>>(), [0, 1, 2, 3]);
        for pair in layout.nodes.windows(2) {
            assert!(pair[0].x + pair[0].w < pair[1].x);
        }
        assert!(layout.edges.iter().all(|e| !e.reversed && !e.self_loop));
    }

    #[test]
    fn copes_with_cycles_and_self_loops_without_overlapping_nodes() {
        let layout = layout_graph(&ids(&["a", "b", "c"]), &[edge(0, 1), edge(1, 2), edge(2, 0), edge(1, 1)]);
        assert_eq!(layout.nodes.len(), 3);
        assert_eq!(layout.edges.iter().filter(|e| e.reversed).count(), 1);
        assert_eq!(layout.edges.iter().filter(|e| e.self_loop).count(), 1);
        assert!(layout.width > 0.0 && layout.height > 0.0);
        // No two nodes may overlap.
        for i in 0..layout.nodes.len() {
            for j in (i + 1)..layout.nodes.len() {
                let (a, b) = (&layout.nodes[i], &layout.nodes[j]);
                let sep_x = a.x + a.w <= b.x || b.x + b.w <= a.x;
                let sep_y = a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(sep_x || sep_y, "nodes {} and {} overlap", a.id, b.id);
            }
        }
    }

    #[test]
    fn crossing_minimisation_untangles_swapped_edges() {
        // Without crossing minimisation, alphabetical order in layer 1 (`alpha`, `zeta`) would
        // cross when `a -> zeta` and `b -> alpha`.
        let layout = layout_graph(&ids(&["a", "b", "alpha", "zeta"]), &[edge(0, 3), edge(1, 2)]);
        let a = &layout.nodes[0];
        let b = &layout.nodes[1];
        let alpha = &layout.nodes[2];
        let zeta = &layout.nodes[3];
        assert_eq!(a.layer, 0);
        assert_eq!(b.layer, 0);
        assert_eq!(alpha.layer, 1);
        assert_eq!(zeta.layer, 1);
        assert_eq!(a.y < b.y, zeta.y < alpha.y, "crossing edges should be untangled");
    }

    #[test]
    fn fit_camera_and_zoom_at_preserve_pivot_and_hit_testing() {
        let layout = layout_graph(&ids(&["web", "api"]), &[edge(0, 1)]);
        let cam = fit_camera(layout.width, layout.height, 800.0, 500.0, 24.0);
        assert!(cam.zoom >= MIN_ZOOM && cam.zoom <= 1.1);

        let pivot = [300.0, 220.0];
        let before = screen_to_world(cam, pivot);
        let zoomed = zoom_at(cam, 1.5, pivot);
        let after = screen_to_world(zoomed, pivot);
        assert!((before[0] - after[0]).abs() < 1e-3);
        assert!((before[1] - after[1]).abs() < 1e-3);

        let first = &layout.nodes[0];
        let hit = hit_test_node(&layout, [first.x + 10.0, first.y + 10.0]);
        assert_eq!(hit.map(|n| n.id.as_str()), Some("web"));
    }
}
