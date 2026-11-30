use config::ChromeColors;
use layout::Rect;
use layout::icon::{Icon, Place};
use layout::tabs::{DOT, Geometry, Hit, ICON_GAP, INSET, RAIL_BAR};
use render::Renderer;
use render::icons::Mask;
use render::image::Rgba;

use crate::logo::Logos;

const DASH: usize = 4;
const DASH_GAP: usize = 3;
const NEW_TAB: &str = "New tab";
const NEW_TAB_KEYS: &str = "Ctrl+Shift+T";
const COLLAPSE: &str = "Collapse";
const COLLAPSE_KEYS: &str = "Ctrl+Shift+B";
const KEYS_GAP: usize = 2;
const RAIL_NAME: usize = 8;

pub const CLAUDE_MARK: u32 = 0x00d9_7757;

pub struct Item<'a> {
    pub title: &'a str,
    pub path: &'a str,
    pub active: bool,
    pub activity: bool,
    pub cursor: Option<usize>,
    pub icon: Icon,
    pub command: Option<&'a str>,
}

pub fn icon_color(p: &ChromeColors, icon: Icon, active: bool) -> u32 {
    match icon {
        Icon::Claude => CLAUDE_MARK,
        _ if active => p.title_active,
        _ => p.title,
    }
}

pub fn mask(icon: Icon) -> Mask {
    match icon {
        Icon::Claude => Mask::Claude,
        Icon::Agent(_) => Mask::Agent,
        Icon::Command => Mask::Command,
        Icon::Place(Place::Repo) => Mask::Repo,
        Icon::Place(Place::Home) => Mask::Home,
        Icon::Place(Place::Folder) => Mask::Folder,
    }
}

/// Picked at runtime: a font without the glyph draws tofu instead.
pub struct Glyphs {
    pub close: char,
    pub ellipsis: char,
    pub collapse: char,
    pub expand: char,
}

impl Glyphs {
    pub fn pick(has: impl Fn(char) -> bool, close: char) -> Self {
        let first = |candidates: [char; 2]| {
            if has(candidates[0]) {
                candidates[0]
            } else {
                candidates[1]
            }
        };
        Self {
            close,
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
    p: &'a ChromeColors,
    logos: &'a mut Logos,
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

    fn dot(&mut self, r: Rect) {
        let (x, y, side) = (px(r.x), px(r.y), px(r.w));
        let mut fill = |area| {
            self.renderer
                .fill_area(self.buf, self.w, self.h, area, self.p.accent)
        };
        fill((x + 1, y, side - 2, side));
        fill((x, y + 1, side, side - 2));
    }

    /// `bg` is the row's own background: the mask is antialiased against it,
    /// and a hovered row blended against the plain one shows a dark halo.
    fn icon(&mut self, r: Rect, item: &Item, bg: u32) {
        let area = (px(r.x), px(r.y), px(r.w), px(r.h));
        let logo = self.logos.get(item.command, area.2, area.3);
        draw_icon(
            self.renderer,
            self.buf,
            (self.w, self.h),
            area,
            item.icon,
            icon_color(self.p, item.icon, item.active),
            bg,
            logo.as_deref(),
        );
    }

    fn centred(&mut self, r: Rect, text: &str, fg: u32, bg: u32) {
        let cols = self.cols(r.w).min(RAIL_NAME);
        let shown = fit(text, cols, self.glyphs.ellipsis);
        let width = shown.chars().count() as f32 * self.cw;
        let x = r.x + ((r.w - width) / 2.0).max(0.0);
        self.text(x, r.y, width, &shown, fg, bg);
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
        let bg = row_background(self.p, item, hovered);
        self.fill(row, bg);
        if item.active {
            self.fill(Rect::new(row.x, row.y, RAIL_BAR, row.h), self.p.accent);
        }
        self.icon(geo.icon(row), item, bg);

        let title = geo.title(row);
        let (text_x, y) = (title.x, title.y);
        let close = geo.close(row);
        let shows_close = geo.closable && (item.active || hovered);
        let title_end = if shows_close {
            close.x
        } else {
            title.x + title.w
        };
        let title_fg = if item.active {
            self.p.title_active
        } else {
            self.p.title
        };
        let title_w = (title_end - text_x).max(0.0);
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
                    self.fill(Rect::new(x, y, thick, self.ch), self.p.accent);
                }
            }
        }

