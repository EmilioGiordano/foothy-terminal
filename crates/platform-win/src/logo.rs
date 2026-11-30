use std::collections::{BTreeMap, HashMap};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use png::{BitDepth, ColorType, Decoder, Limits, OutputInfo, Transformations};
use render::image::Rgba;

/// A logo is a file the user dropped in a folder, so it may have come from
/// anywhere: every cap is checked against the header before anything is
/// allocated for the pixels.
const MAX_SIDE: u32 = 2048;
const MAX_PIXELS: u64 = 1024 * 1024;
const MAX_FILE: u64 = 8 << 20;
const MAX_DECODE: usize = 24 << 20;
/// Entries, not bytes: two per tab at most, and a tab's logo is 1-4 KiB.
const CACHE: usize = 64;

pub struct Logos {
    dir: Option<PathBuf>,
    mapped: BTreeMap<String, String>,
    cache: HashMap<(String, usize, usize), Option<Rc<Rgba>>>,
}

impl Logos {
    pub fn new(dir: Option<PathBuf>, mapped: BTreeMap<String, String>) -> Self {
        Self {
            dir,
            mapped,
            cache: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub fn none() -> Self {
        Self::new(None, BTreeMap::new())
    }

    /// A miss is cached too: without that, a sidebar of plain commands would
    /// stat the folder once per row per frame.
    pub fn get(&mut self, command: Option<&str>, w: usize, h: usize) -> Option<Rc<Rgba>> {
        if w == 0 || h == 0 {
            return None;
        }
        let name = layout::icon::command_name(command?);
        if name.is_empty() {
            return None;
        }
        let key = (name.to_ascii_lowercase(), w, h);
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }
        if self.cache.len() >= CACHE {
            self.cache.clear();
        }
        let found = self
            .candidates(&key.0)
            .into_iter()
            .find_map(|path| load(&path))
            .and_then(|img| img.fitted(w, h))
            .map(Rc::new);
        self.cache.insert(key, found.clone());
        found
    }

    /// The mapping first, then `<command>.png` in the folder. A mapped value
    /// that is not absolute joins the folder rather than the process's current
    /// directory, which a user never set.
    fn candidates(&self, name: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(value) = self.mapped.get(name) {
            let value = Path::new(value);
            if value.is_absolute() {
                out.push(value.to_path_buf());
            } else if let Some(dir) = &self.dir {
                out.push(dir.join(value));
            }
        }
        if let Some(dir) = &self.dir {
            out.push(dir.join(format!("{name}.png")));
        }
        out
    }
}

fn load(path: &Path) -> Option<Rgba> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_FILE {
        return None;
    }
    let mut decoder = Decoder::new(BufReader::new(file));
    decoder.set_transformations(Transformations::normalize_to_color8());
    decoder.set_limits(Limits { bytes: MAX_DECODE });
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    let mut raw = vec![0u8; reader.output_buffer_size()?];
    let out = reader.next_frame(&mut raw).ok()?;
    to_rgba(&raw, &out)
}

