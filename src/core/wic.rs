//! Decoding through the Windows Imaging Component, i.e. whatever codecs the
//! PC has installed: HEIC/HEIF, camera RAW, JPEG XR and so on.

use anyhow::{anyhow, bail, Result};
use image::DynamicImage;
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Foundation::GENERIC_ACCESS_RIGHTS;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

const GENERIC_READ: GENERIC_ACCESS_RIGHTS = GENERIC_ACCESS_RIGHTS(0x8000_0000);

/// Decode the first frame of `path` to 8-bit pixels. The system codecs for
/// HEIC and RAW already rotate the picture upright, so no orientation is
/// applied afterwards.
pub fn decode(path: &Path) -> Result<DynamicImage> {
    unsafe {
        // Worker threads start without COM. A thread that already has it (in
        // either mode) reports that harmlessly, so the result is ignored.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let name = HSTRING::from(path.as_os_str());
        let decoder = factory.CreateDecoderFromFilename(&name, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut width, mut height) = (0u32, 0u32);
        converter.GetSize(&mut width, &mut height)?;
        let bytes = width as u64 * height as u64 * 4;
        if width == 0 || height == 0 || bytes > u32::MAX as u64 {
            bail!("Unsupported image size {width} × {height}");
        }
        let mut pixels = vec![0u8; bytes as usize];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        let rgba = image::RgbaImage::from_raw(width, height, pixels).ok_or_else(|| anyhow!("Unexpected pixel data"))?;
        // Photos are opaque; dropping the unused alpha keeps JPEG the natural output.
        if rgba.pixels().all(|p| p[3] == 255) {
            Ok(DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba).to_rgb8()))
        } else {
            Ok(DynamicImage::ImageRgba8(rgba))
        }
    }
}
