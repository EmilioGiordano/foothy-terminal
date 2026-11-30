use crate::Rect;

pub type TabId = u64;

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

    /// Returns false for the last tab: a strip always has one.
    pub fn close(&mut self, id: TabId) -> bool {
        if self.order.len() <= 1 {
            return false;
        }
        let Some(index) = self.index_of(id) else {
            return false;
        };
        self.order.remove(index);
        if self.active == id {
            self.active = self.order[index.min(self.order.len() - 1)];
        }
        true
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

    /// Two cells wide, so the agent monogram fits inside it.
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

    /// Beside the icon when the sidebar is open, under it in the rail.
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
        assert!(s.close(b));
        assert!(s.close(a));
        let c = s.add();
        assert!(![0, a, b].contains(&c), "{c} was already used");
        assert_eq!(s.tabs(), [0, c]);
    }

    #[test]
    fn closing_the_active_tab_activates_the_one_after_it() {
        let mut s = strip_of(4);
        assert!(s.activate(1));
        assert!(s.close(1));
        assert_eq!(s.tabs(), [0, 2, 3]);
        assert_eq!(s.active(), 2);
    }

    #[test]
    fn closing_the_active_tab_at_the_end_activates_the_one_before_it() {
        let mut s = strip_of(3);
        assert_eq!(s.active(), 2);
        assert!(s.close(2));
        assert_eq!(s.tabs(), [0, 1]);
        assert_eq!(s.active(), 1);
    }

    #[test]
    fn closing_an_inactive_tab_leaves_the_active_one_alone() {
        let mut s = strip_of(4);
        assert_eq!(s.active(), 3);
        assert!(s.close(0));
        assert_eq!(s.active(), 3);
        assert!(s.close(2));
        assert_eq!(s.active(), 3);
        assert_eq!(s.tabs(), [1, 3]);
    }

    #[test]
    fn the_last_tab_and_an_unknown_tab_cannot_be_closed() {
        let mut s = Strip::new();
        assert!(!s.close(0));
        assert_eq!(s.tabs(), [0]);
        assert_eq!(s.active(), 0);

        let mut s = strip_of(2);
        assert!(!s.close(99));
        assert_eq!(s.tabs(), [0, 1]);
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
        assert!(s.close(1));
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
