use config::{ChromeColors, Config, Partial, Variant};
use render::Renderer;

use crate::config_file;
use crate::modal::{self, Focus, Hit, Question};
use crate::palette::{Half, Mode, Palette, ThemeEntry};

pub const SWATCH: usize = 6;
pub const MAX_COLS: usize = 76;
const MAX_ROWS: usize = 18;
const CHROME_LINES: usize = 2;

pub struct ThemeList {
    pub entries: Vec<ThemeEntry>,
    pub layers: Vec<Partial>,
    pub swatches: Vec<[u32; SWATCH]>,
}

impl ThemeList {
    pub fn build() -> (Self, Vec<String>) {
        let user = config_file::user_theme_names();
        let read = |name: &str| config_file::read_user_theme(name);
        let mut list = Self {
            entries: Vec::new(),
            layers: Vec::new(),
            swatches: Vec::new(),
        };
        let mut problems = Vec::new();
        // Resolving each theme to a full Config would rebuild the 256-colour
        // palette 86 times.
        let fallback = config::default_palette();
        for name in config_file::theme_names(&user) {
            let (layer, found) = config_file::theme_layer(&name, &read);
            problems.extend(found);
            let variant = layer.variant_for(Variant::Dark);
            let c = layer.colors_for(Variant::Dark);
            let slot = |i: usize| c.palette[i].unwrap_or(fallback[i]);
            list.swatches.push([
                c.background.unwrap_or(config_file::BG),
                c.foreground.unwrap_or(config_file::FG),
                slot(1),
                slot(2),
                slot(3),
                slot(4),
            ]);
            list.layers.push(layer);
            list.entries.push(ThemeEntry { name, variant });
        }
        (list, problems)
    }
}

pub struct Layout {
    /// The same number must reach `visible` and `marker`.
    pub rows: usize,
    pub cols: usize,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub text_x: usize,
    pub filter_y: usize,
    pub rows_y: usize,
    pub footer_y: usize,
}

pub fn layout(
    win: (usize, usize),
    cell: (usize, usize),
    notes: usize,
    wanted_rows: usize,
) -> Option<Layout> {
    let (w, h) = win;
    let (cw, ch) = cell;
    if cw == 0 || ch == 0 {
        return None;
    }
    let lines_chrome = CHROME_LINES + notes;
    let cols = (w / cw).saturating_sub(4).min(MAX_COLS);
    let fits = (h / ch).saturating_sub(lines_chrome + 2).min(MAX_ROWS);
    let rows = fits.min(wanted_rows.max(1));
    if cols < 16 || rows == 0 {
        return None;
    }

    let pad_x = cw;
    let pad_y = (ch / 2).max(2);
    let box_w = cols * cw + 2 * pad_x;
    let box_h = (rows + lines_chrome) * ch + 2 * pad_y;
    let x = w.saturating_sub(box_w) / 2;
    // Placed as if the list were full, so the filter line does not move up the
    // window as typing narrows the list.
    let y = h.saturating_sub((fits + lines_chrome) * ch + 2 * pad_y) / 2;
    Some(Layout {
        rows,
        cols,
        x,
        y,
        w: box_w,
        h: box_h,
        text_x: x + pad_x,
        filter_y: y + pad_y,
        rows_y: y + pad_y + ch,
        footer_y: y + pad_y + (rows + 1) * ch,
    })
}

const MIN_LABEL_COLS: usize = 8;

#[derive(Debug)]
struct RowSpans {
    label: (usize, usize),
    swatch: Option<usize>,
    tag: (usize, usize),
}

fn row_spans(list_cols: usize, tag_len: usize, swatch: bool) -> RowSpans {
    let label_col = 1;
    let min_end = label_col + MIN_LABEL_COLS;
    // One cell between the label and the tag, or a clipped label would run
    // straight into the shortcut.
    let tag_cols = tag_len.min(list_cols.saturating_sub(min_end + 1));
    let tag_col = list_cols - tag_cols;
    let mut label_end = tag_col.saturating_sub(1);
    let swatch_col = if swatch && label_end >= min_end + SWATCH {
        label_end -= SWATCH;
        Some(label_end)
    } else {
        None
    };
    RowSpans {
        label: (label_col, label_end.saturating_sub(label_col)),
        swatch: swatch_col,
        tag: (tag_col, tag_cols),
    }
}

