use config::ChromeColors;
use layout::{Divider, Orientation};
use render::Renderer;

use crate::panes::{DIVIDER_DRAW, Header, Panes};

pub struct HeaderState<'a> {
    pub text: &'a str,
    pub close_glyph: &'a str,
    pub focused: bool,
    pub close_hovered: bool,
}

pub fn header(
    renderer: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    panes: &Panes,
    header: Header,
    state: &HeaderState,
    chrome: &ChromeColors,
) {
    let (w, h) = win;
    let (bg, fg) = if state.focused {
        (chrome.header_focused, chrome.header_text)
    } else {
        (chrome.header_idle, chrome.header_text_idle)
    };
    renderer.fill_area(buf, w, h, (header.x, header.y, header.w, header.h), bg);

    let (bx, by, bw, bh) = panes.close_button(header);
    let label_w = bx.saturating_sub(header.x);
    renderer.draw_text(buf, w, h, header.x, header.y, label_w, state.text, fg, bg);

    let (close_fg, close_bg) = if state.close_hovered {
        renderer.fill_area(buf, w, h, (bx, by, bw, bh), chrome.close_hover);
        (chrome.close_text, chrome.close_hover)
    } else {
        (fg, bg)
    };
    let gx = panes.close_glyph_x(header);
    renderer.draw_text(
        buf,
        w,
        h,
        gx,
        by,
        bx + bw - gx,
        state.close_glyph,
        close_fg,
        close_bg,
    );
}

pub fn dividers(
    renderer: &Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    dividers: &[Divider],
    color: u32,
) {
    let px = |v: f32| v.round().max(0.0) as usize;
    for d in dividers {
        let area = match d.orientation {
            Orientation::Horizontal => (
                px(d.rect.x + d.rect.w / 2.0),
                px(d.rect.y),
                DIVIDER_DRAW,
                px(d.rect.h),
            ),
            Orientation::Vertical => (
                px(d.rect.x),
                px(d.rect.y + d.rect.h / 2.0),
                px(d.rect.w),
                DIVIDER_DRAW,
            ),
        };
        renderer.fill_area(buf, win.0, win.1, area, color);
    }
}

/// No role shares a colour with another or with the shipped look, so a pixel
/// test fails on a role drawn from the wrong field or from a constant.
#[cfg(test)]
pub(crate) const TEST_CHROME: ChromeColors = ChromeColors {
    background: 0x0020_1030,
    row_active: 0x0060_4010,
    row_hover: 0x0010_4060,
    accent: 0x0000_ff40,
    accent_active: 0x0000_c0ff,
    title_active: 0x00ff_ff00,
    title: 0x00ff_80ff,
    tip_title: 0x00c0_ff00,
    muted: 0x0080_a0c0,
    muted_active: 0x00a0_80c0,
    button_text: 0x0040_ffc0,
    divider: 0x00ff_4000,
    close_hover: 0x00c0_00c0,
    close_text: 0x00e0_ffe0,
    danger: 0x00ff_6060,
    header_focused: 0x0030_5070,
    header_idle: 0x0050_3070,
    header_text: 0x00f0_e010,
    header_text_idle: 0x0090_d0f0,
};

#[cfg(test)]
mod tests {
    use super::*;
    use layout::{DropZone, Rect};

    const SENTINEL: u32 = 0x0012_3456;
    const WIN: (usize, usize) = (600, 400);
    const P: ChromeColors = TEST_CHROME;

    struct Shot {
        buf: Vec<u32>,
        header: Header,
        close: (usize, usize, usize, usize),
    }

    impl Shot {
        fn count(&self, area: (usize, usize, usize, usize), wanted: u32) -> usize {
            let (x, y, w, h) = area;
            (y..y + h)
                .flat_map(|row| (x..x + w).map(move |col| (col, row)))
                .filter(|(col, row)| self.buf[row * WIN.0 + col] == wanted)
                .count()
        }

        fn all(&self) -> (usize, usize, usize, usize) {
            (self.header.x, self.header.y, self.header.w, self.header.h)
        }

        fn label(&self) -> (usize, usize, usize, usize) {
            let (x, y, _, h) = self.all();
            (x, y, self.close.0 - x, h)
        }
    }

    fn shoot(focused: bool, close_hovered: bool) -> Shot {
        let font = std::fs::read(crate::FONT_PATH).expect("the system font");
        let mut renderer = Renderer::new(&font, 32.0, &config::default_palette()).unwrap();
        let panes = Panes::new(renderer.header_height(), renderer.cell_size().0);
        let (header, _) = panes.chrome(Rect::new(40.0, 30.0, 400.0, 300.0), true);
        let mut buf = vec![SENTINEL; WIN.0 * WIN.1];
        let state = HeaderState {
            text: "HHHH",
            close_glyph: "x",
            focused,
            close_hovered,
        };
        super::header(&mut renderer, &mut buf, WIN, &panes, header, &state, &P);
        Shot {
            buf,
            header,
            close: panes.close_button(header),
        }
    }

