//! The pane tree: branches hold children with flex ratios, leaves hold a pane.
//!
//! Modelled on Warp's design (docs/03) and i3/tmux before it. Knows nothing
//! about terminals, windows or pixels beyond the rectangle it is asked to fill,
//! so the whole thing is testable without opening a window.

use std::collections::HashMap;

pub mod icon;
pub mod tabs;

/// The divider under a point, if any.
///
/// Hit areas overlap where an inner branch meets an outer one; the smaller
/// rectangle wins because it is the more specific boundary the eye sees. Equal
/// areas fall back to the id, so the cursor icon and the click that follows it
/// can never pick different dividers.
pub fn divider_at(dividers: &[Divider], x: f32, y: f32) -> Option<Divider> {
    dividers
        .iter()
        .copied()
        .filter(|d| x >= d.rect.x && x <= d.rect.right() && y >= d.rect.y && y <= d.rect.bottom())
        .min_by(|a, b| {
            let area_of = |d: &Divider| d.rect.w * d.rect.h;
            area_of(a)
                .partial_cmp(&area_of(b))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| (a.id.branch, a.id.after).cmp(&(b.id.branch, b.id.after)))
        })
}

/// How much better a zone has to be before the preview leaves the one it is
/// already showing. The four zones meet at the centre of a pane, so without a
/// dead band a still hand flips the preview between them.
const ZONE_HYSTERESIS: f32 = 0.06;

pub type PaneId = u64;
type NodeId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Children side by side, left to right.
    Horizontal,
    /// Children stacked, top to bottom.
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn axis(self) -> Orientation {
        match self {
            Direction::Left | Direction::Right => Orientation::Horizontal,
            Direction::Up | Direction::Down => Orientation::Vertical,
        }
    }
}

/// Which side of a pane a dragged pane would land on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropZone {
    Left,
    Right,
    Top,
    Bottom,
}

impl DropZone {
    fn orientation(self) -> Orientation {
        match self {
            DropZone::Left | DropZone::Right => Orientation::Horizontal,
            DropZone::Top | DropZone::Bottom => Orientation::Vertical,
        }
    }

    /// Whether the arriving pane goes before the target in its branch.
    fn before(self) -> bool {
        matches!(self, DropZone::Left | DropZone::Top)
    }
}

/// Identifies the gap between two adjacent children of one branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DividerId {
    branch: usize,
    /// The divider sits after this child.
    after: usize,
}

/// A draggable boundary between two panes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    pub id: DividerId,
    /// Hit target, already widened to `thickness`.
    pub rect: Rect,
    /// The axis it slides along: `Horizontal` moves left and right.
    pub orientation: Orientation,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

#[derive(Debug, Clone)]
enum Kind {
    Leaf(PaneId),
    Branch {
        orientation: Orientation,
        children: Vec<NodeId>,
        /// One per child, summing to 1.0.
        flex: Vec<f32>,
    },
}

#[derive(Debug, Clone)]
struct Node {
    parent: Option<NodeId>,
    kind: Kind,
}

#[derive(Debug, Clone)]
pub struct Tree {
    nodes: Vec<Node>,
    root: NodeId,
    /// Freed slots, so ids do not grow without bound as panes come and go.
    vacant: Vec<NodeId>,
    next_pane: PaneId,
}

/// Leaves carry nothing: the nth leaf, depth first, is the nth pane of
/// [`Tree::panes`], and a caller keeps its own data in that order.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Leaf,
    Branch {
        orientation: Orientation,
        children: Vec<Shape>,
        flex: Vec<f32>,
    },
}

const MAX_SHAPE_DEPTH: usize = 32;

/// A pane under this much of its branch rounds to no pixels, which leaves a
/// live shell nobody can see or reach.
const MIN_SHARE: f32 = 0.05;

fn shares(flex: &[f32], count: usize) -> Vec<f32> {
    let sum: f32 = flex.iter().sum();
    let sound =
        flex.len() == count && sum.is_finite() && flex.iter().all(|f| f.is_finite() && *f > 0.0);
    if !sound {
        return vec![1.0 / count as f32; count];
    }
    let mut shares: Vec<f32> = flex.iter().map(|f| (f / sum).max(MIN_SHARE)).collect();
    let total: f32 = shares.iter().sum();
    for share in &mut shares {
        *share /= total;
    }
    shares
}

// Flattening and collapsing keep the leaves in order, so a caller's per-leaf
// data still lines up with the repaired shape.
fn repaired(shape: &Shape, depth: usize) -> Option<Shape> {
    let Shape::Branch {
        orientation,
        children,
        flex,
    } = shape
    else {
        return Some(Shape::Leaf);
    };
    if depth >= MAX_SHAPE_DEPTH || children.is_empty() {
        return None;
    }
    let mut kept = Vec::new();
    let mut kept_flex = Vec::new();
    for (child, share) in children.iter().zip(shares(flex, children.len())) {
        match repaired(child, depth + 1)? {
            Shape::Branch {
                orientation: inner,
                children: grandchildren,
                flex: inner_flex,
            } if inner == *orientation => {
                kept_flex.extend(inner_flex.iter().map(|f| f * share));
                kept.extend(grandchildren);
            }
            other => {
                kept.push(other);
                kept_flex.push(share);
            }
        }
    }
    if kept.len() == 1 {
        return kept.pop();
    }
    // Flattening multiplies the shares, so the floor has to hold again here.
    let flex = shares(&kept_flex, kept.len());
    Some(Shape::Branch {
        orientation: *orientation,
        children: kept,
        flex,
    })
}

impl Tree {
    /// A tree with a single pane filling everything.
    pub fn new() -> Self {
        let root = Node {
            parent: None,
            kind: Kind::Leaf(0),
        };
        Self {
            nodes: vec![root],
            root: 0,
            vacant: Vec::new(),
            next_pane: 1,
        }
    }

    pub fn to_shape(&self) -> Shape {
        self.shape_of(self.root)
    }

    fn shape_of(&self, node: NodeId) -> Shape {
        match &self.nodes[node].kind {
            Kind::Leaf(_) => Shape::Leaf,
            Kind::Branch {
                orientation,
                children,
                flex,
            } => Shape::Branch {
                orientation: *orientation,
                children: children.iter().map(|&c| self.shape_of(c)).collect(),
                flex: flex.clone(),
            },
        }
    }

    pub fn from_shape(shape: &Shape) -> Option<(Self, Vec<PaneId>)> {
        let shape = repaired(shape, 0)?;
        let mut tree = Self {
            nodes: Vec::new(),
            root: 0,
            vacant: Vec::new(),
            next_pane: 0,
        };
        let mut panes = Vec::new();
        tree.root = tree.grow(&shape, None, &mut panes);
        Some((tree, panes))
    }

