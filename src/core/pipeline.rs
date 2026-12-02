//! Decode -> orient -> edit -> resize -> encode.

use super::config::{FormatChoice, PadColor, ResizeMode, ResizeSpec, Settings};
use anyhow::{anyhow, bail, Context, Result};
use fast_image_resize as fir;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::io::Cursor;
use std::path::Path;

/// Extensions decoded by the app itself, on every platform.
pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "webp", "heic", "heif", "hif", "avif", "jxl", "gif", "bmp", "tif", "tiff",
    "tga", "qoi", "ico", "ppm", "pgm", "pbm", "pnm", "dds", "hdr", "exr", "ff",
];

/// Extensions handed to Windows' own codecs: camera RAW needs the free
/// "Raw Image Extension" from the Microsoft Store. The same codecs are also
/// the second chance for any file the built-in decoders reject.
pub const SYSTEM_EXTENSIONS: &[&str] = if cfg!(windows) {
    &["dng", "cr2", "cr3", "nef", "nrw", "arw", "sr2", "orf", "rw2", "raf", "pef", "srw", "jxr", "wdp"]
} else {
    &[]
};

pub fn all_extensions() -> impl Iterator<Item = &'static str> {
    EXTENSIONS.iter().chain(SYSTEM_EXTENSIONS).copied()
}

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| all_extensions().any(|x| x.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
}

/// A pixel rectangle in the photo *after* orientation, [`Op`]s and free
/// rotation. It may reach past the photo; whatever lies outside becomes
/// empty space in the bar colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Per-photo adjustments made in the crop editor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    pub ops: Vec<Op>,
    /// Free rotation in degrees, clockwise, applied after `ops`.
    pub angle: f32,
    pub crop: Option<CropRect>,
}

/// Angles this small are treated as no rotation at all.
const ANGLE_EPSILON: f32 = 0.01;
const MAX_SIDE: u32 = 30_000;

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.crop.is_none() && !self.has_angle()
    }

    pub fn has_angle(&self) -> bool {
        self.angle.abs() >= ANGLE_EPSILON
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

    /// Size of the area the crop rectangle lives in: the photo after `ops`,
    /// grown to hold the freely rotated picture.
    pub fn canvas_size(&self, w: u32, h: u32) -> (u32, u32) {
        let (w, h) = if self.swaps_axes() { (h, w) } else { (w, h) };
        if self.has_angle() { rotated_size(w, h, self.angle) } else { (w, h) }
    }

    /// Size of the photo once the ops, rotation and crop are applied.
    pub fn output_size(&self, w: u32, h: u32) -> (u32, u32) {
        match self.crop {
            Some(c) => (c.w.clamp(1, MAX_SIDE), c.h.clamp(1, MAX_SIDE)),
            None => self.canvas_size(w, h),
        }
    }
}

