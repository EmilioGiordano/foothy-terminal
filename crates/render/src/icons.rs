//! Line-art masks for the tab icons, synthesised per size.
//!
//! The font carries none of these, so they are stroked here the way
//! `builtin` stroked the chip's glyphs and handed to the caller as coverage.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mask {
    Claude,
    Command,
    Repo,
    Home,
    Folder,
    /// The dashed box an agent's monogram sits in until its logo is loaded.
    Agent,
}

/// Side of the grid the shapes are drawn on, in design units.
const GRID: f32 = 16.0;
const STROKE: f32 = 1.4;
const CLAUDE_STROKE: f32 = 1.9;
const SUB: usize = 4;

/// Coverage the size of `w` by `h`, the shape centred in the square that fits.
pub fn coverage(mask: Mask, w: usize, h: usize) -> Option<Vec<u8>> {
    if w == 0 || h == 0 {
        return None;
    }
    // The dashed box frames the monogram, so it takes the whole rectangle;
    // every other shape is square or it comes out sheared.
    let (sx, sy) = if mask == Mask::Agent {
        (w as f32 / GRID, h as f32 / GRID)
    } else {
        let s = w.min(h) as f32 / GRID;
        (s, s)
    };
    let (ox, oy) = ((w as f32 - sx * GRID) / 2.0, (h as f32 - sy * GRID) / 2.0);
    let step = 1.0 / SUB as f32;
    let mut out = vec![0u8; w * h];
    for py in 0..h {
        for px in 0..w {
            let mut hits = 0;
            for sub_y in 0..SUB {
                for sub_x in 0..SUB {
                    let x = (px as f32 + (sub_x as f32 + 0.5) * step - ox) / sx;
                    let y = (py as f32 + (sub_y as f32 + 0.5) * step - oy) / sy;
                    if inside(mask, x, y) {
                        hits += 1;
                    }
                }
            }
            out[py * w + px] = ((hits * 255) / (SUB * SUB)) as u8;
        }
    }
    Some(out)
}

fn inside(mask: Mask, x: f32, y: f32) -> bool {
    match mask {
        Mask::Claude => claude(x, y),
        Mask::Command => command(x, y),
        Mask::Repo => repo(x, y),
        Mask::Home => home(x, y),
        Mask::Folder => folder(x, y),
        Mask::Agent => agent(x, y),
    }
}

/// Eight spokes from the centre, four on the axes and four between them.
fn claude(x: f32, y: f32) -> bool {
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::FRAC_PI_4;
        let reach = if i % 2 == 0 { 6.0 } else { 4.7 };
        let (dx, dy) = (angle.cos() * reach, angle.sin() * reach);
        if segment(x, y, 8.0, 8.0, 8.0 + dx, 8.0 + dy, CLAUDE_STROKE) {
            return true;
        }
    }
    false
}

fn command(x: f32, y: f32) -> bool {
    box_outline(x, y, 1.6, 3.2, 14.4, 12.8, 2.2, false)
        || path(x, y, &[(4.8, 6.3), (7.4, 8.0), (4.8, 9.7)])
        || segment(x, y, 8.8, 9.7, 11.6, 9.7, STROKE)
}

fn repo(x: f32, y: f32) -> bool {
    let nodes = [(5.0, 4.0), (5.0, 12.0), (11.4, 4.0)];
    if nodes.iter().any(|(cx, cy)| ring(x, y, *cx, *cy, 1.9)) {
        return true;
    }
    if segment(x, y, 5.0, 5.9, 5.0, 10.1, STROKE) {
        return true;
    }
    // The limb leaves the spine and curves up to the third node.
    bezier(x, y, (5.0, 8.8), (9.6, 8.8), (11.4, 5.9))
}

fn home(x: f32, y: f32) -> bool {
    path(x, y, &[(2.2, 8.6), (8.0, 3.2), (13.8, 8.6)])
        || segment(x, y, 4.2, 7.4, 4.2, 13.4, STROKE)
        || segment(x, y, 11.8, 7.4, 11.8, 13.4, STROKE)
        || segment(x, y, 4.2, 13.4, 11.8, 13.4, STROKE)
}

