//! Decode -> orient -> edit -> resize -> encode.

use super::config::{FormatChoice, ResizeMode, ResizeSpec, Settings};
use anyhow::{anyhow, bail, Context, Result};
use fast_image_resize as fir;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::io::Cursor;
use std::path::Path;

/// File extensions the app opens.
pub const EXTENSIONS: &[&str] =
    &["jpg", "jpeg", "jpe", "jfif", "png", "webp", "bmp", "gif", "tif", "tiff"];

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
}

/// A pixel rectangle in the photo *after* orientation and [`Op`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Per-photo adjustments made in the crop editor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    pub ops: Vec<Op>,
    pub crop: Option<CropRect>,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.crop.is_none()
    }

    /// Whether the ops swap width and height.
    pub fn swaps_axes(&self) -> bool {
        self.ops
            .iter()
            .filter(|op| matches!(op, Op::RotateCw | Op::RotateCcw))
            .count()
            % 2
            == 1
    }

    /// Size of the photo once the ops and crop are applied.
    pub fn output_size(&self, w: u32, h: u32) -> (u32, u32) {
        let (w, h) = if self.swaps_axes() { (h, w) } else { (w, h) };
        match self.crop {
            Some(c) => {
                let c = clamp_crop(c, w, h);
                (c.w, c.h)
            }
            None => (w, h),
        }
    }
}

pub fn clamp_crop(c: CropRect, w: u32, h: u32) -> CropRect {
    let x = c.x.min(w.saturating_sub(1));
    let y = c.y.min(h.saturating_sub(1));
    CropRect { x, y, w: c.w.clamp(1, w - x), h: c.h.clamp(1, h - y) }
}

pub fn apply_ops(mut img: DynamicImage, ops: &[Op]) -> DynamicImage {
    for op in ops {
        img = match op {
            Op::RotateCw => img.rotate90(),
            Op::RotateCcw => img.rotate270(),
            Op::FlipH => img.fliph(),
            Op::FlipV => img.flipv(),
        };
    }
    img
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutFormat {
    Jpeg,
    Png,
    WebP,
    Bmp,
    Gif,
    Tiff,
}

impl OutFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::WebP => "webp",
            Self::Bmp => "bmp",
            Self::Gif => "gif",
            Self::Tiff => "tif",
        }
    }

    pub fn has_quality(self) -> bool {
        matches!(self, Self::Jpeg | Self::WebP)
    }

    fn from_source(format: ImageFormat) -> Self {
        match format {
            ImageFormat::Jpeg => Self::Jpeg,
            ImageFormat::WebP => Self::WebP,
            ImageFormat::Bmp => Self::Bmp,
            ImageFormat::Gif => Self::Gif,
            ImageFormat::Tiff => Self::Tiff,
            _ => Self::Png,
        }
    }

    pub fn resolve(choice: FormatChoice, source: ImageFormat) -> Self {
        match choice {
            FormatChoice::Same => Self::from_source(source),
            FormatChoice::Jpeg => Self::Jpeg,
            FormatChoice::Png => Self::Png,
            FormatChoice::WebP => Self::WebP,
        }
    }
}

pub struct Loaded {
    /// Pixels with the EXIF orientation already applied.
    pub image: DynamicImage,
    pub format: ImageFormat,
    pub icc: Option<Vec<u8>>,
    /// Raw EXIF (TIFF) block with the orientation tag reset.
    pub exif: Option<Vec<u8>>,
}

pub fn load(path: &Path) -> Result<Loaded> {
    let reader = ImageReader::open(path)
        .with_context(|| format!("Can't open {}", path.display()))?
        .with_guessed_format()?;
    let format = reader.format().ok_or_else(|| anyhow!("Not a supported image"))?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut exif = decoder.exif_metadata().ok().flatten();
    if let Some(chunk) = exif.as_mut() {
        let _ = Orientation::remove_from_exif_chunk(chunk);
    }
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(Loaded { image, format, icc, exif })
}

/// Read the displayed size of a photo without decoding its pixels.
#[cfg(test)]
pub fn probe(path: &Path) -> Result<(u32, u32)> {
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    let swap = matches!(
        decoder.orientation().unwrap_or(Orientation::NoTransforms),
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    Ok(if swap { (h, w) } else { (w, h) })
}

/// Which part of the source is used and how large the result is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub out_w: u32,
    pub out_h: u32,
}