    fn grow(&mut self, shape: &Shape, parent: Option<NodeId>, panes: &mut Vec<PaneId>) -> NodeId {
        match shape {
            Shape::Leaf => {
                let pane = self.next_pane;
                self.next_pane += 1;
                panes.push(pane);
                self.alloc(Node {
                    parent,
                    kind: Kind::Leaf(pane),
                })
            }
            Shape::Branch {
                orientation,
                children,
                flex,
            } => {
                let node = self.alloc(Node {
                    parent,
                    kind: Kind::Branch {
                        orientation: *orientation,
                        children: Vec::new(),
                        flex: flex.clone(),
                    },
                });
                let grown: Vec<NodeId> = children
                    .iter()
                    .map(|child| self.grow(child, Some(node), panes))
                    .collect();
                if let Kind::Branch { children, .. } = &mut self.nodes[node].kind {
                    *children = grown;
                }
                node
            }
        }
    }

    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(self.root, &mut out);
        out
    }

    fn collect(&self, node: NodeId, out: &mut Vec<PaneId>) {
        match &self.nodes[node].kind {
            Kind::Leaf(pane) => out.push(*pane),
            Kind::Branch { children, .. } => {
                for &c in children {
                    self.collect(c, out);
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        self.panes().len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    fn find(&self, pane: PaneId) -> Option<NodeId> {
        (0..self.nodes.len()).find(|&i| {
            !self.vacant.contains(&i) && matches!(self.nodes[i].kind, Kind::Leaf(p) if p == pane)
        })
    }

    fn alloc(&mut self, node: Node) -> NodeId {
        match self.vacant.pop() {
            Some(slot) => {
                self.nodes[slot] = node;
                slot
            }
            None => {
                self.nodes.push(node);
                self.nodes.len() - 1
            }
        }
    }

    /// Splits `pane`, putting the new pane after it. Returns the new pane's id.
    ///
    /// When the target already sits in a branch of the same orientation the new
    /// pane joins that branch instead of nesting a new one; otherwise every
    /// split would deepen the tree and the ratios would stop being comparable.
    pub fn split(&mut self, pane: PaneId, orientation: Orientation) -> Option<PaneId> {
        let zone = match orientation {
            Orientation::Horizontal => DropZone::Right,
            Orientation::Vertical => DropZone::Bottom,
        };
        self.split_towards(pane, zone)
    }

    /// Splits `pane`, putting the new one on the side `zone` names.
    pub fn split_towards(&mut self, pane: PaneId, zone: DropZone) -> Option<PaneId> {
        let node = self.find(pane)?;
        let new_pane = self.next_pane;
        if !self.insert_beside(node, new_pane, zone) {
            return None;
        }
        self.next_pane += 1;
        Some(new_pane)
    }

    /// Removes a pane. The last one cannot be closed: a tree always has a pane.
    pub fn close(&mut self, pane: PaneId) -> bool {
        if self.len() <= 1 {
            return false;
        }
        self.detach(pane)
    }

    /// Grows `pane` by `delta` (a fraction of its branch) at its siblings' cost.
    pub fn resize(&mut self, pane: PaneId, delta: f32) -> bool {
        let Some(node) = self.find(pane) else {
            return false;
        };
        let Some(parent) = self.nodes[node].parent else {
            return false;
        };

        if let Kind::Branch { children, flex, .. } = &mut self.nodes[parent].kind {
            let at = children.iter().position(|&c| c == node).unwrap();
            let others: f32 = flex
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != at)
                .map(|(_, f)| f)
                .sum();
            let target =
                (flex[at] + delta).clamp(MIN_SHARE, 1.0 - MIN_SHARE * (flex.len() - 1) as f32);
            let applied = target - flex[at];
            if others <= 0.0 {
                return false;
            }
            flex[at] = target;
            for (i, f) in flex.iter_mut().enumerate() {
                if i != at {
                    *f -= applied * (*f / others);
                }
            }
            return true;
        }
        false
    }

    /// Every pane's rectangle inside `area`.
    pub fn layout(&self, area: Rect) -> HashMap<PaneId, Rect> {
        let mut out = HashMap::new();
        self.place(self.root, area, &mut out);
        out
    }

    /// Rectangles of every node, branches included: dragging needs the branch's
    /// extent to turn a pixel delta into a flex fraction.
    fn node_rects(&self, area: Rect) -> HashMap<NodeId, Rect> {
        let mut out = HashMap::new();
        self.place_nodes(self.root, area, &mut out);
        out
    }

    fn place_nodes(&self, node: NodeId, area: Rect, out: &mut HashMap<NodeId, Rect>) {
        out.insert(node, area);
        if let Kind::Branch {
            orientation,
            children,
            flex,
        } = &self.nodes[node].kind
        {
            let mut offset = 0.0;
            for (i, &child) in children.iter().enumerate() {
                let last = i == children.len() - 1;
                let rect = child_rect(area, *orientation, flex[i], offset, last);
                offset += span_of(rect, *orientation);
                self.place_nodes(child, rect, out);
            }
        }
    }

    /// Where a pane dropped at this point would land, and the rectangle to
    /// preview. The nearest edge of the pane under the cursor wins.
    ///
    /// `current` is the zone already on screen, if any; it keeps its slot unless
    /// another beats it by [`ZONE_HYSTERESIS`].
    pub fn drop_target(
        &self,
        x: f32,
        y: f32,
        area: Rect,
        current: Option<(PaneId, DropZone)>,
    ) -> Option<(PaneId, DropZone, Rect)> {
        let rects = self.layout(area);
        let (&pane, &r) = rects
            .iter()
            .find(|(_, r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)?;
        if r.w <= 0.0 || r.h <= 0.0 {
            return None;
        }

        let distance = |zone: DropZone| match zone {
            DropZone::Left => (x - r.x) / r.w,
            DropZone::Right => 1.0 - (x - r.x) / r.w,
            DropZone::Top => (y - r.y) / r.h,
            DropZone::Bottom => 1.0 - (y - r.y) / r.h,
        };

        let mut zone = DropZone::Left;
        let mut best = distance(DropZone::Left);
        for candidate in [DropZone::Right, DropZone::Top, DropZone::Bottom] {
            let d = distance(candidate);
            if d < best {
                best = d;
                zone = candidate;
            }
        }

        if let Some((held_pane, held)) = current
            && held_pane == pane
            && distance(held) <= best + ZONE_HYSTERESIS
        {
            zone = held;
        }

        let preview = match zone {
            DropZone::Left => Rect::new(r.x, r.y, r.w / 2.0, r.h),
            DropZone::Right => Rect::new(r.x + r.w / 2.0, r.y, r.w / 2.0, r.h),
            DropZone::Top => Rect::new(r.x, r.y, r.w, r.h / 2.0),
            DropZone::Bottom => Rect::new(r.x, r.y + r.h / 2.0, r.w, r.h / 2.0),
        };
        Some((pane, zone, preview))
    }

    /// Moves `pane` next to `target`. The pane keeps its identity, so whatever
    /// terminal it holds moves with it.
    pub fn move_pane(&mut self, pane: PaneId, target: PaneId, zone: DropZone) -> bool {
        if pane == target || self.find(pane).is_none() || self.find(target).is_none() {
            return false;
        }
        let saved = self.clone();
        if !self.detach(pane) {
            *self = saved;
            return false;
        }
        // Detaching may have collapsed a branch, so the target is looked up again.
        let Some(target_node) = self.find(target) else {
            *self = saved;
            return false;
        };
        // A refused insert would otherwise leave the detached pane nowhere.
        if !self.insert_beside(target_node, pane, zone) {
            *self = saved;
            return false;
        }
        true
    }

    /// Removes a leaf without touching the pane's identity, collapsing a branch
    /// left with a single child.
    fn detach(&mut self, pane: PaneId) -> bool {
        let Some(node) = self.find(pane) else {
            return false;
        };
        let Some(parent) = self.nodes[node].parent else {
            return false;
        };
        let remaining = if let Kind::Branch { children, flex, .. } = &mut self.nodes[parent].kind {
            let at = children.iter().position(|&c| c == node).unwrap();
            children.remove(at);
            flex.remove(at);
            equalize(flex);
            children.clone()
        } else {
            return false;
        };
        self.vacant.push(node);

        if remaining.len() == 1 {
            let only = remaining[0];
            let kind = self.nodes[only].kind.clone();
            self.nodes[parent].kind = kind;
            self.vacant.push(only);
            if let Kind::Branch { children, .. } = &self.nodes[parent].kind.clone() {
                for &c in children {
                    self.nodes[c].parent = Some(parent);
                }
            }
            self.merge_into_same_axis_parent(parent);
        }
        true
    }

    // A collapse can promote a branch into a parent of the same orientation;
    // left nested, its panes would split one share instead of the whole row.
    fn merge_into_same_axis_parent(&mut self, node: NodeId) {
        let Some(grand) = self.nodes[node].parent else {
            return;
        };
        let Kind::Branch {
            orientation: inner,
            children: promoted,
            ..
        } = self.nodes[node].kind.clone()
        else {
            return;
        };
        let Kind::Branch {
            orientation: outer,
            children,
            flex,
        } = &mut self.nodes[grand].kind
        else {
            return;
        };
        if *outer != inner {
            return;
        }
        let at = children.iter().position(|&c| c == node).unwrap();
        children.splice(at..=at, promoted.iter().copied());
        flex.splice(at..=at, promoted.iter().map(|_| 0.0));
        equalize(flex);
        for &c in &promoted {
            self.nodes[c].parent = Some(grand);
        }
        self.vacant.push(node);
    }

    fn branches_above(&self, node: NodeId) -> usize {
        let mut levels = 0;
        let mut at = node;
        while let Some(parent) = self.nodes[at].parent {
            levels += 1;
            at = parent;
        }
        levels
    }

    fn insert_beside(&mut self, target_node: NodeId, pane: PaneId, zone: DropZone) -> bool {
        let orientation = zone.orientation();
        let parent = self.nodes[target_node].parent;
        let same_axis = parent.is_some_and(|p| {
            matches!(&self.nodes[p].kind, Kind::Branch { orientation: o, .. } if *o == orientation)
        });

        // `repaired` refuses a deeper shape, so a tree that grew past the limit
        // would serialise to a session file no launch can read back.
        if !same_axis && self.branches_above(target_node) >= MAX_SHAPE_DEPTH {
            return false;
        }

        if same_axis {
            let parent = parent.unwrap();
            let leaf = self.alloc(Node {
                parent: Some(parent),
                kind: Kind::Leaf(pane),
            });
            if let Kind::Branch { children, flex, .. } = &mut self.nodes[parent].kind {
                let at = children.iter().position(|&c| c == target_node).unwrap();
                let slot = if zone.before() { at } else { at + 1 };
                flex.insert(slot, 0.0);
                children.insert(slot, leaf);
                equalize(flex);
            }
        } else {
            let existing = self.alloc(Node {
                parent: Some(target_node),
                kind: self.nodes[target_node].kind.clone(),
            });
            let arriving = self.alloc(Node {
                parent: Some(target_node),
                kind: Kind::Leaf(pane),
            });
            let children = if zone.before() {
                vec![arriving, existing]
            } else {
                vec![existing, arriving]
            };
            self.nodes[target_node].kind = Kind::Branch {
                orientation,
                children,
                flex: vec![0.5, 0.5],
            };
        }
        true
    }

    /// Every draggable boundary, as hit targets `thickness` pixels wide.
    pub fn dividers(&self, area: Rect, thickness: f32) -> Vec<Divider> {
        let rects = self.node_rects(area);
        let half = thickness / 2.0;
        let mut out = Vec::new();

        for (node, node_rect) in &rects {
            let Kind::Branch {
                orientation,
                children,
                flex,
            } = &self.nodes[*node].kind
            else {
                continue;
            };
            let mut offset = 0.0;
            // Every child but the last: the last one has no boundary after it.
            for (i, share) in flex.iter().enumerate().take(children.len() - 1) {
                let rect = child_rect(*node_rect, *orientation, *share, offset, false);
                offset += span_of(rect, *orientation);
                let hit = match orientation {
                    Orientation::Horizontal => Rect::new(
                        node_rect.x + offset - half,
                        node_rect.y,
                        thickness,
                        node_rect.h,
                    ),
                    Orientation::Vertical => Rect::new(
                        node_rect.x,
                        node_rect.y + offset - half,
                        node_rect.w,
                        thickness,
                    ),
                };
                out.push(Divider {
                    id: DividerId {
                        branch: *node,
                        after: i,
                    },
                    rect: hit,
                    orientation: *orientation,
                });
            }
        }
        // node_rects is a HashMap, so iteration order changes between calls.
        // Without this the same point can grab different dividers on different
        // frames, and the cursor icon disagrees with what the click grabs.
        out.sort_by_key(|d| (d.id.branch, d.id.after));
        out
    }

    /// The divider under a point, if any. Callers holding a cached set should
    /// use [`divider_at`] directly instead of rebuilding the layout.
    pub fn divider_at(&self, x: f32, y: f32, area: Rect, thickness: f32) -> Option<Divider> {
        divider_at(&self.dividers(area, thickness), x, y)
    }

    /// Moves one boundary by `delta` pixels.
    ///
    /// Unlike [`Tree::resize`], the space comes from the neighbour across that
    /// boundary alone; the rest of the branch stays put, which is what dragging
    /// a divider looks like.
    pub fn drag_divider(&mut self, id: DividerId, delta: f32, area: Rect) -> bool {
        let Some(branch_rect) = self.node_rects(area).get(&id.branch).copied() else {
            return false;
        };
        let Kind::Branch {
            orientation, flex, ..
        } = &mut self.nodes[id.branch].kind
        else {
            return false;
        };
        if id.after + 1 >= flex.len() {
            return false;
        }
        let extent = span_of(branch_rect, *orientation);
        if extent <= 0.0 {
            return false;
        }

        let (a, b) = (id.after, id.after + 1);
        // Clamped so neither neighbour is squeezed out of existence.
        let applied = (delta / extent)
            .max(MIN_SHARE - flex[a])
            .min(flex[b] - MIN_SHARE);
        if applied.abs() < f32::EPSILON {
            return false;
        }
        flex[a] += applied;
        flex[b] -= applied;
        true
    }

    fn place(&self, node: NodeId, area: Rect, out: &mut HashMap<PaneId, Rect>) {
        match &self.nodes[node].kind {
            Kind::Leaf(pane) => {
                out.insert(*pane, area);
            }
            Kind::Branch {
                orientation,
                children,
                flex,
            } => {
                let mut offset = 0.0;
                for (i, &child) in children.iter().enumerate() {
                    let last = i == children.len() - 1;
                    let rect = child_rect(area, *orientation, flex[i], offset, last);
                    offset += span_of(rect, *orientation);
                    self.place(child, rect, out);
                }
            }
        }
    }

    /// The pane to focus when moving `direction` from `pane`.
    ///
    /// Warp warns that this is the hard part, because tree order does not match
    /// what the eye expects. So this ignores the tree and works on geometry:
    /// among the panes on that side, take the one that overlaps the most across
    /// the movement axis, and break ties by distance. That is the rule a person
    /// actually has in mind.
    pub fn neighbour(&self, pane: PaneId, direction: Direction, area: Rect) -> Option<PaneId> {
        let rects = self.layout(area);
        let from = *rects.get(&pane)?;
        const EPS: f32 = 0.01;

        let mut best: Option<(PaneId, f32, f32)> = None;
        for (&other, rect) in &rects {
            if other == pane {
                continue;
            }
            let beyond = match direction {
                Direction::Left => rect.right() <= from.x + EPS,
                Direction::Right => rect.x >= from.right() - EPS,
                Direction::Up => rect.bottom() <= from.y + EPS,
                Direction::Down => rect.y >= from.bottom() - EPS,
            };
            if !beyond {
                continue;
            }

            let overlap = match direction.axis() {
                Orientation::Horizontal => {
                    (from.bottom().min(rect.bottom()) - from.y.max(rect.y)).max(0.0)
                }
                Orientation::Vertical => {
                    (from.right().min(rect.right()) - from.x.max(rect.x)).max(0.0)
                }
            };
            if overlap <= 0.0 {
                continue;
            }

            let (fx, fy) = from.center();
            let (ox, oy) = rect.center();
            let distance = match direction.axis() {
                Orientation::Horizontal => (ox - fx).abs(),
                Orientation::Vertical => (oy - fy).abs(),
            };

            let better = match best {
                None => true,
                Some((_, bo, bd)) => overlap > bo + EPS || (overlap > bo - EPS && distance < bd),
            };
            if better {
                best = Some((other, overlap, distance));
            }
        }
        best.map(|(id, _, _)| id)
    }
}

fn equalize(flex: &mut [f32]) {
    let share = 1.0 / flex.len() as f32;
    flex.fill(share);
}

fn span_of(rect: Rect, orientation: Orientation) -> f32 {
    match orientation {
        Orientation::Horizontal => rect.w,
        Orientation::Vertical => rect.h,
    }
}

/// The last child absorbs the rounding, so the area is exactly filled.
fn child_rect(area: Rect, orientation: Orientation, share: f32, offset: f32, last: bool) -> Rect {
    match orientation {
        Orientation::Horizontal => {
            let w = if last {
                area.w - offset
            } else {
                area.w * share
            };
            Rect::new(area.x + offset, area.y, w, area.h)
        }
        Orientation::Vertical => {
            let h = if last {
                area.h - offset
            } else {
                area.h * share
            };
            Rect::new(area.x, area.y + offset, area.w, h)
        }
    }
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 100.0,
        h: 100.0,
    };

    fn assert_close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.01, "{a} != {b}");
    }

    #[test]
    fn starts_with_one_pane_filling_everything() {
        let t = Tree::new();
        assert_eq!(t.panes(), vec![0]);
        let l = t.layout(AREA);
        assert_eq!(l[&0], AREA);
    }

    #[test]
    fn horizontal_split_puts_panes_side_by_side() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let l = t.layout(AREA);
        assert_close(l[&0].w, 50.0);
        assert_close(l[&b].w, 50.0);
        assert_close(l[&0].h, 100.0);
        assert_close(l[&0].x, 0.0);
        assert_close(l[&b].x, 50.0);
    }

    #[test]
    fn vertical_split_stacks_panes() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Vertical).unwrap();
        let l = t.layout(AREA);
        assert_close(l[&0].h, 50.0);
        assert_close(l[&b].y, 50.0);
        assert_close(l[&0].w, 100.0);
    }

    #[test]
    fn splitting_on_the_same_axis_does_not_nest() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Horizontal).unwrap();
        let l = t.layout(AREA);
        assert_eq!(l.len(), 3);
        for p in [0, b, c] {
            assert_close(l[&p].w, 100.0 / 3.0);
            assert_close(l[&p].h, 100.0);
        }
    }

    #[test]
    fn every_split_on_one_axis_shares_the_row_equally() {
        let mut t = Tree::new();
        let mut last = 0;
        for n in 2..=5 {
            last = t.split(last, Orientation::Horizontal).unwrap();
            let l = t.layout(AREA);
            assert_eq!(l.len(), n);
            for r in l.values() {
                assert_close(r.w, 100.0 / n as f32);
            }
        }
    }

    #[test]
    fn splitting_the_first_pane_also_shares_equally() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(0, Orientation::Horizontal).unwrap();
        let l = t.layout(AREA);
        for p in [0, b, c] {
            assert_close(l[&p].w, 100.0 / 3.0);
        }
    }

    #[test]
    fn closing_shares_the_freed_space_equally() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Horizontal).unwrap();
        let d = t.split(c, Orientation::Horizontal).unwrap();
        assert!(t.resize(0, 0.3));
        assert!(t.close(c));
        let l = t.layout(AREA);
        assert_eq!(l.len(), 3);
        for p in [0, b, d] {
            assert_close(l[&p].w, 100.0 / 3.0);
        }
    }

    #[test]
    fn a_split_resets_a_manual_resize_in_its_row() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        assert!(t.resize(0, 0.2));
        assert_close(t.layout(AREA)[&0].w, 70.0);
        let c = t.split(b, Orientation::Horizontal).unwrap();
        let l = t.layout(AREA);
        for p in [0, b, c] {
            assert_close(l[&p].w, 100.0 / 3.0);
        }
    }

    #[test]
    fn a_split_shares_only_its_own_column() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        assert!(t.resize(0, 0.2));
        let d = t.split(c, Orientation::Vertical).unwrap();
        let l = t.layout(AREA);
        assert_close(l[&0].w, 70.0);
        for p in [b, c, d] {
            assert_close(l[&p].w, 30.0);
            assert_close(l[&p].h, 100.0 / 3.0);
        }
    }

    #[test]
    fn a_close_shares_only_its_own_column() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        let d = t.split(c, Orientation::Vertical).unwrap();
        assert!(t.resize(0, 0.2));
        assert!(t.close(d));
        let l = t.layout(AREA);
        assert_close(l[&0].w, 70.0);
        assert_close(l[&b].h, 50.0);
        assert_close(l[&c].h, 50.0);
    }

    #[test]
    fn a_close_that_leaves_a_row_inside_a_row_flattens_it() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        let d = t.split(b, Orientation::Horizontal).unwrap();
        assert!(t.close(c));
        let l = t.layout(AREA);
        assert_eq!(l.len(), 3);
        for p in [0, b, d] {
            assert_close(l[&p].w, 100.0 / 3.0);
            assert_close(l[&p].h, 100.0);
        }
        let e = t.split(d, Orientation::Horizontal).unwrap();
        let l = t.layout(AREA);
        for p in [0, b, d, e] {
            assert_close(l[&p].w, 25.0);
        }
    }

    #[test]
    fn moving_a_pane_into_a_row_shares_it_equally() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        assert!(t.move_pane(c, 0, DropZone::Left));
        let l = t.layout(AREA);
        assert_eq!(l.len(), 3);
        for p in [0, b, c] {
            assert_close(l[&p].w, 100.0 / 3.0);
            assert_close(l[&p].h, 100.0);
        }
    }

    #[test]
    fn layout_covers_the_area_without_gaps_or_overlap() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        let d = t.split(c, Orientation::Horizontal).unwrap();
        let l = t.layout(AREA);
        assert_eq!(l.len(), 4);

        let total: f32 = l.values().map(|r| r.w * r.h).sum();
        assert_close(total, AREA.w * AREA.h);

        let rects: Vec<&Rect> = l.values().collect();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let overlap = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0)
                    * (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
                assert_close(overlap, 0.0);
            }
        }
        let _ = d;
    }

    #[test]
    fn closing_gives_the_space_back() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        assert!(t.close(b));
        assert_eq!(t.panes(), vec![0]);
        assert_eq!(t.layout(AREA)[&0], AREA);
    }

    #[test]
    fn closing_collapses_a_branch_left_with_one_child() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        assert!(t.close(c));
        let l = t.layout(AREA);
        assert_eq!(l.len(), 2);
        assert_close(l[&b].h, 100.0);
    }

    #[test]
    fn the_last_pane_cannot_be_closed() {
        let mut t = Tree::new();
        assert!(!t.close(0));
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn resize_moves_space_between_siblings() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        assert!(t.resize(0, 0.2));
        let l = t.layout(AREA);
        assert_close(l[&0].w, 70.0);
        assert_close(l[&b].w, 30.0);
        assert_close(l[&0].w + l[&b].w, 100.0);
    }

    #[test]
    fn resize_will_not_starve_a_pane() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        t.resize(0, 5.0);
        let l = t.layout(AREA);
        assert!(l[&b].w > 1.0, "the sibling ended up at {}", l[&b].w);
    }

    #[test]
    fn splitting_towards_a_side_puts_the_new_pane_there() {
        for (zone, expect_before) in [
            (DropZone::Left, true),
            (DropZone::Right, false),
            (DropZone::Top, true),
            (DropZone::Bottom, false),
        ] {
            let mut t = Tree::new();
            let new = t.split_towards(0, zone).unwrap();
            let l = t.layout(AREA);
            let (old, fresh) = (l[&0], l[&new]);
            match zone {
                DropZone::Left | DropZone::Right => {
                    assert_close(old.w, 50.0);
                    assert_close(fresh.w, 50.0);
                    if expect_before {
                        assert!(fresh.x < old.x, "{zone:?}: should land before");
                    } else {
                        assert!(fresh.x > old.x, "{zone:?}: should land after");
                    }
                }
                DropZone::Top | DropZone::Bottom => {
                    assert_close(old.h, 50.0);
                    assert_close(fresh.h, 50.0);
                    if expect_before {
                        assert!(fresh.y < old.y, "{zone:?}: should land above");
                    } else {
                        assert!(fresh.y > old.y, "{zone:?}: should land below");
                    }
                }
            }
        }
    }

    #[test]
    fn splitting_left_then_right_keeps_the_original_in_the_middle() {
        let mut t = Tree::new();
        let left = t.split_towards(0, DropZone::Left).unwrap();
        let right = t.split_towards(0, DropZone::Right).unwrap();
        let l = t.layout(AREA);
        assert!(l[&left].x < l[&0].x, "left");
        assert!(l[&right].x > l[&0].x, "right");
        assert_close(l[&left].w + l[&0].w + l[&right].w, 100.0);
    }

    #[test]
    fn divider_at_is_stable_across_calls() {
        // A T-junction: the outer boundary and an inner one overlap near the
        // crossing, and node_rects is a HashMap, so order used to vary per call.
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        t.split(b, Orientation::Vertical);

        let first = t.divider_at(50.0, 50.0, AREA, 8.0).map(|d| d.id);
        for _ in 0..50 {
            assert_eq!(t.divider_at(50.0, 50.0, AREA, 8.0).map(|d| d.id), first);
        }

        let ids: Vec<_> = t.dividers(AREA, 8.0).iter().map(|d| d.id).collect();
        for _ in 0..20 {
            let again: Vec<_> = t.dividers(AREA, 8.0).iter().map(|d| d.id).collect();
            assert_eq!(again, ids, "dividers() must keep a stable order");
        }
    }

    // --- moving a pane elsewhere in the layout ---

    #[test]
    fn drop_target_picks_the_nearest_edge() {
        let mut t = Tree::new();
        t.split(0, Orientation::Horizontal);
        // Inside the left pane (0..50 x 0..100).
        let (pane, zone, _) = t.drop_target(5.0, 50.0, AREA, None).unwrap();
        assert_eq!(pane, 0);
        assert_eq!(zone, DropZone::Left);

        let (_, zone, _) = t.drop_target(45.0, 50.0, AREA, None).unwrap();
        assert_eq!(zone, DropZone::Right);

        let (_, zone, _) = t.drop_target(25.0, 3.0, AREA, None).unwrap();
        assert_eq!(zone, DropZone::Top);

        let (_, zone, _) = t.drop_target(25.0, 97.0, AREA, None).unwrap();
        assert_eq!(zone, DropZone::Bottom);
    }

    #[test]
    fn the_previewed_zone_sticks_near_the_centre() {
        let mut t = Tree::new();
        t.split(0, Orientation::Horizontal);
        // Just left of the middle of pane 0 (0..50 x 0..100).
        let point = (24.0, 50.0);

        let (_, fresh, _) = t.drop_target(point.0, point.1, AREA, None).unwrap();
        assert_eq!(
            fresh,
            DropZone::Left,
            "with nothing on screen, nearest wins"
        );

        let (_, held, _) = t
            .drop_target(point.0, point.1, AREA, Some((0, DropZone::Right)))
            .unwrap();
        assert_eq!(
            held,
            DropZone::Right,
            "a hair past the middle must not flip it"
        );

        let (_, moved, _) = t
            .drop_target(10.0, 50.0, AREA, Some((0, DropZone::Right)))
            .unwrap();
        assert_eq!(moved, DropZone::Left, "a deliberate move still flips it");
    }

    #[test]
    fn the_zone_does_not_stick_across_panes() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        // Held zone belongs to the other pane, so it carries no weight here.
        let (pane, zone, _) = t
            .drop_target(24.0, 50.0, AREA, Some((b, DropZone::Right)))
            .unwrap();
        assert_eq!(pane, 0);
        assert_eq!(zone, DropZone::Left);
    }

    #[test]
    fn the_preview_marks_the_half_it_drops_into() {
        let mut t = Tree::new();
        t.split(0, Orientation::Horizontal);
        let (_, _, preview) = t.drop_target(45.0, 50.0, AREA, None).unwrap();
        // Right half of the left pane.
        assert_close(preview.x, 25.0);
        assert_close(preview.w, 25.0);
        assert_close(preview.h, 100.0);
    }

    #[test]
    fn moving_a_pane_keeps_every_pane() {
        //   +----+----+          +----+----+
        //   |    | b  |          | c  | b  |
        //   | 0  +----+  c left  | 0  +----+
        //   |    | c  |          |    |    |
        //   +----+----+          +----+----+
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();

        assert!(t.move_pane(c, 0, DropZone::Left));
        let mut panes = t.panes();
        panes.sort_unstable();
        assert_eq!(panes, vec![0, b, c], "no pane may be lost or duplicated");

        let l = t.layout(AREA);
        // c ended up left of 0, and b takes the whole right side.
        assert!(l[&c].x < l[&0].x, "c should sit left of 0");
        assert_close(l[&b].h, 100.0);
    }

    #[test]
    fn moving_below_a_pane_stacks_them() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        assert!(t.move_pane(b, 0, DropZone::Bottom));

        let l = t.layout(AREA);
        assert_close(l[&0].w, 100.0);
        assert_close(l[&b].w, 100.0);
        assert!(l[&b].y > l[&0].y, "b should sit below");
    }

    #[test]
    fn a_pane_cannot_be_moved_onto_itself() {
        let mut t = Tree::new();
        t.split(0, Orientation::Horizontal);
        assert!(!t.move_pane(0, 0, DropZone::Left));
    }

    #[test]
    fn moving_leaves_no_gaps_or_overlap() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        let d = t.split(c, Orientation::Horizontal).unwrap();

        assert!(t.move_pane(d, 0, DropZone::Top));

        let l = t.layout(AREA);
        assert_eq!(l.len(), 4);
        let total: f32 = l.values().map(|r| r.w * r.h).sum();
        assert_close(total, AREA.w * AREA.h);
    }

    #[test]
    fn navigation_still_works_after_a_move() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        t.move_pane(c, 0, DropZone::Bottom);

        for p in t.panes() {
            for d in [
                Direction::Left,
                Direction::Right,
                Direction::Up,
                Direction::Down,
            ] {
                if let Some(n) = t.neighbour(p, d, AREA) {
                    assert_ne!(n, p);
                    assert!(t.panes().contains(&n));
                }
            }
        }
    }

    // --- dividers: the boundaries the user drags ---

    #[test]
    fn a_single_pane_has_no_dividers() {
        let t = Tree::new();
        assert!(t.dividers(AREA, 6.0).is_empty());
    }

    #[test]
    fn one_split_makes_one_divider_on_the_boundary() {
        let mut t = Tree::new();
        t.split(0, Orientation::Horizontal);
        let d = t.dividers(AREA, 6.0);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].orientation, Orientation::Horizontal);
        // Centred on the 50/50 boundary and spanning the full height.
        assert_close(d[0].rect.x + d[0].rect.w / 2.0, 50.0);
        assert_close(d[0].rect.w, 6.0);
        assert_close(d[0].rect.h, 100.0);
    }

    #[test]
    fn nested_splits_expose_one_divider_per_gap() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        t.split(c, Orientation::Vertical);
        // One gap on the outer branch, two on the inner one.
        assert_eq!(t.dividers(AREA, 6.0).len(), 3);
    }

    #[test]
    fn divider_at_finds_the_boundary_and_misses_elsewhere() {
        let mut t = Tree::new();
        t.split(0, Orientation::Horizontal);
        assert!(t.divider_at(50.0, 40.0, AREA, 6.0).is_some());
        assert!(t.divider_at(52.0, 40.0, AREA, 6.0).is_some());
        assert!(t.divider_at(20.0, 40.0, AREA, 6.0).is_none());
        assert!(t.divider_at(80.0, 40.0, AREA, 6.0).is_none());
    }

    #[test]
    fn dragging_moves_the_boundary_by_the_pixels_asked() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let id = t.dividers(AREA, 6.0)[0].id;

        assert!(t.drag_divider(id, 20.0, AREA));
        let l = t.layout(AREA);
        assert_close(l[&0].w, 70.0);
        assert_close(l[&b].w, 30.0);
    }

    #[test]
    fn dragging_only_touches_the_two_neighbours() {
        // Three side by side. Moving the first boundary must leave the third alone,
        // which is what tells a divider drag apart from `resize`.
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Horizontal).unwrap();
        let before = t.layout(AREA)[&c];

        let mut dividers = t.dividers(AREA, 6.0);
        dividers.sort_by(|a, b| a.rect.x.partial_cmp(&b.rect.x).unwrap());
        assert!(t.drag_divider(dividers[0].id, 10.0, AREA));

        let l = t.layout(AREA);
        assert_close(l[&c].w, before.w);
        assert_close(l[&c].x, before.x);
        assert_close(l[&0].w + l[&b].w + l[&c].w, 100.0);
    }

    #[test]
    fn dragging_stops_before_starving_a_neighbour() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let id = t.dividers(AREA, 6.0)[0].id;

        t.drag_divider(id, 10_000.0, AREA);
        let l = t.layout(AREA);
        assert!(l[&b].w >= 4.0, "the neighbour ended up at {}", l[&b].w);
        assert_close(l[&0].w + l[&b].w, 100.0);
    }

    #[test]
    fn dragging_back_returns_to_the_start() {
        let mut t = Tree::new();
        t.split(0, Orientation::Vertical);
        let id = t.dividers(AREA, 6.0)[0].id;

        t.drag_divider(id, 25.0, AREA);
        t.drag_divider(id, -25.0, AREA);
        assert_close(t.layout(AREA)[&0].h, 50.0);
    }

    #[test]
    fn dividers_follow_the_area_they_are_asked_about() {
        let mut t = Tree::new();
        t.split(0, Orientation::Horizontal);
        let wide = Rect::new(0.0, 0.0, 400.0, 200.0);
        let d = t.dividers(wide, 8.0);
        assert_close(d[0].rect.x + d[0].rect.w / 2.0, 200.0);
        assert_close(d[0].rect.h, 200.0);
    }

    // --- directional navigation: the part Warp flags as hard ---

    #[test]
    fn moves_between_side_by_side_panes() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        assert_eq!(t.neighbour(0, Direction::Right, AREA), Some(b));
        assert_eq!(t.neighbour(b, Direction::Left, AREA), Some(0));
        assert_eq!(t.neighbour(0, Direction::Left, AREA), None);
        assert_eq!(t.neighbour(0, Direction::Up, AREA), None);
    }

    #[test]
    fn moves_between_stacked_panes() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Vertical).unwrap();
        assert_eq!(t.neighbour(0, Direction::Down, AREA), Some(b));
        assert_eq!(t.neighbour(b, Direction::Up, AREA), Some(0));
    }

    #[test]
    fn crosses_branches_by_geometry_not_by_tree_order() {
        // Left spans the full height; the right side is split in two.
        //   +--------+--------+
        //   |        |   b    |
        //   |   0    +--------+
        //   |        |   c    |
        //   +--------+--------+
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();

        // From the top right, moving left lands on 0 even though the tree does
        // not make them siblings.
        assert_eq!(t.neighbour(b, Direction::Left, AREA), Some(0));
        assert_eq!(t.neighbour(c, Direction::Left, AREA), Some(0));
        assert_eq!(t.neighbour(b, Direction::Down, AREA), Some(c));
        assert_eq!(t.neighbour(c, Direction::Up, AREA), Some(b));
    }

    #[test]
    fn picks_the_neighbour_that_overlaps_most() {
        // 0 spans the left. Three panes are stacked on the right; the one that
        // overlaps 0 most wins, ties going to the nearest.
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        let d = t.split(c, Orientation::Vertical).unwrap();
        assert!(t.resize(c, 0.2));

        let l = t.layout(AREA);
        assert!(
            l[&c].h > l[&b].h && l[&c].h > l[&d].h,
            "c must be the tallest"
        );

        // The middle pane: neither first nor last in tree order can stand in for the overlap.
        assert_eq!(t.neighbour(0, Direction::Right, AREA), Some(c));
    }

    #[test]
    fn never_returns_a_pane_that_only_touches_at_a_corner() {
        //   +--------+--------+
        //   |   0    |   b    |
        //   +--------+--------+
        //   |   d    |   c    |
        //   +--------+--------+
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        let d = t.split(0, Orientation::Vertical).unwrap();

        // No diagonal neighbour: 0 and c only touch at the corner.
        assert_ne!(t.neighbour(0, Direction::Down, AREA), Some(c));
        assert_eq!(t.neighbour(0, Direction::Down, AREA), Some(d));
        assert_eq!(t.neighbour(0, Direction::Right, AREA), Some(b));
    }

    #[test]
    fn navigation_survives_closing_panes() {
        let mut t = Tree::new();
        let b = t.split(0, Orientation::Horizontal).unwrap();
        let c = t.split(b, Orientation::Vertical).unwrap();
        t.close(b);
        assert_eq!(t.neighbour(0, Direction::Right, AREA), Some(c));
        assert_eq!(t.neighbour(c, Direction::Left, AREA), Some(0));
    }

    #[test]
    fn ids_are_reused_without_confusing_the_tree() {
        let mut t = Tree::new();
        for _ in 0..20 {
            let p = t.split(0, Orientation::Horizontal).unwrap();
            assert!(t.close(p));
        }
        assert_eq!(t.panes(), vec![0]);
        assert_eq!(t.layout(AREA)[&0], AREA);
    }

    use Orientation::{Horizontal, Vertical};

    fn branch(orientation: Orientation, children: Vec<Shape>, flex: &[f32]) -> Shape {
        Shape::Branch {
            orientation,
            children,
            flex: flex.to_vec(),
        }
    }

    fn rebuilt(shape: &Shape) -> Shape {
        Tree::from_shape(shape).expect("a tree").0.to_shape()
    }

    fn assert_same_shape(got: &Shape, want: &Shape) {
        match (got, want) {
            (Shape::Leaf, Shape::Leaf) => {}
            (
                Shape::Branch {
                    orientation: go,
                    children: gc,
                    flex: gf,
                },
                Shape::Branch {
                    orientation: wo,
                    children: wc,
                    flex: wf,
                },
            ) => {
                assert_eq!(go, wo, "{got:?} against {want:?}");
                assert_eq!(gc.len(), wc.len(), "{got:?} against {want:?}");
                assert_eq!(gf.len(), wf.len(), "{got:?} against {want:?}");
                for (g, w) in gf.iter().zip(wf) {
                    assert!((g - w).abs() < 1e-4, "flex {gf:?} against {wf:?}");
                }
                for (g, w) in gc.iter().zip(wc) {
                    assert_same_shape(g, w);
                }
            }
            _ => panic!("{got:?} against {want:?}"),
        }
    }

    fn rects_in_leaf_order(t: &Tree) -> Vec<Rect> {
        let l = t.layout(AREA);
        t.panes().iter().map(|p| l[p]).collect()
    }

    fn a_dragged_and_rearranged_tree() -> Tree {
        let mut t = Tree::new();
        let b = t.split(0, Horizontal).unwrap();
        let c = t.split(b, Vertical).unwrap();
        let d = t.split(c, Horizontal).unwrap();
        let e = t.split(0, Vertical).unwrap();
        for (x, y, delta) in [(50.0, 20.0, -17.0), (70.0, 50.0, 11.0), (20.0, 50.0, 23.0)] {
            let divider = t.divider_at(x, y, AREA, 4.0).expect("a divider");
            assert!(t.drag_divider(divider.id, delta, AREA));
        }
        assert!(t.move_pane(e, d, DropZone::Top));
        t
    }

    #[test]
    fn one_pane_is_a_leaf_and_a_leaf_is_one_pane() {
        assert_eq!(Tree::new().to_shape(), Shape::Leaf);
        let (t, panes) = Tree::from_shape(&Shape::Leaf).unwrap();
        assert_eq!(panes, vec![0]);
        assert_eq!(t.panes(), vec![0]);
        assert_eq!(t.layout(AREA)[&0], AREA);
    }

    #[test]
    fn a_shape_names_the_axis_the_children_and_their_shares() {
        let mut t = Tree::new();
        let b = t.split(0, Horizontal).unwrap();
        t.split(b, Vertical).unwrap();
        let divider = t.divider_at(50.0, 20.0, AREA, 4.0).unwrap();
        assert!(t.drag_divider(divider.id, -20.0, AREA));
        assert_same_shape(
            &t.to_shape(),
            &branch(
                Horizontal,
                vec![
                    Shape::Leaf,
                    branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]),
                ],
                &[0.3, 0.7],
            ),
        );
    }

    #[test]
    fn a_tree_rebuilt_from_its_shape_puts_every_pane_where_it_was() {
        let t = a_dragged_and_rearranged_tree();
        let before = rects_in_leaf_order(&t);
        assert_eq!(before.len(), 5);

        let (back, panes) = Tree::from_shape(&t.to_shape()).unwrap();
        assert_eq!(panes, back.panes(), "the panes are not in leaf order");
        assert_eq!(panes, vec![0, 1, 2, 3, 4]);
        let after = rects_in_leaf_order(&back);
        assert_eq!(after.len(), before.len());
        for (i, (a, b)) in after.iter().zip(&before).enumerate() {
            for (got, want) in [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)] {
                assert!((got - want).abs() < 0.01, "leaf {i}: {a:?} was {b:?}");
            }
        }
        assert_same_shape(&back.to_shape(), &t.to_shape());
    }

    #[test]
    fn a_rebuilt_tree_is_a_working_tree() {
        let (mut t, panes) = Tree::from_shape(&a_dragged_and_rearranged_tree().to_shape()).unwrap();

        let new = t.split(panes[1], Horizontal).expect("a split");
        assert!(!panes.contains(&new), "pane {new} already exists");
        assert_eq!(t.len(), 6);

        for pane in t.panes() {
            let alone = t.len() == 1;
            assert_eq!(t.close(pane), !alone, "closing {pane}");
        }
        let left = t.panes();
        assert_eq!(left.len(), 1);
        assert_eq!(
            t.layout(AREA)[&left[0]],
            AREA,
            "the survivor fills the area"
        );

        let (mut t, panes) = Tree::from_shape(&branch(
            Horizontal,
            vec![Shape::Leaf, Shape::Leaf, Shape::Leaf],
            &[0.2, 0.3, 0.5],
        ))
        .unwrap();
        assert_eq!(
            t.neighbour(panes[0], Direction::Right, AREA),
            Some(panes[1])
        );
        let divider = t.divider_at(20.0, 50.0, AREA, 4.0).expect("a divider");
        assert!(t.drag_divider(divider.id, 10.0, AREA));
        assert_close(t.layout(AREA)[&panes[0]].w, 30.0);
        assert!(t.resize(panes[2], 0.1));
        assert_close(t.layout(AREA)[&panes[2]].w, 60.0);
    }

    #[test]
    fn a_branch_nested_in_one_of_its_own_axis_joins_it_without_moving_a_pane() {
        let nested = branch(
            Horizontal,
            vec![
                Shape::Leaf,
                branch(Horizontal, vec![Shape::Leaf, Shape::Leaf], &[0.25, 0.75]),
                branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]),
            ],
            &[0.2, 0.4, 0.4],
        );
        assert_same_shape(
            &rebuilt(&nested),
            &branch(
                Horizontal,
                vec![
                    Shape::Leaf,
                    Shape::Leaf,
                    Shape::Leaf,
                    branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]),
                ],
                &[0.2, 0.1, 0.3, 0.4],
            ),
        );
        let (t, panes) = Tree::from_shape(&nested).unwrap();
        assert_eq!(panes.len(), 5);
        let l = t.layout(AREA);
        assert_close(l[&panes[1]].x, 20.0);
        assert_close(l[&panes[1]].w, 10.0);
        assert_close(l[&panes[2]].x, 30.0);
        assert_close(l[&panes[2]].w, 30.0);
        assert_close(l[&panes[4]].y, 50.0);
    }

    #[test]
    fn a_branch_with_one_child_is_replaced_by_that_child() {
        assert_eq!(
            rebuilt(&branch(Horizontal, vec![Shape::Leaf], &[1.0])),
            Shape::Leaf
        );
        assert_eq!(
            rebuilt(&branch(
                Vertical,
                vec![branch(Horizontal, vec![Shape::Leaf], &[1.0])],
                &[1.0]
            )),
            Shape::Leaf
        );

        let column = branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]);
        assert_same_shape(
            &rebuilt(&branch(Horizontal, vec![column.clone()], &[1.0])),
            &column,
        );

        let promoted_into_its_own_axis = branch(
            Vertical,
            vec![branch(Horizontal, vec![column], &[1.0]), Shape::Leaf],
            &[0.5, 0.5],
        );
        assert_same_shape(
            &rebuilt(&promoted_into_its_own_axis),
            &branch(
                Vertical,
                vec![Shape::Leaf, Shape::Leaf, Shape::Leaf],
                &[0.25, 0.25, 0.5],
            ),
        );
    }

    #[test]
    fn shares_that_cannot_be_trusted_become_equal_ones() {
        let three = || vec![Shape::Leaf, Shape::Leaf, Shape::Leaf];
        let third = 1.0 / 3.0;
        for bad in [
            &[f32::NAN, 0.5, 0.5][..],
            &[0.5, f32::INFINITY, 0.5],
            &[f32::MAX, f32::MAX, f32::MAX],
            &[-0.5, 1.0, 0.5],
            &[0.0, 0.5, 0.5],
            &[0.5, 0.5],
            &[0.25, 0.25, 0.25, 0.25],
            &[],
        ] {
            let (t, panes) = Tree::from_shape(&branch(Horizontal, three(), bad)).unwrap();
            assert_same_shape(
                &t.to_shape(),
                &branch(Horizontal, three(), &[third, third, third]),
            );
            let l = t.layout(AREA);
            for pane in panes {
                assert!((l[&pane].w - 100.0 * third).abs() < 0.01, "{bad:?}");
            }
        }
    }

    #[test]
    fn shares_that_do_not_add_up_to_one_keep_their_proportions() {
        for (given, want) in [
            (&[2.0, 6.0][..], [0.25, 0.75]),
            (&[0.1, 0.1], [0.5, 0.5]),
            (&[0.3, 0.7], [0.3, 0.7]),
        ] {
            let two = vec![Shape::Leaf, Shape::Leaf];
            let (t, panes) = Tree::from_shape(&branch(Vertical, two.clone(), given)).unwrap();
            assert_same_shape(&t.to_shape(), &branch(Vertical, two, &want));
            let l = t.layout(AREA);
            assert_close(l[&panes[0]].h, 100.0 * want[0]);
            assert_close(l[&panes[1]].y, 100.0 * want[0]);
        }
    }

    #[test]
    fn a_share_too_small_to_see_is_lifted_until_the_pane_can_be_grabbed() {
        let floor = AREA.w * MIN_SHARE * 0.9;
        let two = vec![Shape::Leaf, Shape::Leaf];
        for tiny in [1e-20f32, 1e-6, 0.001, 0.02] {
            let (t, panes) =
                Tree::from_shape(&branch(Horizontal, two.clone(), &[tiny, 1.0])).unwrap();
            let l = t.layout(AREA);
            assert!(l[&panes[0]].w >= floor, "{tiny}: {:?}", l[&panes[0]]);
            assert_close(l[&panes[0]].w + l[&panes[1]].w, AREA.w);
        }

        let mut nested = branch(Horizontal, two.clone(), &[1e-20, 1.0]);
        for _ in 0..6 {
            nested = branch(Horizontal, vec![nested, Shape::Leaf], &[1e-20, 1.0]);
        }
        let (t, panes) = Tree::from_shape(&nested).unwrap();
        let l = t.layout(AREA);
        assert_eq!(panes.len(), 8);
        let mut total = 0.0;
        for pane in &panes {
            assert!(l[pane].w >= 2.0, "pane {pane}: {:?}", l[pane]);
            total += l[pane].w;
        }
        assert_close(total, AREA.w);
    }

    #[test]
    fn a_branch_with_no_children_is_refused_wherever_it_is() {
        assert!(Tree::from_shape(&branch(Horizontal, vec![], &[])).is_none());
        assert!(Tree::from_shape(&branch(Horizontal, vec![], &[1.0])).is_none());
        let inside = branch(
            Horizontal,
            vec![Shape::Leaf, branch(Vertical, vec![], &[])],
            &[0.5, 0.5],
        );
        assert!(Tree::from_shape(&inside).is_none());
    }

    fn nested(depth: usize) -> Shape {
        let mut shape = Shape::Leaf;
        for level in 0..depth {
            let orientation = if level % 2 == 0 { Horizontal } else { Vertical };
            shape = branch(orientation, vec![Shape::Leaf, shape], &[0.5, 0.5]);
        }
        shape
    }

    #[test]
    fn nesting_is_followed_to_a_limit_and_refused_past_it() {
        let (deepest, panes) = Tree::from_shape(&nested(MAX_SHAPE_DEPTH)).expect("the limit");
        assert_eq!(panes.len(), MAX_SHAPE_DEPTH + 1);
        assert_eq!(deepest.layout(AREA).len(), MAX_SHAPE_DEPTH + 1);

        assert!(Tree::from_shape(&nested(MAX_SHAPE_DEPTH + 1)).is_none());
        assert!(Tree::from_shape(&nested(5_000)).is_none());

        let mut chain = Shape::Leaf;
        for _ in 0..5_000 {
            chain = branch(Horizontal, vec![chain], &[1.0]);
        }
        assert!(
            Tree::from_shape(&chain).is_none(),
            "a chain that would collapse to one pane is still not followed"
        );
    }

    fn depth_of(shape: &Shape) -> usize {
        match shape {
            Shape::Leaf => 0,
            Shape::Branch { children, .. } => 1 + children.iter().map(depth_of).max().unwrap_or(0),
        }
    }

    /// Alternating splits, each one nesting a branch, until one more would not
    /// fit. Returns the tree and the leaf at the bottom of the nesting.
    fn at_the_nesting_limit() -> (Tree, PaneId) {
        let mut t = Tree::new();
        let mut leaf = 0;
        for level in 0..MAX_SHAPE_DEPTH {
            let zone = if level % 2 == 0 {
                DropZone::Right
            } else {
                DropZone::Bottom
            };
            leaf = t
                .split_towards(leaf, zone)
                .unwrap_or_else(|| panic!("split {level} is still within the limit"));
        }
        (t, leaf)
    }

    /// Past the limit on purpose, which `from_shape` would refuse: a tree built
    /// by an older build has to keep working.
    fn grown_past_the_limit(levels: usize) -> (Tree, Vec<PaneId>) {
        let mut t = Tree {
            nodes: Vec::new(),
            root: 0,
            vacant: Vec::new(),
            next_pane: 0,
        };
        let mut panes = Vec::new();
        t.root = t.grow(&nested(levels), None, &mut panes);
        (t, panes)
    }

    #[test]
    fn splits_stop_one_short_of_a_shape_that_cannot_be_read_back() {
        let (t, _) = at_the_nesting_limit();
        assert_eq!(depth_of(&t.to_shape()), MAX_SHAPE_DEPTH);
        assert_eq!(t.len(), MAX_SHAPE_DEPTH + 1);
        assert!(
            Tree::from_shape(&t.to_shape()).is_some(),
            "the deepest reachable tree must still be readable"
        );
    }

    #[test]
    fn the_split_that_would_nest_past_the_limit_changes_nothing() {
        let (mut t, deepest) = at_the_nesting_limit();
        let shape = t.to_shape();
        let panes = t.panes();
        let rects = rects_in_leaf_order(&t);

        assert_eq!(
            t.split_towards(deepest, DropZone::Right),
            None,
            "a perpendicular split would nest one branch too many"
        );
        assert_eq!(t.to_shape(), shape, "the tree was left changed");
        assert_eq!(t.panes(), panes, "the panes were left changed");
        assert_eq!(rects_in_leaf_order(&t), rects);

        // The refused pane id must not have been spent either.
        let next = t.split_towards(deepest, DropZone::Bottom).expect("a split");
        assert_eq!(next, panes.len() as PaneId);
    }

    #[test]
    fn a_split_on_the_axis_it_already_sits_on_still_works_at_the_limit() {
        let (mut t, deepest) = at_the_nesting_limit();
        let new = t
            .split_towards(deepest, DropZone::Bottom)
            .expect("joining a branch nests nothing");
        assert_eq!(depth_of(&t.to_shape()), MAX_SHAPE_DEPTH);
        assert!(Tree::from_shape(&t.to_shape()).is_some());

        let l = t.layout(AREA);
        assert_close(l[&deepest].h, l[&new].h);
        assert_close(l[&deepest].w, l[&new].w);
    }

    #[test]
    fn a_move_that_would_nest_past_the_limit_changes_nothing() {
        let (mut t, deepest) = at_the_nesting_limit();
        // A third child, so detaching it collapses no branch and the target
        // stays as deep as it was.
        let third = t.split_towards(deepest, DropZone::Bottom).expect("a split");
        let shape = t.to_shape();
        let panes = t.panes();

        assert!(
            !t.move_pane(third, deepest, DropZone::Right),
            "a perpendicular drop would nest one branch too many"
        );
        assert_eq!(t.to_shape(), shape, "the tree was left changed");
        assert_eq!(t.panes(), panes, "a pane was detached and never put back");
    }

    #[test]
    fn a_tree_deeper_than_the_limit_keeps_working() {
        let levels = MAX_SHAPE_DEPTH + 4;
        let (mut t, panes) = grown_past_the_limit(levels);
        assert_eq!(depth_of(&t.to_shape()), levels);
        assert_eq!(t.layout(AREA).len(), panes.len());

        // `nested` makes the innermost branch Horizontal, and the deepest leaf
        // is its last child.
        let deepest = *panes.last().expect("a pane");
        assert_eq!(
            t.split_towards(deepest, DropZone::Bottom),
            None,
            "an already too deep tree must not be deepened further"
        );
        assert!(
            t.split_towards(deepest, DropZone::Right).is_some(),
            "joining an existing branch must not be refused"
        );

        for pane in t.panes() {
            let alone = t.len() == 1;
            assert_eq!(t.close(pane), !alone, "closing {pane}");
        }
        assert_eq!(t.len(), 1);
        assert_eq!(t.layout(AREA)[&t.panes()[0]], AREA);
    }

    #[test]
    fn nesting_splits_never_outgrow_what_can_be_read_back() {
        let (mut t, mut leaf) = at_the_nesting_limit();
        for level in 0..200 {
            let zone = if level % 2 == 0 {
                DropZone::Right
            } else {
                DropZone::Bottom
            };
            if let Some(new) = t.split_towards(leaf, zone) {
                leaf = new;
            }
            assert!(
                Tree::from_shape(&t.to_shape()).is_some(),
                "after {level} further splits the tree no longer reads back"
            );
        }
        assert!(depth_of(&t.to_shape()) <= MAX_SHAPE_DEPTH);
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;

    /// Deterministic so a failure is reproducible; no dependency for it.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn check_invariants(t: &Tree, area: Rect) {
        let panes = t.panes();
        assert!(!panes.is_empty(), "the tree ran out of panes");

        let mut sorted = panes.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), panes.len(), "duplicated panes: {panes:?}");

        let rects = t.layout(area);
        assert_eq!(rects.len(), panes.len(), "layout and tree disagree");

        assert!(
            Tree::from_shape(&t.to_shape()).is_some(),
            "the tree serialises to a shape it cannot read back"
        );

        let total: f32 = rects.values().map(|r| r.w * r.h).sum();
        assert!(
            (total - area.w * area.h).abs() < 0.5,
            "the area is not covered: {total} vs {}",
            area.w * area.h
        );

        for r in rects.values() {
            assert!(r.w > 0.0 && r.h > 0.0, "degenerate rectangle: {r:?}");
        }

        let list: Vec<&Rect> = rects.values().collect();
        for (i, a) in list.iter().enumerate() {
            for b in &list[i + 1..] {
                let overlap = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0)
                    * (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
                assert!(overlap < 0.5, "overlapping: {a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn random_split_close_resize_keeps_the_tree_sane() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        for seed in 0..40u64 {
            let mut rng = Lcg(seed.wrapping_mul(0x9E3779B9) + 1);
            let mut t = Tree::new();

            for _ in 0..120 {
                let panes = t.panes();
                let pane = panes[rng.below(panes.len())];
                match rng.below(10) {
                    0..=4 => {
                        let o = if rng.below(2) == 0 {
                            Orientation::Horizontal
                        } else {
                            Orientation::Vertical
                        };
                        t.split(pane, o);
                    }
                    5..=7 => {
                        t.close(pane);
                    }
                    _ => {
                        let delta = (rng.below(21) as f32 - 10.0) / 50.0;
                        t.resize(pane, delta);
                    }
                }
                check_invariants(&t, area);
            }

            // Navigation must never return a missing pane, nor the pane itself.
            let panes = t.panes();
            for &p in &panes {
                for d in [
                    Direction::Left,
                    Direction::Right,
                    Direction::Up,
                    Direction::Down,
                ] {
                    if let Some(n) = t.neighbour(p, d, area) {
                        assert_ne!(n, p, "navigated back to itself");
                        assert!(panes.contains(&n), "no such neighbour: {n}");
                    }
                }
            }
        }
    }

    fn garbage(rng: &mut Lcg, depth: usize) -> Shape {
        if depth == 0 || rng.below(3) == 0 {
            return Shape::Leaf;
        }
        let count = if rng.below(12) == 0 {
            0
        } else {
            1 + rng.below(4)
        };
        let shares = if rng.below(4) == 0 {
            rng.below(6)
        } else {
            count
        };
        Shape::Branch {
            orientation: if rng.below(2) == 0 {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            },
            children: (0..count).map(|_| garbage(rng, depth - 1)).collect(),
            flex: (0..shares)
                .map(|_| match rng.below(10) {
                    0 => f32::NAN,
                    1 => -1.0,
                    2 => 0.0,
                    3 => f32::INFINITY,
                    _ => 0.1 + rng.below(20) as f32 / 10.0,
                })
                .collect(),
        }
    }

    fn leaves(shape: &Shape) -> usize {
        match shape {
            Shape::Leaf => 1,
            Shape::Branch { children, .. } => children.iter().map(leaves).sum(),
        }
    }

    fn has_an_empty_branch(shape: &Shape) -> bool {
        match shape {
            Shape::Leaf => false,
            Shape::Branch { children, .. } => {
                children.is_empty() || children.iter().any(has_an_empty_branch)
            }
        }
    }

    fn check_repaired(shape: &Shape) {
        let Shape::Branch {
            orientation,
            children,
            flex,
        } = shape
        else {
            return;
        };
        assert!(children.len() >= 2, "a branch of {}", children.len());
        assert_eq!(flex.len(), children.len());
        assert!(flex.iter().all(|f| f.is_finite() && *f > 0.0), "{flex:?}");
        let sum: f32 = flex.iter().sum();
        assert!((sum - 1.0).abs() < 1e-3, "{flex:?} adds up to {sum}");
        for child in children {
            if let Shape::Branch { orientation: o, .. } = child {
                assert_ne!(o, orientation, "nested in its own axis");
            }
            check_repaired(child);
        }
    }

    #[test]
    fn a_shape_made_of_garbage_is_refused_or_repaired_and_never_panics() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let (mut refused, mut rebuilt) = (0, 0);
        for seed in 0..400u64 {
            let mut rng = Lcg(seed.wrapping_mul(0x9E3779B9) + 1);
            let shape = garbage(&mut rng, 6);
            match Tree::from_shape(&shape) {
                None => {
                    assert!(has_an_empty_branch(&shape), "refused: {shape:?}");
                    refused += 1;
                }
                Some((t, panes)) => {
                    assert!(!has_an_empty_branch(&shape), "accepted: {shape:?}");
                    assert_eq!(panes.len(), leaves(&shape), "{shape:?}");
                    assert_eq!(panes, t.panes());
                    check_invariants(&t, area);
                    check_repaired(&t.to_shape());
                    rebuilt += 1;
                }
            }
        }
        assert!(
            refused > 20 && rebuilt > 20,
            "{refused} refused, {rebuilt} rebuilt"
        );
    }

    #[test]
    fn a_random_tree_survives_its_own_shape() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        for seed in 0..40u64 {
            let mut rng = Lcg(seed.wrapping_mul(0x9E3779B9) + 1);
            let mut t = Tree::new();
            for _ in 0..60 {
                let panes = t.panes();
                let pane = panes[rng.below(panes.len())];
                match rng.below(10) {
                    0..=4 => {
                        let o = if rng.below(2) == 0 {
                            Orientation::Horizontal
                        } else {
                            Orientation::Vertical
                        };
                        t.split(pane, o);
                    }
                    5..=6 => {
                        t.close(pane);
                    }
                    _ => {
                        t.resize(pane, (rng.below(21) as f32 - 10.0) / 50.0);
                    }
                }
            }

            let (back, panes) = Tree::from_shape(&t.to_shape()).expect("its own shape");
            check_invariants(&back, area);
            let (was, now) = (t.layout(area), back.layout(area));
            for (old, new) in t.panes().iter().zip(&panes) {
                let (a, b) = (was[old], now[new]);
                let off =
                    (a.x - b.x).abs() + (a.y - b.y).abs() + (a.w - b.w).abs() + (a.h - b.h).abs();
                assert!(off < 0.05, "seed {seed}: {b:?} was {a:?}");
            }
            assert_eq!(t.len(), panes.len());
        }
    }

    #[test]
    fn moving_and_coming_back_is_stable() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let mut rng = Lcg(7);
        let mut t = Tree::new();
        for _ in 0..30 {
            let panes = t.panes();
            let pane = panes[rng.below(panes.len())];
            let o = if rng.below(2) == 0 {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            };
            t.split(pane, o);
        }

        // Going and coming back must land somewhere that leads back: otherwise
        // navigation "gets lost" and the user notices.
        for &p in &t.panes() {
            for (go, back) in [
                (Direction::Left, Direction::Right),
                (Direction::Up, Direction::Down),
            ] {
                if let Some(n) = t.neighbour(p, go, area) {
                    let there_and_back = t.neighbour(n, back, area);
                    assert!(
                        there_and_back.is_some(),
                        "from {p} going {go:?} reaches {n}, but {n} does not lead back"
                    );
                }
            }
        }
    }
}
