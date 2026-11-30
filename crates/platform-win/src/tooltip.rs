use std::time::Duration;

use layout::Rect;
use layout::tabs::{Geometry, TOOLTIP_PAD};
use render::Renderer;

use crate::sidebar::{self, Glyphs, Item};

pub const DELAY: Duration = Duration::from_millis(500);
const MAX_COLS: usize = 48;
const ICON_COLS: usize = 2;

fn px(v: f32) -> usize {
    v.round().max(0.0) as usize
}

fn lines(item: &Item) -> Vec<(String, u32)> {
    let state = if item.active {
        "Active"
    } else if item.activity {
        "Unseen output"
    } else {
        "Background"
    };
    let mut out = vec![(item.title.to_string(), sidebar::TITLE_ACTIVE)];
    if !item.path.is_empty() {
        out.push((item.path.to_string(), sidebar::MUTED));
    }
    out.push((format!("{state} - {}", item.icon.label()), sidebar::TITLE));
    out
}

pub fn draw(
    r: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    geo: &Geometry,
    tab: usize,
    item: &Item,
    glyphs: &Glyphs,
) {
    let (cw, ch) = r.cell_size();
    let text = lines(item);
    let cols = text
        .iter()
        .enumerate()
        .map(|(i, (line, _))| line.chars().count() + if i == 0 { ICON_COLS } else { 0 })
        .max()
        .unwrap_or(0)
        .min(MAX_COLS);
    let window = Rect::new(0.0, 0.0, win.0 as f32, win.1 as f32);
    let Some(frame) = geo.tooltip(window, tab, (cw as f32, ch as f32), cols, text.len()) else {
        return;
    };

    let area = (px(frame.x), px(frame.y), px(frame.w), px(frame.h));
    r.fill_area(buf, win.0, win.1, area, sidebar::BACKGROUND);
    r.outline_area(buf, win.0, win.1, area, sidebar::MUTED, 255);

    let (x, y) = (px(frame.x + TOOLTIP_PAD), px(frame.y + TOOLTIP_PAD));
    let mut one = [0u8; 4];
    r.draw_text(
        buf,
        win.0,
        win.1,
        x,
        y,
        cw,
        glyphs.icon(item.icon).encode_utf8(&mut one),
        sidebar::icon_color(item.icon),
        sidebar::BACKGROUND,
    );
    for (i, (line, fg)) in text.iter().enumerate() {
        let indent = if i == 0 { ICON_COLS } else { 0 };
        let room = cols - indent;
        let shown = sidebar::fit(line, room, glyphs.ellipsis);
        r.draw_text(
            buf,
            win.0,
            win.1,
            x + indent * cw,
            y + i * ch,
            room * cw,
            &shown,
            *fg,
            sidebar::BACKGROUND,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::{App, Icon, Place};
    use layout::tabs::{Metrics, Sidebar, geometry};

    const SENTINEL: u32 = 0x0012_3456;
    const WIN: (usize, usize) = (900, 700);

    fn item<'a>(title: &'a str, path: &'a str, icon: Icon) -> Item<'a> {
        Item {
            title,
            path,
            active: false,
            activity: false,
            cursor: None,
            icon,
        }
    }

    #[test]
    fn a_tooltip_carries_the_title_the_whole_path_and_what_the_row_is_doing() {
        let mut it = item("foothy", r"~\code\foot-terminal", Icon::Cli(App::Claude));
        let text =
            |i: &Item| -> Vec<String> { lines(i).into_iter().map(|(line, _)| line).collect() };
        assert_eq!(
            text(&it),
            ["foothy", r"~\code\foot-terminal", "Background - Claude"]
        );

        it.active = true;
        assert_eq!(text(&it)[2], "Active - Claude");
        it.active = false;
        it.activity = true;
        assert_eq!(text(&it)[2], "Unseen output - Claude");

        let bare = item("foothy", "", Icon::Shell(Place::Repo));
        assert_eq!(
            text(&bare),
            ["foothy", "Background - Git repository"],
            "an empty path leaves no empty line"
        );
        assert!(
            text(&it)[2].is_ascii(),
            "the state line is ours to keep ascii"
        );
    }

    struct Shot {
        buf: Vec<u32>,
        frame: Option<Rect>,
    }

    fn shoot(sidebar: Sidebar, item: &Item, tab: usize) -> Shot {
        let font = std::fs::read(crate::FONT_PATH).expect("the system font");
        let mut r = Renderer::new(&font, 20.0, &config::default_palette()).unwrap();
        let (cw, ch) = r.cell_size();
        let metrics = Metrics {
            cell_w: cw as f32,
            cell_h: ch as f32,
            edge_hit: 8.0,
        };
        let window = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        let geo = geometry(window, sidebar, 3, 0, metrics);
        let glyphs = Glyphs::pick(|c| r.has_glyph(c), 'x', '|');
        let mut buf = vec![SENTINEL; WIN.0 * WIN.1];
        draw(&mut r, &mut buf, WIN, &geo, tab, item, &glyphs);
        let text = lines(item);
        let cols = text
            .iter()
            .enumerate()
            .map(|(i, (line, _))| line.chars().count() + if i == 0 { ICON_COLS } else { 0 })
            .max()
            .unwrap()
            .min(MAX_COLS);
        Shot {
            buf,
            frame: geo.tooltip(window, tab, (cw as f32, ch as f32), cols, text.len()),
        }
    }

    impl Shot {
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
    }

    fn rail() -> Sidebar {
        Sidebar {
            width: 380.0,
            collapsed: true,
        }
    }

    #[test]
    fn the_tooltip_paints_a_framed_box_and_leaves_the_rest_of_the_window_alone() {
        let it = item("foothy", r"~\code\foot-terminal", Icon::Cli(App::Claude));
        let s = shoot(rail(), &it, 1);
        let frame = s.frame.expect("a tooltip");
        let whole = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        assert_eq!(
            s.count(whole, |p| p != SENTINEL),
            s.count(frame, |p| p != SENTINEL),
            "painted outside the tooltip"
        );
        assert_eq!(s.count(frame, |p| p == SENTINEL), 0, "a hole in the box");
        let top = Rect::new(frame.x, frame.y, frame.w, 1.0);
        assert_eq!(s.count(top, |p| p == sidebar::MUTED), px(frame.w), "border");
        assert!(
            s.count(frame, |p| p == sidebar::TITLE_ACTIVE) > 0,
            "no title"
        );
        assert!(s.count(frame, |p| p == sidebar::TITLE) > 0, "no state line");
        assert!(
            s.count(frame, |p| p == sidebar::icon_color(it.icon)) > 0,
            "no icon"
        );
    }

    #[test]
    fn an_expanded_sidebar_draws_no_tooltip_at_all() {
        let it = item("foothy", r"~\code\foot-terminal", Icon::Cli(App::Claude));
        let open = Sidebar {
            width: 380.0,
            collapsed: false,
        };
        let s = shoot(open, &it, 1);
        assert_eq!(s.frame, None);
        let whole = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        assert_eq!(s.count(whole, |p| p != SENTINEL), 0);
    }
}
