use crate::Rect;

pub type TabId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    NoSuchTab,
    LastTab,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strip {
    order: Vec<TabId>,
    active: TabId,
    next_id: TabId,
}

impl Strip {
    pub fn new() -> Self {
        Self {
            order: vec![0],
            active: 0,
            next_id: 1,
        }
    }

    pub fn tabs(&self) -> &[TabId] {
        &self.order
    }

    #[allow(clippy::len_without_is_empty, reason = "a strip always has one tab")]
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn active(&self) -> TabId {
        self.active
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.order.iter().position(|t| *t == id)
    }

    pub fn active_index(&self) -> usize {
        self.index_of(self.active).unwrap_or(0)
    }

    pub fn add(&mut self) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        self.order.push(id);
        self.active = id;
        id
    }

    /// A missing tab is answered before the count: the caller closes the
    /// window on `LastTab`, and a stale id must never reach that.
    pub fn close(&mut self, id: TabId) -> Closed {
        let Some(index) = self.index_of(id) else {
            return Closed::NoSuchTab;
        };
        if self.order.len() <= 1 {
            return Closed::LastTab;
        }
        self.order.remove(index);
        if self.active == id {
            self.active = self.order[index.min(self.order.len() - 1)];
        }
        Closed::Done
    }

    pub fn activate(&mut self, id: TabId) -> bool {
        if id == self.active || self.index_of(id).is_none() {
            return false;
        }
        self.active = id;
        true
    }

    pub fn select_next(&mut self) -> bool {
        self.go_to((self.active_index() + 1) % self.order.len())
    }

    pub fn select_previous(&mut self) -> bool {
        let len = self.order.len();
        self.go_to((self.active_index() + len - 1) % len)
    }

    pub fn go_to(&mut self, index: usize) -> bool {
        match self.order.get(index) {
            Some(&id) => self.activate(id),
            None => false,
        }
    }

    pub fn move_up(&mut self) -> bool {
        let index = self.active_index();
        if index == 0 {
            return false;
        }
        self.order.swap(index, index - 1);
        true
    }

    pub fn move_down(&mut self) -> bool {
        let index = self.active_index();
        if index + 1 >= self.order.len() {
            return false;
        }
        self.order.swap(index, index + 1);
        true
    }

    pub fn move_to(&mut self, id: TabId, index: usize) -> bool {
        let Some(from) = self.index_of(id) else {
            return false;
        };
        let to = index.min(self.order.len() - 1);
        if from == to {
            return false;
        }
        let tab = self.order.remove(from);
        self.order.insert(to, tab);
        true
    }
}

impl Default for Strip {
    fn default() -> Self {
        Self::new()
    }
}

pub const MIN_WIDTH: f32 = 160.0;
pub const MAX_WIDTH: f32 = 380.0;
pub const DEFAULT_WIDTH: f32 = 232.0;
pub const COLLAPSED_WIDTH: f32 = 76.0;
pub const PAD_X: f32 = 6.0;
pub const PAD_Y: f32 = 8.0;
pub const ROW_GAP: f32 = 2.0;
pub const BORDER: f32 = 1.0;
pub const INSET: f32 = 4.0;
pub const ICON_GAP: f32 = 2.0;
pub const DOT: f32 = 6.0;
pub const RAIL_BAR: f32 = 2.0;
pub const TOOLTIP_GAP: f32 = 10.0;
pub const TOOLTIP_PAD: f32 = 6.0;

pub fn clamp_width(width: f32) -> f32 {
    if width.is_nan() {
        return DEFAULT_WIDTH;
    }
    width.clamp(MIN_WIDTH, MAX_WIDTH).round()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sidebar {
    pub width: f32,
    pub collapsed: bool,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            collapsed: false,
        }
    }
}