fn folder(x: f32, y: f32) -> bool {
    path(
        x,
        y,
        &[
            (1.8, 12.8),
            (1.8, 4.2),
            (6.0, 4.2),
            (7.4, 6.2),
            (14.2, 6.2),
            (14.2, 12.8),
            (1.8, 12.8),
        ],
    )
}

fn agent(x: f32, y: f32) -> bool {
    box_outline(x, y, 0.8, 0.8, 15.2, 15.2, 3.0, true)
}

const DASH: f32 = 1.5;
const DASH_PERIOD: f32 = 2.6;

fn dashed(v: f32) -> bool {
    v.rem_euclid(DASH_PERIOD) < DASH
}

#[allow(clippy::too_many_arguments)]
fn box_outline(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, dash: bool) -> bool {
    let straight = |along: f32| !dash || dashed(along);
    if straight(x)
        && (segment(x, y, x0 + r, y0, x1 - r, y0, STROKE)
            || segment(x, y, x0 + r, y1, x1 - r, y1, STROKE))
    {
        return true;
    }
    if straight(y)
        && (segment(x, y, x0, y0 + r, x0, y1 - r, STROKE)
            || segment(x, y, x1, y0 + r, x1, y1 - r, STROKE))
    {
        return true;
    }
    for (cx, cy) in [
        (x0 + r, y0 + r),
        (x1 - r, y0 + r),
        (x0 + r, y1 - r),
        (x1 - r, y1 - r),
    ] {
        let corner = (x <= x0 + r || x >= x1 - r) && (y <= y0 + r || y >= y1 - r);
        let quadrant = (x - cx).abs() <= r + STROKE && (y - cy).abs() <= r + STROKE;
        if corner && quadrant && ring(x, y, cx, cy, r) {
            return true;
        }
    }
    false
}

fn path(x: f32, y: f32, points: &[(f32, f32)]) -> bool {
    points
        .windows(2)
        .any(|p| segment(x, y, p[0].0, p[0].1, p[1].0, p[1].1, STROKE))
}

/// A quadratic curve, sampled finely enough that the strokes overlap.
fn bezier(x: f32, y: f32, a: (f32, f32), c: (f32, f32), b: (f32, f32)) -> bool {
    const STEPS: usize = 8;
    let at = |t: f32| {
        let u = 1.0 - t;
        (
            u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0,
            u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1,
        )
    };
    (0..STEPS).any(|i| {
        let (x0, y0) = at(i as f32 / STEPS as f32);
        let (x1, y1) = at((i + 1) as f32 / STEPS as f32);
        segment(x, y, x0, y0, x1, y1, STROKE)
    })
}