struct Look {
    bg: u32,
    fg: u32,
    dim: u32,
    sel_bg: u32,
    sel_fg: u32,
}

fn look(cfg: &Config) -> Look {
    let (sel_fg, sel_bg) = match cfg.colors.selection {
        Some(s) => (s.foreground, s.background),
        None => (cfg.colors.background, cfg.colors.foreground),
    };
    Look {
        bg: cfg.colors.background,
        fg: cfg.colors.foreground,
        dim: cfg.colors.palette[8],
        sel_bg,
        sel_fg,
    }
}

fn footer(mode: Mode) -> &'static str {
    match (mode, mode.parent().is_some()) {
        (Mode::Themes, true) => "Enter: keep   Esc: back   Up/Down: preview",
        (Mode::Styles, true) => "Enter: keep   Esc: back   Applies at the next prompt",
        (_, true) => "Enter: choose   Esc: back   Type to filter",
        (_, false) => "Enter: run   Esc: close   Type to filter",
    }
}

fn prompt(mode: Mode) -> &'static str {
    match mode {
        Mode::Commands => "Command> ",
        Mode::Themes => "Theme> ",
        Mode::Styles => "Style> ",
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    r: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    p: &Palette,
    list: &ThemeList,
    cfg: &Config,
    notes: &[String],
) {
    let (w, h) = win;
    let (cw, ch) = r.cell_size();
    // Ask for one row per match so a short list does not leave a hole.
    let wanted = p.visible(MAX_ROWS).len();
    let Some(l) = layout(win, (cw, ch), notes.len(), wanted) else {
        return;
    };
    let look = look(cfg);
    let rows = p.visible(l.rows);
    let marker = p.marker(l.rows);

    r.fill_area(buf, w, h, (l.x, l.y, l.w, l.h), look.bg);
    r.outline_area(buf, w, h, (l.x, l.y, l.w, l.h), look.fg, 255);

    let inner_w = l.cols * cw;
    let text_x = l.text_x;
    // The last two cell columns hold the marker track and the gap before it,
    // so no label or tag runs under the marker.
    let list_cols = l.cols.saturating_sub(2);

    r.draw_text(
        buf,
        w,
        h,
        text_x,
        l.filter_y,
        inner_w,
        &format!("{}{}_", prompt(p.mode()), p.filter()),
        look.fg,
        look.bg,
    );
    r.fill_area(buf, w, h, (text_x, l.rows_y - 1, inner_w, 1), look.dim);

    let track_w = (cw / 3).max(2);
    let track_x = text_x + (l.cols - 1) * cw + cw.saturating_sub(track_w) / 2;
    if marker.is_some() {
        r.fill_area(
            buf,
            w,
            h,
            (track_x, l.rows_y, track_w, l.rows * ch),
            look.dim,
        );
    }

    for (n, row) in rows.iter().enumerate() {
        let y = l.rows_y + n * ch;
        let (fg, bg) = if row.selected {
            (look.sel_fg, look.sel_bg)
        } else {
            (look.fg, look.bg)
        };
        if row.selected {
            r.fill_area(buf, w, h, (text_x, y, list_cols * cw, ch), bg);
        }

        let spans = row_spans(list_cols, row.tag.chars().count(), row.theme.is_some());

        if let (Some(i), Some(col)) = (row.theme, spans.swatch) {
            for (k, color) in list.swatches[i].iter().enumerate() {
                r.fill_area(
                    buf,
                    w,
                    h,
                    (text_x + (col + k) * cw, y + 1, cw, ch.saturating_sub(2)),
                    *color,
                );
            }
        }

        let (label_col, label_cols) = spans.label;
        let (tag_col, tag_cols) = spans.tag;
        let label_x = text_x + label_col * cw;
        r.draw_text(buf, w, h, label_x, y, label_cols * cw, row.label, fg, bg);
        let tag_x = text_x + tag_col * cw;
        r.draw_text(buf, w, h, tag_x, y, tag_cols * cw, row.tag, fg, bg);
    }

    if let Some(m) = marker {
        let y = l.rows_y + m.row * ch + if m.half == Half::Bottom { ch / 2 } else { 0 };
        // A rectangle, never a half-block glyph: `font=` may point anywhere.
        r.fill_area(buf, w, h, (track_x, y, track_w, (ch / 2).max(1)), look.fg);
    }

    r.fill_area(buf, w, h, (text_x, l.footer_y, inner_w, 1), look.dim);
    r.draw_text(
        buf,
        w,
        h,
        text_x,
        l.footer_y,
        inner_w,
        footer(p.mode()),
        look.dim,
        look.bg,
    );
    for (n, note) in notes.iter().enumerate() {
        r.draw_text(
            buf,
            w,
            h,
            text_x,
            l.footer_y + (n + 1) * ch,
            inner_w,
            note,
            look.fg,
            look.bg,
        );
    }
}