        let path = geo.path(row);
        let shows_dot = item.activity && !item.active;
        let path_w = if shows_dot {
            (path.w - DOT - ICON_GAP).max(0.0)
        } else {
            path.w
        };
        let path_fg = if item.active {
            self.p.muted_active
        } else {
            self.p.muted
        };
        self.text(path.x, path.y, path_w, item.path, path_fg, bg);
        if shows_dot {
            self.dot(geo.dot(row));
        }

        if shows_close {
            let (fg, back) = if close_hovered {
                self.fill(close, self.p.close_hover);
                (self.p.close_text, self.p.close_hover)
            } else {
                (title_fg, bg)
            };
            let x = close.x + ((close.w - self.cw) / 2.0).max(0.0);
            self.glyph(x, close.y, self.glyphs.close, fg, back);
        }
    }

    fn mini(&mut self, geo: &Geometry, row: Rect, item: &Item, hovered: bool) {
        let bg = row_background(self.p, item, hovered);
        self.fill(row, bg);
        if item.active {
            self.fill(
                Rect::new(row.x, row.y, RAIL_BAR, row.h),
                self.p.accent_active,
            );
        }
        self.icon(geo.icon(row), item, bg);
        if item.activity && !item.active {
            self.dot(geo.dot(row));
        }
        let fg = if item.active {
            self.p.title_active
        } else {
            self.p.title
        };
        let source = if item.title.is_empty() {
            item.path
        } else {
            item.title
        };
        self.centred(geo.title(row), source, fg, bg);
    }

    fn button(&mut self, r: Rect, label: &str, keys: &str, fg: u32, hovered: bool, narrow: bool) {
        let bg = if hovered {
            self.p.row_hover
        } else {
            self.p.background
        };
        self.fill(r, bg);
        let y = r.y + INSET;
        if narrow {
            self.centred(Rect::new(r.x, y, r.w, self.ch), label, fg, bg);
            return;
        }
        let x = r.x + self.cw;
        let width = r.w - 2.0 * self.cw;
        self.text(x, y, width, label, fg, bg);

        let keys_cols = keys.chars().count();
        if self.cols(width) >= label.chars().count() + KEYS_GAP + keys_cols {
            let keys_w = keys_cols as f32 * self.cw;
            self.text(x + width - keys_w, y, keys_w, keys, self.p.muted, bg);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_icon(
    renderer: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    area: (usize, usize, usize, usize),
    icon: Icon,
    fg: u32,
    bg: u32,
    logo: Option<&Rgba>,
) {
    if let Some(logo) = logo {
        render::image::draw(buf, win.0, win.1, area, logo, bg);
        return;
    }
    renderer.draw_mask(buf, win.0, win.1, area, mask(icon), fg, bg);
    let Icon::Agent(monogram) = icon else {
        return;
    };
    let pad = (area.3 / 4).max(2);
    let inner = (
        area.0 + pad,
        area.1 + pad,
        area.2.saturating_sub(2 * pad),
        area.3.saturating_sub(2 * pad),
    );
    let text: String = monogram.iter().collect();
    renderer.draw_fitted(buf, win.0, win.1, inner, &text, fg, bg);
}

fn row_background(p: &ChromeColors, item: &Item, hovered: bool) -> u32 {
    if item.active {
        p.row_active
    } else if hovered {
        p.row_hover
    } else {
        p.background
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    renderer: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    geo: &Geometry,
    items: &[Item],
    hover: Hit,
    glyphs: &Glyphs,
    p: &ChromeColors,
    logos: &mut Logos,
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
        p,
        logos,
    };
    c.fill(geo.sidebar, p.background);

    for (tab, item) in items.iter().enumerate() {
        let Some(row) = geo.row(tab) else {
            continue;
        };
        if geo.collapsed {
            c.mini(geo, row, item, hover == Hit::Row(tab));
        } else {
            c.row(geo, row, item, hover, tab);
        }
    }

    let on_new_tab = hover == Hit::NewTab;
    let on_toggle = hover == Hit::Toggle;
    let rail = geo.collapsed;
    let label = if rail {
        "+".to_string()
    } else {
        format!("+ {NEW_TAB}")
    };
    c.button(
        geo.new_tab,
        &label,
        NEW_TAB_KEYS,
        p.button_text,
        on_new_tab,
        rail,
    );
    let label = if rail {
        glyphs.expand.to_string()
    } else {
        format!("{} {COLLAPSE}", glyphs.collapse)
    };
    c.button(geo.toggle, &label, COLLAPSE_KEYS, p.muted, on_toggle, rail);
    c.dashed(geo.new_tab, p.divider);

    if geo.sidebar.w >= 1.0 {
        let border = Rect::new(
            geo.sidebar.x + geo.sidebar.w - 1.0,
            geo.sidebar.y,
            1.0,
            geo.sidebar.h,
        );
        c.fill(border, p.divider);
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
#[allow(clippy::too_many_arguments)]
pub fn draw_drag(
    renderer: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    geo: &Geometry,
    items: &[Item],
    drag: &Drag,
    glyphs: &Glyphs,
    p: &ChromeColors,
    logos: &mut Logos,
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
        p,
        logos,
    };
    if let Some(home) = geo.row(drag.tab) {
        c.fill(home, p.background);
    }
    if geo.collapsed {
        c.mini(geo, drag.row, item, true);
    } else {
        c.row(geo, drag.row, item, Hit::Row(drag.tab), drag.tab);
    }
    if let Some(line) = drag.line {
        c.fill(line, p.accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layout::tabs::{Metrics, Sidebar, geometry};

    const SENTINEL: u32 = 0x0012_3456;
    const WIN: (usize, usize) = (900, 700);
    const P: ChromeColors = crate::frame::TEST_CHROME;
    const BACKGROUND: u32 = P.background;
    const ROW_ACTIVE: u32 = P.row_active;
    const ROW_HOVER: u32 = P.row_hover;
    const ACCENT: u32 = P.accent;
    const ACCENT_ACTIVE: u32 = P.accent_active;
    const TITLE_ACTIVE: u32 = P.title_active;
    const TITLE: u32 = P.title;
    const MUTED: u32 = P.muted;
    const MUTED_ACTIVE: u32 = P.muted_active;
    const BUTTON_TEXT: u32 = P.button_text;
    const DIVIDER_COLOR: u32 = P.divider;
    const CLOSE_HOVER: u32 = P.close_hover;
    const CLOSE_TEXT: u32 = P.close_text;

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

        fn title_line(&self, row: Rect) -> Rect {
            self.geo.title(row)
        }

        fn path_line(&self, row: Rect) -> Rect {
            self.geo.path(row)
        }

        fn icon_cell(&self, row: Rect) -> Rect {
            self.geo.icon(row)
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

    fn metrics(font_px: f32) -> Metrics {
        let (cell_w, cell_h) = cell(font_px);
        Metrics {
            cell_w,
            cell_h,
            edge_hit: 8.0,
        }
    }

    /// A width whose text area ends just short of one more column, so text
    /// that ignored the inset would gain a cell and show it.
    fn tight(font_px: f32) -> Sidebar {
        let m = metrics(font_px);
        let window = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        let short = |width: &f32| {
            let sidebar = Sidebar {
                width: *width,
                collapsed: false,
            };
            let g = geometry(window, sidebar, 2, 0, m);
            g.title(g.rows[0]).w % m.cell_w >= m.cell_w - 3.0
        };
        let width = (200..=380)
            .map(|w| w as f32)
            .find(short)
            .expect("a width that leaves the last column short");
        Sidebar {
            width,
            collapsed: false,
        }
    }

    /// A width where the room the dot needs costs the path a whole column.
    fn dot_sized(font_px: f32) -> Sidebar {
        let m = metrics(font_px);
        let window = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        let cols = |w: f32| (w / m.cell_w).floor();
        let bites = |width: &f32| {
            let sidebar = Sidebar {
                width: *width,
                collapsed: false,
            };
            let g = geometry(window, sidebar, 2, 0, m);
            let w = g.path(g.rows[0]).w;
            cols(w) > cols(w - DOT - ICON_GAP)
        };
        let width = (160..=380)
            .map(|w| w as f32)
            .find(bites)
            .expect("a width the dot costs a column");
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
            icon: Icon::Place(Place::Folder),
            command: None,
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
        shoot_logos(window, font_px, sidebar, items, hover, &mut Logos::none())
    }

    fn shoot_logos(
        window: Rect,
        font_px: f32,
        sidebar: Sidebar,
        items: &[Item],
        hover: Hit,
        logos: &mut Logos,
    ) -> Shot {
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
        let glyphs = Glyphs::pick(|c| renderer.has_glyph(c), 'x');
        let mut buf = vec![SENTINEL; WIN.0 * WIN.1];
        draw(
            &mut renderer,
            &mut buf,
            WIN,
            &geo,
            items,
            hover,
            &glyphs,
            &P,
            logos,
        );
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
        let all = Glyphs::pick(|_| true, 'x');
        assert_eq!((all.ellipsis, all.collapse, all.expand), ('…', '«', '»'));
        assert_eq!(all.close, 'x');
        let ascii = Glyphs::pick(|c| c.is_ascii(), 'x');
        assert_eq!(
            (ascii.ellipsis, ascii.collapse, ascii.expand),
            ('.', '<', '>')
        );
    }

    const ICONS: [Icon; 6] = [
        Icon::Claude,
        Icon::Agent(['C', 'x']),
        Icon::Command,
        Icon::Place(Place::Repo),
        Icon::Place(Place::Home),
        Icon::Place(Place::Folder),
    ];

    #[test]
    fn every_icon_has_a_mask_of_its_own_and_claude_alone_has_a_colour() {
        let mut masks = ICONS.map(mask).to_vec();
        masks.dedup();
        assert_eq!(
            masks.len(),
            ICONS.len(),
            "two icons share a mask: {masks:?}"
        );

        assert_eq!(icon_color(&P, Icon::Claude, false), CLAUDE_MARK);
        assert_eq!(icon_color(&P, Icon::Claude, true), CLAUDE_MARK);
        for icon in ICONS.into_iter().filter(|i| *i != Icon::Claude) {
            assert_eq!(icon_color(&P, icon, true), P.title_active, "{icon:?}");
            assert_eq!(icon_color(&P, icon, false), P.title, "{icon:?}");
        }
    }

    #[test]
    fn a_rail_row_paints_a_different_icon_for_every_rule_of_the_ladder() {
        let items = ICONS.map(|icon| Item {
            icon,
            ..item("HH", false, false)
        });
        let s = shoot(20.0, rail(), &items, Hit::Content);
        let drawn: Vec<Vec<u32>> = (0..ICONS.len())
            .map(|i| s.pixels(s.icon_cell(s.geo.rows[i])))
            .collect();
        for (i, icon) in ICONS.iter().enumerate() {
            let cell = s.icon_cell(s.geo.rows[i]);
            assert!(
                s.count(cell, |p| p != BACKGROUND) > 8,
                "almost nothing drawn for {icon:?}"
            );
            for (j, other) in ICONS.iter().enumerate().skip(i + 1) {
                assert_ne!(
                    drawn[i], drawn[j],
                    "{icon:?} and {other:?} are drawn the same"
                );
            }
        }
        let claude = s.icon_cell(s.geo.rows[0]);
        assert!(
            s.count(claude, |p| p == CLAUDE_MARK) > 0,
            "the Claude mark lost its own colour"
        );
        assert_eq!(
            s.count(s.icon_cell(s.geo.rows[2]), |p| p == CLAUDE_MARK),
            0,
            "another icon took the brand colour"
        );
    }

    fn with_logo(tag: &str, pixel: [u8; 4]) -> Logos {
        use crate::logo::tests::{rgba_png, scratch, write};
        let dir = scratch(tag);
        write(&dir, "codex.png", &rgba_png(64, pixel));
        Logos::new(Some(dir), std::collections::BTreeMap::new())
    }

    fn running<'a>(icon: Icon) -> Item<'a> {
        Item {
            icon,
            command: Some("codex --flag"),
            ..item("HH", false, false)
        }
    }

    #[test]
    fn a_user_logo_replaces_whatever_the_ladder_picked() {
        const GREEN: u32 = 0x0000_ff00;
        let mut logos = with_logo("sidebar-replace", [0, 255, 0, 255]);
        let items = [
            running(Icon::Claude),
            running(Icon::Command),
            running(Icon::Agent(['C', 'x'])),
        ];
        let window = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        let s = shoot_logos(window, 20.0, rail(), &items, Hit::Content, &mut logos);
        for i in 0..items.len() {
            let cell = s.icon_cell(s.geo.rows[i]);
            assert!(s.count(cell, |p| p == GREEN) > 8, "row {i} has no logo");
            assert_eq!(
                s.count(cell, |p| p != BACKGROUND && p != GREEN),
                0,
                "row {i} keeps ink of the built-in icon"
            );
        }
    }

    #[test]
    fn a_translucent_logo_blends_against_the_row_it_sits_on() {
        let mut logos = with_logo("sidebar-halo", [255, 255, 255, 128]);
        let items = [running(Icon::Command)];
        let window = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        let over = |bg: u32| -> u32 {
            let mix = |shift: u32| {
                let b = (bg >> shift) & 0xff;
                (b + (0xff - b) * 128 / 255) << shift
            };
            mix(16) | mix(8) | mix(0)
        };
        let hovered = shoot_logos(window, 20.0, rail(), &items, Hit::Row(0), &mut logos);
        let idle = shoot_logos(window, 20.0, rail(), &items, Hit::Content, &mut logos);
        let cell = hovered.icon_cell(hovered.geo.rows[0]);
        assert!(hovered.count(cell, |p| p == over(ROW_HOVER)) > 8);
        assert_eq!(
            hovered.count(cell, |p| p == over(BACKGROUND)),
            0,
            "blended against the wrong background: that is the dark halo"
        );
        assert!(idle.count(cell, |p| p == over(BACKGROUND)) > 8);
    }

    #[test]
    fn an_agent_with_no_logo_shows_its_monogram_inside_the_dashed_box() {
        // Only the first row is drawn, and nothing is painted to its right:
        // what is left in the icon cell is the box and the letters.
        let items = [Item {
            icon: Icon::Agent(['C', 'x']),
            ..item("HH", false, false)
        }];
        let with = shoot(20.0, rail(), &items, Hit::Content);
        let plain = shoot(
            20.0,
            rail(),
            &[Item {
                icon: Icon::Command,
                ..item("HH", false, false)
            }],
            Hit::Content,
        );
        let cell = with.icon_cell(with.geo.rows[0]);
        let box_only = plain.icon_cell(plain.geo.rows[0]);
        assert_ne!(with.pixels(cell), plain.pixels(box_only));

        let middle = Rect::new(
            cell.x + cell.w / 4.0,
            cell.y + cell.h / 4.0,
            cell.w / 2.0,
            cell.h / 2.0,
        );
        assert!(
            with.count(middle, |p| p != BACKGROUND) > 4,
            "the middle of the box is empty, so there is no monogram"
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
    fn only_the_active_row_is_highlighted_and_carries_the_accent_bar() {
        let items = [item("HH", false, false), item("HH", true, false)];
        let s = shoot(32.0, wide(), &items, Hit::Content);
        let (idle, active) = (s.geo.rows[0], s.geo.rows[1]);
        let bar = |row: Rect| Rect::new(row.x, row.y, RAIL_BAR, row.h);

        assert_eq!(s.bare(active), ROW_ACTIVE);
        assert_eq!(s.bare(idle), BACKGROUND);
        assert_eq!(
            s.count(bar(active), |p| p == ACCENT),
            px(RAIL_BAR) * px(active.h),
            "the active row has no bar"
        );
        assert_eq!(
            s.count(bar(idle), |p| p != BACKGROUND),
            0,
            "an idle row drew a bar"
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

        // The icon is antialiased against the row it sits on: blended against
        // the plain background it would ring the hovered row in dark pixels.
        let channels = |p: u32| [(p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff];
        let floor = channels(ROW_HOVER);
        let cell = on_idle.icon_cell(on_idle.geo.rows[0]);
        for p in on_idle.pixels(cell) {
            assert!(
                channels(p)
                    .iter()
                    .zip(floor)
                    .all(|(got, least)| *got >= least),
                "{p:#08x} under the icon is darker than the row"
            );
        }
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
        assert!(s.count(s.path_line(idle), |p| p == MUTED) > 0);
        assert!(
            s.count(s.path_line(active), |p| p == MUTED_ACTIVE) > 0,
            "the active row takes the ink floored against its own colour"
        );
        assert_eq!(s.count(s.path_line(active), |p| p == MUTED), 0);
        for row in [idle, active] {
            assert_eq!(s.count(s.title_line(row), |p| p == MUTED), 0);
            assert_eq!(s.count(s.title_line(row), |p| p == MUTED_ACTIVE), 0);
        }
    }

    #[test]
    fn an_idle_tab_with_unseen_output_shows_a_dot_and_a_quiet_one_does_not() {
        let dot_pixels = px(DOT) * px(DOT) - 4;
        let noisy = [item("HH", true, false), item("HH", false, true)];
        let s = shoot(32.0, wide(), &noisy, Hit::Content);
        assert_eq!(
            s.count(s.geo.dot(s.geo.rows[1]), |p| p == ACCENT),
            dot_pixels
        );
        assert_eq!(s.count(s.geo.rows[1], |p| p == ACCENT), dot_pixels);

        let quiet = [item("HH", true, false), item("HH", false, false)];
        let s = shoot(32.0, wide(), &quiet, Hit::Content);
        assert_eq!(s.count(s.geo.rows[1], |p| p == ACCENT), 0);

        // A path long enough to reach the dot has to stop short of it, or the
        // two draw over each other.
        let long = "H".repeat(200);
        let with = [
            item("HH", true, false),
            Item {
                path: &long,
                ..item("HH", false, true)
            },
        ];
        let without = [
            item("HH", true, false),
            Item {
                path: &long,
                ..item("HH", false, false)
            },
        ];
        let noisy = shoot(32.0, dot_sized(32.0), &with, Hit::Content);
        let quiet = shoot(32.0, dot_sized(32.0), &without, Hit::Content);
        let cells = |s: &Shot| {
            let line = s.path_line(s.geo.rows[1]);
            (0..(line.w / s.cell.0).floor() as usize)
                .filter(|col| {
                    let x = line.x + *col as f32 * s.cell.0;
                    let cell = Rect::new(x, line.y, s.cell.0, line.h);
                    s.count(cell, |p| p == MUTED) > 0
                })
                .count()
        };
        assert!(
            cells(&noisy) < cells(&quiet),
            "the path kept its last cell under the dot: {} of {}",
            cells(&noisy),
            cells(&quiet)
        );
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
        assert!(s.count(close, |p| p == CLOSE_TEXT) > 0, "the x itself");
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
        let glyphs = Glyphs::pick(|c| renderer.has_glyph(c), 'x');
        let drag = drag(&s.geo);
        draw_drag(
            &mut renderer,
            &mut s.buf,
            WIN,
            &s.geo,
            items,
            &drag,
            &glyphs,
            &P,
            &mut Logos::none(),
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
        assert_eq!((px(line.w), px(line.h)), (px(rows[0].w), 2));
        assert_eq!(s.count(line, |p| p == ACCENT), px(rows[0].w) * 2);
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
                ..item("", false, false)
            },
            item("HH", true, false),
        ];
        let (cw, ch) = cell(32.0);
        let s = shoot(32.0, tight(32.0), &items, Hit::Content);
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
            let cols = (line.w / cw).floor();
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
    fn a_rail_row_shows_the_icon_over_a_name_cut_to_eight_characters() {
        let items = [
            Item {
                icon: Icon::Claude,
                path: r"~\code\foot-terminal",
                ..item("foot-terminal", true, false)
            },
            item("HH", false, true),
            item("HH", false, false),
        ];
        let s = shoot(20.0, rail(), &items, Hit::Content);
        let (active, noisy, quiet) = (s.geo.rows[0], s.geo.rows[1], s.geo.rows[2]);

        assert_eq!(s.at(active.x, active.y + 1.0), ACCENT_ACTIVE);
        assert_eq!(
            s.at(active.x + 1.0, active.y + active.h - 1.0),
            ACCENT_ACTIVE
        );
        assert_eq!(s.at(active.x + 2.0, active.y + 1.0), ROW_ACTIVE);
        assert!(
            s.count(s.icon_cell(active), |p| p == CLAUDE_MARK) > 0,
            "no Claude mark"
        );
        let name = s.title_line(active);
        assert!(s.count(name, |p| p == TITLE_ACTIVE) > 0, "no name");
        assert!(name.y > s.icon_cell(active).y, "the name is not under it");

        // A cell small enough that the rail has room for more than the cap,
        // or the cap is not what the truncation is being measured against.
        let small = shoot(8.0, rail(), &items, Hit::Content);
        let line = small.title_line(small.geo.rows[0]);
        let room = (line.w / small.cell.0).floor() as usize;
        assert!(room > RAIL_NAME, "the rail fits only {room} characters");
        let inked = (0..room)
            .filter(|col| {
                let x = line.x + *col as f32 * small.cell.0;
                let cell = Rect::new(x, line.y, small.cell.0, line.h);
                small.count(cell, |p| p != ROW_ACTIVE) > 0
            })
            .count();
        assert_eq!(inked, 8, "the name is not cut to eight characters");

        assert_eq!(s.at(noisy.x, noisy.y + 1.0), BACKGROUND, "a bar on idle");
        assert_eq!(s.count(noisy, |p| p == ACCENT), px(DOT) * px(DOT) - 4);
        assert_eq!(
            s.count(s.geo.dot(noisy), |p| p == ACCENT),
            px(DOT) * px(DOT) - 4
        );
        assert!(s.count(s.title_line(noisy), |p| p == TITLE) > 0, "no name");
        assert_eq!(s.count(quiet, |p| p == ACCENT), 0);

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
            s.count(s.geo.dot(before), |p| p == ACCENT),
            px(DOT) * px(DOT) - 4
        );
        assert_eq!(s.bare(s.geo.rows[0]), BACKGROUND);
    }

    #[test]
    fn the_buttons_are_lettered_in_the_button_ink_and_their_hints_in_the_muted_one() {
        let items = [item("HH", true, false)];
        let label = |r: Rect| Rect::new(r.x + 1.0, r.y + 1.0, r.w * 0.5, r.h - 2.0);
        let hint = |r: Rect| Rect::new(r.x + r.w * 0.6, r.y + 1.0, r.w * 0.4 - 1.0, r.h - 2.0);

        let s = shoot(16.0, wide(), &items, Hit::Content);
        let (new_tab, toggle) = (s.geo.new_tab, s.geo.toggle);
        assert!(s.count(label(new_tab), |p| p == BUTTON_TEXT) > 0);
        assert_eq!(s.count(label(new_tab), |p| p == MUTED), 0);
        assert!(s.count(hint(new_tab), |p| p == MUTED) > 0, "no hint");
        assert_eq!(s.count(hint(new_tab), |p| p == BUTTON_TEXT), 0);
        assert!(s.count(label(toggle), |p| p == MUTED) > 0);
        assert!(s.count(hint(toggle), |p| p == MUTED) > 0, "no hint");
        assert_eq!(s.count(toggle, |p| p == BUTTON_TEXT), 0);

        let s = shoot(20.0, rail(), &items, Hit::Content);
        assert!(s.count(s.geo.new_tab, |p| p == BUTTON_TEXT) > 0);
        assert_eq!(s.count(s.geo.new_tab, |p| p == MUTED), 0);
        assert!(s.count(s.geo.toggle, |p| p == MUTED) > 0);
        assert_eq!(s.count(s.geo.toggle, |p| p == BUTTON_TEXT), 0);
    }
}