impl Geometry {
    fn full(sw: u32, sh: u32, out_w: u32, out_h: u32) -> Self {
        Self { x: 0.0, y: 0.0, w: sw as f64, h: sh as f64, out_w, out_h }
    }

    pub fn is_identity(&self, sw: u32, sh: u32) -> bool {
        self.x == 0.0
            && self.y == 0.0
            && self.w == sw as f64
            && self.h == sh as f64
            && self.out_w == sw
            && self.out_h == sh
    }
}

fn round_dim(v: f64) -> u32 {
    (v.round() as i64).clamp(1, 65_535) as u32
}

/// Largest centred region of `sw` x `sh` with the given proportions.
fn centre_crop(sw: u32, sh: u32, aspect: f64) -> (f64, f64, f64, f64) {
    let (sw, sh) = (sw as f64, sh as f64);
    if sw / sh > aspect {
        let w = sh * aspect;
        ((sw - w) / 2.0, 0.0, w, sh)
    } else {
        let h = sw / aspect;
        (0.0, (sh - h) / 2.0, sw, h)
    }
}

pub fn geometry(sw: u32, sh: u32, spec: &ResizeSpec, no_upscale: bool) -> Geometry {
    let (fw, fh) = (sw as f64, sh as f64);
    if !spec.is_valid() {
        return Geometry::full(sw, sh, sw, sh);
    }
    match spec.mode {
        ResizeMode::Original => Geometry::full(sw, sh, sw, sh),
        ResizeMode::Fit => {
            let sx = if spec.width > 0 { spec.width as f64 / fw } else { f64::INFINITY };
            let sy = if spec.height > 0 { spec.height as f64 / fh } else { f64::INFINITY };
            let mut scale = sx.min(sy);
            if no_upscale {
                scale = scale.min(1.0);
            }
            // Snap to the requested size on the constraining side so rounding
            // never produces 1919 instead of 1920.
            let (mut ow, mut oh) = (round_dim(fw * scale), round_dim(fh * scale));
            if scale == sx && spec.width > 0 {
                ow = spec.width;
            }
            if scale == sy && spec.height > 0 {
                oh = spec.height;
            }
            Geometry::full(sw, sh, ow, oh)
        }
        ResizeMode::Percent => {
            let mut scale = spec.percent as f64 / 100.0;
            if no_upscale {
                scale = scale.min(1.0);
            }
            Geometry::full(sw, sh, round_dim(fw * scale), round_dim(fh * scale))
        }
        ResizeMode::Stretch => Geometry::full(sw, sh, spec.width, spec.height),
        ResizeMode::Fill => {
            let (x, y, w, h) = centre_crop(sw, sh, spec.width as f64 / spec.height as f64);
            Geometry { x, y, w, h, out_w: spec.width, out_h: spec.height }
        }
        ResizeMode::Ratio => {
            let (x, y, w, h) = centre_crop(sw, sh, spec.width as f64 / spec.height as f64);
            // Whole pixels, so nothing is resampled.
            let (ow, oh) = (round_dim(w).min(sw), round_dim(h).min(sh));
            let _ = (x, y);
            Geometry {
                x: ((sw - ow) / 2) as f64,
                y: ((sh - oh) / 2) as f64,
                w: ow as f64,
                h: oh as f64,
                out_w: ow,
                out_h: oh,
            }
        }
    }
}

/// Final pixel size for a photo of `w` x `h` with `edit` and `spec` applied.
pub fn predicted_size(w: u32, h: u32, edit: &Edit, spec: &ResizeSpec, no_upscale: bool) -> (u32, u32) {
    let (w, h) = edit.output_size(w, h);
    let g = geometry(w, h, spec, no_upscale);
    (g.out_w, g.out_h)
}

fn to_8bit(img: DynamicImage) -> DynamicImage {
    match img {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_) => img,
        other if other.color().has_alpha() => DynamicImage::ImageRgba8(other.to_rgba8()),
        other => DynamicImage::ImageRgb8(other.to_rgb8()),
    }
}