/// Bounding box of a `w` x `h` photo rotated by `angle` degrees.
pub fn rotated_size(w: u32, h: u32, angle: f32) -> (u32, u32) {
    let (sin, cos) = (angle as f64).to_radians().sin_cos();
    let (w, h) = (w as f64, h as f64);
    let bw = (w * cos.abs() + h * sin.abs()).round().max(1.0);
    let bh = (w * sin.abs() + h * cos.abs()).round().max(1.0);
    (bw as u32, bh as u32)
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

fn fill_rgba(color: PadColor) -> [u8; 4] {
    match color {
        PadColor::Black => [0, 0, 0, 255],
        PadColor::White => [255, 255, 255, 255],
        PadColor::Transparent => [0, 0, 0, 0],
    }
}

/// Rotate by any angle (degrees, clockwise) about the centre. The result is
/// large enough to hold the whole photo; the corners it leaves are `fill`.
pub fn rotate_free(img: &DynamicImage, angle: f32, fill: PadColor) -> DynamicImage {
    use rayon::prelude::*;
    if angle.abs() < ANGLE_EPSILON {
        return img.clone();
    }
    let fill_px = fill_rgba(fill);
    let alpha = img.color().has_alpha() || fill == PadColor::Transparent;
    let channels = if alpha { 4 } else { 3 };
    let src: Vec<u8> = if alpha { img.to_rgba8().into_raw() } else { img.to_rgb8().into_raw() };
    let (sw, sh) = (img.width() as usize, img.height() as usize);
    let (dw, dh) = rotated_size(img.width(), img.height(), angle);
    let (dw, dh) = (dw as usize, dh as usize);
    let (sin, cos) = (angle as f64).to_radians().sin_cos();
    let (half_sw, half_sh) = (sw as f64 / 2.0, sh as f64 / 2.0);
    let (half_dw, half_dh) = (dw as f64 / 2.0, dh as f64 / 2.0);

    // A sample outside the photo reads as the fill colour, which also
    // softens the rotated edges.
    let sample = |x: i64, y: i64, c: usize| -> f64 {
        if x < 0 || y < 0 || x >= sw as i64 || y >= sh as i64 {
            fill_px[c] as f64
        } else {
            src[(y as usize * sw + x as usize) * channels + c] as f64
        }
    };
    let mut out = vec![0u8; dw * dh * channels];
    out.par_chunks_mut(dw * channels).enumerate().for_each(|(y, row)| {
        let cy = y as f64 + 0.5 - half_dh;
        for x in 0..dw {
            let cx = x as f64 + 0.5 - half_dw;
            // Inverse rotation: where in the source does this pixel come from?
            let u = cx * cos + cy * sin + half_sw - 0.5;
            let v = -cx * sin + cy * cos + half_sh - 0.5;
            let pixel = &mut row[x * channels..(x + 1) * channels];
            if u <= -1.0 || v <= -1.0 || u >= sw as f64 || v >= sh as f64 {
                pixel.copy_from_slice(&fill_px[..channels]);
                continue;
            }
            let (x0, y0) = (u.floor(), v.floor());
            let (fx, fy) = (u - x0, v - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            for (c, value) in pixel.iter_mut().enumerate() {
                let top = sample(x0, y0, c) * (1.0 - fx) + sample(x0 + 1, y0, c) * fx;
                let bottom = sample(x0, y0 + 1, c) * (1.0 - fx) + sample(x0 + 1, y0 + 1, c) * fx;
                *value = (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    });
    if alpha {
        DynamicImage::ImageRgba8(image::RgbaImage::from_raw(dw as u32, dh as u32, out).expect("sized above"))
    } else {
        DynamicImage::ImageRgb8(image::RgbImage::from_raw(dw as u32, dh as u32, out).expect("sized above"))
    }
}

/// Cut `rect` out of `img`. Parts of the rectangle outside the photo are
/// filled with `fill`.
pub fn crop_padded(img: &DynamicImage, rect: CropRect, fill: PadColor) -> DynamicImage {
    let (iw, ih) = (img.width() as i64, img.height() as i64);
    let (w, h) = (rect.w.clamp(1, MAX_SIDE), rect.h.clamp(1, MAX_SIDE));
    let (x, y) = (rect.x as i64, rect.y as i64);
    if x >= 0 && y >= 0 && x + w as i64 <= iw && y + h as i64 <= ih {
        return img.crop_imm(x as u32, y as u32, w, h);
    }
    // The part of the rectangle that overlaps the photo, if any.
    let (left, top) = (x.max(0), y.max(0));
    let (right, bottom) = ((x + w as i64).min(iw), (y + h as i64).min(ih));
    let fill_px = fill_rgba(fill);
    let overlap = (right > left && bottom > top)
        .then(|| img.crop_imm(left as u32, top as u32, (right - left) as u32, (bottom - top) as u32));
    if fill == PadColor::Transparent || img.color().has_alpha() {
        let mut canvas = image::RgbaImage::from_pixel(w, h, image::Rgba(fill_px));
        if let Some(part) = overlap {
            image::imageops::replace(&mut canvas, &part.to_rgba8(), left - x, top - y);
        }
        DynamicImage::ImageRgba8(canvas)
    } else {
        let mut canvas = image::RgbImage::from_pixel(w, h, image::Rgb([fill_px[0], fill_px[1], fill_px[2]]));
        if let Some(part) = overlap {
            image::imageops::replace(&mut canvas, &part.to_rgb8(), left - x, top - y);
        }
        DynamicImage::ImageRgb8(canvas)
    }
}

/// Apply every per-photo adjustment. `scale` is how much smaller `img` is
/// than the real photo (1.0 for the real thing, less for previews), so the
/// crop rectangle, which is in real pixels, can be scaled to match.
pub fn apply_edit(img: DynamicImage, edit: &Edit, scale: f64, fill: PadColor) -> DynamicImage {
    let mut image = to_8bit(apply_ops(img, &edit.ops));
    if edit.has_angle() {
        image = rotate_free(&image, edit.angle, fill);
    }
    if let Some(crop) = edit.crop {
        let s = |v: f64| (v * scale).round();
        let rect = CropRect {
            x: s(crop.x as f64) as i32,
            y: s(crop.y as f64) as i32,
            w: s(crop.w as f64).max(1.0) as u32,
            h: s(crop.h as f64).max(1.0) as u32,
        };
        if (rect.x, rect.y, rect.w, rect.h) != (0, 0, image.width(), image.height()) {
            image = crop_padded(&image, rect, fill);
        }
    }
    image
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutFormat {
    Jpeg,
    Png,
    WebP,
    Avif,
    Tiff,
    Bmp,
    Gif,
    Tga,
    Qoi,
}

impl OutFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::WebP => "webp",
            Self::Avif => "avif",
            Self::Tiff => "tif",
            Self::Bmp => "bmp",
            Self::Gif => "gif",
            Self::Tga => "tga",
            Self::Qoi => "qoi",
        }
    }

    pub fn has_quality(self) -> bool {
        matches!(self, Self::Jpeg | Self::WebP | Self::Avif)
    }

    /// The format to write when the user keeps "same as original", if the
    /// app can write that format at all.
    fn from_source(format: ImageFormat) -> Option<Self> {
        Some(match format {
            ImageFormat::Jpeg => Self::Jpeg,
            ImageFormat::Png => Self::Png,
            ImageFormat::WebP => Self::WebP,
            ImageFormat::Avif => Self::Avif,
            ImageFormat::Tiff => Self::Tiff,
            ImageFormat::Bmp => Self::Bmp,
            ImageFormat::Gif => Self::Gif,
            ImageFormat::Tga => Self::Tga,
            ImageFormat::Qoi => Self::Qoi,
            _ => return None,
        })
    }

    /// Formats the app can only read (HEIC, RAW, JPEG XL, ...) are saved as
    /// JPEG, or PNG when they have transparency.
    pub fn resolve(choice: FormatChoice, keep: Option<Self>, has_alpha: bool) -> Self {
        match choice {
            FormatChoice::Same => keep.unwrap_or(if has_alpha { Self::Png } else { Self::Jpeg }),
            FormatChoice::Jpeg => Self::Jpeg,
            FormatChoice::Png => Self::Png,
            FormatChoice::WebP => Self::WebP,
            FormatChoice::Avif => Self::Avif,
            FormatChoice::Tiff => Self::Tiff,
            FormatChoice::Bmp => Self::Bmp,
            FormatChoice::Gif => Self::Gif,
        }
    }
}

pub struct Loaded {
    /// Pixels with the EXIF orientation already applied.
    pub image: DynamicImage,
    /// What "same format" means for this photo; `None` if it can't be written back.
    pub keep: Option<OutFormat>,
    pub icc: Option<Vec<u8>>,
    /// Raw EXIF (TIFF) block with the orientation tag reset.
    pub exif: Option<Vec<u8>>,
}

fn is_jxl(header: &[u8]) -> bool {
    header.starts_with(&[0xFF, 0x0A]) || header.starts_with(&[0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A])
}

fn is_avif(header: &[u8]) -> bool {
    header.len() >= 12 && &header[4..8] == b"ftyp" && matches!(&header[8..12], b"avif" | b"avis")
}

fn is_heif(header: &[u8]) -> bool {
    header.len() >= 12
        && &header[4..8] == b"ftyp"
        && matches!(
            &header[8..12],
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"hevm" | b"hevs" | b"mif1" | b"msf1"
        )
}

fn load_heic(path: &Path) -> Result<Loaded> {
    use heic::{DecoderConfig, ImageInfo, PixelLayout};
    let data = std::fs::read(path)?;
    let config = DecoderConfig::new();
    let alpha = ImageInfo::from_bytes(&data).map(|info| info.has_alpha).unwrap_or(false);
    let layout = if alpha { PixelLayout::Rgba8 } else { PixelLayout::Rgb8 };
    // The decoder applies the rotation and mirroring stored in the file.
    let out = config.decode(&data, layout).map_err(|e| anyhow!("Can't read this HEIC: {e}"))?;
    let bad = || anyhow!("Can't read this HEIC");
    let image = if alpha {
        DynamicImage::ImageRgba8(image::RgbaImage::from_raw(out.width, out.height, out.data).ok_or_else(bad)?)
    } else {
        DynamicImage::ImageRgb8(image::RgbImage::from_raw(out.width, out.height, out.data).ok_or_else(bad)?)
    };
    let icc = config.extract_icc(&data).ok().flatten();
    let mut exif = config.extract_exif(&data).ok().flatten().map(|bytes| bytes.into_owned());
    if let Some(chunk) = exif.as_mut() {
        let _ = Orientation::remove_from_exif_chunk(chunk);
    }
    Ok(Loaded { image, keep: None, icc, exif })
}

fn from_decoder(mut decoder: impl ImageDecoder, keep: Option<OutFormat>) -> Result<Loaded> {
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut exif = decoder.exif_metadata().ok().flatten();
    if let Some(chunk) = exif.as_mut() {
        let _ = Orientation::remove_from_exif_chunk(chunk);
    }
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(Loaded { image, keep, icc, exif })
}

fn load_avif(path: &Path) -> Result<Loaded> {
    use avif_decode::Image;
    let data = std::fs::read(path)?;
    let decoded = avif_decode::Decoder::from_avif(&data)
        .and_then(|d| d.to_image())
        .map_err(|e| anyhow!("Can't read this AVIF: {e}"))?;
    fn bad() -> anyhow::Error {
        anyhow!("Can't read this AVIF")
    }
    let image = match decoded {
        Image::Rgb8(img) => {
            let (w, h) = (img.width() as u32, img.height() as u32);
            let raw: Vec<u8> = img.pixels().flat_map(|p| [p.r, p.g, p.b]).collect();
            DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, raw).ok_or_else(bad)?)
        }
        Image::Rgba8(img) => {
            let (w, h) = (img.width() as u32, img.height() as u32);
            let raw: Vec<u8> = img.pixels().flat_map(|p| [p.r, p.g, p.b, p.a]).collect();
            DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, raw).ok_or_else(bad)?)
        }
        Image::Rgb16(img) => {
            let (w, h) = (img.width() as u32, img.height() as u32);
            let raw: Vec<u16> = img.pixels().flat_map(|p| [p.r, p.g, p.b]).collect();
            DynamicImage::ImageRgb16(image::ImageBuffer::from_raw(w, h, raw).ok_or_else(bad)?)
        }
        Image::Rgba16(img) => {
            let (w, h) = (img.width() as u32, img.height() as u32);
            let raw: Vec<u16> = img.pixels().flat_map(|p| [p.r, p.g, p.b, p.a]).collect();
            DynamicImage::ImageRgba16(image::ImageBuffer::from_raw(w, h, raw).ok_or_else(bad)?)
        }
        Image::Gray8(img) => {
            let (w, h) = (img.width() as u32, img.height() as u32);
            let raw: Vec<u8> = img.pixels().map(|p| p.value()).collect();
            DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, raw).ok_or_else(bad)?)
        }
        Image::Gray16(img) => {
            let (w, h) = (img.width() as u32, img.height() as u32);
            let raw: Vec<u16> = img.pixels().map(|p| p.value()).collect();
            DynamicImage::ImageLuma16(image::ImageBuffer::from_raw(w, h, raw).ok_or_else(bad)?)
        }
    };
    Ok(Loaded { image, keep: Some(OutFormat::Avif), icc: None, exif: None })
}

