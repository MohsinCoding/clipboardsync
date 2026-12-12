//! Decodes whatever image format the phone sent (PNG, JPEG, GIF, HEIC, WebP, …) with Windows
//! Imaging Component, which ships with Windows, so no image library is bundled. HEIC/WebP need
//! the free "HEIF/WebP Image Extensions" from the Microsoft Store (preinstalled on most Windows 11).

use windows::core::{w, Interface, Result};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream, PropVariantClear, PROPVARIANT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STREAM_SEEK_END};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Variant::VT_UI2;

pub struct Decoded {
    /// CF_DIB: BITMAPINFOHEADER + bottom-up 32bpp pixels (transparency flattened onto white).
    pub dib: Vec<u8>,
    /// Original bytes when the source was a PNG, for apps that read the "PNG" clipboard format
    /// (keeps transparency in browsers, Discord, Office, …).
    pub png: Option<Vec<u8>>,
}

pub fn decode(data: &[u8]) -> Option<Decoded> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = decode_inner(data).ok();
        if com.is_ok() {
            CoUninitialize();
        }
        result
    }
}

unsafe fn decode_inner(data: &[u8]) -> Result<Decoded> {
    let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let stream = factory.CreateStream()?;
    stream.InitializeFromMemory(data)?;
    let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
    let container = decoder.GetContainerFormat()?;
    let frame = decoder.GetFrame(0)?;
    let mut source: IWICBitmapSource = frame.cast()?;

    // JPEG pixels are stored unrotated with an EXIF orientation tag; bake it in so the picture
    // isn't sideways on Windows. (HEIF decoders already apply rotation themselves.)
    if container == GUID_ContainerFormatJpeg {
        if let Some(transform) = exif_transform(&frame) {
            let rotator = factory.CreateBitmapFlipRotator()?;
            rotator.Initialize(&source, transform)?;
            source = rotator.cast()?;
        }
    }

    let converter = factory.CreateFormatConverter()?;
    converter.Initialize(&source, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    let (mut width, mut height) = (0u32, 0u32);
    converter.GetSize(&mut width, &mut height)?;
    let stride = width as usize * 4;
    let mut pixels = vec![0u8; stride * height as usize];
    converter.CopyPixels(std::ptr::null(), stride as u32, &mut pixels)?;

    Ok(Decoded {
        dib: to_dib(&pixels, width, height),
        png: (container == GUID_ContainerFormatPng).then(|| data.to_vec()),
    })
}

unsafe fn exif_transform(frame: &IWICBitmapFrameDecode) -> Option<WICBitmapTransformOptions> {
    let reader = frame.GetMetadataQueryReader().ok()?;
    let mut value = PROPVARIANT::default();
    reader.GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut value).ok()?;
    let inner = &value.Anonymous.Anonymous;
    let orientation = if inner.vt == VT_UI2 { inner.Anonymous.uiVal } else { 1 };
    let _ = PropVariantClear(&mut value);

    let combine = |a: WICBitmapTransformOptions, b: WICBitmapTransformOptions| WICBitmapTransformOptions(a.0 | b.0);
    Some(match orientation {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => combine(WICBitmapTransformRotate90, WICBitmapTransformFlipHorizontal),
        6 => WICBitmapTransformRotate90,
        7 => combine(WICBitmapTransformRotate270, WICBitmapTransformFlipHorizontal),
        8 => WICBitmapTransformRotate270,
        _ => return None,
    })
}

/// A clipboard DIB (CF_DIB / CF_DIBV5, 24 or 32 bpp) → PNG bytes, for sending a PC image to the phone.
pub fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let (width, height, bgra) = dib_to_bgra(dib)?;
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = encode_png(width, height, &bgra).ok();
        if com.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Parses an uncompressed 24/32-bpp DIB into top-down BGRA.
fn dib_to_bgra(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let u32_at = |o: usize| dib.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let header_size = u32_at(0)? as usize;
    let width = u32_at(4)? as i32;
    let height = u32_at(8)? as i32;
    let bpp = u16::from_le_bytes([*dib.get(14)?, *dib.get(15)?]) as usize;
    let compression = u32_at(16)?;
    let colors_used = u32_at(32)? as usize;
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;
    if width <= 0 || height == 0 || !(bpp == 24 || bpp == 32) || !(compression == BI_RGB || compression == BI_BITFIELDS) {
        return None;
    }
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    let mut offset = header_size + colors_used * 4;
    if compression == BI_BITFIELDS && header_size == 40 {
        offset += 12; // the three colour masks follow a plain BITMAPINFOHEADER
    }
    let stride = (w * bpp / 8 + 3) & !3;
    let pixels = dib.get(offset..offset + stride * h)?;

    // Only trust the alpha channel when the header declares one (BITMAPV5HEADER alpha mask) and
    // it's actually used; plain 32-bpp DIBs usually leave it as 0, which would mean "invisible".
    let alpha_mask = if header_size >= 56 { u32_at(52)? } else { 0 };
    let use_alpha = bpp == 32 && alpha_mask != 0 && pixels.chunks_exact(4).any(|p| p[3] != 0);

    let mut out = vec![0u8; w * h * 4];
    let px = bpp / 8;
    for y in 0..h {
        let src_row = if height > 0 { h - 1 - y } else { y }; // positive height = bottom-up
        let row = &pixels[src_row * stride..src_row * stride + w * px];
        for (x, src) in row.chunks_exact(px).enumerate() {
            let dst = &mut out[(y * w + x) * 4..][..4];
            dst[..3].copy_from_slice(&src[..3]);
            dst[3] = if use_alpha { src[3] } else { 255 };
        }
    }
    Some((w as u32, h as u32, out))
}

unsafe fn encode_png(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>> {
    let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let bitmap = factory.CreateBitmapFromMemory(width, height, &GUID_WICPixelFormat32bppBGRA, width * 4, bgra)?;
    let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
    let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
    encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
    let (mut frame, mut options) = (None, None);
    encoder.CreateNewFrame(&mut frame, &mut options)?;
    let frame = frame.ok_or_else(windows::core::Error::empty)?;
    frame.Initialize(options.as_ref())?;
    frame.WriteSource(&bitmap, std::ptr::null())?;
    frame.Commit()?;
    encoder.Commit()?;

    let mut len = 0u64;
    stream.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
    let mem = GetHGlobalFromStream(&stream)?;
    let src = GlobalLock(mem);
    if src.is_null() {
        return Err(windows::core::Error::from_thread());
    }
    let png = std::slice::from_raw_parts(src.cast::<u8>(), len as usize).to_vec();
    let _ = GlobalUnlock(mem);
    Ok(png)
}

/// Top-down BGRA → CF_DIB (bottom-up, opaque, alpha composited onto white).
fn to_dib(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let stride = width as usize * 4;
    let size = stride * height as usize;
    let mut out = Vec::with_capacity(40 + size);
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes()); // positive = bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bit count
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]); // resolution + palette fields
    for row in pixels.chunks_exact(stride).rev() {
        for px in row.chunks_exact(4) {
            let a = px[3] as u32;
            let blend = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
            out.extend_from_slice(&[blend(px[0]), blend(px[1]), blend(px[2]), 255]);
        }
    }
    out
}