    #[test]
    fn a_focused_header_is_painted_in_the_focused_pair_and_an_idle_one_in_the_idle_pair() {
        for (focused, bg, fg, other_bg, other_fg) in [
            (
                true,
                P.header_focused,
                P.header_text,
                P.header_idle,
                P.header_text_idle,
            ),
            (
                false,
                P.header_idle,
                P.header_text_idle,
                P.header_focused,
                P.header_text,
            ),
        ] {
            let s = shoot(focused, false);
            let (x, y, w, h) = s.all();
            assert_eq!(s.buf[y * WIN.0 + x], bg, "focused: {focused}");
            assert_eq!(s.buf[(y + h - 1) * WIN.0 + x + w - 1], bg);
            assert_eq!(s.count(s.all(), SENTINEL), 0, "a hole in the header");
            assert!(s.count(s.label(), fg) > 0, "no label, focused: {focused}");
            assert!(s.count(s.close, fg) > 0, "no x, focused: {focused}");
            assert_eq!(s.count(s.all(), other_bg), 0, "focused: {focused}");
            assert_eq!(s.count(s.all(), other_fg), 0, "focused: {focused}");
            assert_eq!(s.count(s.all(), P.close_hover), 0);

            let painted = s.buf.iter().filter(|p| **p != SENTINEL).count();
            assert_eq!(painted, w * h, "painted outside the header");
        }
    }

    #[test]
    fn hovering_the_close_button_paints_it_in_the_close_pair() {
        for focused in [true, false] {
            let s = shoot(focused, true);
            let (bx, by, bw, bh) = s.close;
            assert_eq!(s.buf[by * WIN.0 + bx], P.close_hover);
            assert_eq!(
                s.buf[(by + bh - 1) * WIN.0 + bx + bw - 1],
                P.close_hover,
                "the whole button"
            );
            assert!(s.count(s.close, P.close_text) > 0, "the x itself");
            assert_eq!(s.count(s.close, P.header_text), 0);
            assert_eq!(s.count(s.close, P.header_text_idle), 0);
            assert_eq!(s.count(s.label(), P.close_hover), 0, "only the button");
            assert_eq!(s.count(s.label(), P.close_text), 0);
        }
    }

    #[test]
    fn dividers_are_one_line_of_the_colour_they_are_given() {
        let mut panes = Panes::new(20, 10);
        panes.split(DropZone::Right).unwrap();
        panes.split(DropZone::Bottom).unwrap();
        let area = Rect::new(0.0, 0.0, WIN.0 as f32, WIN.1 as f32);
        let found = panes.dividers(area);
        assert_eq!(found.len(), 2);
        assert_ne!(found[0].orientation, found[1].orientation);

        let font = std::fs::read(crate::FONT_PATH).expect("the system font");
        let renderer = Renderer::new(&font, 16.0, &config::default_palette()).unwrap();

        let mut expected = 0;
        for d in &found {
            let mut one = vec![SENTINEL; WIN.0 * WIN.1];
            dividers(&renderer, &mut one, WIN, std::slice::from_ref(d), P.divider);
            let mid = (
                (d.rect.x + d.rect.w / 2.0).round() as usize,
                (d.rect.y + d.rect.h / 2.0).round() as usize,
            );
            assert_eq!(one[mid.1 * WIN.0 + mid.0], P.divider, "{d:?}");
            let line = match d.orientation {
                Orientation::Horizontal => d.rect.h.round() as usize * DIVIDER_DRAW,
                Orientation::Vertical => d.rect.w.round() as usize * DIVIDER_DRAW,
            };
            let painted = one.iter().filter(|p| **p != SENTINEL).count();
            assert_eq!(painted, line, "{d:?} is a line, not the whole hit area");
            assert_eq!(one.iter().filter(|p| **p == P.divider).count(), painted);
            expected += line;
        }

        // The two lines are perpendicular, so they cross on one pixel, which is
        // painted once: summing their lengths counts it twice.
        let mut buf = vec![SENTINEL; WIN.0 * WIN.1];
        dividers(&renderer, &mut buf, WIN, &found, P.divider);
        let painted = buf.iter().filter(|p| **p != SENTINEL).count();
        assert_eq!(painted, expected - 1);
        assert_eq!(buf.iter().filter(|p| **p == P.divider).count(), painted);
    }
}