impl Sidebar {
    pub fn shown_width(&self) -> f32 {
        if self.collapsed {
            COLLAPSED_WIDTH
        } else {
            clamp_width(self.width)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub cell_w: f32,
    pub cell_h: f32,
    pub edge_hit: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Content,
    Edge,
    Row(usize),
    Close(usize),
    NewTab,
    Toggle,
    Blank,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    pub sidebar: Rect,
    pub content: Rect,
    pub collapsed: bool,
    /// `rows[0]` is tab `first`, not tab 0: with more tabs than fit, only the
    /// window around the active one is laid out.
    pub first: usize,
    pub rows: Vec<Rect>,
    pub closable: bool,
    pub new_tab: Rect,
    pub toggle: Rect,
    pub edge: Option<Rect>,
    cell: (f32, f32),
}

fn inside(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

pub fn content(window: Rect, sidebar: Sidebar) -> Rect {
    let taken = sidebar.shown_width().min(window.w.max(0.0));
    Rect::new(
        window.x + taken,
        window.y,
        (window.w - taken).max(0.0),
        window.h,
    )
}

pub fn geometry(
    window: Rect,
    sidebar: Sidebar,
    tabs: usize,
    active: usize,
    metrics: Metrics,
) -> Geometry {
    let content = content(window, sidebar);
    let side = Rect::new(window.x, window.y, content.x - window.x, window.h);

    let (x, w, row_h, button_h) = if sidebar.collapsed {
        (
            side.x + PAD_X,
            (side.w - 2.0 * PAD_X).max(0.0),
            2.0 * metrics.cell_h + ICON_GAP + 2.0 * INSET,
            metrics.cell_h + 2.0 * INSET,
        )
    } else {
        (
            side.x + PAD_X,
            (side.w - 2.0 * PAD_X - BORDER).max(0.0),
            2.0 * metrics.cell_h + 2.0 * INSET,
            metrics.cell_h + 2.0 * INSET,
        )
    };

    let toggle = Rect::new(x, side.bottom() - PAD_Y - button_h, w, button_h);
    let new_tab = Rect::new(x, toggle.y - ROW_GAP - button_h, w, button_h);

    let top = side.y + PAD_Y;
    let room = new_tab.y - top;
    let fit = if room > 0.0 {
        (room / (row_h + ROW_GAP)).floor() as usize
    } else {
        0
    };
    let shown = fit.min(tabs);
    let first = if shown == 0 || active < shown {
        0
    } else {
        (active + 1 - shown).min(tabs - shown)
    };
    let rows = (0..shown)
        .map(|i| Rect::new(x, top + i as f32 * (row_h + ROW_GAP), w, row_h))
        .collect();

    Geometry {
        sidebar: side,
        content,
        collapsed: sidebar.collapsed,
        first,
        rows,
        closable: !sidebar.collapsed && tabs > 1,
        new_tab,
        toggle,
        edge: (!sidebar.collapsed).then(|| {
            Rect::new(
                side.right() - metrics.edge_hit / 2.0,
                side.y,
                metrics.edge_hit,
                side.h,
            )
        }),
        cell: (metrics.cell_w, metrics.cell_h),
    }
}

impl Geometry {
    pub fn row(&self, tab: usize) -> Option<Rect> {
        self.rows.get(tab.checked_sub(self.first)?).copied()
    }

    pub fn close(&self, row: Rect) -> Rect {
        let w = (self.cell.0 + PAD_X).min(row.w);
        Rect::new(row.right() - w, row.y + INSET, w, self.cell.1)
    }

    pub fn icon(&self, row: Rect) -> Rect {
        let wanted = 2.0 * self.cell.0;
        let x = if self.collapsed {
            row.x + ((row.w - wanted) / 2.0).max(0.0)
        } else {
            row.x + RAIL_BAR + INSET
        };
        let w = wanted.min((row.right() - x).max(0.0));
        Rect::new(x, row.y + INSET, w, self.cell.1)
    }

    pub fn title(&self, row: Rect) -> Rect {
        if self.collapsed {
            let y = row.y + INSET + self.cell.1 + ICON_GAP;
            let w = (row.w - 2.0 * ICON_GAP).max(0.0);
            return Rect::new(row.x + ICON_GAP, y, w, self.cell.1);
        }
        let icon = self.icon(row);
        let x = (icon.right() + INSET).min(row.right());
        Rect::new(x, icon.y, (row.right() - INSET - x).max(0.0), self.cell.1)
    }

    pub fn path(&self, row: Rect) -> Rect {
        let title = self.title(row);
        Rect::new(title.x, title.y + self.cell.1, title.w, self.cell.1)
    }

    pub fn dot(&self, row: Rect) -> Rect {
        if self.collapsed {
            return Rect::new(row.right() - DOT - ICON_GAP, row.y + ICON_GAP, DOT, DOT);
        }
        let path = self.path(row);
        let y = path.y + ((self.cell.1 - DOT) / 2.0).max(0.0);
        Rect::new(path.right() - DOT, y, DOT, DOT)
    }

    pub fn tooltip(
        &self,
        window: Rect,
        tab: usize,
        cell: (f32, f32),
        cols: usize,
        lines: usize,
    ) -> Option<Rect> {
        if !self.collapsed || cols == 0 || lines == 0 {
            return None;
        }
        let row = self.row(tab)?;
        let w = cols as f32 * cell.0 + 2.0 * TOOLTIP_PAD;
        let h = lines as f32 * cell.1 + 2.0 * TOOLTIP_PAD;
        if w > window.w || h > window.h {
            return None;
        }
        let x = (self.sidebar.right() + TOOLTIP_GAP).min(window.right() - w);
        let y = row.y.min(window.bottom() - h);
        Some(Rect::new(x, y, w, h))
    }

    /// The edge is tested first: half of its hit area lies outside the sidebar.
    pub fn hit(&self, x: f32, y: f32) -> Hit {
        if self.edge.is_some_and(|e| inside(e, x, y)) {
            return Hit::Edge;
        }
        if !inside(self.sidebar, x, y) {
            return Hit::Content;
        }
        if inside(self.toggle, x, y) {
            return Hit::Toggle;
        }
        if inside(self.new_tab, x, y) {
            return Hit::NewTab;
        }
        for (i, row) in self.rows.iter().enumerate() {
            if inside(*row, x, y) {
                let tab = self.first + i;
                return if self.closable && inside(self.close(*row), x, y) {
                    Hit::Close(tab)
                } else {
                    Hit::Row(tab)
                };
            }
        }
        Hit::Blank
    }

    /// A gap, not a position: gap `n` is the one above tab `n`.
    pub fn drop_slot(&self, y: f32) -> Option<usize> {
        if self.rows.is_empty() {
            return None;
        }
        let above = self.rows.iter().filter(|r| y >= r.y + r.h / 2.0).count();
        Some(self.first + above)
    }

    pub fn slot_line(&self, slot: usize) -> Option<Rect> {
        let gap = slot.checked_sub(self.first)?;
        let (top, last) = (self.rows.first()?, self.rows.last()?);
        let middle = match self.rows.get(gap) {
            Some(row) => row.y - ROW_GAP / 2.0,
            None if gap == self.rows.len() => last.bottom() + ROW_GAP / 2.0,
            None => return None,
        };
        Some(Rect::new(top.x, middle - DROP_LINE / 2.0, top.w, DROP_LINE))
    }

    pub fn landing(&self, from: usize, y: f32) -> Option<(usize, Rect)> {
        let slot = self.drop_slot(y)?;
        Some((drop_index(from, slot)?, self.slot_line(slot)?))
    }

    pub fn floating(&self, top: f32) -> Option<Rect> {
        let (first, last) = (self.rows.first()?, self.rows.last()?);
        let y = top.clamp(first.y, last.y).round();
        Some(Rect::new(first.x, y, first.w, first.h))
    }

    pub fn grab(&self, tab: TabId, x: f32, y: f32) -> Option<Drag> {
        match self.hit(x, y) {
            Hit::Row(index) => Some(Drag::new(tab, (x, y), self.row(index)?)),
            _ => None,
        }
    }

    pub fn edge_scroll(&self, top: f32, tabs: usize) -> Option<usize> {
        let (first, last) = (self.rows.first()?, self.rows.last()?);
        if top < first.y {
            self.first.checked_sub(1)
        } else if top > last.y && self.first + self.rows.len() < tabs {
            Some(self.first + 1)
        } else {
            None
        }
    }
}

pub const DROP_LINE: f32 = 2.0;
pub const DRAG_THRESHOLD: f32 = 4.0;

/// `slot` is a gap as `Geometry::drop_slot` counts them. The two gaps around
/// the tab itself leave it where it is.
pub fn drop_index(from: usize, slot: usize) -> Option<usize> {
    if slot < from {
        Some(slot)
    } else if slot > from + 1 {
        Some(slot - 1)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    tab: TabId,
    press: (f32, f32),
    grab: f32,
    moving: bool,
}

impl Drag {
    pub fn new(tab: TabId, press: (f32, f32), row: Rect) -> Self {
        Self {
            tab,
            press,
            grab: press.1 - row.y,
            moving: false,
        }
    }

    pub fn tab(&self) -> TabId {
        self.tab
    }

    pub fn is_moving(&self) -> bool {
        self.moving
    }

    /// Latches: a row pulled back to where it was pressed is still dragged.
    pub fn pointer(&mut self, x: f32, y: f32) -> bool {
        let far = |a: f32, b: f32| (a - b).abs() >= DRAG_THRESHOLD;
        self.moving |= far(x, self.press.0) || far(y, self.press.1);
        self.moving
    }

    pub fn top(&self, y: f32) -> f32 {
        y - self.grab
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1200.0,
        h: 700.0,
    };

    const METRICS: Metrics = Metrics {
        cell_w: 10.0,
        cell_h: 19.0,
        edge_hit: 8.0,
    };

    const ROW_H: f32 = 2.0 * 19.0 + 2.0 * INSET;

    fn expanded(width: f32) -> Sidebar {
        Sidebar {
            width,
            collapsed: false,
        }
    }

    fn rail() -> Sidebar {
        Sidebar {
            width: DEFAULT_WIDTH,
            collapsed: true,
        }
    }

    fn centre(r: Rect) -> (f32, f32) {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    fn strip_of(n: usize) -> Strip {
        let mut s = Strip::new();
        for _ in 1..n {
            s.add();
        }
        s
    }

    #[test]
    fn a_new_strip_has_one_active_tab() {
        let s = Strip::new();
        assert_eq!(s.tabs(), [0]);
        assert_eq!(s.active(), 0);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn adding_appends_and_activates() {
        let mut s = Strip::new();
        let a = s.add();
        let b = s.add();
        assert_eq!(s.tabs(), [0, a, b]);
        assert_eq!(s.active(), b);
        assert_eq!(s.active_index(), 2);
    }

    #[test]
    fn an_id_is_never_handed_out_twice() {
        let mut s = Strip::new();
        let a = s.add();
        let b = s.add();
        assert_eq!(s.close(b), Closed::Done);
        assert_eq!(s.close(a), Closed::Done);
        let c = s.add();
        assert!(![0, a, b].contains(&c), "{c} was already used");
        assert_eq!(s.tabs(), [0, c]);
    }

    #[test]
    fn closing_the_active_tab_activates_the_one_after_it() {
        let mut s = strip_of(4);
        assert!(s.activate(1));
        assert_eq!(s.close(1), Closed::Done);
        assert_eq!(s.tabs(), [0, 2, 3]);
        assert_eq!(s.active(), 2);
    }

    #[test]
    fn closing_the_active_tab_at_the_end_activates_the_one_before_it() {
        let mut s = strip_of(3);
        assert_eq!(s.active(), 2);
        assert_eq!(s.close(2), Closed::Done);
        assert_eq!(s.tabs(), [0, 1]);
        assert_eq!(s.active(), 1);
    }

    #[test]
    fn closing_an_inactive_tab_leaves_the_active_one_alone() {
        let mut s = strip_of(4);
        assert_eq!(s.active(), 3);
        assert_eq!(s.close(0), Closed::Done);
        assert_eq!(s.active(), 3);
        assert_eq!(s.close(2), Closed::Done);
        assert_eq!(s.active(), 3);
        assert_eq!(s.tabs(), [1, 3]);
    }

    #[test]
    fn the_last_tab_and_an_unknown_tab_cannot_be_closed() {
        let mut s = Strip::new();
        assert_eq!(s.close(0), Closed::LastTab);
        assert_eq!(s.tabs(), [0]);
        assert_eq!(s.active(), 0);

        let mut s = strip_of(2);
        assert_eq!(s.close(99), Closed::NoSuchTab);
        assert_eq!(s.tabs(), [0, 1]);
    }

    #[test]
    fn an_unknown_tab_is_not_the_last_tab_even_when_one_is_left() {
        let mut s = strip_of(3);
        assert_eq!(s.close(1), Closed::Done);
        assert_eq!(s.close(2), Closed::Done);
        assert_eq!(s.tabs(), [0]);
        assert_eq!(s.close(1), Closed::NoSuchTab, "it was closed already");
        assert_eq!(s.close(99), Closed::NoSuchTab, "it never existed");
        assert_eq!(s.close(0), Closed::LastTab);
        assert_eq!(s.tabs(), [0]);
    }

    #[test]
    fn next_and_previous_wrap_around() {
        let mut s = strip_of(3);
        assert_eq!(s.active(), 2);
        assert!(s.select_next());
        assert_eq!(s.active(), 0, "next from the last wraps to the first");
        assert!(s.select_next());
        assert_eq!(s.active(), 1);
        assert!(s.select_previous());
        assert_eq!(s.active(), 0);
        assert!(s.select_previous());
        assert_eq!(s.active(), 2, "previous from the first wraps to the last");
    }

    #[test]
    fn next_and_previous_follow_the_order_after_a_move() {
        let mut s = strip_of(3);
        assert!(s.activate(0));
        assert!(s.move_down());
        assert_eq!(s.tabs(), [1, 0, 2]);
        assert!(s.select_next());
        assert_eq!(s.active(), 2);
        assert!(s.select_previous());
        assert!(s.select_previous());
        assert_eq!(s.active(), 1);
    }

    #[test]
    fn with_one_tab_there_is_nowhere_to_go() {
        let mut s = Strip::new();
        assert!(!s.select_next());
        assert!(!s.select_previous());
        assert!(!s.move_up());
        assert!(!s.move_down());
        assert_eq!(s.active(), 0);
    }

    #[test]
    fn go_to_takes_a_position_not_an_id() {
        let mut s = strip_of(4);
        assert_eq!(s.close(1), Closed::Done);
        assert_eq!(s.tabs(), [0, 2, 3]);
        assert!(s.go_to(1));
        assert_eq!(s.active(), 2);
        assert!(!s.go_to(1), "already there");
        assert!(!s.go_to(3), "past the end");
        assert_eq!(s.active(), 2);
        assert!(s.go_to(0));
        assert_eq!(s.active(), 0);
    }

    #[test]
    fn activating_an_unknown_or_the_current_tab_changes_nothing() {
        let mut s = strip_of(2);
        assert!(!s.activate(1));
        assert!(!s.activate(7));
        assert_eq!(s.active(), 1);
        assert!(s.activate(0));
        assert_eq!(s.active(), 0);
    }

    #[test]
    fn moving_reorders_and_keeps_the_same_tab_active() {
        let mut s = strip_of(3);
        assert!(s.activate(1));
        assert!(s.move_up());
        assert_eq!(s.tabs(), [1, 0, 2]);
        assert_eq!(s.active(), 1);
        assert!(s.move_down());
        assert!(s.move_down());
        assert_eq!(s.tabs(), [0, 2, 1]);
        assert_eq!(s.active(), 1);
    }

    #[test]
    fn moving_stops_at_both_ends() {
        let mut s = strip_of(3);
        assert!(!s.move_down(), "the last tab cannot move further down");
        assert_eq!(s.tabs(), [0, 1, 2]);
        assert!(s.activate(0));
        assert!(!s.move_up(), "the first tab cannot move further up");
        assert_eq!(s.tabs(), [0, 1, 2]);
    }

    #[test]
    fn a_tab_moves_to_any_position_and_the_rest_keep_their_order() {
        for (id, to, expected) in [
            (1, 0, [1, 0, 2, 3]),
            (1, 2, [0, 2, 1, 3]),
            (1, 3, [0, 2, 3, 1]),
            (0, 3, [1, 2, 3, 0]),
            (0, 1, [1, 0, 2, 3]),
            (3, 0, [3, 0, 1, 2]),
            (3, 2, [0, 1, 3, 2]),
            (2, 1, [0, 2, 1, 3]),
        ] {
            let mut s = strip_of(4);
            assert!(s.move_to(id, to), "tab {id} to {to}");
            assert_eq!(s.tabs(), expected, "tab {id} to {to}");
        }

        for from in 0..5 {
            for to in 0..5 {
                let mut s = strip_of(5);
                let id = s.tabs()[from];
                assert_eq!(s.move_to(id, to), from != to, "{from} to {to}");
                assert_eq!(s.index_of(id), Some(to), "{from} to {to}");
                let rest: Vec<TabId> = s.tabs().iter().copied().filter(|t| *t != id).collect();
                let before: Vec<TabId> = (0..5).filter(|t| *t != id).collect();
                assert_eq!(rest, before, "{from} to {to} shuffled the others");
            }
        }
    }

    #[test]
    fn moving_a_tab_to_where_it_is_or_moving_a_stranger_changes_nothing() {
        let mut s = strip_of(4);
        for index in 0..4 {
            let id = s.tabs()[index];
            assert!(!s.move_to(id, index), "tab {id} is already at {index}");
        }
        assert!(!s.move_to(99, 0), "no such tab");
        assert_eq!(s.tabs(), [0, 1, 2, 3]);

        assert!(s.move_to(1, 99), "past the end is the end");
        assert_eq!(s.tabs(), [0, 2, 3, 1]);
        assert!(!s.move_to(1, 99), "already last");

        let mut one = Strip::new();
        assert!(!one.move_to(0, 0));
        assert!(!one.move_to(0, 5));
        assert_eq!(one.tabs(), [0]);
    }

    #[test]
    fn the_active_tab_is_the_same_tab_wherever_a_move_puts_it() {
        let mut s = strip_of(4);
        assert!(s.activate(1));
        assert!(s.move_to(1, 3), "the active tab itself");
        assert_eq!(s.active(), 1);
        assert_eq!(s.active_index(), 3);

        assert!(s.move_to(3, 0), "a tab that jumps over the active one");
        assert_eq!(s.tabs(), [3, 0, 2, 1]);
        assert_eq!(s.active(), 1);
        assert!(s.move_to(1, 0));
        assert_eq!(s.active(), 1);
        assert_eq!(s.active_index(), 0);
        assert!(s.select_next());
        assert_eq!(s.active(), 3, "next follows the new order");
    }

    #[test]
    fn the_width_is_clamped_to_its_limits() {
        assert_eq!(clamp_width(10.0), MIN_WIDTH);
        assert_eq!(clamp_width(159.9), MIN_WIDTH);
        assert_eq!(clamp_width(160.0), 160.0);
        assert_eq!(clamp_width(300.4), 300.0);
        assert_eq!(clamp_width(380.0), 380.0);
        assert_eq!(clamp_width(9999.0), MAX_WIDTH);
        assert_eq!(clamp_width(f32::NAN), DEFAULT_WIDTH);
        assert_eq!(MIN_WIDTH, 160.0);
        assert_eq!(MAX_WIDTH, 380.0);
    }

    #[test]
    fn the_expanded_sidebar_and_the_content_tile_the_window() {
        let g = geometry(WINDOW, Sidebar::default(), 1, 0, METRICS);
        assert_eq!(g.sidebar, Rect::new(0.0, 0.0, 232.0, 700.0));
        assert_eq!(g.content, Rect::new(232.0, 0.0, 968.0, 700.0));
        assert_eq!(content(WINDOW, Sidebar::default()), g.content);
        assert!(!g.collapsed);
    }

    #[test]
    fn the_geometry_clamps_a_width_outside_the_limits() {
        let narrow = geometry(WINDOW, expanded(20.0), 1, 0, METRICS);
        assert_eq!(narrow.sidebar.w, 160.0);
        assert_eq!(narrow.content.x, 160.0);
        assert_eq!(narrow.content.w, 1040.0);

        let wide = geometry(WINDOW, expanded(900.0), 1, 0, METRICS);
        assert_eq!(wide.sidebar.w, 380.0);
        assert_eq!(wide.content.x, 380.0);
        assert_eq!(wide.content.w, 820.0);
    }

    #[test]
    fn the_collapsed_sidebar_is_a_76_pixel_rail_whatever_the_stored_width() {
        let g = geometry(WINDOW, rail(), 3, 0, METRICS);
        assert_eq!(g.sidebar, Rect::new(0.0, 0.0, COLLAPSED_WIDTH, 700.0));
        assert_eq!(
            g.content,
            Rect::new(COLLAPSED_WIDTH, 0.0, 1200.0 - COLLAPSED_WIDTH, 700.0)
        );
        assert!(g.collapsed);
        assert_eq!(g.edge, None);
    }

    #[test]
    fn the_window_origin_carries_into_every_rectangle() {
        let window = Rect::new(100.0, 50.0, 1000.0, 600.0);
        let g = geometry(window, Sidebar::default(), 2, 0, METRICS);
        assert_eq!(g.sidebar, Rect::new(100.0, 50.0, 232.0, 600.0));
        assert_eq!(g.content, Rect::new(332.0, 50.0, 768.0, 600.0));
        assert_eq!(g.rows[0].x, 100.0 + PAD_X);
        assert_eq!(g.rows[0].y, 50.0 + PAD_Y);
        assert_eq!(g.toggle.bottom(), 650.0 - PAD_Y);
        assert_eq!(g.edge.unwrap().y, 50.0);
        assert_eq!(g.hit(110.0, 60.0), Hit::Row(0));
        assert_eq!(g.hit(10.0, 60.0), Hit::Content);
    }

    #[test]
    fn a_window_narrower_than_the_sidebar_leaves_no_negative_content() {
        let window = Rect::new(0.0, 0.0, 100.0, 400.0);
        let g = geometry(window, Sidebar::default(), 1, 0, METRICS);
        assert_eq!(g.sidebar.w, 100.0);
        assert_eq!(g.content, Rect::new(100.0, 0.0, 0.0, 400.0));
    }

    #[test]
    fn expanded_rows_stack_from_the_top_inside_the_padding() {
        let g = geometry(WINDOW, Sidebar::default(), 3, 0, METRICS);
        assert_eq!(g.rows.len(), 3);
        assert_eq!(g.first, 0);
        for (i, row) in g.rows.iter().enumerate() {
            assert_eq!(row.x, PAD_X, "row {i}");
            assert_eq!(row.w, 232.0 - 2.0 * PAD_X - BORDER, "row {i}");
            assert_eq!(row.h, ROW_H, "row {i}");
            assert_eq!(row.y, PAD_Y + i as f32 * (ROW_H + ROW_GAP), "row {i}");
        }
    }

    #[test]
    fn a_rail_row_is_64_by_48_with_the_icon_over_the_name() {
        let g = geometry(WINDOW, rail(), 3, 0, METRICS);
        assert_eq!(g.sidebar.w, COLLAPSED_WIDTH);
        assert_eq!(g.rows.len(), 3);
        let button_h = 19.0 + 2.0 * INSET;
        for (i, row) in g.rows.iter().enumerate() {
            assert_eq!(row.x, PAD_X, "row {i}");
            assert_eq!((row.w, row.h), (64.0, 48.0), "row {i}");
            assert_eq!(row.y, PAD_Y + i as f32 * (48.0 + ROW_GAP), "row {i}");
        }
        assert_eq!((g.new_tab.w, g.new_tab.h), (g.rows[0].w, button_h));
        assert_eq!((g.toggle.w, g.toggle.h), (g.rows[0].w, button_h));
        assert_eq!(g.new_tab.x, PAD_X);

        let row = g.rows[0];
        let icon = g.icon(row);
        assert_eq!(icon.w, 2.0 * METRICS.cell_w, "two cells for a monogram");
        assert_eq!(icon.h, METRICS.cell_h);
        assert_eq!(icon.y, row.y + INSET);
        assert_eq!(
            icon.x - row.x,
            row.right() - icon.right(),
            "the icon is off centre: {icon:?} in {row:?}"
        );
        let name = g.title(row);
        assert_eq!(name.y, icon.bottom() + ICON_GAP);
        assert_eq!(name.bottom(), row.bottom() - INSET);
        assert!(
            name.w >= 4.0 * METRICS.cell_w,
            "no room for a name: {name:?}"
        );
        let dot = g.dot(row);
        assert_eq!(dot.right(), row.right() - ICON_GAP);
        assert_eq!(dot.y, row.y + ICON_GAP);
        assert_eq!((dot.w, dot.h), (DOT, DOT));
    }

    #[test]
    fn an_open_row_puts_the_icon_left_of_the_title_with_the_path_under_it() {
        let g = geometry(WINDOW, Sidebar::default(), 3, 0, METRICS);
        let row = g.rows[1];
        let icon = g.icon(row);
        assert_eq!(icon.x, row.x + RAIL_BAR + INSET);
        assert_eq!((icon.w, icon.h), (2.0 * METRICS.cell_w, METRICS.cell_h));

        let title = g.title(row);
        assert_eq!(title.y, icon.y);
        assert!(title.x >= icon.right(), "the title runs over the icon");
        assert_eq!(title.right(), row.right() - INSET);
        let path = g.path(row);
        assert_eq!((path.x, path.w), (title.x, title.w));
        assert_eq!(path.y, title.bottom());
        assert!(path.bottom() <= row.bottom(), "{path:?} leaves {row:?}");
        let dot = g.dot(row);
        assert_eq!(dot.right(), path.right());
        assert!(dot.y >= path.y && dot.bottom() <= path.bottom(), "{dot:?}");
        assert!(dot.x > g.close(row).x, "the dot is under the close button");
    }

    #[test]
    fn a_row_narrower_than_the_icon_keeps_every_part_inside_it() {
        let window = Rect::new(0.0, 0.0, 30.0, 700.0);
        for sidebar in [Sidebar::default(), rail()] {
            let g = geometry(window, sidebar, 2, 0, METRICS);
            let row = g.rows[0];
            for part in [g.icon(row), g.title(row), g.path(row), g.close(row)] {
                assert!(part.w >= 0.0, "{part:?} {sidebar:?}");
                assert!(part.right() <= row.right(), "{part:?} {sidebar:?}");
            }
        }
    }

    const CELL: (f32, f32) = (METRICS.cell_w, METRICS.cell_h);

    #[test]
    fn a_tooltip_opens_beside_the_rail_row_it_explains() {
        let g = geometry(WINDOW, rail(), 3, 0, METRICS);
        let tip = g.tooltip(WINDOW, 1, CELL, 20, 3).expect("a tooltip");
        assert_eq!(tip.x, g.sidebar.right() + TOOLTIP_GAP);
        assert_eq!(tip.y, g.rows[1].y);
        assert_eq!(tip.w, 20.0 * CELL.0 + 2.0 * TOOLTIP_PAD);
        assert_eq!(tip.h, 3.0 * CELL.1 + 2.0 * TOOLTIP_PAD);

        assert_eq!(g.tooltip(WINDOW, 1, CELL, 0, 3), None, "nothing to say");
        assert_eq!(g.tooltip(WINDOW, 1, CELL, 20, 0), None, "no lines");
        assert_eq!(g.tooltip(WINDOW, 7, CELL, 20, 3), None, "no such row");
        let open = geometry(WINDOW, expanded(DEFAULT_WIDTH), 3, 0, METRICS);
        assert_eq!(
            open.tooltip(WINDOW, 1, CELL, 20, 3),
            None,
            "an expanded row already shows its title and path"
        );
    }

    #[test]
    fn a_tooltip_at_the_bottom_row_rides_up_instead_of_leaving_the_window() {
        let g = geometry(WINDOW, rail(), 40, 39, METRICS);
        let last = g.rows.len() - 1;
        let tall = g
            .tooltip(WINDOW, g.first + last, CELL, 20, 20)
            .expect("a tooltip");
        assert!(tall.y < g.rows[last].y, "{tall:?}");
        assert_eq!(tall.bottom(), WINDOW.bottom());
        assert!(tall.y >= WINDOW.y, "{tall:?}");
    }

    #[test]
    fn a_tooltip_too_big_for_the_window_is_not_placed_at_all() {
        let small = Rect::new(300.0, 200.0, 400.0, 300.0);
        let g = geometry(small, rail(), 2, 0, METRICS);
        assert_eq!(
            g.tooltip(small, 0, CELL, 60, 3),
            None,
            "wider than the window"
        );
        assert_eq!(g.tooltip(small, 0, CELL, 20, 20), None, "taller than it");

        let tip = g.tooltip(small, 0, CELL, 38, 3).expect("a tooltip");
        assert!(tip.x >= small.x, "{tip:?}");
        assert_eq!(tip.right(), small.right(), "pushed back inside");
        assert!(
            tip.y >= small.y && tip.bottom() <= small.bottom(),
            "{tip:?}"
        );
    }

    #[test]
    fn the_buttons_sit_at_the_bottom_with_new_tab_above_the_toggle() {
        for sidebar in [Sidebar::default(), rail()] {
            let g = geometry(WINDOW, sidebar, 2, 0, METRICS);
            assert_eq!(g.toggle.bottom(), 700.0 - PAD_Y, "{sidebar:?}");
            assert_eq!(g.new_tab.bottom(), g.toggle.y - ROW_GAP, "{sidebar:?}");
            assert!(g.new_tab.h > 0.0 && g.toggle.h > 0.0, "{sidebar:?}");
            let last = g.rows.last().unwrap();
            assert!(last.bottom() <= g.new_tab.y, "{sidebar:?}");
        }
        let g = geometry(WINDOW, Sidebar::default(), 2, 0, METRICS);
        assert_eq!(g.new_tab.h, 19.0 + 2.0 * INSET);
        assert_eq!(g.new_tab.x, PAD_X);
        assert_eq!(g.new_tab.w, 232.0 - 2.0 * PAD_X - BORDER);
    }

    #[test]
    fn more_tabs_than_fit_show_the_window_around_the_active_one() {
        let window = Rect::new(0.0, 0.0, 800.0, 300.0);
        let per_row = ROW_H + ROW_GAP;
        let button = 19.0 + 2.0 * INSET;
        let room = 300.0 - 2.0 * PAD_Y - 2.0 * button - ROW_GAP;
        let fit = (room / per_row).floor() as usize;
        assert!((2..10).contains(&fit), "the fixture must overflow: {fit}");

        for active in 0..10 {
            let g = geometry(window, Sidebar::default(), 10, active, METRICS);
            assert_eq!(g.rows.len(), fit, "active {active}");
            assert!(
                (g.first..g.first + fit).contains(&active),
                "active {active} is outside the rows shown from {}",
                g.first
            );
            assert!(g.first + fit <= 10, "active {active} runs past the end");
            let last = g.rows.last().unwrap();
            assert!(last.bottom() <= g.new_tab.y, "active {active}");
            assert_eq!(g.row(active), Some(g.rows[active - g.first]));
        }

        let top = geometry(window, Sidebar::default(), 10, 0, METRICS);
        assert_eq!(top.first, 0);
        assert_eq!(top.row(fit), None, "the tab past the fold has no row");
        let end = geometry(window, Sidebar::default(), 10, 9, METRICS);
        assert_eq!(end.first, 10 - fit);
        assert_eq!(end.row(0), None, "the tab above the fold has no row");
        let (x, y) = centre(end.rows[0]);
        assert_eq!(end.hit(x - 20.0, y), Hit::Row(10 - fit));

        let stray = geometry(window, Sidebar::default(), 10, 99, METRICS);
        assert_eq!(stray.first, 10 - fit, "rows must stay on tabs that exist");
    }

    #[test]
    fn a_window_too_short_for_any_row_has_none() {
        let window = Rect::new(0.0, 0.0, 800.0, 60.0);
        let g = geometry(window, Sidebar::default(), 3, 2, METRICS);
        assert!(g.rows.is_empty());
        assert_eq!(g.first, 0);
        assert_eq!(g.row(2), None);
    }

    const SHORT: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 800.0,
        h: 300.0,
    };

    fn overflowing(active: usize) -> Geometry {
        let g = geometry(SHORT, Sidebar::default(), 10, active, METRICS);
        assert_eq!(g.rows.len(), 4, "the fixture must show four rows of ten");
        g
    }

    #[test]
    fn the_pointer_picks_the_gap_its_half_of_the_row_faces() {
        for sidebar in [Sidebar::default(), rail()] {
            let g = geometry(WINDOW, sidebar, 3, 0, METRICS);
            for (i, row) in g.rows.iter().enumerate() {
                let centre = row.y + row.h / 2.0;
                assert_eq!(g.drop_slot(row.y), Some(i), "top of row {i}");
                assert_eq!(g.drop_slot(centre - 0.5), Some(i), "upper half of {i}");
                assert_eq!(g.drop_slot(centre), Some(i + 1), "lower half of {i}");
                assert_eq!(g.drop_slot(row.bottom() - 0.5), Some(i + 1), "end of {i}");
                assert_eq!(g.drop_slot(row.bottom() + 1.0), Some(i + 1), "under {i}");
            }
            assert_eq!(g.drop_slot(2.0), Some(0), "the top padding");
            assert_eq!(g.drop_slot(-400.0), Some(0), "above the window");
            assert_eq!(g.drop_slot(g.new_tab.y + 3.0), Some(3), "over the buttons");
            assert_eq!(g.drop_slot(9000.0), Some(3), "below the window");
        }
    }

    #[test]
    fn past_the_fold_a_gap_is_numbered_by_the_tab_under_it() {
        let end = overflowing(9);
        assert_eq!(end.first, 6);
        assert_eq!(end.drop_slot(-50.0), Some(6));
        assert_eq!(end.drop_slot(end.rows[0].y + 1.0), Some(6));
        assert_eq!(end.drop_slot(end.rows[1].y + 1.0), Some(7));
        assert_eq!(end.drop_slot(end.rows[3].bottom() - 1.0), Some(10));
        assert_eq!(end.drop_slot(9000.0), Some(10));

        let middle = overflowing(5);
        assert_eq!(middle.first, 2);
        assert_eq!(middle.drop_slot(-50.0), Some(2));
        assert_eq!(
            middle.drop_slot(9000.0),
            Some(6),
            "not the end of the strip"
        );

        let none = geometry(Rect::new(0.0, 0.0, 800.0, 60.0), rail(), 3, 2, METRICS);
        assert!(none.rows.is_empty());
        assert_eq!(none.drop_slot(30.0), None);
        assert_eq!(none.slot_line(0), None);
        assert_eq!(none.landing(2, 30.0), None);
        assert_eq!(none.floating(30.0), None);
        assert_eq!(none.edge_scroll(-30.0, 3), None);
    }

    #[test]
    fn a_gap_next_to_the_tab_itself_moves_nothing() {
        assert_eq!(drop_index(2, 0), Some(0));
        assert_eq!(drop_index(2, 1), Some(1));
        assert_eq!(drop_index(2, 2), None, "the gap above it");
        assert_eq!(drop_index(2, 3), None, "the gap below it");
        assert_eq!(drop_index(2, 4), Some(3));
        assert_eq!(drop_index(2, 5), Some(4));
        assert_eq!(drop_index(0, 0), None);
        assert_eq!(drop_index(0, 1), None);
        assert_eq!(drop_index(0, 2), Some(1));
        assert_eq!(drop_index(4, 5), None);
        assert_eq!(drop_index(4, 4), None);
        assert_eq!(drop_index(4, 3), Some(3));
    }

    #[test]
    fn the_line_is_two_pixels_in_the_gap_between_two_rows() {
        assert_eq!(DROP_LINE, 2.0);
        for sidebar in [Sidebar::default(), rail()] {
            let g = geometry(WINDOW, sidebar, 3, 0, METRICS);
            for slot in 0..=3 {
                let line = g.slot_line(slot).unwrap();
                assert_eq!(line.h, 2.0, "slot {slot}");
                assert_eq!((line.x, line.w), (g.rows[0].x, g.rows[0].w), "slot {slot}");
                if slot > 0 {
                    assert_eq!(line.y, g.rows[slot - 1].bottom(), "under row {slot}");
                }
                if slot < 3 {
                    assert_eq!(line.bottom(), g.rows[slot].y, "above row {slot}");
                }
                assert_eq!(g.hit(line.x + 1.0, line.y), Hit::Blank, "slot {slot}");
                assert_eq!(g.hit(line.x + 1.0, line.y + 1.0), Hit::Blank, "slot {slot}");
            }
            assert!(g.slot_line(0).unwrap().y >= g.sidebar.y);
            assert_eq!(g.slot_line(4), None, "no such gap");
        }

        let g = overflowing(5);
        assert_eq!(g.slot_line(1), None, "above the fold");
        assert_eq!(g.slot_line(2).unwrap().bottom(), g.rows[0].y);
        assert_eq!(g.slot_line(5).unwrap().bottom(), g.rows[3].y);
        let under = g.slot_line(6).unwrap();
        assert_eq!(under.y, g.rows[3].bottom());
        assert!(under.bottom() <= g.new_tab.y, "the line ran into New tab");
        assert_eq!(g.slot_line(7), None, "below the fold");
    }

    #[test]
    fn a_drop_lands_on_the_index_the_line_points_at() {
        let g = geometry(WINDOW, Sidebar::default(), 3, 0, METRICS);
        let centre = |i: usize| g.rows[i].y + g.rows[i].h / 2.0;

        assert_eq!(g.landing(0, centre(0) + 5.0), None, "its own row");
        assert_eq!(g.landing(0, centre(1) - 1.0), None, "the gap under it");
        assert_eq!(g.landing(0, centre(1)), Some((1, g.slot_line(2).unwrap())));
        assert_eq!(g.landing(0, 9000.0), Some((2, g.slot_line(3).unwrap())));
        assert_eq!(g.landing(2, -40.0), Some((0, g.slot_line(0).unwrap())));
        assert_eq!(
            g.landing(2, centre(1) - 1.0),
            Some((1, g.slot_line(1).unwrap()))
        );
        assert_eq!(g.landing(2, centre(1)), None, "the gap above it");
        assert_eq!(g.landing(1, centre(0) + 4.0), None);
        assert_eq!(g.landing(1, centre(2) - 4.0), None);
    }

    #[test]
    fn after_the_drop_the_tab_sits_between_the_rows_the_line_was_between() {
        for active in [0, 5, 9] {
            let g = overflowing(active);
            let shown = |at: &dyn Fn(Rect) -> bool| {
                (0..g.rows.len())
                    .find(|i| at(g.rows[*i]))
                    .map(|i| (g.first + i) as TabId)
            };
            let mut moved = 0;
            for from in 0..10 {
                for y in -20..320 {
                    let Some((index, line)) = g.landing(from, y as f32) else {
                        continue;
                    };
                    let above = shown(&|r| r.bottom() == line.y);
                    let below = shown(&|r| r.y == line.bottom());
                    assert!(above.is_some() || below.is_some(), "a line next to no row");

                    let mut s = strip_of(10);
                    assert!(
                        s.move_to(from as TabId, index),
                        "{from} at y {y} did not move"
                    );
                    assert_eq!(s.index_of(from as TabId), Some(index));
                    let neighbour = |at: Option<usize>| at.and_then(|i| s.tabs().get(i).copied());
                    if let Some(above) = above {
                        assert_eq!(
                            neighbour(index.checked_sub(1)),
                            Some(above),
                            "{from} at y {y}, window from {}",
                            g.first
                        );
                    }
                    if let Some(below) = below {
                        assert_eq!(
                            neighbour(Some(index + 1)),
                            Some(below),
                            "{from} at y {y}, window from {}",
                            g.first
                        );
                    }
                    moved += 1;
                }
            }
            assert!(moved > 1000, "the sweep must find drops: {moved}");
        }
    }

    #[test]
    fn the_dragged_row_follows_the_pointer_but_stays_in_the_list() {
        for sidebar in [Sidebar::default(), rail()] {
            let g = geometry(WINDOW, sidebar, 3, 0, METRICS);
            let (first, last) = (g.rows[0], g.rows[2]);
            let free = g.floating(first.y + 30.4).unwrap();
            assert_eq!(free, Rect::new(first.x, first.y + 30.0, first.w, first.h));
            assert_eq!(g.floating(first.y - 0.6), Some(first));
            assert_eq!(g.floating(-300.0), Some(first), "above the list");
            assert_eq!(g.floating(last.y + 0.6), Some(last));
            assert_eq!(g.floating(9000.0), Some(last), "below the list");
        }
    }

    #[test]
    fn pushing_the_dragged_row_past_an_end_scrolls_one_tab_that_way() {
        let g = overflowing(5);
        let (top, bottom) = (g.rows[0].y, g.rows[3].y);
        assert_eq!(g.first, 2);
        assert_eq!(g.edge_scroll(top - 1.0, 10), Some(1));
        assert_eq!(g.edge_scroll(top, 10), None, "resting on the first row");
        assert_eq!(g.edge_scroll((top + bottom) / 2.0, 10), None);
        assert_eq!(g.edge_scroll(bottom, 10), None, "resting on the last row");
        assert_eq!(g.edge_scroll(bottom + 1.0, 10), Some(3));

        let start = overflowing(0);
        assert_eq!(start.edge_scroll(-90.0, 10), None, "nothing above tab 0");
        assert_eq!(start.edge_scroll(9000.0, 10), Some(1));
        let end = overflowing(9);
        assert_eq!(
            end.edge_scroll(9000.0, 10),
            None,
            "nothing below the last tab"
        );
        assert_eq!(end.edge_scroll(-90.0, 10), Some(5));

        let mut walk = overflowing(9);
        let mut steps = 0;
        while let Some(first) = walk.edge_scroll(-90.0, 10) {
            walk.first = first;
            steps += 1;
        }
        assert_eq!((walk.first, steps), (0, 6));
        while let Some(first) = walk.edge_scroll(9000.0, 10) {
            walk.first = first;
            steps += 1;
        }
        assert_eq!((walk.first, steps), (6, 12), "the last row is the last tab");

        let fits = geometry(WINDOW, Sidebar::default(), 3, 0, METRICS);
        assert_eq!(fits.edge_scroll(-90.0, 3), None);
        assert_eq!(fits.edge_scroll(9000.0, 3), None);
    }

    #[test]
    fn only_a_press_on_the_body_of_a_row_can_become_a_drag() {
        let g = geometry(WINDOW, Sidebar::default(), 3, 0, METRICS);
        let row = g.rows[1];
        let (x, y) = (row.x + 20.0, row.y + 12.0);
        let grabbed = g.grab(7, x, y).expect("a press on a row");
        assert_eq!(grabbed, Drag::new(7, (x, y), row));
        assert_eq!(grabbed.top(y), row.y, "held by the point that was pressed");
        assert!(!grabbed.is_moving());

        let edge = g.edge.unwrap();
        for (what, at) in [
            ("the close button", centre(g.close(row))),
            ("New tab", centre(g.new_tab)),
            ("the toggle", centre(g.toggle)),
            ("the edge", (edge.x + 1.0, row.y + 30.0)),
            ("the gap between rows", (x, row.bottom() + 1.0)),
            ("the padding", (2.0, y)),
            ("the terminal", (600.0, y)),
        ] {
            assert_eq!(g.grab(7, at.0, at.1), None, "{what}");
        }
        assert_eq!(g.hit(edge.x + 1.0, row.y + 30.0), Hit::Edge);

        let squares = geometry(WINDOW, rail(), 3, 0, METRICS);
        let (x, y) = centre(squares.rows[2]);
        assert_eq!(
            squares.grab(4, x, y),
            Some(Drag::new(4, (x, y), squares.rows[2]))
        );
        assert_eq!(
            squares.grab(4, centre(squares.new_tab).0, centre(squares.new_tab).1),
            None
        );
        assert_eq!(
            squares.grab(4, centre(squares.toggle).0, centre(squares.toggle).1),
            None
        );

        let past_the_fold = overflowing(9);
        let (x, y) = centre(past_the_fold.rows[0]);
        assert_eq!(
            past_the_fold.grab(6, x - 20.0, y),
            Some(Drag::new(6, (x - 20.0, y), past_the_fold.rows[0]))
        );
    }

    #[test]
    fn a_press_turns_into_a_drag_four_pixels_away_and_not_before() {
        assert_eq!(DRAG_THRESHOLD, 4.0);
        let row = Rect::new(6.0, 56.0, 203.0, 46.0);
        let press = (50.0, 70.0);

        let mut click = Drag::new(7, press, row);
        assert_eq!(click.tab(), 7);
        assert!(!click.is_moving(), "a press alone is not a drag");
        assert!(!click.pointer(50.0, 70.0), "a move that goes nowhere");
        for (x, y) in [
            (53.9, 70.0),
            (46.1, 70.0),
            (50.0, 73.9),
            (50.0, 66.1),
            (53.9, 66.1),
        ] {
            assert!(!click.pointer(x, y), "{x},{y} is within the threshold");
        }
        assert!(!click.is_moving(), "a shaky click must stay a click");

        for (x, y) in [(54.0, 70.0), (46.0, 70.0), (50.0, 74.0), (50.0, 66.0)] {
            let mut drag = Drag::new(7, press, row);
            assert!(drag.pointer(x, y), "{x},{y} is past the threshold");
            assert!(drag.is_moving());
        }
    }

    #[test]
    fn a_drag_pulled_back_to_where_it_began_is_still_a_drag() {
        let mut drag = Drag::new(3, (50.0, 70.0), Rect::new(6.0, 56.0, 203.0, 46.0));
        assert!(drag.pointer(50.0, 90.0));
        assert!(drag.pointer(50.0, 70.0), "back on the press point");
        assert!(drag.is_moving());
    }

    #[test]
    fn the_dragged_row_keeps_the_point_it_was_grabbed_by_under_the_pointer() {
        let row = Rect::new(6.0, 56.0, 203.0, 46.0);
        let drag = Drag::new(3, (50.0, 70.0), row);
        assert_eq!(
            drag.top(70.0),
            56.0,
            "where it was pressed, it has not moved"
        );
        assert_eq!(drag.top(100.0), 86.0);
        assert_eq!(drag.top(10.0), -4.0);
        let by_its_top = Drag::new(3, (50.0, 56.0), row);
        assert_eq!(by_its_top.top(100.0), 100.0);
    }

    #[test]
    fn the_close_button_is_the_right_end_of_the_title_line() {
        let g = geometry(WINDOW, Sidebar::default(), 2, 0, METRICS);
        let row = g.rows[1];
        let close = g.close(row);
        assert_eq!(close.right(), row.right());
        assert_eq!(close.w, 10.0 + PAD_X);
        assert_eq!(close.y, row.y + INSET);
        assert_eq!(close.h, 19.0);
        assert!(close.x > row.x && close.bottom() < row.bottom());
    }

    #[test]
    fn a_click_lands_on_the_row_or_its_close_button() {
        let g = geometry(WINDOW, Sidebar::default(), 3, 0, METRICS);
        for (i, row) in g.rows.iter().enumerate() {
            let (x, y) = centre(*row);
            assert_eq!(g.hit(x, y), Hit::Row(i));
            let (cx, cy) = centre(g.close(*row));
            assert_eq!(g.hit(cx, cy), Hit::Close(i));
            assert_eq!(
                g.hit(cx, row.bottom() - 1.0),
                Hit::Row(i),
                "below the title line the right end is the row again"
            );
        }
    }

    #[test]
    fn the_only_tab_has_no_close_button() {
        let g = geometry(WINDOW, Sidebar::default(), 1, 0, METRICS);
        assert!(!g.closable);
        let (cx, cy) = centre(g.close(g.rows[0]));
        assert_eq!(g.hit(cx, cy), Hit::Row(0));

        let two = geometry(WINDOW, Sidebar::default(), 2, 0, METRICS);
        assert!(two.closable);
    }

    #[test]
    fn the_collapsed_sidebar_has_rows_and_buttons_but_no_close_and_no_edge() {
        let g = geometry(WINDOW, rail(), 3, 1, METRICS);
        assert!(!g.closable);
        for (i, row) in g.rows.iter().enumerate() {
            let (x, y) = centre(*row);
            assert_eq!(g.hit(x, y), Hit::Row(i));
            assert_eq!(g.hit(row.right() - 1.0, row.y + INSET + 1.0), Hit::Row(i));
        }
        let (x, y) = centre(g.new_tab);
        assert_eq!(g.hit(x, y), Hit::NewTab);
        let (x, y) = centre(g.toggle);
        assert_eq!(g.hit(x, y), Hit::Toggle);
        assert_eq!(
            g.hit(COLLAPSED_WIDTH - 1.0, 350.0),
            Hit::Blank,
            "the sidebar border is inert"
        );
        assert_eq!(g.hit(COLLAPSED_WIDTH, 350.0), Hit::Content);
    }

    #[test]
    fn the_buttons_and_the_padding_are_told_apart() {
        let g = geometry(WINDOW, Sidebar::default(), 2, 0, METRICS);
        let (x, y) = centre(g.new_tab);
        assert_eq!(g.hit(x, y), Hit::NewTab);
        let (x, y) = centre(g.toggle);
        assert_eq!(g.hit(x, y), Hit::Toggle);
        assert_eq!(g.hit(2.0, 30.0), Hit::Blank, "left padding");
        assert_eq!(g.hit(100.0, 3.0), Hit::Blank, "top padding");
        assert_eq!(
            g.hit(100.0, g.rows[0].bottom() + 1.0),
            Hit::Blank,
            "between two rows"
        );
        assert_eq!(g.hit(100.0, 400.0), Hit::Blank, "below the last row");
        assert_eq!(g.hit(600.0, 400.0), Hit::Content);
    }

    #[test]
    fn the_edge_straddles_the_border_and_wins_over_what_it_overlaps() {
        let g = geometry(WINDOW, Sidebar::default(), 2, 0, METRICS);
        let edge = g.edge.unwrap();
        assert_eq!(edge, Rect::new(228.0, 0.0, 8.0, 700.0));

        let row_y = g.rows[0].y + INSET + 2.0;
        assert_eq!(g.hit(228.0, row_y), Hit::Edge, "inside the sidebar");
        assert_eq!(g.hit(232.0, row_y), Hit::Edge, "on the first content pixel");
        assert_eq!(g.hit(235.9, row_y), Hit::Edge, "inside the content");
        assert_eq!(g.hit(236.0, row_y), Hit::Content, "past the hit area");
        assert_eq!(g.hit(227.0, 500.0), Hit::Blank, "short of the hit area");
        assert_eq!(g.hit(230.0, 699.0), Hit::Edge, "the whole height");
    }

    #[test]
    fn the_edge_follows_the_width() {
        let g = geometry(WINDOW, expanded(300.0), 1, 0, METRICS);
        assert_eq!(g.hit(300.0, 100.0), Hit::Edge);
        assert_eq!(g.hit(232.0, 100.0), Hit::Blank);
        let (cx, cy) = centre(g.close(g.rows[0]));
        assert!(
            cx < g.edge.unwrap().x,
            "the close button is clear of the edge"
        );
        assert_eq!(g.hit(cx, cy), Hit::Row(0));
    }
}