pub fn resample(src: &DynamicImage, g: &Geometry) -> Result<DynamicImage> {
    let (sw, sh) = (src.width(), src.height());
    if g.is_identity(sw, sh) {
        return Ok(src.clone());
    }
    let whole = |v: f64| v.fract() == 0.0;
    if g.out_w as f64 == g.w && g.out_h as f64 == g.h && whole(g.x) && whole(g.y) {
        return Ok(src.crop_imm(g.x as u32, g.y as u32, g.out_w, g.out_h));
    }
    let mut dst = DynamicImage::new(g.out_w, g.out_h, src.color());
    let shrinking = (g.out_w as f64) < g.w || (g.out_h as f64) < g.h;
    let filter = if shrinking { fir::FilterType::Lanczos3 } else { fir::FilterType::CatmullRom };
    let options = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(filter))
        .crop(g.x, g.y, g.w, g.h)
        .use_alpha(true);
    fir::Resizer::new()
        .resize(src, &mut dst, &options)
        .map_err(|e| anyhow!("Resize failed: {e}"))?;
    Ok(dst)
}

/// Quick, lower quality downscale used for thumbnails and previews.
pub fn thumbnail(src: &DynamicImage, max_side: u32) -> DynamicImage {
    let (w, h) = (src.width().max(1), src.height().max(1));
    let scale = (max_side as f64 / w.max(h) as f64).min(1.0);
    let (tw, th) = (round_dim(w as f64 * scale), round_dim(h as f64 * scale));
    if (tw, th) == (w, h) {
        return src.clone();
    }
    let mut dst = DynamicImage::new(tw, th, src.color());
    let options = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Bilinear))
        .use_alpha(true);
    match fir::Resizer::new().resize(src, &mut dst, &options) {
        Ok(()) => dst,
        Err(_) => src.thumbnail(tw, th),
    }
}

pub struct Metadata<'a> {
    pub icc: Option<&'a [u8]>,
    pub exif: Option<&'a [u8]>,
}