fn to_rgba(raw: &[u8], out: &OutputInfo) -> Option<Rgba> {
    if out.bit_depth != BitDepth::Eight {
        return None;
    }
    let channels = match out.color_type {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        ColorType::Indexed => return None,
    };
    let (w, h) = (out.width as usize, out.height as usize);
    let row_len = w.checked_mul(channels)?;
    if out.line_size < row_len || raw.len() < out.buffer_size() {
        return None;
    }
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let start = y * out.line_size;
        for p in raw[start..start + row_len].chunks_exact(channels) {
            let (rgb, alpha) = match p {
                [grey] => ([*grey; 3], 255),
                [grey, alpha] => ([*grey; 3], *alpha),
                [r, g, b] => ([*r, *g, *b], 255),
                [r, g, b, alpha] => ([*r, *g, *b], *alpha),
                _ => return None,
            };
            pixels.extend_from_slice(&rgb);
            pixels.push(alpha);
        }
    }
    Rgba::new(w, h, pixels)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    pub fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("foothy-logo-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    pub fn encode(w: u32, h: u32, color: ColorType, depth: BitDepth, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(color);
        encoder.set_depth(depth);
        let mut writer = encoder.write_header().expect("a header");
        writer.write_image_data(data).expect("the pixels");
        writer.finish().expect("the end of the file");
        out
    }

    pub fn rgba_png(side: u32, pixel: [u8; 4]) -> Vec<u8> {
        let data = pixel.repeat((side * side) as usize);
        encode(side, side, ColorType::Rgba, BitDepth::Eight, &data)
    }

    pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("the file");
        path
    }

    fn mapping(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn one_pixel(logos: &mut Logos, command: &str) -> Option<[u8; 4]> {
        let img = logos.get(Some(command), 1, 1)?;
        Some([img.pixels[0], img.pixels[1], img.pixels[2], img.pixels[3]])
    }

    #[test]
    fn a_png_named_after_the_command_needs_no_configuration() {
        let dir = scratch("convention");
        write(&dir, "codex.png", &rgba_png(4, RED));
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        assert_eq!(one_pixel(&mut logos, "codex --yolo"), Some(RED));
        assert_eq!(
            one_pixel(&mut logos, r"C:\bin\CODEX.EXE"),
            Some(RED),
            "the command name is folded and stripped the way the ladder does"
        );
        assert_eq!(one_pixel(&mut logos, "cargo"), None);
    }

    #[test]
    fn the_mapping_wins_over_the_convention_and_ignores_the_extension() {
        let dir = scratch("mapping");
        write(&dir, "codex.png", &rgba_png(4, RED));
        write(&dir, "whatever.dat", &rgba_png(4, BLUE));
        let mut logos = Logos::new(Some(dir), mapping(&[("codex", "whatever.dat")]));
        assert_eq!(one_pixel(&mut logos, "codex"), Some(BLUE));
    }

    #[test]
    fn a_mapping_that_names_nothing_readable_falls_back_to_the_convention() {
        let dir = scratch("mapping-broken");
        write(&dir, "codex.png", &rgba_png(4, RED));
        write(&dir, "junk.png", b"not a png at all");
        for value in ["gone.png", "junk.png"] {
            let mut logos = Logos::new(Some(dir.clone()), mapping(&[("codex", value)]));
            assert_eq!(one_pixel(&mut logos, "codex"), Some(RED), "{value}");
        }
    }

    #[test]
    fn an_absolute_mapping_works_with_no_icons_folder_at_all() {
        let dir = scratch("absolute");
        let path = write(&dir, "elsewhere.png", &rgba_png(4, BLUE));
        let mut logos = Logos::new(None, mapping(&[("agy", path.to_str().unwrap())]));
        assert_eq!(one_pixel(&mut logos, "agy"), Some(BLUE));
    }

    #[test]
    fn a_relative_mapping_resolves_inside_the_icons_folder() {
        let dir = scratch("relative");
        std::fs::create_dir_all(dir.join("deep")).expect("a subfolder");
        write(&dir.join("deep"), "x.png", &rgba_png(4, BLUE));
        let mut logos = Logos::new(Some(dir), mapping(&[("agy", "deep\\x.png")]));
        assert_eq!(one_pixel(&mut logos, "agy"), Some(BLUE));
    }

    #[test]
    fn no_folder_no_file_and_no_command_are_all_simply_nothing() {
        assert_eq!(Logos::none().get(Some("codex"), 8, 8), None);
        let dir = scratch("empty");
        let mut logos = Logos::new(Some(dir.join("not-created")), BTreeMap::new());
        assert_eq!(logos.get(Some("codex"), 8, 8), None);

        write(&dir, "codex.png", &rgba_png(4, RED));
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        assert_eq!(logos.get(None, 8, 8), None);
        assert_eq!(logos.get(Some("   "), 8, 8), None);
        assert_eq!(logos.get(Some("codex"), 0, 8), None);
        assert_eq!(logos.get(Some("codex"), 8, 0), None);
    }

    #[test]
    fn a_file_that_is_not_a_usable_png_is_refused_without_panicking() {
        let dir = scratch("hostile");
        let good = rgba_png(4, RED);
        write(&dir, "a.png", b"");
        write(&dir, "b.png", b"not a png at all, just text");
        write(&dir, "c.png", &good[..good.len() / 2]);
        write(&dir, "d.png", &good[..8]);
        let mut flipped = good.clone();
        flipped[40] ^= 0xff;
        write(&dir, "e.png", &flipped);
        std::fs::create_dir_all(dir.join("f.png")).expect("a folder in the way");
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        for name in ["a", "b", "c", "d", "e", "f"] {
            assert_eq!(logos.get(Some(name), 8, 8), None, "{name}.png");
        }
    }

    #[test]
    fn an_image_past_the_caps_is_refused() {
        let dir = scratch("caps");
        let side = MAX_SIDE + 1;
        let row = vec![0u8; side as usize * 4];
        write(
            &dir,
            "wide.png",
            &encode(side, 1, ColorType::Rgba, BitDepth::Eight, &row),
        );
        let (w, h) = (1100u32, 1000u32);
        assert!(u64::from(w) * u64::from(h) > MAX_PIXELS);
        write(
            &dir,
            "many.png",
            &encode(
                w,
                h,
                ColorType::Rgba,
                BitDepth::Eight,
                &vec![0u8; (w * h * 4) as usize],
            ),
        );
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        assert_eq!(logos.get(Some("wide"), 8, 8), None, "too wide");
        assert_eq!(logos.get(Some("many"), 8, 8), None, "too many pixels");
    }

    #[test]
    fn every_colour_type_the_decoder_can_normalise_is_accepted() {
        let dir = scratch("colours");
        write(
            &dir,
            "grey.png",
            &encode(2, 1, ColorType::Grayscale, BitDepth::Eight, &[128, 128]),
        );
        write(
            &dir,
            "greya.png",
            &encode(
                2,
                1,
                ColorType::GrayscaleAlpha,
                BitDepth::Eight,
                &[128, 255, 128, 255],
            ),
        );
        write(
            &dir,
            "rgb.png",
            &encode(
                2,
                1,
                ColorType::Rgb,
                BitDepth::Eight,
                &[255, 0, 0, 255, 0, 0],
            ),
        );
        let deep = [255u8, 255, 0, 0, 0, 0, 255, 255];
        write(
            &dir,
            "deep.png",
            &encode(
                1,
                1,
                ColorType::Rgba,
                BitDepth::Sixteen,
                &[&deep[..], &deep[..]].concat()[..8],
            ),
        );
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        assert_eq!(one_pixel(&mut logos, "grey"), Some([128, 128, 128, 255]));
        assert_eq!(one_pixel(&mut logos, "greya"), Some([128, 128, 128, 255]));
        assert_eq!(one_pixel(&mut logos, "rgb"), Some(RED));
        assert_eq!(
            one_pixel(&mut logos, "deep"),
            Some(RED),
            "sixteen bits a channel strip down to eight"
        );
    }

    #[test]
    fn alpha_survives_the_decode() {
        let dir = scratch("alpha");
        write(&dir, "half.png", &rgba_png(2, [10, 20, 30, 128]));
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        assert_eq!(one_pixel(&mut logos, "half"), Some([10, 20, 30, 128]));
    }

    #[test]
    fn the_image_comes_back_scaled_to_the_box_it_was_asked_for() {
        let dir = scratch("scaled");
        write(&dir, "big.png", &rgba_png(32, RED));
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        let img = logos.get(Some("big"), 8, 10).expect("a logo");
        assert_eq!((img.w, img.h), (8, 8), "square, and inside the box");
    }

    #[test]
    fn a_decode_happens_once_per_command_and_size() {
        let dir = scratch("cache");
        let path = write(&dir, "codex.png", &rgba_png(4, RED));
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        assert_eq!(one_pixel(&mut logos, "codex"), Some(RED));
        std::fs::remove_file(&path).expect("the file goes away");
        assert_eq!(
            one_pixel(&mut logos, "codex"),
            Some(RED),
            "the second ask never reached the disk"
        );
        assert_eq!(
            logos.get(Some("codex"), 2, 2).map(|i| i.w),
            None,
            "another size is another entry, and the file is gone"
        );
    }

    #[test]
    fn a_miss_is_remembered_too() {
        let dir = scratch("miss");
        let mut logos = Logos::new(Some(dir.clone()), BTreeMap::new());
        assert_eq!(logos.get(Some("codex"), 4, 4), None);
        write(&dir, "codex.png", &rgba_png(4, RED));
        assert_eq!(
            logos.get(Some("codex"), 4, 4),
            None,
            "a file dropped in later is picked up by the next window"
        );
    }

    #[test]
    fn the_cache_cannot_grow_without_a_bound() {
        let dir = scratch("bound");
        write(&dir, "codex.png", &rgba_png(4, RED));
        let mut logos = Logos::new(Some(dir), BTreeMap::new());
        for i in 0..CACHE * 3 {
            logos.get(Some(&format!("cmd{i}")), 4, 4);
            assert!(logos.cache.len() <= CACHE, "{i}: {}", logos.cache.len());
        }
        assert_eq!(one_pixel(&mut logos, "codex"), Some(RED));
    }
}