const CONFIRM_COLS: usize = 58;
const SCRIM: u32 = 0x0000_0000;
const SCRIM_ALPHA: u8 = 132;
const BUTTON_PAD: usize = 2;
const RING: usize = 2;

struct BodyRow {
    text: String,
    muted: bool,
}

pub struct ConfirmBox {
    panel: (usize, usize, usize, usize),
    dot: (usize, usize, usize, usize),
    title_x: usize,
    title_y: usize,
    text_x: usize,
    inner_w: usize,
    body_y: usize,
    rows: Vec<BodyRow>,
    check: (usize, usize, usize, usize),
    suppress: (usize, usize, usize, usize),
    cancel: (usize, usize, usize, usize),
    close: (usize, usize, usize, usize),
    cell: (usize, usize),
}

impl ConfirmBox {
    /// `None` for the panel's own surface as well as the dimmed window: only a
    /// control answers.
    pub fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        let inside = |(rx, ry, rw, rh): (usize, usize, usize, usize)| {
            x >= rx as f64 && x < (rx + rw) as f64 && y >= ry as f64 && y < (ry + rh) as f64
        };
        if inside(self.cancel) {
            Some(Hit::Cancel)
        } else if inside(self.close) {
            Some(Hit::Close)
        } else if inside(self.suppress) {
            Some(Hit::Suppress)
        } else {
            None
        }
    }
}

pub fn confirm_box(win: (usize, usize), cell: (usize, usize), q: &Question) -> Option<ConfirmBox> {
    let (w, h) = win;
    let (cw, ch) = cell;
    if cw == 0 || ch == 0 {
        return None;
    }
    let cancel_cells = modal::CANCEL_LABEL.chars().count() + 2 * BUTTON_PAD;
    let close_cells = q.label().chars().count() + 2 * BUTTON_PAD;
    let cols = (w / cw).saturating_sub(4).min(CONFIRM_COLS);
    // One cell between the buttons, or the quiet one reads as part of the other.
    if cols < cancel_cells + close_cells + 1 {
        return None;
    }

    let (pad_x, pad_y) = (2 * cw, ch);
    let btn_h = ch + 2 * (ch / 4).max(2);
    let fixed = 2 * pad_y + 5 * ch + btn_h;
    let room = h.checked_sub(fixed)? / ch;

    let mut rows: Vec<BodyRow> = Vec::new();
    for (i, line) in q.body().iter().enumerate() {
        rows.extend(
            modal::wrap(line, cols)
                .into_iter()
                .map(|text| BodyRow { text, muted: i > 0 }),
        );
    }
    rows.truncate(room);
    if rows.is_empty() {
        return None;
    }

    let inner_w = cols * cw;
    let box_w = inner_w + 2 * pad_x;
    let box_h = fixed + rows.len() * ch;
    let x = w.saturating_sub(box_w) / 2;
    let y = h.saturating_sub(box_h) / 2;
    let text_x = x + pad_x;
    let top = y + pad_y;
    let body_y = top + 2 * ch;
    let check_y = body_y + (rows.len() + 1) * ch;
    let btn_y = check_y + 2 * ch;

    let dot_side = (ch / 3).max(3);
    let check_side = (ch * 2 / 3).max(5);
    let (cancel_w, close_w) = (cancel_cells * cw, close_cells * cw);
    let close_x = text_x + inner_w - close_w;
    let label_cells = (modal::SUPPRESS_LABEL.chars().count() + 2).min(cols);

    Some(ConfirmBox {
        panel: (x, y, box_w, box_h),
        dot: (
            text_x,
            top + ch.saturating_sub(dot_side) / 2,
            dot_side,
            dot_side,
        ),
        title_x: text_x + 2 * cw,
        title_y: top,
        text_x,
        inner_w,
        body_y,
        rows,
        // A floored side is wider than a short cell: the dot and the box are
        // never centred by subtracting more than there is.
        check: (
            text_x,
            check_y + ch.saturating_sub(check_side) / 2,
            check_side,
            check_side,
        ),
        suppress: (text_x, check_y, label_cells * cw, ch),
        cancel: (close_x - cw - cancel_w, btn_y, cancel_w, btn_h),
        close: (close_x, btn_y, close_w, btn_h),
        cell,
    })
}