fn flatten_on_white(img: &DynamicImage) -> image::RgbImage {
    let rgba = img.to_rgba8();
    let mut out = image::RgbImage::new(rgba.width(), rgba.height());
    for (dst, src) in out.pixels_mut().zip(rgba.pixels()) {
        let a = src[3] as u32;
        for c in 0..3 {
            dst[c] = ((src[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

pub fn encode(img: &DynamicImage, format: OutFormat, quality: u8, meta: &Metadata) -> Result<Vec<u8>> {
    let quality = quality.clamp(1, 100);
    let mut buf = Vec::new();
    match format {
        OutFormat::Jpeg => {
            let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
            if img.color().has_alpha() {
                flatten_on_white(img).write_with_encoder(encoder)?;
            } else if img.color().has_color() {
                img.to_rgb8().write_with_encoder(encoder)?;
            } else {
                img.to_luma8().write_with_encoder(encoder)?;
            }
        }
        OutFormat::Png => {
            let encoder = image::codecs::png::PngEncoder::new_with_quality(
                &mut buf,
                image::codecs::png::CompressionType::Default,
                image::codecs::png::FilterType::Adaptive,
            );
            img.write_with_encoder(encoder)?;
        }
        OutFormat::WebP => {
            let (w, h) = (img.width(), img.height());
            if w > 16_383 || h > 16_383 {
                bail!("WebP can't be larger than 16383 px on a side");
            }
            let memory = if img.color().has_alpha() {
                let rgba = img.to_rgba8();
                webp_encode(webp::Encoder::from_rgba(&rgba, w, h), quality)?
            } else {
                let rgb = img.to_rgb8();
                webp_encode(webp::Encoder::from_rgb(&rgb, w, h), quality)?
            };
            buf = memory;
        }
        OutFormat::Bmp => img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Bmp)?,
        OutFormat::Gif => {
            DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut Cursor::new(&mut buf), ImageFormat::Gif)?
        }
        OutFormat::Tiff => img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Tiff)?,
    }
    Ok(embed_metadata(buf, format, meta))
}

fn webp_encode(encoder: webp::Encoder, quality: u8) -> Result<Vec<u8>> {
    let result = if quality >= 100 {
        encoder.encode_simple(true, 100.0)
    } else {
        encoder.encode_simple(false, quality as f32)
    };
    result
        .map(|memory| memory.to_vec())
        .map_err(|e| anyhow!("WebP encoding failed: {e:?}"))
}

fn embed_metadata(bytes: Vec<u8>, format: OutFormat, meta: &Metadata) -> Vec<u8> {
    use img_parts::{Bytes, ImageEXIF, ImageICC};
    if meta.icc.is_none() && meta.exif.is_none() {
        return bytes;
    }
    if !matches!(format, OutFormat::Jpeg | OutFormat::Png | OutFormat::WebP) {
        return bytes;
    }
    let shared = Bytes::from(bytes);
    let Ok(Some(mut parts)) = img_parts::DynImage::from_bytes(shared.clone()) else {
        return shared.to_vec();
    };
    if let Some(icc) = meta.icc {
        parts.set_icc_profile(Some(Bytes::copy_from_slice(icc)));
    }
    if let Some(exif) = meta.exif {
        parts.set_exif(Some(Bytes::copy_from_slice(exif)));
    }
    parts.encoder().bytes().to_vec()
}

/// Everything that decides how one photo is rendered.
#[derive(Clone, Debug)]
pub struct RenderOptions {
    pub spec: ResizeSpec,
    pub format: FormatChoice,
    pub quality: u8,
    pub limit_bytes: Option<u64>,
    pub keep_metadata: bool,
    pub no_upscale: bool,
}

impl RenderOptions {
    pub fn from_settings(settings: &Settings, spec: ResizeSpec) -> Self {
        Self {
            spec,
            format: settings.format,
            quality: settings.quality,
            limit_bytes: settings.limit_size.then(|| settings.limit_kb as u64 * 1024),
            keep_metadata: settings.keep_metadata,
            no_upscale: settings.no_upscale,
        }
    }
}

pub struct Rendered {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: OutFormat,
}

const MIN_QUALITY: u8 = 20;

/// Render already-decoded pixels to an encoded file in memory.
pub fn render(loaded: Loaded, edit: &Edit, opts: &RenderOptions) -> Result<Rendered> {
    let format = OutFormat::resolve(opts.format, loaded.format);
    let Loaded { image, icc, exif, .. } = loaded;
    let mut image = to_8bit(apply_ops(image, &edit.ops));
    if let Some(crop) = edit.crop {
        let c = clamp_crop(crop, image.width(), image.height());
        if (c.w, c.h) != (image.width(), image.height()) {
            image = image.crop_imm(c.x, c.y, c.w, c.h);
        }
    }
    let g = geometry(image.width(), image.height(), &opts.spec, opts.no_upscale);
    let mut out = resample(&image, &g)?;
    drop(image);

    let meta = Metadata {
        icc: icc.as_deref(),
        exif: if opts.keep_metadata { exif.as_deref() } else { None },
    };
    let mut bytes = encode(&out, format, opts.quality, &meta)?;

    if let Some(limit) = opts.limit_bytes {
        // First trade quality, then pixels.
        for _ in 0..8 {
            if bytes.len() as u64 <= limit {
                break;
            }
            if format.has_quality() && opts.quality > MIN_QUALITY {
                let (mut lo, mut hi) = (MIN_QUALITY, opts.quality - 1);
                let mut best: Option<Vec<u8>> = None;
                while lo <= hi {
                    let mid = lo + (hi - lo) / 2;
                    let attempt = encode(&out, format, mid, &meta)?;
                    if attempt.len() as u64 <= limit {
                        best = Some(attempt);
                        lo = mid + 1;
                    } else {
                        if mid == MIN_QUALITY {
                            bytes = attempt;
                        }
                        hi = mid - 1;
                    }
                }
                if let Some(best) = best {
                    bytes = best;
                    break;
                }
            }
            if out.width() <= 16 || out.height() <= 16 {
                break;
            }
            let scale = ((limit as f64 / bytes.len() as f64).sqrt() * 0.95).clamp(0.3, 0.95);
            let g = Geometry::full(
                out.width(),
                out.height(),
                round_dim(out.width() as f64 * scale),
                round_dim(out.height() as f64 * scale),
            );
            out = resample(&out, &g)?;
            let q = if format.has_quality() { opts.quality.min(MIN_QUALITY.max(60)) } else { opts.quality };
            bytes = encode(&out, format, q, &meta)?;
        }
    }

    Ok(Rendered { bytes, width: out.width(), height: out.height(), format })
}

pub fn render_file(path: &Path, edit: &Edit, opts: &RenderOptions) -> Result<Rendered> {
    render(load(path)?, edit, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn spec(mode: ResizeMode, width: u32, height: u32) -> ResizeSpec {
        ResizeSpec { mode, width, height, percent: 50.0 }
    }

    fn opts(spec: ResizeSpec) -> RenderOptions {
        RenderOptions {
            spec,
            format: FormatChoice::Same,
            quality: 85,
            limit_bytes: None,
            keep_metadata: true,
            no_upscale: true,
        }
    }

    fn gradient(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| {
            Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, ((x * 7 + y * 13) % 256) as u8])
        }))
    }

    fn loaded(image: DynamicImage, format: ImageFormat) -> Loaded {
        Loaded { image, format, icc: None, exif: None }
    }

    fn decode(bytes: &[u8]) -> DynamicImage {
        image::load_from_memory(bytes).unwrap()
    }

    #[test]
    fn fit_keeps_proportions_and_hits_exact_edge() {
        let g = geometry(4032, 3024, &spec(ResizeMode::Fit, 1920, 1080), true);
        assert_eq!((g.out_w, g.out_h), (1440, 1080));
        let g = geometry(3024, 4032, &spec(ResizeMode::Fit, 1920, 1920), true);
        assert_eq!((g.out_w, g.out_h), (1440, 1920));
        // 1000/3 is not a whole number; the constrained edge must still be exact.
        let g = geometry(3001, 1999, &spec(ResizeMode::Fit, 1000, 0), true);
        assert_eq!(g.out_w, 1000);
        let g = geometry(4000, 3000, &spec(ResizeMode::Fit, 0, 600), true);
        assert_eq!((g.out_w, g.out_h), (800, 600));
    }

    #[test]
    fn fit_respects_no_upscale() {
        let small = spec(ResizeMode::Fit, 1920, 1920);
        let g = geometry(640, 480, &small, true);
        assert_eq!((g.out_w, g.out_h), (640, 480));
        let g = geometry(640, 480, &small, false);
        assert_eq!((g.out_w, g.out_h), (1920, 1440));
    }

    #[test]
    fn fill_is_exact_and_centred() {
        let g = geometry(4000, 3000, &spec(ResizeMode::Fill, 1080, 1080), true);
        assert_eq!((g.out_w, g.out_h), (1080, 1080));
        assert_eq!((g.x, g.y, g.w, g.h), (500.0, 0.0, 3000.0, 3000.0));
        // Exact sizes win over "don't enlarge".
        let g = geometry(200, 100, &spec(ResizeMode::Fill, 400, 400), true);
        assert_eq!((g.out_w, g.out_h), (400, 400));
    }

    #[test]
    fn ratio_crops_without_scaling() {
        let g = geometry(4000, 3000, &spec(ResizeMode::Ratio, 16, 9), true);
        assert_eq!((g.out_w, g.out_h), (4000, 2250));
        assert_eq!((g.x, g.y), (0.0, 375.0));
        let g = geometry(3000, 4000, &spec(ResizeMode::Ratio, 1, 1), true);
        assert_eq!((g.out_w, g.out_h, g.x, g.y), (3000, 3000, 0.0, 500.0));
    }

    #[test]
    fn percent_and_stretch_and_original() {
        let g = geometry(4000, 3000, &ResizeSpec::percent(25.0), true);
        assert_eq!((g.out_w, g.out_h), (1000, 750));
        let g = geometry(4000, 3000, &spec(ResizeMode::Stretch, 100, 900), true);
        assert_eq!((g.out_w, g.out_h), (100, 900));
        let g = geometry(4000, 3000, &ResizeSpec::ORIGINAL, true);
        assert!(g.is_identity(4000, 3000));
    }

    #[test]
    fn invalid_spec_leaves_photo_alone() {
        let g = geometry(400, 300, &spec(ResizeMode::Fill, 0, 500), true);
        assert!(g.is_identity(400, 300));
    }

    #[test]
    fn renders_each_format_at_the_requested_size() {
        for (choice, expect) in [
            (FormatChoice::Jpeg, ImageFormat::Jpeg),
            (FormatChoice::Png, ImageFormat::Png),
            (FormatChoice::WebP, ImageFormat::WebP),
        ] {
            let mut o = opts(spec(ResizeMode::Fill, 300, 200));
            o.format = choice;
            let r = render(loaded(gradient(900, 700), ImageFormat::Png), &Edit::default(), &o).unwrap();
            assert_eq!((r.width, r.height), (300, 200));
            assert_eq!(image::guess_format(&r.bytes).unwrap(), expect);
            let back = decode(&r.bytes);
            assert_eq!((back.width(), back.height()), (300, 200));
        }
    }

    #[test]
    fn same_format_keeps_the_source_format() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP, ImageFormat::Bmp, ImageFormat::Gif, ImageFormat::Tiff] {
            let r = render(loaded(gradient(64, 48), format), &Edit::default(), &opts(ResizeSpec::percent(50.0))).unwrap();
            assert_eq!(image::guess_format(&r.bytes).unwrap(), format, "{format:?}");
            assert_eq!((r.width, r.height), (32, 24));
        }
    }

    #[test]
    fn edit_ops_and_crop_apply_before_resize() {
        let edit = Edit { ops: vec![Op::RotateCw], crop: Some(CropRect { x: 10, y: 20, w: 100, h: 200 }) };
        assert_eq!(edit.output_size(800, 600), (100, 200));
        let mut o = opts(ResizeSpec::percent(50.0));
        o.format = FormatChoice::Png;
        let r = render(loaded(gradient(800, 600), ImageFormat::Png), &edit, &o).unwrap();
        assert_eq!((r.width, r.height), (50, 100));
        assert_eq!(predicted_size(800, 600, &edit, &o.spec, true), (50, 100));
    }

    #[test]
    fn crop_only_is_pixel_exact() {
        let src = gradient(200, 100);
        let edit = Edit { ops: vec![], crop: Some(CropRect { x: 50, y: 10, w: 60, h: 40 }) };
        let mut o = opts(ResizeSpec::ORIGINAL);
        o.format = FormatChoice::Png;
        let r = render(loaded(src.clone(), ImageFormat::Png), &edit, &o).unwrap();
        let back = decode(&r.bytes).to_rgb8();
        assert_eq!(back.get_pixel(0, 0), src.to_rgb8().get_pixel(50, 10));
        assert_eq!(back.get_pixel(59, 39), src.to_rgb8().get_pixel(109, 49));
    }

    #[test]
    fn rotation_moves_pixels_the_right_way() {
        let mut img = RgbImage::from_pixel(4, 2, Rgb([0, 0, 0]));
        img.put_pixel(0, 0, Rgb([255, 0, 0])); // top-left red
        let out = apply_ops(DynamicImage::ImageRgb8(img), &[Op::RotateCw]).to_rgb8();
        assert_eq!(out.dimensions(), (2, 4));
        assert_eq!(out.get_pixel(1, 0), &Rgb([255, 0, 0])); // now top-right
    }

    #[test]
    fn jpeg_flattens_transparency_on_white() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0])));
        let mut o = opts(ResizeSpec::ORIGINAL);
        o.format = FormatChoice::Jpeg;
        let r = render(loaded(img, ImageFormat::Png), &Edit::default(), &o).unwrap();
        let px = *decode(&r.bytes).to_rgb8().get_pixel(16, 16);
        assert!(px.0.iter().all(|&c| c > 250), "{px:?}");
    }

    #[test]
    fn png_keeps_transparency_through_resize() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_fn(64, 64, |x, _| {
            if x < 32 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 0, 0]) }
        }));
        let r = render(loaded(img, ImageFormat::Png), &Edit::default(), &opts(ResizeSpec::percent(50.0))).unwrap();
        let back = decode(&r.bytes).to_rgba8();
        assert_eq!(back.get_pixel(2, 16), &Rgba([255, 0, 0, 255]));
        assert_eq!(back.get_pixel(30, 16)[3], 0);
    }

    #[test]
    fn size_limit_is_met() {
        // Noise compresses badly, so both quality and dimensions must give.
        let mut seed = 12345u32;
        let noisy = DynamicImage::ImageRgb8(RgbImage::from_fn(900, 700, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        }));
        for format in [FormatChoice::Jpeg, FormatChoice::WebP, FormatChoice::Png] {
            let mut o = opts(ResizeSpec::ORIGINAL);
            o.format = format;
            o.limit_bytes = Some(60 * 1024);
            let r = render(loaded(noisy.clone(), ImageFormat::Png), &Edit::default(), &o).unwrap();
            assert!(r.bytes.len() <= 60 * 1024, "{format:?}: {} bytes", r.bytes.len());
            assert!(r.width >= 16);
        }
        // An easy image keeps its size and just lowers quality if needed.
        let mut o = opts(ResizeSpec::ORIGINAL);
        o.format = FormatChoice::Jpeg;
        o.limit_bytes = Some(200 * 1024);
        let r = render(loaded(gradient(900, 700), ImageFormat::Png), &Edit::default(), &o).unwrap();
        assert_eq!((r.width, r.height), (900, 700));
    }

    /// Minimal little-endian EXIF block with only an orientation tag.
    fn exif_with_orientation(value: u16) -> Vec<u8> {
        let mut e = b"II*\0".to_vec();
        e.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
        e.extend_from_slice(&1u16.to_le_bytes()); // one entry
        e.extend_from_slice(&0x0112u16.to_le_bytes());
        e.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        e.extend_from_slice(&1u32.to_le_bytes());
        e.extend_from_slice(&value.to_le_bytes());
        e.extend_from_slice(&[0, 0]);
        e.extend_from_slice(&0u32.to_le_bytes()); // no next IFD
        e
    }

    fn jpeg_with_exif(img: &DynamicImage, exif: Vec<u8>) -> Vec<u8> {
        use image::ImageEncoder;
        let mut buf = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90);
        encoder.set_exif_metadata(exif).unwrap();
        encoder.set_icc_profile(vec![7u8; 300]).unwrap();
        let rgb = img.to_rgb8();
        encoder
            .write_image(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
            .unwrap();
        buf
    }

    #[test]
    fn exif_orientation_is_applied_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rotated.jpg");
        std::fs::write(&path, jpeg_with_exif(&gradient(400, 200), exif_with_orientation(6))).unwrap();

        assert_eq!(probe(&path).unwrap(), (200, 400));
        let loaded = load(&path).unwrap();
        assert_eq!((loaded.image.width(), loaded.image.height()), (200, 400));

        let r = render(loaded, &Edit::default(), &opts(ResizeSpec::percent(50.0))).unwrap();
        assert_eq!((r.width, r.height), (100, 200));

        // The output must not be rotated a second time by viewers.
        let out = dir.path().join("out.jpg");
        std::fs::write(&out, &r.bytes).unwrap();
        assert_eq!(probe(&out).unwrap(), (100, 200));
        let mut decoder = ImageReader::open(&out).unwrap().into_decoder().unwrap();
        assert!(decoder.exif_metadata().unwrap().is_some(), "EXIF kept");
        assert_eq!(decoder.icc_profile().unwrap().unwrap(), vec![7u8; 300]);
    }

    #[test]
    fn metadata_can_be_stripped_but_colour_profile_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("in.jpg");
        std::fs::write(&path, jpeg_with_exif(&gradient(80, 60), exif_with_orientation(1))).unwrap();
        for format in [FormatChoice::Jpeg, FormatChoice::Png, FormatChoice::WebP] {
            for keep in [true, false] {
                let mut o = opts(ResizeSpec::ORIGINAL);
                o.format = format;
                o.keep_metadata = keep;
                let r = render_file(&path, &Edit::default(), &o).unwrap();
                let out = dir.path().join(format!("out.{}", r.format.extension()));
                std::fs::write(&out, &r.bytes).unwrap();
                let mut decoder = ImageReader::open(&out).unwrap().into_decoder().unwrap();
                assert_eq!(decoder.exif_metadata().unwrap().is_some(), keep, "{format:?} keep={keep}");
                assert!(decoder.icc_profile().unwrap().is_some(), "{format:?} icc");
            }
        }
    }

    #[test]
    fn supported_extensions() {
        assert!(is_supported(Path::new("a/b/IMG_1.JPG")));
        assert!(is_supported(Path::new("x.webp")));
        assert!(!is_supported(Path::new("x.heic")));
        assert!(!is_supported(Path::new("noext")));
    }
}
