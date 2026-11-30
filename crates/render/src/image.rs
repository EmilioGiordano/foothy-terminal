//! Straight-alpha RGBA8 handed in from outside, scaled and composited.

use super::blend;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u8>,
}

impl Rgba {
    pub fn new(w: usize, h: usize, pixels: Vec<u8>) -> Option<Self> {
        if w == 0 || h == 0 || pixels.len() != w * h * 4 {
            return None;
        }
        Some(Self { w, h, pixels })
    }

    /// Aspect kept, centred later by `draw`. Never enlarged: a logo smaller
    /// than the box stays pixel-exact instead of being smeared up to it.
    pub fn fitted(&self, box_w: usize, box_h: usize) -> Option<Self> {
        if box_w == 0 || box_h == 0 {
            return None;
        }
        let scale = (box_w as f32 / self.w as f32)
            .min(box_h as f32 / self.h as f32)
            .min(1.0);
        let w = ((self.w as f32 * scale).round() as usize).clamp(1, box_w);
        let h = ((self.h as f32 * scale).round() as usize).clamp(1, box_h);
        if (w, h) == (self.w, self.h) {
            return Some(self.clone());
        }
        Some(Self {
            w,
            h,
            pixels: resample(self, w, h),
        })
    }

    fn at(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.w + x) * 4;
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }
}