fn load_builtin(path: &Path) -> Result<Loaded> {
    use std::io::Read;
    let mut header = [0u8; 16];
    let read = std::fs::File::open(path)
        .with_context(|| format!("Can't open {}", path.display()))?
        .read(&mut header)?;
    let header = &header[..read];
    if is_avif(header) {
        return load_avif(path);
    }
    if is_heif(header) {
        return load_heic(path);
    }
    if is_jxl(header) {
        let file = std::io::BufReader::new(std::fs::File::open(path)?);
        let decoder = jxl_oxide::integration::JxlDecoder::new(file)?;
        // jxl-oxide already applies the orientation stored in the file.
        let mut loaded = from_decoder(decoder, None)?;
        loaded.exif = None;
        return Ok(loaded);
    }
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let format = reader.format().ok_or_else(|| anyhow!("This isn't a photo format the app can read"))?;
    from_decoder(reader.into_decoder()?, OutFormat::from_source(format))
}

pub fn load(path: &Path) -> Result<Loaded> {
    match load_builtin(path) {
        Ok(loaded) => Ok(loaded),
        Err(error) => system_fallback(path, error),
    }
}

/// Second chance through the operating system's codecs.
#[cfg(windows)]
fn system_fallback(path: &Path, error: anyhow::Error) -> Result<Loaded> {
    match super::wic::decode(path) {
        Ok(image) => Ok(Loaded { image, keep: None, icc: None, exif: None }),
        Err(system) => {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if SYSTEM_EXTENSIONS.contains(&ext.as_str()) {
                bail!("Windows has no codec for .{ext} files. Install “Raw Image Extension” from the Microsoft Store. ({system})")
            }
            Err(error)
        }
    }
}