fn ring(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> bool {
    let d = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
    (d - r).abs() <= STROKE / 2.0
}

/// Distance from a point to a segment, against half the stroke: the ends come
/// out round, which is what the board draws.
fn segment(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32) -> bool {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((x - x0) * dx + (y - y0) * dy) / len2).clamp(0.0, 1.0)
    };
    let (nx, ny) = (x0 + dx * t, y0 + dy * t);
    let (ex, ey) = (x - nx, y - ny);
    ex * ex + ey * ey <= (thickness / 2.0) * (thickness / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Mask; 6] = [
        Mask::Claude,
        Mask::Command,
        Mask::Repo,
        Mask::Home,
        Mask::Folder,
        Mask::Agent,
    ];

    const W: usize = 20;
    const H: usize = 19;

    fn cov(mask: Mask) -> Vec<u8> {
        coverage(mask, W, H).expect("a mask")
    }

    #[test]
    fn a_mask_is_exactly_the_rectangle_it_was_asked_for() {
        for mask in ALL {
            assert_eq!(cov(mask).len(), W * H, "{mask:?}");
        }
        assert_eq!(coverage(Mask::Home, 0, 19), None);
        assert_eq!(coverage(Mask::Home, 20, 0), None);
    }

    #[test]
    fn every_mask_draws_line_art_rather_than_nothing_or_a_blob() {
        for mask in ALL {
            let inked = cov(mask).iter().filter(|a| **a > 128).count();
            assert!(inked > 16, "{mask:?} drew almost nothing ({inked} px)");
            assert!(inked < W * H / 2, "{mask:?} is a blob ({inked} px)");
        }
    }

    #[test]
    fn no_two_masks_look_the_same() {
        for (i, mask) in ALL.iter().enumerate() {
            for other in ALL.iter().skip(i + 1) {
                assert_ne!(cov(*mask), cov(*other), "{mask:?} and {other:?}");
            }
        }
    }

    #[test]
    fn a_square_mask_keeps_a_margin_and_stays_inside_its_square() {
        // They sit beside text, so ink on the edge would run into it.
        let side = W.min(H);
        let inset = (W - side) / 2;
        for mask in ALL {
            if mask == Mask::Agent {
                continue;
            }
            let c = cov(mask);
            let lit = |x: usize, y: usize| c[y * W + x] > 0;
            for x in 0..W {
                assert!(!lit(x, 0), "{mask:?} inks the top row");
                assert!(!lit(x, H - 1), "{mask:?} inks the bottom row");
            }
            for y in 0..H {
                assert!(!lit(0, y) && !lit(W - 1, y), "{mask:?} inks a side");
                for x in 0..inset {
                    assert!(!lit(x, y), "{mask:?} spills left of its square");
                    assert!(!lit(W - 1 - x, y), "{mask:?} spills right of it");
                }
            }
        }
    }

    #[test]
    fn the_agent_box_is_dashed_on_all_four_sides() {
        let c = cov(Mask::Agent);
        let lit = |x: usize, y: usize| c[y * W + x] > 0;
        let gaps = |run: Vec<bool>| run.windows(2).filter(|w| w[0] && !w[1]).count();
        let top: Vec<bool> = (0..W).map(|x| (0..3).any(|y| lit(x, y))).collect();
        let bottom: Vec<bool> = (0..W).map(|x| (H - 3..H).any(|y| lit(x, y))).collect();
        let left: Vec<bool> = (0..H).map(|y| (0..3).any(|x| lit(x, y))).collect();
        let right: Vec<bool> = (0..H).map(|y| (W - 3..W).any(|x| lit(x, y))).collect();
        for (side, run) in [
            ("top", top),
            ("bottom", bottom),
            ("left", left),
            ("right", right),
        ] {
            assert!(run.iter().any(|on| *on), "{side} is missing");
            assert!(gaps(run) >= 2, "{side} is not dashed");
        }
    }

    #[test]
    fn the_claude_mark_reaches_out_in_eight_directions() {
        // Fewer spokes still looks like a star at 16 px; counting the ink on a
        // ring around the centre is what tells them apart.
        let c = coverage(Mask::Claude, 32, 32).expect("a mask");
        let lit = |x: usize, y: usize| c[y * 32 + x] > 64;
        let r = 10.0;
        let on: Vec<bool> = (0..72)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 72.0;
                let x = (16.0 + r * a.cos()) as usize;
                let y = (16.0 + r * a.sin()) as usize;
                lit(x.min(31), y.min(31))
            })
            .collect();
        let runs = (0..on.len())
            .filter(|i| on[*i] && !on[(*i + on.len() - 1) % on.len()])
            .count();
        assert_eq!(runs, 8, "{on:?}");
    }

    #[test]
    fn a_tiny_or_a_lopsided_box_still_produces_something_drawable() {
        for mask in ALL {
            assert_eq!(coverage(mask, 4, 6).expect("a mask").len(), 24, "{mask:?}");
            assert_eq!(
                coverage(mask, 40, 9).expect("a mask").len(),
                360,
                "{mask:?}"
            );
        }
    }
}