#[allow(clippy::too_many_arguments)]
fn button(
    r: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    rect: (usize, usize, usize, usize),
    cell: (usize, usize),
    label: &str,
    ink: u32,
    fill: Option<u32>,
    surface: u32,
) {
    let (w, h) = win;
    let (x, y, bw, bh) = rect;
    let (cw, ch) = cell;
    let back = match fill {
        Some(color) => {
            r.fill_area(buf, w, h, rect, color);
            color
        }
        None => {
            r.outline_area(buf, w, h, rect, ink, 255);
            surface
        }
    };
    r.draw_text(
        buf,
        w,
        h,
        x + BUTTON_PAD * cw,
        y + (bh - ch) / 2,
        bw.saturating_sub(2 * BUTTON_PAD * cw),
        label,
        ink,
        back,
    );
}

pub fn confirm(
    r: &mut Renderer,
    buf: &mut [u32],
    win: (usize, usize),
    q: &Question,
    p: &ChromeColors,
) {
    let (w, h) = win;
    // The scrim comes after the fit test: a dimmed window with no panel on it
    // takes the input and shows nothing to answer with.
    let Some(l) = confirm_box(win, r.cell_size(), q) else {
        return;
    };
    r.tint_area(buf, w, h, (0, 0, w, h), SCRIM, SCRIM_ALPHA);
    let (cw, ch) = l.cell;
    let bg = p.background;
    r.fill_area(buf, w, h, l.panel, bg);
    r.outline_area(buf, w, h, l.panel, p.divider, 255);

    // Two rectangles, never a glyph: `font=` may point at a font with no dot.
    let (dx, dy, side, _) = l.dot;
    r.fill_area(buf, w, h, (dx + 1, dy, side - 2, side), p.danger);
    r.fill_area(buf, w, h, (dx, dy + 1, side, side - 2), p.danger);

    r.draw_text(
        buf,
        w,
        h,
        l.title_x,
        l.title_y,
        l.inner_w,
        q.label(),
        p.title,
        bg,
    );
    for (i, row) in l.rows.iter().enumerate() {
        let ink = if row.muted { p.muted } else { p.button_text };
        r.draw_text(
            buf,
            w,
            h,
            l.text_x,
            l.body_y + i * ch,
            l.inner_w,
            &row.text,
            ink,
            bg,
        );
    }

    r.outline_area(buf, w, h, l.check, p.muted, 255);
    if q.suppress() {
        let (bx, by, bside, _) = l.check;
        r.fill_area(buf, w, h, (bx + 2, by + 2, bside - 4, bside - 4), p.accent);
    }
    r.draw_text(
        buf,
        w,
        h,
        l.text_x + 2 * cw,
        l.suppress.1,
        l.inner_w,
        modal::SUPPRESS_LABEL,
        p.button_text,
        bg,
    );

    button(
        r,
        buf,
        win,
        l.cancel,
        l.cell,
        modal::CANCEL_LABEL,
        p.title_active,
        Some(p.row_active),
        bg,
    );
    button(r, buf, win, l.close, l.cell, q.label(), p.danger, None, bg);

    let (rx, ry, rw, rh) = match q.focus() {
        Focus::Cancel => l.cancel,
        Focus::Close => l.close,
        Focus::Suppress => l.suppress,
    };
    r.outline_area(
        buf,
        w,
        h,
        (
            rx.saturating_sub(RING),
            ry.saturating_sub(RING),
            rw + 2 * RING,
            rh + 2 * RING,
        ),
        p.accent,
        255,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_fits_inside_the_window_and_leaves_room_for_every_line() {
        for notes in 0..3 {
            let l = layout((1200, 800), (9, 19), notes, 60).unwrap();
            assert!(l.x + l.w <= 1200, "notes {notes}");
            assert!(l.y + l.h <= 800, "notes {notes}");
            assert!(l.footer_y + (notes + 1) * 19 <= l.y + l.h, "notes {notes}");
            assert_eq!(l.rows_y, l.filter_y + 19);
            assert_eq!(l.footer_y, l.rows_y + l.rows * 19);
        }
    }

    #[test]
    fn a_tiny_window_draws_nothing_rather_than_half_a_palette() {
        assert!(layout((80, 60), (9, 19), 0, 60).is_none());
        assert!(layout((1200, 40), (9, 19), 0, 60).is_none());
        assert!(layout((1200, 800), (0, 0), 0, 60).is_none());
    }

    #[test]
    fn a_short_list_shrinks_the_box_instead_of_leaving_holes() {
        let l = layout((1200, 800), (9, 19), 0, 3).unwrap();
        assert_eq!(l.rows, 3);
    }

    fn every_tag() -> Vec<String> {
        let mut p = Palette::commands(Vec::new(), None, config::ChipStyle::Surface);
        let mut tags: Vec<String> = p.visible(50).iter().map(|r| r.tag.to_string()).collect();
        p.key(crate::palette::Key::Down);
        p.key(crate::palette::Key::Enter);
        assert_eq!(p.mode(), Mode::Styles);
        tags.extend(p.visible(50).iter().map(|r| r.tag.to_string()));
        tags.push("dark".to_string());
        tags.push("light".to_string());
        tags
    }

    /// At the narrowest admitted width the longest tag is wider than the list,
    /// and a right-aligned tag used to take the whole row.
    #[test]
    fn the_narrowest_admitted_box_still_shows_a_label() {
        let cw = 9;
        let narrowest = (1..400usize)
            .map(|cells| cells * cw)
            .find(|&w| layout((w, 800), (cw, 19), 0, 60).is_some())
            .expect("no width is admitted");
        for extra in 0..2 {
            let l = layout((narrowest + extra * cw, 800), (cw, 19), 0, 60).unwrap();
            let list_cols = l.cols - 2;
            for tag in every_tag() {
                for swatch in [false, true] {
                    let s = row_spans(list_cols, tag.chars().count(), swatch);
                    let (label_col, label_cols) = s.label;
                    let (tag_col, tag_cols) = s.tag;
                    let case = format!("cols {} tag {tag} swatch {swatch}: {s:?}", l.cols);
                    assert!(label_cols >= MIN_LABEL_COLS, "{case}");
                    assert!(label_col + label_cols < tag_col, "{case}");
                    assert!(tag_col + tag_cols <= list_cols, "{case}");
                    if let Some(col) = s.swatch {
                        assert!(col >= label_col + label_cols, "{case}");
                        assert!(col + SWATCH < tag_col, "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_wide_box_shows_every_tag_whole_and_every_swatch() {
        let l = layout((1200, 800), (9, 19), 0, 60).unwrap();
        for tag in every_tag() {
            let s = row_spans(l.cols - 2, tag.chars().count(), true);
            assert_eq!(s.tag.1, tag.chars().count(), "{tag}");
            assert!(s.swatch.is_some(), "{tag}");
        }
    }

    #[test]
    fn every_string_the_palette_draws_is_ascii() {
        for mode in MODES {
            assert!(footer(mode).is_ascii());
            assert!(prompt(mode).is_ascii());
        }
    }

    const MODES: [Mode; 3] = [Mode::Commands, Mode::Themes, Mode::Styles];

    #[test]
    fn a_sub_list_offers_the_way_back_and_the_root_offers_the_way_out() {
        for mode in MODES {
            let hint = footer(mode);
            if mode.parent().is_some() {
                assert!(hint.contains("Esc: back"), "{mode:?}: {hint}");
            } else {
                assert!(hint.contains("Esc: close"), "{mode:?}: {hint}");
            }
        }
        assert!(footer(Mode::Styles).contains("next prompt"));
    }

    #[test]
    fn every_mode_has_its_own_prompt() {
        let mut seen: Vec<&str> = MODES.iter().map(|m| prompt(*m)).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), MODES.len());
    }

    #[test]
    fn the_catalogue_holds_every_bundled_theme_with_a_swatch() {
        // Problems are not asserted away: a broken theme in the user's own
        // directory must not fail the suite.
        let (list, _) = ThemeList::build();
        assert!(list.entries.len() >= config::bundled_names().len());
        assert_eq!(list.entries.len(), list.swatches.len());
        assert_eq!(list.entries.len(), list.layers.len());
        let at = |name: &str| list.entries.iter().position(|e| e.name == name).unwrap();
        let i = at("gruvbox-light");
        assert_eq!(list.entries[i].variant, Variant::Light);
        let mocha = at("catppuccin-mocha");
        assert_eq!(list.swatches[mocha][0], 0x001e_1e2e);
        assert_eq!(list.swatches[mocha][1], 0x00cd_d6f4);
    }

    fn renderer() -> Option<Renderer> {
        let bytes = std::fs::read(r"C:\Windows\Fonts\CascadiaMono.ttf").ok()?;
        Renderer::new(&bytes, 16.0, &config::default_palette()).ok()
    }

    #[test]
    fn drawing_paints_inside_the_box_and_never_panics() {
        let Some(mut r) = renderer() else {
            return;
        };
        let (list, _) = ThemeList::build();
        let cfg = Config::default();
        let (w, h) = (1200usize, 800usize);

        for win in [(w, h), (300, 240), (80, 60), (1, 1)] {
            let mut buf = vec![0u32; win.0 * win.1];
            let mut p = Palette::commands(list.entries.clone(), Some("nord"), cfg.prompt_style);
            draw(&mut r, &mut buf, win, &p, &list, &cfg, &[]);
            p.key(crate::palette::Key::Enter);
            for _ in 0..90 {
                p.key(crate::palette::Key::Down);
            }
            draw(
                &mut r,
                &mut buf,
                win,
                &p,
                &list,
                &cfg,
                &["a note".to_string()],
            );
            if win == (w, h) {
                let l = layout(win, r.cell_size(), 1, MAX_ROWS).unwrap();
                let inside = buf[(l.y + l.h / 2) * win.0 + l.x + l.w / 2];
                assert_ne!(inside, 0, "the box was not painted");
                assert_eq!(buf[0], 0, "painted outside the box");
            }
        }
    }

    #[test]
    #[ignore]
    fn dump_the_palette() {
        let mut r = renderer().expect("font");
        let (list, _) = ThemeList::build();
        let (w, h) = (1000usize, 620usize);
        let mut buf = vec![0u32; w * h];
        let mut p = Palette::commands(
            list.entries.clone(),
            Some("nord"),
            config::ChipStyle::Surface,
        );
        p.key(crate::palette::Key::Enter);
        let i = list
            .entries
            .iter()
            .position(|e| e.name == "nord")
            .unwrap_or(0);
        let cfg = config_file::compose(&Partial::default(), list.layers[i].clone(), &|_| None);
        r.set_colors(cfg.colors.foreground, cfg.colors.background);
        r.set_palette(&cfg.colors.palette);
        r.clear(&mut buf);
        let notes = config_file::Pins {
            theme_file: true,
            style_file: true,
            env_fg: true,
            env_bg: true,
        }
        .notes();
        draw(&mut r, &mut buf, (w, h), &p, &list, &cfg, &notes);

        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for px in &buf {
            out.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, *px as u8]);
        }
        let path = std::env::temp_dir().join("foothy-palette.ppm");
        std::fs::write(&path, out).unwrap();
        println!("wrote {}", path.display());
    }

    #[test]
    fn the_catalogue_keeps_the_filtered_theme_layer() {
        let (list, _) = ThemeList::build();
        for layer in &list.layers {
            assert_eq!(layer.settings.font_size, None);
            assert_eq!(layer.settings.theme, None);
        }
    }
    const CELL: (usize, usize) = (9, 19);

    fn running(command: &str, secs: u64) -> modal::Running {
        modal::Running {
            command: Some(command.to_string()),
            elapsed: Some(std::time::Duration::from_secs(secs)),
        }
    }

    fn question(target: modal::Target) -> Question {
        modal::Question::new(target, "foot-terminal", 1, vec![running("cargo", 134)])
            .expect("a question")
    }

    fn ring(r: (usize, usize, usize, usize)) -> (usize, usize, usize, usize) {
        (r.0 - RING, r.1 - RING, r.2 + 2 * RING, r.3 + 2 * RING)
    }

    #[test]
    fn the_panel_fits_the_window_and_holds_every_control() {
        for win in [(1200, 800), (640, 480), (420, 300)] {
            for target in [modal::Target::Tab(1), modal::Target::Window] {
                let q = question(target);
                let l = confirm_box(win, CELL, &q).expect("a panel");
                let (px, py, pw, ph) = l.panel;
                let case = format!("{win:?} {:?}", q.label());
                assert!(px + pw <= win.0 && py + ph <= win.1, "{case}");
                for (what, r) in [
                    ("dot", l.dot),
                    ("check", l.check),
                    ("suppress", l.suppress),
                    ("cancel", l.cancel),
                    ("close", l.close),
                ] {
                    assert!(r.0 >= px && r.0 + r.2 <= px + pw, "{what} across: {case}");
                    assert!(r.1 >= py && r.1 + r.3 <= py + ph, "{what} down: {case}");
                }
                assert!(l.cancel.0 + l.cancel.2 < l.close.0, "{case}");
                assert_eq!(l.cancel.1, l.close.1, "{case}");
                let body_end = l.body_y + l.rows.len() * CELL.1;
                assert!(
                    body_end <= l.suppress.1,
                    "the body runs into the box: {case}"
                );
                assert!(
                    l.suppress.1 + CELL.1 <= l.cancel.1,
                    "the box runs into the buttons: {case}"
                );
                assert!(l.title_y + CELL.1 <= l.body_y, "{case}");
            }
        }
    }

    #[test]
    fn only_a_control_takes_a_click() {
        let q = question(modal::Target::Tab(1));
        let l = confirm_box((1200, 800), CELL, &q).expect("a panel");
        let mid =
            |r: (usize, usize, usize, usize)| ((r.0 + r.2 / 2) as f64, (r.1 + r.3 / 2) as f64);
        for (want, r) in [
            (Hit::Cancel, l.cancel),
            (Hit::Close, l.close),
            (Hit::Suppress, l.suppress),
        ] {
            let (x, y) = mid(r);
            assert_eq!(l.hit(x, y), Some(want), "{want:?}");
        }
        let (_, button_y) = mid(l.cancel);
        assert_eq!(
            l.hit((l.cancel.0 + l.cancel.2) as f64 + 1.0, button_y),
            None,
            "the gap between the buttons"
        );
        let (dot_x, dot_y) = mid(l.dot);
        assert_eq!(l.hit(dot_x, dot_y), None, "the title row");
        assert_eq!(l.hit(0.0, 0.0), None, "the dimmed window");
        assert_eq!(
            l.hit((l.panel.0 + l.panel.2 - 1) as f64, button_y),
            None,
            "the padding past the last button"
        );
        assert_eq!(
            l.hit(mid(l.suppress).0, (l.suppress.1 + CELL.1) as f64),
            None,
            "the row below the box"
        );
    }

    #[test]
    fn a_cell_shorter_than_the_checkbox_lays_out_instead_of_underflowing() {
        for target in [modal::Target::Tab(1), modal::Target::Window] {
            let q = question(target);
            for ch in 1..8 {
                let l = confirm_box((1200, 800), (9, ch), &q).expect("a panel");
                let (px, py, pw, ph) = l.panel;
                assert!(px + pw <= 1200 && py + ph <= 800, "cell height {ch}");
                for (what, r) in [
                    ("dot", l.dot),
                    ("check", l.check),
                    ("suppress", l.suppress),
                    ("cancel", l.cancel),
                    ("close", l.close),
                ] {
                    assert!(r.1 >= py, "{what} above the panel: cell height {ch}");
                    assert!(
                        r.1 + r.3 <= py + ph,
                        "{what} below the panel: cell height {ch}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_window_with_no_room_draws_no_panel() {
        let q = question(modal::Target::Window);
        assert!(confirm_box((200, 800), CELL, &q).is_none(), "too narrow");
        assert!(confirm_box((1200, 100), CELL, &q).is_none(), "too short");
        assert!(confirm_box((1200, 800), (0, 0), &q).is_none());
    }

    #[test]
    fn the_body_wraps_to_the_panel_and_the_names_are_quieter() {
        let q = modal::Question::new(
            modal::Target::Tab(1),
            "foot-terminal",
            1,
            vec![running("cargo", 10), running("npm", 20)],
        )
        .expect("a question");
        let l = confirm_box((520, 800), CELL, &q).expect("a panel");
        assert!(
            l.rows.len() > 3,
            "the sentence did not wrap: {:?}",
            l.rows.len()
        );
        for row in &l.rows {
            assert!(
                row.text.chars().count() * CELL.0 <= l.inner_w,
                "{:?} is wider than the panel",
                row.text
            );
        }
        let quiet: Vec<&str> = l
            .rows
            .iter()
            .filter(|r| r.muted)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(quiet, ["cargo", "npm"]);
    }

    #[test]
    fn a_short_window_drops_trailing_lines_instead_of_overflowing() {
        let many: Vec<modal::Running> = (0..9).map(|i| running(&format!("cmd{i}"), 5)).collect();
        let q = modal::Question::new(modal::Target::Window, "", 3, many).expect("a question");
        let tall = confirm_box((1200, 800), CELL, &q).expect("a panel");
        let short = confirm_box((1200, 300), CELL, &q).expect("a panel");
        assert!(
            short.rows.len() < tall.rows.len(),
            "{} of {}",
            short.rows.len(),
            tall.rows.len()
        );
        assert!(short.panel.1 + short.panel.3 <= 300);
    }

    #[test]
    fn the_panel_paints_each_role_where_it_belongs() {
        let Some(mut r) = renderer() else {
            return;
        };
        let p = crate::frame::TEST_CHROME;
        let (w, h) = (1200usize, 800usize);
        let count = |buf: &[u32], area: (usize, usize, usize, usize), want: u32| {
            let (x, y, aw, ah) = area;
            (y..y + ah)
                .flat_map(|row| (x..x + aw).map(move |col| (col, row)))
                .filter(|(col, row)| buf[row * w + col] == want)
                .count()
        };

        let q = question(modal::Target::Tab(1));
        let mut buf = vec![0u32; w * h];
        confirm(&mut r, &mut buf, (w, h), &q, &p);
        let l = confirm_box((w, h), r.cell_size(), &q).expect("a panel");
        assert_eq!(
            buf[(l.panel.1 + 1) * w + l.panel.0 + 1],
            p.background,
            "the panel surface"
        );
        assert!(count(&buf, l.dot, p.danger) > 0, "the dot");
        assert!(count(&buf, l.close, p.danger) > 0, "the quiet button");
        assert_eq!(count(&buf, l.close, p.row_active), 0, "it is never filled");
        assert!(count(&buf, l.cancel, p.row_active) > 0, "Cancel is filled");
        assert!(count(&buf, l.cancel, p.title_active) > 0, "its label");
        assert!(
            count(&buf, ring(l.cancel), p.accent) > 0,
            "the ring starts on Cancel"
        );
        assert_eq!(count(&buf, ring(l.close), p.accent), 0);
        assert_eq!(count(&buf, l.check, p.accent), 0, "the box is not ticked");

        let mut c = modal::Confirm::default();
        c.ask(question(modal::Target::Tab(1)));
        c.click(Some(Hit::Suppress));
        c.key(modal::Key::BackTab);
        let ticked = c.pending().expect("still open");
        assert_eq!(ticked.focus(), Focus::Close);
        let mut buf = vec![0u32; w * h];
        confirm(&mut r, &mut buf, (w, h), ticked, &p);
        assert!(count(&buf, l.check, p.accent) > 0, "the box is ticked");
        assert!(
            count(&buf, ring(l.close), p.accent) > 0,
            "the ring followed the focus"
        );
        assert_eq!(count(&buf, ring(l.cancel), p.accent), 0);
    }

    #[test]
    fn the_window_is_dimmed_only_where_a_panel_fits() {
        let Some(mut r) = renderer() else {
            return;
        };
        let p = crate::frame::TEST_CHROME;
        let q = question(modal::Target::Window);
        let mut fitted = 0;
        let mut missed = 0;
        for win in [(1200, 800), (600, 400), (300, 200), (80, 60), (1, 1)] {
            let blank = vec![0x00ff_ffffu32; win.0 * win.1];
            let mut buf = blank.clone();
            confirm(&mut r, &mut buf, win, &q, &p);
            if confirm_box(win, r.cell_size(), &q).is_some() {
                fitted += 1;
                assert_ne!(buf[0], 0x00ff_ffff, "{win:?} was not dimmed");
            } else {
                missed += 1;
                assert!(buf == blank, "{win:?} was dimmed with no panel on it");
            }
        }
        assert!(fitted > 0 && missed > 0, "both cases must be covered");
    }
}