#[cfg(not(windows))]
fn system_fallback(_path: &Path, error: anyhow::Error) -> Result<Loaded> {
    Err(error)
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
    /// Final size when the photo is centred on a larger canvas (bars mode).
    pub canvas: Option<(u32, u32)>,
}

impl Geometry {
    fn full(sw: u32, sh: u32, out_w: u32, out_h: u32) -> Self {
        Self { x: 0.0, y: 0.0, w: sw as f64, h: sh as f64, out_w, out_h, canvas: None }
    }

    pub fn is_identity(&self, sw: u32, sh: u32) -> bool {
        self.x == 0.0
            && self.y == 0.0
            && self.w == sw as f64
            && self.h == sh as f64
            && self.out_w == sw
            && self.out_h == sh
    }

    /// Pixel size of the finished photo.
    pub fn final_size(&self) -> (u32, u32) {
        self.canvas.unwrap_or((self.out_w, self.out_h))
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

/// Size that fits inside `width` x `height` (zero = unconstrained), exact on
/// the constraining side so rounding never produces 1919 instead of 1920.
fn fit_inside(sw: u32, sh: u32, width: u32, height: u32, no_upscale: bool) -> (u32, u32) {
    let (fw, fh) = (sw as f64, sh as f64);
    let sx = if width > 0 { width as f64 / fw } else { f64::INFINITY };
    let sy = if height > 0 { height as f64 / fh } else { f64::INFINITY };
    let mut scale = sx.min(sy);
    if no_upscale {
        scale = scale.min(1.0);
    }
    let (mut ow, mut oh) = (round_dim(fw * scale), round_dim(fh * scale));
    if scale == sx && width > 0 {
        ow = width;
    }
    if scale == sy && height > 0 {
        oh = height;
    }
    (ow, oh)
}

pub fn geometry(sw: u32, sh: u32, spec: &ResizeSpec, no_upscale: bool) -> Geometry {
    let (fw, fh) = (sw as f64, sh as f64);
    if !spec.is_valid() {
        return Geometry::full(sw, sh, sw, sh);
    }
    match spec.mode {
        ResizeMode::Original => Geometry::full(sw, sh, sw, sh),
        ResizeMode::Fit => {
            let (ow, oh) = fit_inside(sw, sh, spec.width, spec.height, no_upscale);
            Geometry::full(sw, sh, ow, oh)
        }
        ResizeMode::Pad => {
            let (ow, oh) = fit_inside(sw, sh, spec.width, spec.height, no_upscale);
            let (ow, oh) = (ow.min(spec.width), oh.min(spec.height));
            let canvas = (spec.width, spec.height);
            Geometry { canvas: ((ow, oh) != canvas).then_some(canvas), ..Geometry::full(sw, sh, ow, oh) }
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
            Geometry { x, y, w, h, out_w: spec.width, out_h: spec.height, canvas: None }
        }
        ResizeMode::Ratio => {
            let (_, _, w, h) = centre_crop(sw, sh, spec.width as f64 / spec.height as f64);
            // Whole pixels, so nothing is resampled.
            let (ow, oh) = (round_dim(w).min(sw), round_dim(h).min(sh));
            Geometry {
                x: ((sw - ow) / 2) as f64,
                y: ((sh - oh) / 2) as f64,
                w: ow as f64,
                h: oh as f64,
                out_w: ow,
                out_h: oh,
                canvas: None,
            }
        }
    }
}

/// Final pixel size for a photo of `w` x `h` with `edit` and `spec` applied.
pub fn predicted_size(w: u32, h: u32, edit: &Edit, spec: &ResizeSpec, no_upscale: bool) -> (u32, u32) {
    let (w, h) = edit.output_size(w, h);
    geometry(w, h, spec, no_upscale).final_size()
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

fn to_8bit(img: DynamicImage) -> DynamicImage {
    match img {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_) => img,
        // HDR and EXR store linear light; viewers expect sRGB.
        DynamicImage::ImageRgb32F(f) => {
            let raw: Vec<u8> = f.as_raw().iter().map(|v| linear_to_srgb(*v)).collect();
            DynamicImage::ImageRgb8(image::RgbImage::from_raw(f.width(), f.height(), raw).expect("same size"))
        }
        DynamicImage::ImageRgba32F(f) => {
            let raw: Vec<u8> = f
                .as_raw()
                .chunks_exact(4)
                .flat_map(|p| {
                    [linear_to_srgb(p[0]), linear_to_srgb(p[1]), linear_to_srgb(p[2]), (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8]
                })
                .collect();
            DynamicImage::ImageRgba8(image::RgbaImage::from_raw(f.width(), f.height(), raw).expect("same size"))
        }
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

/// Centre `img` on a `w` x `h` canvas filled with the bar colour.
fn add_bars(img: &DynamicImage, (w, h): (u32, u32), color: PadColor) -> DynamicImage {
    let x = ((w - img.width().min(w)) / 2) as i64;
    let y = ((h - img.height().min(h)) / 2) as i64;
    let fill = fill_rgba(color);
    if color == PadColor::Transparent || img.color().has_alpha() {
        let mut canvas = image::RgbaImage::from_pixel(w, h, image::Rgba(fill));
        image::imageops::replace(&mut canvas, &img.to_rgba8(), x, y);
        DynamicImage::ImageRgba8(canvas)
    } else {
        let mut canvas = image::RgbImage::from_pixel(w, h, image::Rgb([fill[0], fill[1], fill[2]]));
        image::imageops::replace(&mut canvas, &img.to_rgb8(), x, y);
        DynamicImage::ImageRgb8(canvas)
    }
}

/// Quick, lower quality downscale used for thumbnails and previews.
pub fn thumbnail(src: &DynamicImage, max_side: u32) -> DynamicImage {
    let (w, h) = (src.width().max(1), src.height().max(1));
    let scale = (max_side as f64 / w.max(h) as f64).min(1.0);
    let (tw, th) = (round_dim(w as f64 * scale), round_dim(h as f64 * scale));
    let src = match src {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_) => std::borrow::Cow::Borrowed(src),
        other => std::borrow::Cow::Owned(to_8bit(other.clone())),
    };
    if (tw, th) == (w, h) {
        return src.into_owned();
    }
    let mut dst = DynamicImage::new(tw, th, src.color());
    let options = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Bilinear))
        .use_alpha(true);
    match fir::Resizer::new().resize(&*src, &mut dst, &options) {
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
        OutFormat::Avif => {
            use image::ImageEncoder;
            // Speed 8 keeps a 2 MP photo around a second; slower settings gain little.
            let mut encoder = image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut buf, 8, quality);
            if let Some(exif) = meta.exif {
                let _ = encoder.set_exif_metadata(exif.to_vec());
            }
            if img.color().has_alpha() {
                let rgba = img.to_rgba8();
                encoder.write_image(&rgba, rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)?;
            } else {
                let rgb = img.to_rgb8();
                encoder.write_image(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)?;
            }
        }
        OutFormat::Bmp => img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Bmp)?,
        OutFormat::Gif => {
            DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut Cursor::new(&mut buf), ImageFormat::Gif)?
        }
        OutFormat::Tiff => img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Tiff)?,
        OutFormat::Tga => img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Tga)?,
        OutFormat::Qoi => img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Qoi)?,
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
    pub bars: PadColor,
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
            bars: settings.bar_color,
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
    let Loaded { image, keep, icc, exif } = loaded;
    let image = apply_edit(image, edit, 1.0, opts.bars);
    let g = geometry(image.width(), image.height(), &opts.spec, opts.no_upscale);
    let mut out = resample(&image, &g)?;
    drop(image);
    if let Some(canvas) = g.canvas {
        out = add_bars(&out, canvas, opts.bars);
    }
    let format = OutFormat::resolve(opts.format, keep, out.color().has_alpha());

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
            bars: PadColor::Black,
        }
    }

    fn gradient(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| {
            Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, ((x * 7 + y * 13) % 256) as u8])
        }))
    }

    fn loaded(image: DynamicImage, format: ImageFormat) -> Loaded {
        Loaded { image, keep: OutFormat::from_source(format), icc: None, exif: None }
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
        let edit = Edit { ops: vec![Op::RotateCw], angle: 0.0, crop: Some(CropRect { x: 10, y: 20, w: 100, h: 200 }) };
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
        let edit = Edit { ops: vec![], angle: 0.0, crop: Some(CropRect { x: 50, y: 10, w: 60, h: 40 }) };
        let mut o = opts(ResizeSpec::ORIGINAL);
        o.format = FormatChoice::Png;
        let r = render(loaded(src.clone(), ImageFormat::Png), &edit, &o).unwrap();
        let back = decode(&r.bytes).to_rgb8();
        assert_eq!(back.get_pixel(0, 0), src.to_rgb8().get_pixel(50, 10));
        assert_eq!(back.get_pixel(59, 39), src.to_rgb8().get_pixel(109, 49));
    }

    #[test]
    fn a_crop_reaching_past_the_photo_is_padded() {
        let red = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 60, Rgb([240, 10, 10])));
        // 20 px of empty space on every side.
        let edit = Edit { ops: vec![], angle: 0.0, crop: Some(CropRect { x: -20, y: -20, w: 140, h: 100 }) };
        assert_eq!(edit.output_size(100, 60), (140, 100));
        for (bars, want) in [(PadColor::Black, [0, 0, 0, 255]), (PadColor::White, [255, 255, 255, 255]), (PadColor::Transparent, [0, 0, 0, 0])] {
            let mut o = opts(ResizeSpec::ORIGINAL);
            o.format = FormatChoice::Png;
            o.bars = bars;
            let r = render(loaded(red.clone(), ImageFormat::Png), &edit, &o).unwrap();
            assert_eq!((r.width, r.height), (140, 100));
            let back = decode(&r.bytes).to_rgba8();
            assert_eq!(back.get_pixel(5, 5).0, want, "{bars:?} corner");
            assert_eq!(back.get_pixel(135, 95).0, want, "{bars:?} far corner");
            assert_eq!(back.get_pixel(20, 20).0, [240, 10, 10, 255], "{bars:?} photo starts at the offset");
            assert_eq!(back.get_pixel(119, 79).0, [240, 10, 10, 255], "{bars:?} photo ends at the offset");
        }
        // Entirely outside the photo: just empty space, never a panic.
        let outside = crop_padded(&red, CropRect { x: 500, y: 500, w: 10, h: 10 }, PadColor::White).to_rgb8();
        assert_eq!(outside.get_pixel(5, 5), &Rgb([255, 255, 255]));
    }

    #[test]
    fn free_rotation_turns_clockwise_and_grows_the_canvas() {
        // A quarter turn done the slow way must match the exact one.
        let mut img = RgbImage::from_pixel(40, 20, Rgb([0, 0, 0]));
        for y in 0..10 {
            for x in 0..20 {
                img.put_pixel(x, y, Rgb([255, 0, 0])); // red top-left quarter
            }
        }
        let img = DynamicImage::ImageRgb8(img);
        assert_eq!(rotated_size(40, 20, 90.0), (20, 40));
        let slow = rotate_free(&img, 90.0, PadColor::Black).to_rgb8();
        let exact = img.rotate90().to_rgb8();
        assert_eq!(slow.dimensions(), exact.dimensions());
        for (x, y) in [(15, 5), (5, 5), (15, 30), (5, 30)] {
            assert_eq!(slow.get_pixel(x, y), exact.get_pixel(x, y), "at {x},{y}");
        }

        // 45 degrees: a bigger canvas, photo in the middle, fill in the corners.
        let white = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 100, Rgb([255, 255, 255])));
        let (w, h) = rotated_size(100, 100, 45.0);
        assert_eq!((w, h), (141, 141));
        let turned = rotate_free(&white, 45.0, PadColor::Black).to_rgb8();
        assert_eq!(turned.dimensions(), (141, 141));
        assert_eq!(turned.get_pixel(70, 70), &Rgb([255, 255, 255]));
        assert_eq!(turned.get_pixel(2, 2), &Rgb([0, 0, 0]));
        assert_eq!(turned.get_pixel(138, 2), &Rgb([0, 0, 0]));

        // No angle means no work and no change.
        assert_eq!(rotate_free(&white, 0.0, PadColor::Black).to_rgb8(), white.to_rgb8());
        let edit = Edit { ops: vec![Op::RotateCw], angle: 45.0, crop: None };
        assert_eq!(edit.canvas_size(200, 100), rotated_size(100, 200, 45.0));
        assert!(!edit.is_empty());
    }

    #[test]
    fn previews_scale_the_crop_with_the_picture() {
        let img = gradient(400, 200);
        let edit = Edit { ops: vec![], angle: 0.0, crop: Some(CropRect { x: 100, y: 50, w: 200, h: 100 }) };
        let full = apply_edit(img.clone(), &edit, 1.0, PadColor::Black);
        let half = apply_edit(thumbnail(&img, 200), &edit, 0.5, PadColor::Black);
        assert_eq!((full.width(), full.height()), (200, 100));
        assert_eq!((half.width(), half.height()), (100, 50));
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
        assert!(is_supported(Path::new("IMG_0001.HEIC")));
        assert!(is_supported(Path::new("x.jxl")));
        assert!(!is_supported(Path::new("x.txt")));
        assert!(!is_supported(Path::new("noext")));
        assert_eq!(is_supported(Path::new("x.cr2")), cfg!(windows));
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
    }

    /// The fixtures are a 96 x 64 picture with red, green, blue and white quadrants.
    fn assert_quadrants(img: &DynamicImage, what: &str) {
        let rgb = img.to_rgb8();
        assert_eq!(rgb.dimensions(), (96, 64), "{what}");
        let near = |p: &Rgb<u8>, want: [u8; 3]| p.0.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() < 40);
        assert!(near(rgb.get_pixel(20, 12), [220, 30, 30]), "{what} red {:?}", rgb.get_pixel(20, 12));
        assert!(near(rgb.get_pixel(70, 12), [30, 200, 30]), "{what} green {:?}", rgb.get_pixel(70, 12));
        assert!(near(rgb.get_pixel(20, 50), [30, 30, 220]), "{what} blue {:?}", rgb.get_pixel(20, 50));
        assert!(near(rgb.get_pixel(70, 50), [255, 255, 255]), "{what} white {:?}", rgb.get_pixel(70, 50));
    }

    #[test]
    fn reads_heic_avif_and_jpeg_xl_made_by_other_encoders() {
        for (name, keep) in [("sample.heic", None), ("sample.avif", Some(OutFormat::Avif)), ("sample.jxl", None)] {
            let loaded = load(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert_eq!(loaded.keep, keep, "{name}");
            assert_quadrants(&loaded.image, name);
        }
    }

    #[test]
    fn read_only_formats_are_saved_as_jpeg_by_default() {
        for name in ["sample.heic", "sample.jxl"] {
            let r = render_file(&fixture(name), &Edit::default(), &opts(ResizeSpec::percent(50.0))).unwrap();
            assert_eq!(r.format, OutFormat::Jpeg, "{name}");
            assert_eq!((r.width, r.height), (48, 32));
        }
    }

    #[test]
    fn avif_round_trips_through_our_own_encoder() {
        let dir = tempfile::tempdir().unwrap();
        let mut o = opts(ResizeSpec::ORIGINAL);
        o.format = FormatChoice::Avif;
        o.quality = 90;
        let r = render_file(&fixture("sample.jxl"), &Edit::default(), &o).unwrap();
        assert_eq!(r.format.extension(), "avif");
        let path = dir.path().join("out.avif");
        std::fs::write(&path, &r.bytes).unwrap();
        assert_quadrants(&load(&path).unwrap().image, "avif round trip");
    }

    #[test]
    fn reads_and_keeps_the_less_common_formats() {
        let dir = tempfile::tempdir().unwrap();
        let src = gradient(60, 40);
        for (ext, keep) in [
            ("tga", Some(OutFormat::Tga)),
            ("qoi", Some(OutFormat::Qoi)),
            ("ppm", None),
            ("ico", None),
            ("ff", None),
            ("exr", None),
            ("hdr", None),
        ] {
            let path = dir.path().join(format!("in.{ext}"));
            if matches!(ext, "exr" | "hdr") {
                DynamicImage::ImageRgb32F(src.to_rgb32f()).save(&path).unwrap();
            } else if ext == "ff" {
                DynamicImage::ImageRgba16(src.to_rgba16()).save(&path).unwrap();
            } else if ext == "ico" {
                DynamicImage::ImageRgba8(src.to_rgba8()).save(&path).unwrap();
            } else {
                src.save(&path).unwrap();
            }
            let loaded = load(&path).unwrap_or_else(|e| panic!("{ext}: {e:#}"));
            assert_eq!(loaded.keep, keep, "{ext}");
            assert_eq!((loaded.image.width(), loaded.image.height()), (60, 40), "{ext}");
            let r = render(loaded, &Edit::default(), &opts(ResizeSpec::percent(50.0))).unwrap();
            assert_eq!((r.width, r.height), (30, 20), "{ext}");
            let expect = keep.unwrap_or(if ext == "ico" || ext == "ff" { OutFormat::Png } else { OutFormat::Jpeg });
            assert_eq!(r.format, expect, "{ext}");
        }
    }

    #[test]
    fn linear_light_formats_are_converted_for_display() {
        let grey = image::Rgb32FImage::from_pixel(8, 8, image::Rgb([0.5f32, 0.5, 0.5]));
        let out = to_8bit(DynamicImage::ImageRgb32F(grey)).to_rgb8();
        // 0.5 in linear light is a light grey (188), not mid grey (128).
        assert_eq!(out.get_pixel(0, 0), &Rgb([188, 188, 188]));
    }

    #[test]
    fn bars_mode_is_exact_and_centred() {
        let s = spec(ResizeMode::Pad, 400, 400);
        let g = geometry(200, 100, &s, false);
        assert_eq!((g.out_w, g.out_h, g.canvas), (400, 200, Some((400, 400))));
        // Small photos are not enlarged, just centred.
        let g = geometry(200, 100, &s, true);
        assert_eq!((g.out_w, g.out_h, g.canvas), (200, 100, Some((400, 400))));
        // Already the right shape: no bars at all.
        let g = geometry(800, 800, &s, true);
        assert_eq!((g.out_w, g.out_h, g.canvas), (400, 400, None));
        assert_eq!(predicted_size(200, 100, &Edit::default(), &s, true), (400, 400));

        let red = DynamicImage::ImageRgb8(RgbImage::from_pixel(200, 100, Rgb([250, 0, 0])));
        let mut o = opts(s);
        o.format = FormatChoice::Png;
        o.no_upscale = false;
        for (color, want) in [(PadColor::Black, [0, 0, 0, 255]), (PadColor::White, [255, 255, 255, 255]), (PadColor::Transparent, [0, 0, 0, 0])] {
            o.bars = color;
            let r = render(loaded(red.clone(), ImageFormat::Png), &Edit::default(), &o).unwrap();
            assert_eq!((r.width, r.height), (400, 400));
            let back = decode(&r.bytes).to_rgba8();
            assert_eq!(back.get_pixel(200, 20).0, want, "{color:?} top bar");
            assert_eq!(back.get_pixel(200, 380).0, want, "{color:?} bottom bar");
            assert_eq!(back.get_pixel(200, 200).0, [250, 0, 0, 255], "{color:?} photo");
            assert_eq!(back.get_pixel(5, 200).0, [250, 0, 0, 255], "{color:?} reaches the sides");
        }
    }
}
