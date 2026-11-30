use std::time::Duration;

use layout::Rect;
use layout::icon::{self, Icon, Place};
use layout::tabs::{Geometry, TOOLTIP_PAD};
use render::Renderer;

use crate::logo::Logos;
use crate::sidebar::{self, Glyphs, Item};
use config::ChromeColors;

pub const DELAY: Duration = Duration::from_millis(500);
const MAX_COLS: usize = 48;
const ICON_COLS: usize = 2;
/// Tabs past this one have no `Ctrl+<digit>` of their own.
const SHORTCUTS: usize = 9;

fn px(v: f32) -> usize {
    v.round().max(0.0) as usize
}

// The same predicate the icon uses, or a name that trims to nothing would read
// as running here and as no command there.
fn state(item: &Item) -> String {
    if let Some(name) = item
        .command
        .map(icon::command_name)
        .filter(|n| !n.is_empty())
    {
        return format!("Running {name}");
    }
    match item.icon {
        Icon::Place(Place::Repo) => "Git repository",
        Icon::Place(Place::Home) => "Home directory",
        _ => "No command running",
    }
    .to_string()
}

fn lines(p: &ChromeColors, item: &Item, tab: usize) -> Vec<(String, u32)> {
    let mut out = vec![(item.title.to_string(), p.title_active)];
    if !item.path.is_empty() {
        out.push((item.path.to_string(), p.muted));
    }
    out.push((state(item), p.title));
    if tab < SHORTCUTS {
        out.push((format!("Ctrl+{}", tab + 1), p.muted));
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    r: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    geo: &Geometry,
    tab: usize,
    item: &Item,
    glyphs: &Glyphs,
    p: &ChromeColors,
    logos: &mut Logos,
) {
    let (cw, ch) = r.cell_size();
    let text = lines(p, item, tab);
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
    r.fill_area(buf, win.0, win.1, area, p.background);
    r.outline_area(buf, win.0, win.1, area, p.muted, 255);

    let (x, y) = (px(frame.x + TOOLTIP_PAD), px(frame.y + TOOLTIP_PAD));
    let box_icon = (x, y, ICON_COLS * cw, ch);
    let logo = logos.get(item.command, box_icon.2, box_icon.3);
    sidebar::draw_icon(
        r,
        buf,
        win,
        box_icon,
        item.icon,
        sidebar::icon_color(p, item.icon, item.active),
        p.background,
        logo.as_deref(),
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
            p.background,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layout::tabs::{Metrics, Sidebar, geometry};

    const SENTINEL: u32 = 0x0012_3456;
    const WIN: (usize, usize) = (900, 700);
    const P: ChromeColors = crate::frame::TEST_CHROME;

    fn item<'a>(title: &'a str, path: &'a str, icon: Icon) -> Item<'a> {
        Item {
            title,
            path,
            active: false,
            activity: false,
            cursor: None,
            icon,
            command: None,
        }
    }

    #[test]
    fn a_tooltip_carries_the_title_the_path_the_command_and_the_shortcut() {
        let text = |i: &Item, tab: usize| -> Vec<String> {
            lines(&P, i, tab)
                .into_iter()
                .map(|(line, _)| line)
                .collect()
        };
        let mut it = item("foothy", r"~\code\foot-terminal", Icon::Claude);
        it.command = Some(r"C:\bin\claude.exe --resume");
        assert_eq!(
            text(&it, 2),
            [
                "foothy",
                r"~\code\foot-terminal",
                "Running claude",
                "Ctrl+3"
            ]
        );
        assert_eq!(
            text(&it, 9)[2],
            "Running claude",
            "the tenth tab still says what it runs"
        );
        assert_eq!(text(&it, 9).len(), 3, "and has no shortcut to show");

        it.command = None;
        it.icon = Icon::Place(Place::Repo);
        assert_eq!(text(&it, 0)[2], "Git repository");
        it.icon = Icon::Place(Place::Home);
        assert_eq!(text(&it, 0)[2], "Home directory");
        it.icon = Icon::Place(Place::Folder);
        assert_eq!(text(&it, 0)[2], "No command running");

        let bare = item("foothy", "", Icon::Place(Place::Repo));
        assert_eq!(
            text(&bare, 0),
            ["foothy", "Git repository", "Ctrl+1"],
            "an empty path leaves no empty line"
        );
        for line in text(&it, 0).iter().skip(2) {
            assert!(line.is_ascii(), "{line:?} is ours to keep ascii");
        }
    }

    #[test]
    fn a_name_that_trims_to_nothing_reads_the_same_here_as_on_the_icon() {
        let place = Place::Folder;
        let mut it = item("foothy", "", Icon::Place(place));
        it.command = Some(r#""""#);
        assert_eq!(
            icon::pick(it.command, place),
            Icon::Place(place),
            "the icon shows no command"
        );
        assert_eq!(
            lines(&P, &it, 0)[1].0,
            "No command running",
            "so the tooltip must not say one is running"
        );
    }

    struct Shot {
        buf: Vec<u32>,
        frame: Option<Rect>,
    }

    fn shoot(sidebar: Sidebar, item: &Item, tab: usize) -> Shot {
        shoot_logos(sidebar, item, tab, &mut Logos::none())
    }

    fn shoot_logos(sidebar: Sidebar, item: &Item, tab: usize, logos: &mut Logos) -> Shot {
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
        let glyphs = Glyphs::pick(|c| r.has_glyph(c), 'x');
        let mut buf = vec![SENTINEL; WIN.0 * WIN.1];
        draw(&mut r, &mut buf, WIN, &geo, tab, item, &glyphs, &P, logos);
        let text = lines(&P, item, tab);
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
        let it = item("foothy", r"~\code\foot-terminal", Icon::Claude);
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
        assert_eq!(s.count(top, |c| c == P.muted), px(frame.w), "border");
        assert!(s.count(frame, |c| c == P.title_active) > 0, "no title");
        assert!(s.count(frame, |c| c == P.title) > 0, "no state line");
        assert!(
            s.count(frame, |c| c == sidebar::icon_color(&P, it.icon, it.active)) > 0,
            "no icon"
        );
    }

    #[test]
    fn the_tooltip_shows_the_user_logo_instead_of_the_built_in_mark() {
        use crate::logo::tests::{rgba_png, scratch, write};
        const GREEN: u32 = 0x0000_ff00;
        let dir = scratch("tooltip-logo");
        write(&dir, "codex.png", &rgba_png(64, [0, 255, 0, 255]));
        let mut logos = Logos::new(Some(dir), std::collections::BTreeMap::new());
        let mut it = item("foothy", "", Icon::Claude);
        it.command = Some("codex");
        let s = shoot_logos(rail(), &it, 1, &mut logos);
        let frame = s.frame.expect("a tooltip");
        assert!(s.count(frame, |p| p == GREEN) > 8, "no logo");
        assert_eq!(
            s.count(frame, |p| p == sidebar::CLAUDE_MARK),
            0,
            "the built-in mark is still there"
        );
    }

    #[test]
    fn an_expanded_sidebar_draws_no_tooltip_at_all() {
        let it = item("foothy", r"~\code\foot-terminal", Icon::Claude);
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
