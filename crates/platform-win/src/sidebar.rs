use layout::Rect;
use layout::tabs::{Geometry, Hit, INSET};
use render::Renderer;

use crate::{CLOSE_HOVER, DIVIDER_COLOR};

pub const BACKGROUND: u32 = 0x001a_2f38;
pub const ROW_ACTIVE: u32 = 0x0027_4a5c;
pub const ROW_HOVER: u32 = 0x0021_404e;
pub const ACCENT: u32 = 0x005d_c5f8;
pub const TITLE_ACTIVE: u32 = 0x00ff_ffff;
pub const TITLE: u32 = 0x00cf_ecf7;
pub const MUTED: u32 = 0x0078_8f99;
pub const BUTTON_TEXT: u32 = 0x00a9_c3cc;

const DASH: usize = 4;
const DASH_GAP: usize = 3;
const DOT: usize = 6;
const RAIL_BAR: f32 = 2.0;
const NEW_TAB: &str = "New tab";
const NEW_TAB_KEYS: &str = "Ctrl+Shift+T";
const COLLAPSE: &str = "Collapse";
const COLLAPSE_KEYS: &str = "Ctrl+Shift+B";
const KEYS_GAP: usize = 2;

pub struct Item<'a> {
    pub title: &'a str,
    pub path: &'a str,
    pub active: bool,
    pub activity: bool,
    pub cursor: Option<usize>,
}

/// Picked at runtime: a font without the glyph draws tofu instead.
pub struct Glyphs {
    pub close: char,
    pub focus: char,
    pub ellipsis: char,
    pub collapse: char,
    pub expand: char,
}

impl Glyphs {
    pub fn pick(has: impl Fn(char) -> bool, close: char, focus: char) -> Self {
        let first = |candidates: [char; 2]| {
            if has(candidates[0]) {
                candidates[0]
            } else {
                candidates[1]
            }
        };
        Self {
            close,
            focus,
            ellipsis: first(['…', '.']),
            collapse: first(['«', '<']),
            expand: first(['»', '>']),
        }
    }
}

pub fn fit(text: &str, cols: usize, ellipsis: char) -> String {
    if text.chars().count() <= cols {
        return text.to_string();
    }
    if cols == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(cols - 1).collect();
    out.push(ellipsis);
    out
}

fn first_shown(cursor: usize, cols: usize) -> usize {
    (cursor + 1).saturating_sub(cols)
}

pub fn initials(title: &str, cols: usize) -> String {
    title.chars().take(cols.min(2)).collect()
}

fn px(v: f32) -> usize {
    v.round().max(0.0) as usize
}

struct Canvas<'a> {
    renderer: &'a mut Renderer,
    buf: &'a mut [u32],
    w: usize,
    h: usize,
    cw: f32,
    ch: f32,
    glyphs: &'a Glyphs,
}

impl Canvas<'_> {
    fn fill(&mut self, r: Rect, color: u32) {
        let area = (px(r.x), px(r.y), px(r.w), px(r.h));
        self.renderer
            .fill_area(self.buf, self.w, self.h, area, color);
    }

    fn cols(&self, width: f32) -> usize {
        (width / self.cw).floor().max(0.0) as usize
    }

    fn text(&mut self, x: f32, y: f32, width: f32, text: &str, fg: u32, bg: u32) {
        let cols = self.cols(width);
        let shown = fit(text, cols, self.glyphs.ellipsis);
        self.renderer.draw_text(
            self.buf,
            self.w,
            self.h,
            px(x),
            px(y),
            cols * px(self.cw),
            &shown,
            fg,
            bg,
        );
    }

    fn glyph(&mut self, x: f32, y: f32, glyph: char, fg: u32, bg: u32) {
        let mut one = [0u8; 4];
        self.text(x, y, self.cw, glyph.encode_utf8(&mut one), fg, bg);
    }

    fn centred(&mut self, r: Rect, text: &str, fg: u32, bg: u32) {
        let wide = text.chars().count() as f32 * self.cw;
        let x = r.x + ((r.w - wide) / 2.0).max(0.0);
        let y = r.y + ((r.h - self.ch) / 2.0).max(0.0);
        self.text(x, y, r.w, text, fg, bg);
    }

    fn dot(&mut self, x: f32, y: f32) {
        let (x, y) = (px(x), px(y));
        let mut fill = |area| {
            self.renderer
                .fill_area(self.buf, self.w, self.h, area, ACCENT)
        };
        fill((x + 1, y, DOT - 2, DOT));
        fill((x, y + 1, DOT, DOT - 2));
    }

    fn dashed(&mut self, r: Rect, color: u32) {
        let (x, y, w, h) = (px(r.x), px(r.y), px(r.w), px(r.h));
        if w == 0 || h == 0 {
            return;
        }
        let mut fill = |area| {
            self.renderer
                .fill_area(self.buf, self.w, self.h, area, color)
        };
        for start in (0..w).step_by(DASH + DASH_GAP) {
            let len = DASH.min(w - start);
            fill((x + start, y, len, 1));
            fill((x + start, y + h - 1, len, 1));
        }
        for start in (0..h).step_by(DASH + DASH_GAP) {
            let len = DASH.min(h - start);
            fill((x, y + start, 1, len));
            fill((x + w - 1, y + start, 1, len));
        }
    }

    fn row(&mut self, geo: &Geometry, row: Rect, item: &Item, hover: Hit, tab: usize) {
        let close_hovered = hover == Hit::Close(tab);
        let hovered = close_hovered || hover == Hit::Row(tab);
        let bg = row_background(item, hovered);
        self.fill(row, bg);

        let y = row.y + INSET;
        if item.active {
            self.glyph(row.x, y, self.glyphs.focus, ACCENT, bg);
        } else if item.activity {
            let slack = |cell: f32| ((cell - DOT as f32) / 2.0).max(0.0);
            self.dot(row.x + slack(self.cw), y + slack(self.ch));
        }

        let text_x = row.x + self.cw + 2.0;
        let right = row.x + row.w - INSET;
        let close = geo.close(row);
        let shows_close = geo.closable && (item.active || hovered);
        let title_end = if shows_close { close.x } else { right };
        let title_fg = if item.active { TITLE_ACTIVE } else { TITLE };
        let title_w = title_end - text_x;
        match item.cursor {
            None => self.text(text_x, y, title_w, item.title, title_fg, bg),
            Some(cursor) => {
                let cols = self.cols(title_w);
                let first = first_shown(cursor, cols);
                let shown: String = item.title.chars().skip(first).take(cols).collect();
                self.text(text_x, y, title_w, &shown, title_fg, bg);
                if cols > 0 {
                    let x = text_x + (cursor - first) as f32 * self.cw;
                    let thick = (self.cw / 8.0).floor().clamp(1.0, 2.0);
                    self.fill(Rect::new(x, y, thick, self.ch), ACCENT);
                }
            }
        }
        self.text(text_x, y + self.ch, right - text_x, item.path, MUTED, bg);

        if shows_close {
            let (fg, back) = if close_hovered {
                self.fill(close, CLOSE_HOVER);
                (TITLE_ACTIVE, CLOSE_HOVER)
            } else {
                (title_fg, bg)
            };
            let x = close.x + ((close.w - self.cw) / 2.0).max(0.0);
            self.glyph(x, close.y, self.glyphs.close, fg, back);
        }
    }

    fn square(&mut self, square: Rect, item: &Item, hovered: bool) {
        let bg = row_background(item, hovered);
        self.fill(square, bg);
        if item.active {
            self.fill(Rect::new(square.x, square.y, RAIL_BAR, square.h), ACCENT);
        }
        let fg = if item.active { TITLE_ACTIVE } else { TITLE };
        let shown = initials(item.title, self.cols(square.w));
        self.centred(square, &shown, fg, bg);
        if !item.active && item.activity {
            self.dot(square.x + square.w - DOT as f32 - 3.0, square.y + 3.0);
        }
    }

    fn button(&mut self, r: Rect, label: &str, keys: &str, fg: u32, hovered: bool) {
        let bg = if hovered { ROW_HOVER } else { BACKGROUND };
        self.fill(r, bg);
        let x = r.x + self.cw;
        let y = r.y + INSET;
        let width = r.w - 2.0 * self.cw;
        self.text(x, y, width, label, fg, bg);

        let keys_cols = keys.chars().count();
        if self.cols(width) >= label.chars().count() + KEYS_GAP + keys_cols {
            let keys_w = keys_cols as f32 * self.cw;
            self.text(x + width - keys_w, y, keys_w, keys, MUTED, bg);
        }
    }
}