/// Box filter over the source rectangle each destination pixel covers, with
/// the colour weighted by alpha: averaging straight RGBA drags the colour of
/// transparent pixels into the edge of a logo.
fn resample(src: &Rgba, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = vec![0u8; dw * dh * 4];
    let (fx, fy) = (src.w as f32 / dw as f32, src.h as f32 / dh as f32);
    for dy in 0..dh {
        let (y0, y1) = (dy as f32 * fy, (dy + 1) as f32 * fy);
        for dx in 0..dw {
            let (x0, x1) = (dx as f32 * fx, (dx + 1) as f32 * fx);
            let mut sum = [0.0f32; 3];
            let (mut alpha, mut total) = (0.0f32, 0.0f32);
            for sy in span(y0, y1, src.h) {
                let wy = overlap(y0, y1, sy);
                for sx in span(x0, x1, src.w) {
                    let weight = wy * overlap(x0, x1, sx);
                    let p = src.at(sx, sy);
                    let a = p[3] as f32;
                    for (acc, c) in sum.iter_mut().zip(&p[..3]) {
                        *acc += weight * *c as f32 * a;
                    }
                    alpha += weight * a;
                    total += weight;
                }
            }
            let i = (dy * dw + dx) * 4;
            if total <= 0.0 || alpha <= 0.0 {
                continue;
            }
            for (slot, acc) in out[i..i + 3].iter_mut().zip(&sum) {
                *slot = (acc / alpha).round().clamp(0.0, 255.0) as u8;
            }
            out[i + 3] = (alpha / total).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn span(lo: f32, hi: f32, limit: usize) -> std::ops::Range<usize> {
    let first = (lo.floor().max(0.0) as usize).min(limit - 1);
    let last = ((hi.ceil().max(1.0) as usize).max(first + 1)).min(limit);
    first..last
}

fn overlap(lo: f32, hi: f32, cell: usize) -> f32 {
    (hi.min(cell as f32 + 1.0) - lo.max(cell as f32)).max(0.0)
}

/// Centred in `area` and clipped to it. `bg` is what the alpha blends against,
/// so the caller must pass the colour already under the box.
pub fn draw(
    buf: &mut [u32],
    width: usize,
    height: usize,
    area: (usize, usize, usize, usize),
    img: &Rgba,
    bg: u32,
) {
    let (ax, ay, aw, ah) = area;
    let (w, h) = (img.w.min(aw), img.h.min(ah));
    let x0 = ax + (aw - w) / 2;
    let y0 = ay + (ah - h) / 2;
    for y in 0..h.min(height.saturating_sub(y0)) {
        for x in 0..w.min(width.saturating_sub(x0)) {
            let p = img.at(x, y);
            if p[3] == 0 {
                continue;
            }
            let rgb = ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | p[2] as u32;
            buf[(y0 + y) * width + x0 + x] = blend(bg, rgb, p[3]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BG: u32 = 0x0010_2030;

    fn solid(w: usize, h: usize, p: [u8; 4]) -> Rgba {
        Rgba::new(w, h, p.repeat(w * h)).expect("an image")
    }

    #[test]
    fn a_buffer_that_does_not_match_the_size_is_refused() {
        assert!(Rgba::new(2, 2, vec![0; 16]).is_some());
        assert!(Rgba::new(2, 2, vec![0; 15]).is_none());
        assert!(Rgba::new(2, 2, vec![0; 17]).is_none());
        assert!(Rgba::new(0, 2, Vec::new()).is_none());
        assert!(Rgba::new(2, 0, Vec::new()).is_none());
    }

    #[test]
    fn fitting_keeps_the_aspect_and_never_enlarges() {
        let wide = solid(100, 50, [255, 255, 255, 255]);
        let small = wide.fitted(20, 20).expect("a fit");
        assert_eq!((small.w, small.h), (20, 10));
        assert_eq!(small.pixels.len(), 20 * 10 * 4);

        let tall = solid(50, 100, [255, 255, 255, 255]);
        assert_eq!(tall.fitted(20, 20).expect("a fit").w, 10);

        let tiny = solid(5, 5, [1, 2, 3, 4]);
        let kept = tiny.fitted(20, 18).expect("a fit");
        assert_eq!((kept.w, kept.h), (5, 5), "an upscale would blur it");
        assert_eq!(kept.pixels, tiny.pixels);

        assert!(tiny.fitted(0, 18).is_none());
        assert!(tiny.fitted(20, 0).is_none());
        let sliver = solid(100, 1, [9, 9, 9, 255]).fitted(4, 4).expect("a fit");
        assert_eq!(
            (sliver.w, sliver.h),
            (4, 1),
            "a round to zero is clamped up"
        );
    }

    #[test]
    fn scaling_down_averages_the_pixels_it_covers() {
        let mut src = solid(2, 2, [0, 0, 0, 255]);
        src.pixels[0..4].copy_from_slice(&[255, 255, 255, 255]);
        src.pixels[4..8].copy_from_slice(&[255, 255, 255, 255]);
        let one = src.fitted(1, 1).expect("a fit");
        assert_eq!((one.w, one.h), (1, 1));
        assert_eq!(one.pixels[3], 255);
        for c in &one.pixels[..3] {
            assert!(
                (127..=128).contains(c),
                "two white and two black average to grey, not {c}"
            );
        }
    }

    #[test]
    fn a_transparent_pixel_lends_its_alpha_but_not_its_colour() {
        let src = Rgba::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 0]).expect("an image");
        let one = src.fitted(1, 1).expect("a fit");
        assert_eq!(one.pixels[3], 128, "half of the box is transparent");
        assert_eq!(
            &one.pixels[..3],
            [255, 0, 0],
            "blue at alpha 0 must not tint the red"
        );
    }

    #[test]
    fn drawing_composites_the_alpha_over_the_colour_it_was_given() {
        let (w, h) = (8, 4);
        let mut buf = vec![BG; w * h];
        let img = solid(2, 2, [255, 255, 255, 128]);
        draw(&mut buf, w, h, (0, 0, 2, 2), &img, BG);
        let got = buf[0];
        assert_ne!(got, BG, "half-opaque white over the background is lighter");
        assert_ne!(got, 0x00ff_ffff, "it is not opaque either");
        for shift in [16, 8, 0] {
            let under = (BG >> shift) & 0xff;
            let mixed = (got >> shift) & 0xff;
            assert!(mixed > under && mixed < 0xff, "channel {shift}: {mixed:#x}");
        }
        assert_eq!(buf[2], BG, "nothing past the image");
        assert_eq!(buf[w * 2], BG, "nothing below it");
    }

    #[test]
    fn a_fully_transparent_pixel_leaves_what_was_under_it() {
        let (w, h) = (4, 2);
        let mut buf = vec![BG; w * h];
        draw(&mut buf, w, h, (0, 0, 2, 2), &solid(2, 2, [9, 9, 9, 0]), BG);
        assert!(buf.iter().all(|p| *p == BG));
    }

    #[test]
    fn the_image_is_centred_in_a_box_bigger_than_it_is() {
        let (w, h) = (16, 16);
        let mut buf = vec![BG; w * h];
        let img = solid(2, 2, [255, 255, 255, 255]);
        draw(&mut buf, w, h, (0, 0, 8, 8), &img, BG);
        let lit: Vec<usize> = (0..w * h).filter(|i| buf[*i] != BG).collect();
        assert_eq!(lit, [3 * w + 3, 3 * w + 4, 4 * w + 3, 4 * w + 4]);
    }

    #[test]
    fn an_image_past_the_edge_is_clipped_rather_than_wrapped() {
        let (w, h) = (6, 6);
        let mut buf = vec![BG; w * h];
        let img = solid(4, 4, [255, 255, 255, 255]);
        draw(&mut buf, w, h, (4, 4, 4, 4), &img, BG);
        for y in 0..h {
            for x in 0..w {
                let inside = x >= 4 && y >= 4;
                assert_eq!(buf[y * w + x] != BG, inside, "at {x},{y}");
            }
        }
    }

    #[test]
    fn an_image_bigger_than_its_box_is_cut_to_it() {
        let (w, h) = (8, 8);
        let mut buf = vec![BG; w * h];
        let img = solid(6, 6, [255, 255, 255, 255]);
        draw(&mut buf, w, h, (0, 0, 2, 2), &img, BG);
        assert_eq!(buf.iter().filter(|p| **p != BG).count(), 4);
    }
}
