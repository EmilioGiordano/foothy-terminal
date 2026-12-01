use crate::{Colors, mix};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ChromeOverrides {
    pub sidebar_background: Option<u32>,
    pub sidebar_text: Option<u32>,
    pub sidebar_muted: Option<u32>,
    pub sidebar_accent: Option<u32>,
    pub sidebar_active: Option<u32>,
    pub header_focused: Option<u32>,
    pub header_idle: Option<u32>,
}

impl ChromeOverrides {
    pub(crate) fn merge(base: Self, over: Self) -> Self {
        Self {
            sidebar_background: over.sidebar_background.or(base.sidebar_background),
            sidebar_text: over.sidebar_text.or(base.sidebar_text),
            sidebar_muted: over.sidebar_muted.or(base.sidebar_muted),
            sidebar_accent: over.sidebar_accent.or(base.sidebar_accent),
            sidebar_active: over.sidebar_active.or(base.sidebar_active),
            header_focused: over.header_focused.or(base.header_focused),
            header_idle: over.header_idle.or(base.header_idle),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ChromeColors {
    pub background: u32,
    pub row_active: u32,
    pub row_hover: u32,
    pub accent: u32,
    pub accent_active: u32,
    pub title_active: u32,
    pub title: u32,
    pub tip_title: u32,
    pub muted: u32,
    pub muted_active: u32,
    pub button_text: u32,
    pub divider: u32,
    pub close_hover: u32,
    pub close_text: u32,
    pub danger: u32,
    pub header_focused: u32,
    pub header_idle: u32,
    pub header_text: u32,
    pub header_text_idle: u32,
}

const TEXT_FLOOR: f64 = 4.5;
const MARK_FLOOR: f64 = 3.0;
const STEPS: u32 = 32;

const SIDEBAR_LIFT: f32 = 0.024;
const ACTIVE_TINT: f32 = 0.185;
const HOVER_TINT: f32 = 0.11;
const DIVIDER_TINT: f32 = 0.28;
const MUTED_FADE: f32 = 0.487;
const BUTTON_FADE: f32 = 0.215;
const CLOSE_FADE: f32 = 0.33;

fn luminance(color: u32) -> f64 {
    let channel = |shift: u32| {
        let v = ((color >> shift) & 0xff) as f64 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

fn worst(ink: u32, on: &[u32]) -> f64 {
    on.iter()
        .map(|bg| contrast(ink, *bg))
        .fold(f64::INFINITY, f64::min)
}

fn chroma(color: u32) -> u32 {
    let (r, g, b) = channels(color);
    r.max(g).max(b) - r.min(g).min(b)
}

fn strongest(inks: &[u32], on: &[u32]) -> u32 {
    let mut best = inks[0];
    for ink in &inks[1..] {
        if worst(*ink, on) > worst(best, on) {
            best = *ink;
        }
    }
    best
}

fn strong(colors: &Colors, on: &[u32]) -> u32 {
    let own = strongest(
        &[colors.foreground, colors.palette[15], colors.palette[0]],
        on,
    );
    if worst(own, on) >= TEXT_FLOOR {
        own
    } else {
        strongest(&[own, 0x0000_0000, 0x00ff_ffff], on)
    }
}

fn readable(ink: u32, on: &[u32], floor: f64, toward: u32) -> u32 {
    if worst(ink, on) >= floor {
        return ink;
    }
    (1..STEPS)
        .map(|k| mix(ink, toward, k as f32 / STEPS as f32))
        .find(|c| worst(*c, on) >= floor)
        // A mid-luminance surface can put the floor out of reach of any ink.
        // Returning `toward` unchecked hid that behind a plausible colour.
        .unwrap_or_else(|| strongest(&[ink, toward, 0x0000_0000, 0x00ff_ffff], on))
}

fn channels(color: u32) -> (u32, u32, u32) {
    ((color >> 16) & 0xff, (color >> 8) & 0xff, color & 0xff)
}

fn bluish(color: u32) -> bool {
    let (r, _, b) = channels(color);
    b > r
}

fn reddish(color: u32) -> bool {
    let (r, g, b) = channels(color);
    r > g && r > b
}

/// A slot is not trusted to hold the hue it is named for: Solarized's bright
/// slots are greys, and paper-color's bright red is a green.
fn hued(candidates: &[u32], is_hue: fn(u32) -> bool, on: &[u32], floor: f64) -> u32 {
    let most = candidates.iter().map(|c| chroma(*c)).max().unwrap_or(0);
    let mut pool = candidates
        .iter()
        .copied()
        .filter(|c| chroma(*c) * 3 >= most && is_hue(*c));
    let first = pool.clone().next().unwrap_or(candidates[0]);
    pool.find(|c| worst(*c, on) >= floor).unwrap_or(first)
}

pub fn chrome_colors(colors: &Colors) -> ChromeColors {
    let o = colors.chrome;
    let p = &colors.palette;

    let background = o
        .sidebar_background
        .unwrap_or_else(|| mix(colors.background, colors.foreground, SIDEBAR_LIFT));
    let tint = o.sidebar_accent.unwrap_or_else(|| {
        hued(
            &[p[12], p[4], p[14], p[6]],
            bluish,
            &[background],
            MARK_FLOOR,
        )
    });
    let row_active = o
        .sidebar_active
        .unwrap_or_else(|| mix(background, tint, ACTIVE_TINT));
    let row_hover = mix(background, tint, HOVER_TINT);
    let rows = [background, row_hover, row_active];
    let resting = [background, row_hover];
    let resting_ink = strong(colors, &resting);
    let active_ink = strong(colors, &[row_active]);
    let tip_ink = strong(colors, &[background]);

    // `sidebar-active` can be set to the far end of the luminance scale from
    // the resting rows, where no one ink reads on both: every role that is
    // painted on a row is derived once per surface.
    let accent = o
        .sidebar_accent
        .unwrap_or_else(|| readable(tint, &resting, MARK_FLOOR, resting_ink));
    let accent_active = o
        .sidebar_accent
        .unwrap_or_else(|| readable(tint, &[row_active], MARK_FLOOR, active_ink));
    let title = o
        .sidebar_text
        .unwrap_or_else(|| readable(colors.foreground, &resting, TEXT_FLOOR, resting_ink));
    let title_active = match o.sidebar_text {
        Some(text) => readable(text, &[row_active], TEXT_FLOOR, active_ink),
        None => active_ink,
    };
    let tip_title = match o.sidebar_text {
        Some(text) => readable(text, &[background], TEXT_FLOOR, tip_ink),
        None => tip_ink,
    };
    let faded = mix(title, background, MUTED_FADE);
    let muted = o
        .sidebar_muted
        .unwrap_or_else(|| readable(faded, &resting, MARK_FLOOR, resting_ink));
    let muted_active = o
        .sidebar_muted
        .unwrap_or_else(|| readable(faded, &[row_active], MARK_FLOOR, active_ink));
    let button_text = readable(
        mix(title, background, BUTTON_FADE),
        &resting,
        TEXT_FLOOR,
        resting_ink,
    );

    let red = hued(&[p[9], p[1]], reddish, &rows, MARK_FLOOR);
    let close_hover = mix(red, background, CLOSE_FADE);
    let danger = readable(
        hued(&[p[9], p[1]], reddish, &[background], TEXT_FLOOR),
        &[background],
        TEXT_FLOOR,
        tip_ink,
    );

    let header_focused = o.header_focused.unwrap_or(row_active);
    let header_idle = o.header_idle.unwrap_or(background);

    ChromeColors {
        background,
        row_active,
        row_hover,
        accent,
        accent_active,
        title_active,
        title,
        tip_title,
        muted,
        muted_active,
        button_text,
        divider: mix(background, tint, DIVIDER_TINT),
        close_hover,
        close_text: strong(colors, &[close_hover]),
        danger,
        header_focused,
        header_idle,
        header_text: readable(
            title,
            &[header_focused],
            TEXT_FLOOR,
            strong(colors, &[header_focused]),
        ),
        header_text_idle: readable(
            muted,
            &[header_idle],
            MARK_FLOOR,
            strong(colors, &[header_idle]),
        ),
    }
}