fn row_background(item: &Item, hovered: bool) -> u32 {
    if item.active {
        ROW_ACTIVE
    } else if hovered {
        ROW_HOVER
    } else {
        BACKGROUND
    }
}

pub fn draw(
    renderer: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    geo: &Geometry,
    items: &[Item],
    hover: Hit,
    glyphs: &Glyphs,
) {
    let (cw, ch) = renderer.cell_size();
    let mut c = Canvas {
        renderer,
        buf,
        w: win.0,
        h: win.1,
        cw: cw as f32,
        ch: ch as f32,
        glyphs,
    };
    c.fill(geo.sidebar, BACKGROUND);

    for (tab, item) in items.iter().enumerate() {
        let Some(row) = geo.row(tab) else {
            continue;
        };
        if geo.collapsed {
            c.square(row, item, hover == Hit::Row(tab));
        } else {
            c.row(geo, row, item, hover, tab);
        }
    }

    let on_new_tab = hover == Hit::NewTab;
    let on_toggle = hover == Hit::Toggle;
    if geo.collapsed {
        let bg = if on_new_tab { ROW_HOVER } else { BACKGROUND };
        c.fill(geo.new_tab, bg);
        c.centred(geo.new_tab, "+", BUTTON_TEXT, bg);
        let bg = if on_toggle { ROW_HOVER } else { BACKGROUND };
        c.fill(geo.toggle, bg);
        let mut one = [0u8; 4];
        c.centred(geo.toggle, glyphs.expand.encode_utf8(&mut one), MUTED, bg);
    } else {
        let label = format!("+ {NEW_TAB}");
        c.button(geo.new_tab, &label, NEW_TAB_KEYS, BUTTON_TEXT, on_new_tab);
        let label = format!("{} {COLLAPSE}", glyphs.collapse);
        c.button(geo.toggle, &label, COLLAPSE_KEYS, MUTED, on_toggle);
    }
    c.dashed(geo.new_tab, DIVIDER_COLOR);

    if geo.sidebar.w >= 1.0 {
        let border = Rect::new(
            geo.sidebar.x + geo.sidebar.w - 1.0,
            geo.sidebar.y,
            1.0,
            geo.sidebar.h,
        );
        c.fill(border, DIVIDER_COLOR);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    pub tab: usize,
    pub row: Rect,
    pub line: Option<Rect>,
}

/// Painted over a finished `draw`. The line goes last: the lifted row hangs
/// over the gap it points at.
pub fn draw_drag(
    renderer: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    geo: &Geometry,
    items: &[Item],
    drag: &Drag,
    glyphs: &Glyphs,
) {
    let Some(item) = items.get(drag.tab) else {
        return;
    };
    let (cw, ch) = renderer.cell_size();
    let mut c = Canvas {
        renderer,
        buf,
        w: win.0,
        h: win.1,
        cw: cw as f32,
        ch: ch as f32,
        glyphs,
    };
    if let Some(home) = geo.row(drag.tab) {
        c.fill(home, BACKGROUND);
    }
    if geo.collapsed {
        c.square(drag.row, item, true);
    } else {
        c.row(geo, drag.row, item, Hit::Row(drag.tab), drag.tab);
    }
    if let Some(line) = drag.line {
        c.fill(line, ACCENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layout::tabs::{Metrics, Sidebar, geometry};

    const SENTINEL: u32 = 0x0012_3456;
    const WIN: (usize, usize) = (900, 700);

    struct Shot {
        buf: Vec<u32>,
        geo: Geometry,
        cell: (f32, f32),
    }

    impl Shot {
        fn at(&self, x: f32, y: f32) -> u32 {
            self.buf[px(y) * WIN.0 + px(x)]
        }

        fn count(&self, r: Rect, wanted: impl Fn(u32) -> bool) -> usize {
            let mut n = 0;
            for y in px(r.y)..px(r.y + r.h).min(WIN.1) {
                for x in px(r.x)..px(r.x + r.w).min(WIN.0) {
                    if wanted(self.buf[y * WIN.0 + x]) {
                        n += 1;
                    }
                }
            }
            n
        }

        fn marker_cell(&self, row: Rect) -> Rect {
            Rect::new(row.x, row.y + INSET, self.cell.0, self.cell.1)
        }

        fn title_line(&self, row: Rect) -> Rect {
            let x = row.x + self.cell.0 + 2.0;
            Rect::new(x, row.y + INSET, row.x + row.w - x, self.cell.1)
        }

        fn path_line(&self, row: Rect) -> Rect {
            let title = self.title_line(row);
            Rect::new(title.x, title.y + self.cell.1, title.w, self.cell.1)
        }

        fn bare(&self, row: Rect) -> u32 {
            self.at(row.x + row.w - 2.0, row.y + row.h - 2.0)
        }

        fn pixels(&self, r: Rect) -> Vec<u32> {
            let mut out = Vec::new();
            for y in px(r.y)..px(r.y + r.h) {
                for x in px(r.x)..px(r.x + r.w) {
                    out.push(self.buf[y * WIN.0 + x]);
                }
            }
            out
        }

        fn beam(&self, r: Rect) -> Vec<(usize, usize)> {
            (px(r.x)..px(r.x + r.w))
                .filter_map(|x| {
                    let lit = (px(r.y)..px(r.y + r.h))
                        .filter(|y| self.buf[y * WIN.0 + x] == ACCENT)
                        .count();
                    (lit > 0).then_some((x - px(r.x), lit))
                })
                .collect()
        }

        fn margins(&self, r: Rect, bg: u32) -> (usize, usize, usize, usize) {
            let (x0, y0, x1, y1) = (px(r.x), px(r.y), px(r.x + r.w), px(r.y + r.h));
            let mut ink = Vec::new();
            for y in y0..y1 {
                for x in x0..x1 {
                    if self.buf[y * WIN.0 + x] != bg {
                        ink.push((x, y));
                    }
                }
            }
            assert!(!ink.is_empty(), "nothing is drawn there");
            let xs = ink.iter().map(|p| p.0);
            let ys = ink.iter().map(|p| p.1);
            (
                xs.clone().min().unwrap() - x0,
                ys.clone().min().unwrap() - y0,
                x1 - 1 - xs.max().unwrap(),
                y1 - 1 - ys.max().unwrap(),
            )
        }
    }

    fn cell(font_px: f32) -> (f32, f32) {
        let font = std::fs::read(crate::FONT_PATH).expect("the system font");
        let renderer = Renderer::new(&font, font_px, &config::default_palette()).unwrap();
        let (cw, ch) = renderer.cell_size();
        (cw as f32, ch as f32)
    }

    /// A width whose text area ends just short of one more column, so text
    /// that ignored the inset would gain a cell and show it.
    fn tight(cell_w: f32) -> Sidebar {
        let taken = 2.0 * layout::tabs::PAD_X + layout::tabs::BORDER + INSET + 2.0 + cell_w;
        let width = (200..=380)
            .map(|w| w as f32)
            .find(|w| (w - taken) % cell_w >= cell_w - 3.0)
            .expect("a width that leaves the last column short");
        Sidebar {
            width,
            collapsed: false,
        }
    }

    fn item<'a>(title: &'a str, active: bool, activity: bool) -> Item<'a> {
        Item {
            title,
            path: "HHH",
            active,
            activity,
            cursor: None,
        }
    }

    fn renaming<'a>(title: &'a str, cursor: usize) -> Item<'a> {
        Item {
            cursor: Some(cursor),
            ..item(title, true, false)
        }
    }

    fn shoot(font_px: f32, sidebar: Sidebar, items: &[Item], hover: Hit) -> Shot {
        let window = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        shoot_in(window, font_px, sidebar, items, hover)
    }

    fn shoot_in(window: Rect, font_px: f32, sidebar: Sidebar, items: &[Item], hover: Hit) -> Shot {
        let font = std::fs::read(crate::FONT_PATH).expect("the system font");
        let mut renderer = Renderer::new(&font, font_px, &config::default_palette()).unwrap();
        let (cw, ch) = renderer.cell_size();
        let metrics = Metrics {
            cell_w: cw as f32,
            cell_h: ch as f32,
            edge_hit: 8.0,
        };
        let active = items.iter().position(|i| i.active).unwrap_or(0);
        let geo = geometry(window, sidebar, items.len(), active, metrics);
        let glyphs = Glyphs::pick(|c| renderer.has_glyph(c), 'x', '|');
        let mut buf = vec![SENTINEL; WIN.0 * WIN.1];
        draw(&mut renderer, &mut buf, WIN, &geo, items, hover, &glyphs);
        Shot {
            buf,
            geo,
            cell: (cw as f32, ch as f32),
        }
    }

    fn wide() -> Sidebar {
        Sidebar {
            width: 380.0,
            collapsed: false,
        }
    }

    fn rail() -> Sidebar {
        Sidebar {
            width: 380.0,
            collapsed: true,
        }
    }

    #[test]
    fn a_glyph_the_font_lacks_is_replaced_by_its_ascii_stand_in() {
        let all = Glyphs::pick(|_| true, 'x', '|');
        assert_eq!((all.ellipsis, all.collapse, all.expand), ('…', '«', '»'));
        assert_eq!((all.close, all.focus), ('x', '|'));
        let ascii = Glyphs::pick(|c| c.is_ascii(), 'x', '|');
        assert_eq!(
            (ascii.ellipsis, ascii.collapse, ascii.expand),
            ('.', '<', '>')
        );
    }

    #[test]
    fn the_sidebar_fills_its_own_rectangle_and_not_a_pixel_beyond() {
        for sidebar in [wide(), rail()] {
            let s = shoot(24.0, sidebar, &[item("HH", true, false)], Hit::Content);
            let right = s.geo.sidebar.w;
            let outside = Rect::new(right, 0.0, WIN.0 as f32 - right, WIN.1 as f32);
            assert_eq!(
                s.count(outside, |p| p != SENTINEL),
                0,
                "painted over the terminal area: {sidebar:?}"
            );
            assert_eq!(
                s.count(s.geo.sidebar, |p| p == SENTINEL),
                0,
                "left a hole in the sidebar: {sidebar:?}"
            );
            assert_eq!(s.at(2.0, 2.0), BACKGROUND, "{sidebar:?}");
            for y in [0.0, 350.0, 699.0] {
                assert_eq!(s.at(right - 1.0, y), DIVIDER_COLOR, "border, {sidebar:?}");
                assert_ne!(s.at(right - 2.0, y), DIVIDER_COLOR, "one pixel only");
            }
        }
    }

    #[test]
    fn only_the_active_row_is_highlighted_and_carries_the_focus_marker() {
        let items = [item("HH", false, false), item("HH", true, false)];
        let s = shoot(32.0, wide(), &items, Hit::Content);
        let (idle, active) = (s.geo.rows[0], s.geo.rows[1]);

        assert_eq!(s.bare(active), ROW_ACTIVE);
        assert_eq!(s.bare(idle), BACKGROUND);
        assert!(
            s.count(s.marker_cell(active), |p| p == ACCENT) > 0,
            "the active row has no focus marker"
        );
        assert_eq!(
            s.count(s.marker_cell(idle), |p| p != BACKGROUND),
            0,
            "an idle row drew something in the marker cell"
        );
    }

    #[test]
    fn a_hovered_row_is_tinted_unless_it_is_the_active_one() {
        let items = [item("HH", false, false), item("HH", true, false)];
        let on_idle = shoot(32.0, wide(), &items, Hit::Row(0));
        assert_eq!(on_idle.bare(on_idle.geo.rows[0]), ROW_HOVER);
        assert_eq!(on_idle.bare(on_idle.geo.rows[1]), ROW_ACTIVE);

        let on_active = shoot(32.0, wide(), &items, Hit::Row(1));
        assert_eq!(on_active.bare(on_active.geo.rows[1]), ROW_ACTIVE);
        assert_eq!(on_active.bare(on_active.geo.rows[0]), BACKGROUND);
    }

    #[test]
    fn the_title_is_white_when_active_and_pale_otherwise_and_the_path_is_muted() {
        let items = [item("HH", false, false), item("HH", true, false)];
        let s = shoot(32.0, wide(), &items, Hit::Content);
        let (idle, active) = (s.geo.rows[0], s.geo.rows[1]);

        assert!(s.count(s.title_line(active), |p| p == TITLE_ACTIVE) > 0);
        assert_eq!(s.count(s.title_line(active), |p| p == TITLE), 0);
        assert!(s.count(s.title_line(idle), |p| p == TITLE) > 0);
        assert_eq!(s.count(s.title_line(idle), |p| p == TITLE_ACTIVE), 0);
        for row in [idle, active] {
            assert!(s.count(s.path_line(row), |p| p == MUTED) > 0);
            assert_eq!(s.count(s.title_line(row), |p| p == MUTED), 0);
        }
    }

    #[test]
    fn an_idle_tab_with_unseen_output_shows_a_dot_and_a_quiet_one_does_not() {
        let dot_pixels = DOT * DOT - 4;
        let noisy = [item("HH", true, false), item("HH", false, true)];
        let s = shoot(32.0, wide(), &noisy, Hit::Content);
        assert_eq!(
            s.count(s.marker_cell(s.geo.rows[1]), |p| p == ACCENT),
            dot_pixels
        );
        assert_eq!(s.count(s.geo.rows[1], |p| p == ACCENT), dot_pixels);

        let quiet = [item("HH", true, false), item("HH", false, false)];
        let s = shoot(32.0, wide(), &quiet, Hit::Content);
        assert_eq!(s.count(s.geo.rows[1], |p| p == ACCENT), 0);
    }

    #[test]
    fn the_close_glyph_shows_on_the_active_and_the_hovered_row_only() {
        let items = [item("HH", true, false), item("HH", false, false)];
        let inked =
            |s: &Shot, row: usize, bg: u32| s.count(s.geo.close(s.geo.rows[row]), |p| p != bg);

        let s = shoot(32.0, wide(), &items, Hit::Content);
        assert!(inked(&s, 0, ROW_ACTIVE) > 0, "the active row lost its x");
        assert_eq!(inked(&s, 1, BACKGROUND), 0, "an idle row shows an x");

        let s = shoot(32.0, wide(), &items, Hit::Row(1));
        assert!(inked(&s, 1, ROW_HOVER) > 0, "a hovered row has no x");
    }

    #[test]
    fn hovering_the_close_glyph_turns_its_button_red() {
        let items = [item("HH", true, false), item("HH", false, false)];
        let s = shoot(32.0, wide(), &items, Hit::Close(1));
        let close = s.geo.close(s.geo.rows[1]);
        assert_eq!(s.at(close.x, close.y), CLOSE_HOVER);
        assert_eq!(
            s.at(close.x + close.w - 1.0, close.y + close.h - 1.0),
            CLOSE_HOVER
        );
        assert!(s.count(close, |p| p == TITLE_ACTIVE) > 0, "the x itself");
        assert_eq!(s.bare(s.geo.rows[1]), ROW_HOVER, "only the button is red");
        let (left, _, right, _) = s.margins(close, CLOSE_HOVER);
        assert!(
            left.abs_diff(right) <= 2,
            "the x is off centre: {left} px left, {right} px right"
        );

        let s = shoot(32.0, wide(), &items, Hit::Row(1));
        assert_eq!(s.count(s.geo.close(s.geo.rows[1]), |p| p == CLOSE_HOVER), 0);
    }

    #[test]
    fn the_only_tab_has_no_close_glyph() {
        let s = shoot(32.0, wide(), &[item("HH", true, false)], Hit::Row(0));
        let close = s.geo.close(s.geo.rows[0]);
        assert_eq!(s.count(close, |p| p != ROW_ACTIVE), 0);
    }

    fn shoot_drag(
        font_px: f32,
        sidebar: Sidebar,
        items: &[Item],
        drag: impl Fn(&Geometry) -> Drag,
    ) -> Shot {
        let mut s = shoot(font_px, sidebar, items, Hit::Content);
        let font = std::fs::read(crate::FONT_PATH).expect("the system font");
        let mut renderer = Renderer::new(&font, font_px, &config::default_palette()).unwrap();
        let glyphs = Glyphs::pick(|c| renderer.has_glyph(c), 'x', '|');
        let drag = drag(&s.geo);
        draw_drag(
            &mut renderer,
            &mut s.buf,
            WIN,
            &s.geo,
            items,
            &drag,
            &glyphs,
        );
        s
    }

    fn four_tabs() -> [Item<'static>; 4] {
        [
            item("AA", false, false),
            item("BB", false, false),
            item("CC", false, false),
            item("DD", true, false),
        ]
    }

    fn differing(a: &Shot, b: &Shot) -> Vec<(usize, usize)> {
        (0..WIN.0 * WIN.1)
            .filter(|i| a.buf[*i] != b.buf[*i])
            .map(|i| (i % WIN.0, i / WIN.0))
            .collect()
    }

    fn bottom(r: Rect) -> f32 {
        r.y + r.h
    }

    fn within(r: Rect, (x, y): (usize, usize)) -> bool {
        x >= px(r.x) && x < px(r.x + r.w) && y >= px(r.y) && y < px(r.y + r.h)
    }

    #[test]
    fn the_insertion_line_is_two_accent_pixels_across_the_gap_and_nothing_else() {
        let items = four_tabs();
        let held_at_home = |line: Option<Rect>| {
            move |geo: &Geometry| Drag {
                tab: 0,
                row: geo.rows[0],
                line,
            }
        };
        let probe = shoot(24.0, wide(), &items, Hit::Content);
        let line = probe.geo.slot_line(2).unwrap();
        let with = shoot_drag(24.0, wide(), &items, held_at_home(Some(line)));
        let without = shoot_drag(24.0, wide(), &items, held_at_home(None));

        assert_eq!(px(line.h), 2);
        assert_eq!(
            with.count(line, |p| p == ACCENT),
            px(line.w) * 2,
            "the line is not solid"
        );
        assert_eq!(
            without.count(line, |p| p == ACCENT),
            0,
            "a line nobody asked for"
        );
        assert_eq!(line.y, bottom(with.geo.rows[1]), "under the second row");
        assert_eq!(bottom(line), with.geo.rows[2].y, "above the third row");
        assert_eq!((line.x, line.w), (with.geo.rows[0].x, with.geo.rows[0].w));

        let changed = differing(&with, &without);
        assert_eq!(changed.len(), px(line.w) * 2);
        assert!(
            changed.iter().all(|at| within(line, *at)),
            "the line painted outside its two pixels"
        );
    }

    #[test]
    fn the_dragged_row_leaves_its_place_empty_and_is_painted_where_it_is_held() {
        let items = four_tabs();
        let plain = shoot(24.0, wide(), &items, Hit::Content);
        let lifted = shoot(24.0, wide(), &items, Hit::Row(1));
        let rows = plain.geo.rows.clone();
        assert_ne!(
            lifted.pixels(rows[1]),
            plain.pixels(rows[1]),
            "a lifted row must not look like one at rest"
        );
        assert_ne!(
            lifted.pixels(rows[1]),
            shoot(24.0, wide(), &items, Hit::Row(2)).pixels(rows[2]),
            "the fixture needs rows that differ"
        );

        let on_a_row = shoot_drag(24.0, wide(), &items, |geo| Drag {
            tab: 1,
            row: geo.rows[2],
            line: None,
        });
        assert_eq!(on_a_row.count(rows[1], |p| p != BACKGROUND), 0, "its place");
        assert_eq!(on_a_row.pixels(rows[2]), lifted.pixels(rows[1]));
        assert_eq!(on_a_row.pixels(rows[0]), plain.pixels(rows[0]));
        assert_eq!(on_a_row.pixels(rows[3]), plain.pixels(rows[3]));

        let held = Rect::new(rows[0].x, rows[2].y + 20.0, rows[0].w, rows[0].h);
        let between = shoot_drag(24.0, wide(), &items, |_| Drag {
            tab: 1,
            row: held,
            line: None,
        });
        assert_eq!(between.pixels(held), lifted.pixels(rows[1]));
        assert_eq!(between.count(rows[1], |p| p != BACKGROUND), 0, "its place");
        let changed = differing(&between, &plain);
        assert!(
            changed
                .iter()
                .all(|at| within(held, *at) || within(rows[1], *at)),
            "the drag painted outside the held row and the place it left"
        );
        let right = between.geo.sidebar.w;
        let outside = Rect::new(right, 0.0, WIN.0 as f32 - right, WIN.1 as f32);
        assert_eq!(between.count(outside, |p| p != SENTINEL), 0);
    }

    #[test]
    fn the_tab_on_screen_keeps_its_look_while_it_is_dragged() {
        let items = four_tabs();
        let plain = shoot(24.0, wide(), &items, Hit::Content);
        let rows = plain.geo.rows.clone();
        let s = shoot_drag(24.0, wide(), &items, |geo| Drag {
            tab: 3,
            row: geo.rows[0],
            line: None,
        });
        assert_eq!(s.pixels(rows[0]), plain.pixels(rows[3]));
        assert_eq!(s.bare(rows[0]), ROW_ACTIVE);
        assert_eq!(s.count(rows[3], |p| p != BACKGROUND), 0, "its place");
    }

    #[test]
    fn the_line_shows_through_the_row_that_hangs_over_it() {
        let items = four_tabs();
        let s = shoot_drag(24.0, wide(), &items, |geo| Drag {
            tab: 0,
            row: Rect::new(
                geo.rows[0].x,
                geo.rows[1].y + 20.0,
                geo.rows[0].w,
                geo.rows[0].h,
            ),
            line: geo.slot_line(2),
        });
        let line = s.geo.slot_line(2).unwrap();
        let held = Rect::new(line.x, s.geo.rows[1].y + 20.0, line.w, s.geo.rows[0].h);
        assert!(
            line.y > held.y && bottom(line) < bottom(held),
            "the held row must cover the gap"
        );
        assert_eq!(s.count(line, |p| p == ACCENT), px(line.w) * 2);
        assert_eq!(
            s.at(line.x, line.y - 1.0),
            ROW_HOVER,
            "the row above the line"
        );
        assert_eq!(s.at(line.x, bottom(line)), ROW_HOVER, "and below it");
    }

    #[test]
    fn in_the_rail_the_square_is_lifted_and_the_line_is_as_wide_as_a_square() {
        let items = four_tabs();
        let plain = shoot(20.0, rail(), &items, Hit::Content);
        let lifted = shoot(20.0, rail(), &items, Hit::Row(1));
        let rows = plain.geo.rows.clone();
        assert_ne!(lifted.pixels(rows[1]), plain.pixels(rows[1]));

        let held = Rect::new(rows[0].x, rows[2].y + 9.0, rows[0].w, rows[0].h);
        let s = shoot_drag(20.0, rail(), &items, |geo| Drag {
            tab: 1,
            row: held,
            line: geo.slot_line(0),
        });
        let line = s.geo.slot_line(0).unwrap();
        assert_eq!(s.pixels(held), lifted.pixels(rows[1]));
        assert_eq!(s.count(rows[1], |p| p != BACKGROUND), 0, "its place");
        assert_eq!((px(line.w), px(line.h)), (38, 2));
        assert_eq!(s.count(line, |p| p == ACCENT), 38 * 2);
        assert_eq!(s.pixels(rows[0]), plain.pixels(rows[0]));
        let right = s.geo.sidebar.w;
        let outside = Rect::new(right, 0.0, WIN.0 as f32 - right, WIN.1 as f32);
        assert_eq!(s.count(outside, |p| p != SENTINEL), 0);
    }

    #[test]
    fn a_tab_dragged_from_past_the_fold_blanks_no_row_and_a_stranger_paints_nothing() {
        let titles: Vec<String> = (0..40).map(|_| "HH".to_string()).collect();
        let mut items: Vec<Item> = titles.iter().map(|t| item(t, false, false)).collect();
        items[39].active = true;
        let plain = shoot(32.0, wide(), &items, Hit::Content);
        assert!(plain.geo.first > 1, "the fixture must overflow");
        let rows = plain.geo.rows.clone();

        let s = shoot_drag(32.0, wide(), &items, |geo| Drag {
            tab: 1,
            row: geo.rows[2],
            line: None,
        });
        assert_eq!(s.bare(rows[2]), ROW_HOVER, "the held row");
        let changed = differing(&s, &plain);
        assert!(
            changed.iter().all(|at| within(rows[2], *at)),
            "a row was blanked for a tab that has none"
        );

        let stranger = shoot_drag(32.0, wide(), &items, |geo| Drag {
            tab: 40,
            row: geo.rows[2],
            line: geo.slot_line(geo.first),
        });
        assert_eq!(differing(&stranger, &plain), []);
    }

    #[test]
    fn long_text_stops_at_the_row_inset_and_ends_in_an_ellipsis() {
        let long = "H".repeat(200);
        let items = [
            Item {
                title: &long,
                path: &long,
                active: false,
                activity: false,
                cursor: None,
            },
            item("HH", true, false),
        ];
        let (cw, ch) = cell(32.0);
        let s = shoot(32.0, tight(cw), &items, Hit::Content);
        let row = s.geo.rows[0];
        let inset = Rect::new(row.x + row.w - INSET, row.y, INSET, row.h);
        assert_eq!(
            s.count(inset, |p| p != BACKGROUND),
            0,
            "text ran into the inset"
        );
        assert!(s.count(s.title_line(row), |p| p == TITLE) > 0);
        assert!(s.count(s.path_line(row), |p| p == MUTED) > 0);

        for line in [s.title_line(row), s.path_line(row)] {
            let cols = ((line.w - INSET) / cw).floor();
            let at = |col: f32| s.pixels(Rect::new(line.x + col * cw, line.y, cw, ch));
            assert_eq!(at(0.0), at(1.0), "two cells of the same letter differ");
            assert_ne!(at(cols - 1.0), at(0.0), "the last cell is not an ellipsis");
            assert!(
                at(cols - 1.0).iter().any(|p| *p != BACKGROUND),
                "the last cell is empty"
            );
        }

        let short = [item("HH", false, false), item("HH", true, false)];
        let under_long = shoot(32.0, wide(), &items, Hit::Row(0));
        let under_short = shoot(32.0, wide(), &short, Hit::Row(0));
        let close = under_long.geo.close(under_long.geo.rows[0]);
        assert_eq!(
            under_long.pixels(close),
            under_short.pixels(close),
            "the title ran under the close glyph"
        );

        assert_eq!(fit("abcdef", 6, '~'), "abcdef");
        assert_eq!(fit("abcdefg", 6, '~'), "abcde~");
        assert_eq!(fit("abc", 1, '~'), "~");
        assert_eq!(fit("abc", 0, '~'), "");
        assert_eq!(fit("áéíóú", 4, '~'), "áéí~");
    }

    #[test]
    fn the_name_being_edited_carries_a_beam_where_the_next_character_goes() {
        let (cw, ch) = cell(24.0);
        let thick = if cw >= 16.0 { 2 } else { 1 };
        let plain = shoot(
            24.0,
            wide(),
            &[item("HHHH", true, false), item("HH", false, false)],
            Hit::Content,
        );
        let line = plain.title_line(plain.geo.rows[0]);
        assert_eq!(plain.beam(line), [], "a name nobody is editing has no beam");

        for cursor in [0, 2, 4] {
            let items = [renaming("HHHH", cursor), item("HH", false, false)];
            let s = shoot(24.0, wide(), &items, Hit::Content);
            let x = cursor * cw as usize;
            let expected: Vec<(usize, usize)> = (x..x + thick).map(|x| (x, ch as usize)).collect();
            assert_eq!(s.beam(line), expected, "cursor {cursor}");

            let same = s
                .pixels(line)
                .iter()
                .zip(plain.pixels(line))
                .all(|(edited, plain)| *edited == plain || *edited == ACCENT);
            assert!(
                same,
                "the beam is all that sets the row apart, cursor {cursor}"
            );
            assert_eq!(s.beam(s.path_line(s.geo.rows[0])), []);
            assert_eq!(s.beam(s.geo.rows[1]), [], "another tab's row");
        }

        let solid = "\u{2588}".repeat(4);
        let inked = shoot(
            24.0,
            wide(),
            &[item(&solid, true, false), item("HH", false, false)],
            Hit::Content,
        );
        assert_eq!(
            inked.at(line.x + 2.0 * cw, line.y + ch / 2.0),
            TITLE_ACTIVE,
            "the glyph must have ink where the beam goes"
        );
        let s = shoot(
            24.0,
            wide(),
            &[renaming(&solid, 2), item("HH", false, false)],
            Hit::Content,
        );
        let x = 2 * cw as usize;
        let expected: Vec<(usize, usize)> = (x..x + thick).map(|x| (x, ch as usize)).collect();
        assert_eq!(s.beam(line), expected, "the beam goes over the letter");
    }

    #[test]
    fn a_name_longer_than_its_row_scrolls_to_keep_the_cursor_in_view() {
        let (cw, _) = cell(24.0);
        let other = || item("HH", false, false);
        let probe = shoot(24.0, wide(), &[renaming("H", 0), other()], Hit::Content);
        let row = probe.geo.rows[0];
        let line = probe.title_line(row);
        let name = Rect::new(line.x, line.y, probe.geo.close(row).x - line.x, line.h);
        let cols = (name.w / cw).floor() as usize;
        assert!(
            (4..30).contains(&cols),
            "the row must be shorter than the name: {cols}"
        );

        let long = format!("{}{}", "H".repeat(30), "I".repeat(30));
        let shot = |title: &str, cursor: usize| {
            shoot(
                24.0,
                wide(),
                &[renaming(title, cursor), other()],
                Hit::Content,
            )
        };
        let cut = |from: usize| long.chars().skip(from).take(cols).collect::<String>();

        let at_the_end = shot(&long, 60);
        assert_eq!(
            at_the_end.pixels(name),
            shot(&"I".repeat(cols - 1), cols - 1).pixels(name),
            "the tail, with room for the beam after it"
        );
        assert_eq!(
            at_the_end.beam(name).first().map(|b| b.0),
            Some((cols - 1) * cw as usize)
        );
        let right = at_the_end.geo.sidebar.w;
        let outside = Rect::new(right, 0.0, WIN.0 as f32 - right, WIN.1 as f32);
        assert_eq!(at_the_end.count(outside, |p| p != SENTINEL), 0);

        let across = 30 + cols / 2;
        assert_eq!(
            shot(&long, across).pixels(name),
            shot(&cut(across + 1 - cols), cols - 1).pixels(name),
            "the cursor sits in the last column, over the letter it is before"
        );
        assert_ne!(
            shot(&long, across).pixels(name),
            at_the_end.pixels(name),
            "the two windows show different letters"
        );
        assert_eq!(
            shot(&long, 3).pixels(name),
            shot(&cut(0), 3).pixels(name),
            "a cursor that already fits scrolls nothing"
        );
        assert_eq!(
            at_the_end.pixels(at_the_end.geo.close(row)),
            probe.pixels(probe.geo.close(row)),
            "the close glyph keeps its place"
        );
    }

    #[test]
    fn a_row_too_narrow_for_one_letter_draws_no_beam() {
        let window = Rect::new(0.0, 0.0, 50.0, WIN.1 as f32);
        let items = [renaming("HHHH", 2), item("HH", false, false)];
        let s = shoot_in(window, 24.0, wide(), &items, Hit::Content);
        let row = s.geo.rows[0];
        let room = s.geo.close(row).x - s.title_line(row).x;
        assert!(
            room < s.cell.0,
            "the name must have less than a cell: {room}"
        );
        assert!(
            row.w > s.cell.0,
            "and the row must still be there: {}",
            row.w
        );
        assert_eq!(s.beam(s.title_line(row)), []);
        let right = s.geo.sidebar.w;
        let outside = Rect::new(right, 0.0, WIN.0 as f32 - right, WIN.1 as f32);
        assert_eq!(s.count(outside, |p| p != SENTINEL), 0);
    }

    #[test]
    fn the_first_letter_shown_leaves_the_cursor_inside_the_row() {
        assert_eq!(first_shown(0, 5), 0);
        assert_eq!(first_shown(4, 5), 0, "the beam fits in the last column");
        assert_eq!(first_shown(5, 5), 1);
        assert_eq!(first_shown(60, 5), 56);
        assert_eq!(first_shown(0, 1), 0);
        assert_eq!(first_shown(3, 1), 3);
    }

    #[test]
    fn a_rail_square_shows_two_characters_and_marks_the_active_tab_with_a_bar() {
        assert_eq!(initials("foot-terminal", 3), "fo");
        assert_eq!(initials("foot-terminal", 1), "f");
        assert_eq!(initials("x", 3), "x");
        assert_eq!(initials("ñandú", 2), "ña");

        let items = [
            item("HH", true, false),
            item("HH", false, true),
            item("HH", false, false),
        ];
        let s = shoot(20.0, rail(), &items, Hit::Content);
        let (active, noisy, quiet) = (s.geo.rows[0], s.geo.rows[1], s.geo.rows[2]);

        assert_eq!(s.at(active.x, active.y + 1.0), ACCENT);
        assert_eq!(s.at(active.x + 1.0, active.y + active.h - 1.0), ACCENT);
        assert_eq!(s.at(active.x + 2.0, active.y + 1.0), ROW_ACTIVE);
        assert_eq!(s.at(active.x + active.w - 1.0, active.y + 1.0), ROW_ACTIVE);
        assert!(s.count(active, |p| p == TITLE_ACTIVE) > 0, "no initials");

        assert_eq!(s.at(noisy.x, noisy.y + 1.0), BACKGROUND, "a bar on idle");
        assert_eq!(s.count(noisy, |p| p == ACCENT), DOT * DOT - 4);
        assert!(s.count(noisy, |p| p == TITLE) > 0, "no initials");
        assert_eq!(s.count(quiet, |p| p == ACCENT), 0);

        let (left, top, right, bottom) = s.margins(quiet, BACKGROUND);
        assert!(
            left.abs_diff(right) <= 2 && top.abs_diff(bottom) <= 4,
            "the initials are off centre: {left} left, {right} right, {top} above, {bottom} below"
        );

        let hovered = shoot(20.0, rail(), &items, Hit::Row(2));
        let quiet = hovered.geo.rows[2];
        assert_eq!(hovered.at(quiet.x + 1.0, quiet.y + 1.0), ROW_HOVER);
    }

    #[test]
    fn new_tab_has_a_dashed_border_and_the_collapse_row_has_none() {
        for sidebar in [wide(), rail()] {
            let s = shoot(20.0, sidebar, &[item("HH", true, false)], Hit::Content);
            let r = s.geo.new_tab;
            let bottom = r.y + r.h - 1.0;
            let far = r.x + r.w - 1.0;
            let step = (DASH + DASH_GAP) as f32;
            for (x, y) in [
                (r.x, r.y),
                (r.x + step, r.y),
                (r.x + step, bottom),
                (r.x, r.y + step),
                (far, r.y + step),
            ] {
                assert_eq!(s.at(x, y), DIVIDER_COLOR, "dash at {x},{y} {sidebar:?}");
            }
            for (x, y) in [
                (r.x + DASH as f32, r.y),
                (r.x + step - 1.0, bottom),
                (r.x, r.y + DASH as f32),
                (far, r.y + step - 1.0),
            ] {
                assert_eq!(s.at(x, y), BACKGROUND, "gap at {x},{y} {sidebar:?}");
            }
            assert_eq!(s.at(r.x + 1.0, r.y + 1.0), BACKGROUND, "{sidebar:?}");

            let t = s.geo.toggle;
            let edge = Rect::new(t.x, t.y, t.w, 1.0);
            assert_eq!(s.count(edge, |p| p != BACKGROUND), 0, "{sidebar:?}");
            let ink = |r: Rect| s.count(r, |p| p != BACKGROUND && p != DIVIDER_COLOR);
            assert!(ink(r) > 0, "new tab has no label: {sidebar:?}");
            assert!(ink(t) > 0, "the toggle has no label: {sidebar:?}");
        }
    }

    #[test]
    fn the_buttons_are_tinted_under_the_pointer() {
        for sidebar in [wide(), rail()] {
            let items = [item("HH", true, false)];
            let inside = |s: &Shot, r: Rect| s.at(r.x + 1.0, r.y + 1.0);

            let s = shoot(20.0, sidebar, &items, Hit::NewTab);
            assert_eq!(inside(&s, s.geo.new_tab), ROW_HOVER, "{sidebar:?}");
            assert_eq!(inside(&s, s.geo.toggle), BACKGROUND, "{sidebar:?}");

            let s = shoot(20.0, sidebar, &items, Hit::Toggle);
            assert_eq!(inside(&s, s.geo.toggle), ROW_HOVER, "{sidebar:?}");
            assert_eq!(inside(&s, s.geo.new_tab), BACKGROUND, "{sidebar:?}");
        }
    }

    #[test]
    fn the_shortcut_hint_is_drawn_only_when_the_label_leaves_room_for_it() {
        let hint_zone = |s: &Shot| {
            let r = s.geo.new_tab;
            Rect::new(r.x + r.w * 0.6, r.y + 1.0, r.w * 0.4 - 1.0, r.h - 2.0)
        };
        let items = [item("HH", true, false)];

        let roomy = shoot(12.0, wide(), &items, Hit::Content);
        assert!(roomy.count(hint_zone(&roomy), |p| p != BACKGROUND) > 0);

        let tight = shoot(32.0, wide(), &items, Hit::Content);
        assert_eq!(tight.count(hint_zone(&tight), |p| p != BACKGROUND), 0);
        let label = Rect::new(
            tight.geo.new_tab.x + 1.0,
            tight.geo.new_tab.y + 1.0,
            tight.geo.new_tab.w * 0.5,
            tight.geo.new_tab.h - 2.0,
        );
        assert!(tight.count(label, |p| p != BACKGROUND) > 0, "no label");
    }

    #[test]
    fn rows_past_the_fold_draw_the_tabs_they_stand_for() {
        let titles: Vec<String> = (0..40).map(|_| "HH".to_string()).collect();
        let mut items: Vec<Item> = titles.iter().map(|t| item(t, false, false)).collect();
        items[39].active = true;
        items[38].activity = true;
        let s = shoot(32.0, wide(), &items, Hit::Content);
        assert!(s.geo.first > 0, "the fixture must overflow");

        let last = *s.geo.rows.last().unwrap();
        let before = s.geo.rows[s.geo.rows.len() - 2];
        assert_eq!(s.bare(last), ROW_ACTIVE, "the active tab is the last row");
        assert_eq!(
            s.count(s.marker_cell(before), |p| p == ACCENT),
            DOT * DOT - 4
        );
        assert_eq!(s.bare(s.geo.rows[0]), BACKGROUND);
    }
}
