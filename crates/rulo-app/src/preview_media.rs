//! Native off-thread image, SVG, PDF, and macOS `.app` bundle preview decoding.
//!
//! All decoders run on background worker threads and emit premultiplied RGBA8 pixel buffers
//! ready for direct upload into the renderer's dynamic preview texture slot.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_IMAGE_KEY: AtomicU64 = AtomicU64::new(1);

fn next_image_key() -> u64 {
    NEXT_IMAGE_KEY.fetch_add(1, Ordering::Relaxed)
}

/// Premultiplied RGBA8 bitmap ready for GPU upload.
#[derive(Debug, Clone)]
pub struct PreviewImageData {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub orig_width: u32,
    pub orig_height: u32,
    pub pixels: Arc<Vec<u8>>,
}

/// Metadata + optional icon extracted from a macOS `.app` bundle.
#[derive(Debug, Clone)]
pub struct AppBundleMeta {
    pub version: Option<String>,
    pub bundle_id: Option<String>,
    pub icon: Option<PreviewImageData>,
}

pub fn is_image_extension(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "bmp"
            | "tiff"
            | "tif"
            | "ico"
            | "heic"
            | "heif"
            | "svg"
            | "icns"
    )
}

pub fn is_pdf_extension(ext: &str) -> bool {
    ext == "pdf"
}

/// Decodes an image or SVG file into a premultiplied RGBA8 thumbnail bounded by `max_dim`.
pub fn load_image_preview(path: &Path, max_dim: u32) -> Option<PreviewImageData> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "svg" {
        return render_svg_preview(path, max_dim);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(img) = macos::decode_image_via_imageio(path, max_dim) {
            return Some(img);
        }
    }
    if ext == "png" {
        return decode_png_fallback(path, max_dim);
    }
    None
}

/// Renders page 1 of a PDF into a crisp white-backed RGBA8 thumbnail and returns `(image, page_count)`.
pub fn load_pdf_preview(path: &Path, max_dim: u32) -> Option<(PreviewImageData, usize)> {
    #[cfg(target_os = "macos")]
    {
        macos::render_pdf_page1(path, max_dim)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, max_dim);
        None
    }
}

/// Extracts version, bundle identifier, and `.icns` icon from a macOS `.app` bundle directory.
pub fn load_app_bundle_meta(bundle_dir: &Path) -> Option<AppBundleMeta> {
    let ext = bundle_dir
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "app" {
        return None;
    }
    let plist_path = bundle_dir.join("Contents/Info.plist");
    let plist_text = fs::read_to_string(&plist_path).ok();
    let version = plist_text.as_deref().and_then(|t| {
        extract_plist_string(t, "CFBundleShortVersionString")
            .or_else(|| extract_plist_string(t, "CFBundleVersion"))
    });
    let bundle_id = plist_text
        .as_deref()
        .and_then(|t| extract_plist_string(t, "CFBundleIdentifier"));

    let mut icon_candidates = Vec::new();
    if let Some(ref text) = plist_text
        && let Some(icon_name) = extract_plist_string(text, "CFBundleIconFile")
    {
        let res = bundle_dir.join("Contents/Resources");
        icon_candidates.push(res.join(&icon_name));
        if !icon_name.ends_with(".icns") {
            icon_candidates.push(res.join(format!("{icon_name}.icns")));
        }
    }
    icon_candidates.push(bundle_dir.join("Contents/Resources/AppIcon.icns"));

    let icon = icon_candidates
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|p| load_image_preview(&p, 160));

    Some(AppBundleMeta {
        version,
        bundle_id,
        icon,
    })
}

fn extract_plist_string(xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let pos = xml.find(&needle)?;
    let rest = &xml[pos + needle.len()..];
    let s_open = rest.find("<string>")?;
    let val_start = &rest[s_open + "<string>".len()..];
    let s_close = val_start.find("</string>")?;
    let val = val_start[..s_close].trim();
    (!val.is_empty()).then(|| val.to_string())
}

fn render_svg_preview(path: &Path, max_dim: u32) -> Option<PreviewImageData> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() > 4 * 1024 * 1024 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_data(&bytes, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let orig_w = size.width().round().max(1.0) as u32;
    let orig_h = size.height().round().max(1.0) as u32;
    let scale = (max_dim as f32 / orig_w.max(orig_h) as f32).min(4.0);
    let target_w = ((size.width() * scale).round() as u32).clamp(1, max_dim);
    let target_h = ((size.height() * scale).round() as u32).clamp(1, max_dim);

    let mut pixmap = resvg::tiny_skia::Pixmap::new(target_w, target_h)?;
    let sx = target_w as f32 / size.width().max(1.0);
    let sy = target_h as f32 / size.height().max(1.0);
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    Some(PreviewImageData {
        key: next_image_key(),
        width: target_w,
        height: target_h,
        orig_width: orig_w,
        orig_height: orig_h,
        pixels: Arc::new(pixmap.take()),
    })
}

fn decode_png_fallback(path: &Path, max_dim: u32) -> Option<PreviewImageData> {
    let file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > 24 * 1024 * 1024 {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let orig_w = info.width;
    let orig_h = info.height;
    if orig_w == 0 || orig_h == 0 {
        return None;
    }
    let raw = &buf[..info.buffer_size()];
    let mut rgba = Vec::with_capacity((orig_w * orig_h * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(raw),
        png::ColorType::Rgb => {
            for px in raw.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in raw.chunks_exact(2) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in raw {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        _ => return None,
    }
    let (tw, th) = fit_dimensions(orig_w, orig_h, max_dim);
    let scaled = if tw == orig_w && th == orig_h {
        rgba
    } else {
        downscale_rgba_bilinear(&rgba, orig_w, orig_h, tw, th)
    };
    let premul = premultiply_rgba(scaled);
    Some(PreviewImageData {
        key: next_image_key(),
        width: tw,
        height: th,
        orig_width: orig_w,
        orig_height: orig_h,
        pixels: Arc::new(premul),
    })
}

fn fit_dimensions(w: u32, h: u32, max_dim: u32) -> (u32, u32) {
    let longest = w.max(h);
    if longest <= max_dim || longest == 0 {
        return (w.max(1), h.max(1));
    }
    let scale = max_dim as f64 / longest as f64;
    (
        ((w as f64 * scale).round() as u32).clamp(1, max_dim),
        ((h as f64 * scale).round() as u32).clamp(1, max_dim),
    )
}

fn downscale_rgba_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        let sy = ((y as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;

            let i00 = ((y0 * sw + x0) * 4) as usize;
            let i10 = ((y0 * sw + x1) * 4) as usize;
            let i01 = ((y1 * sw + x0) * 4) as usize;
            let i11 = ((y1 * sw + x1) * 4) as usize;
            let out = ((y * dw + x) * 4) as usize;
            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                let bot = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                dst[out + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

fn premultiply_rgba(mut rgba: Vec<u8>) -> Vec<u8> {
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u16;
        if a < 255 {
            px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
        }
    }
    rgba
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{PreviewImageData, fit_dimensions, next_image_key};
    use core_foundation::base::TCFType;
    use core_foundation::data::CFData;
    use core_graphics::base::kCGImageAlphaPremultipliedLast;
    use core_graphics::geometry::{CGAffineTransform, CGPoint, CGRect, CGSize};
    use std::ffi::c_void;
    use std::fs;
    use std::path::Path;
    use std::ptr;
    use std::sync::Arc;

    type CFDataRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CGImageSourceRef = *const c_void;
    type CGImageRef = *const c_void;
    type CGColorSpaceRef = *const c_void;
    type CGDataProviderRef = *const c_void;
    type CGPDFDocumentRef = *const c_void;
    type CGPDFPageRef = *const c_void;
    type CGContextRef = *mut c_void;

    const K_CG_PDF_CROP_BOX: i32 = 1;
    const K_CG_INTERPOLATION_HIGH: i32 = 3;

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithData(
            data: CFDataRef,
            options: CFDictionaryRef,
        ) -> CGImageSourceRef;
        fn CGImageSourceCreateImageAtIndex(
            isrc: CGImageSourceRef,
            index: usize,
            options: CFDictionaryRef,
        ) -> CGImageRef;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        fn CGColorSpaceRelease(space: CGColorSpaceRef);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: CGColorSpaceRef,
            bitmap_info: u32,
        ) -> CGContextRef;
        fn CGContextRelease(c: CGContextRef);
        fn CGContextSetRGBFillColor(c: CGContextRef, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(c: CGContextRef, rect: CGRect);
        fn CGImageGetWidth(image: CGImageRef) -> usize;
        fn CGImageGetHeight(image: CGImageRef) -> usize;
        fn CGImageRelease(image: CGImageRef);
        fn CGContextDrawImage(c: CGContextRef, rect: CGRect, image: CGImageRef);
        fn CGContextSetInterpolationQuality(c: CGContextRef, quality: i32);
        fn CGContextConcatCTM(c: CGContextRef, transform: CGAffineTransform);

        fn CGDataProviderCreateWithCFData(data: CFDataRef) -> CGDataProviderRef;
        fn CGDataProviderRelease(provider: CGDataProviderRef);

        fn CGPDFDocumentCreateWithProvider(provider: CGDataProviderRef) -> CGPDFDocumentRef;
        fn CGPDFDocumentGetNumberOfPages(doc: CGPDFDocumentRef) -> usize;
        fn CGPDFDocumentGetPage(doc: CGPDFDocumentRef, page_number: usize) -> CGPDFPageRef;
        fn CGPDFDocumentRelease(doc: CGPDFDocumentRef);

        fn CGPDFPageGetBoxRect(page: CGPDFPageRef, box_kind: i32) -> CGRect;
        fn CGPDFPageGetRotationAngle(page: CGPDFPageRef) -> i32;
        fn CGPDFPageGetDrawingTransform(
            page: CGPDFPageRef,
            box_kind: i32,
            rect: CGRect,
            rotate: i32,
            preserve_aspect_ratio: bool,
        ) -> CGAffineTransform;
        fn CGContextDrawPDFPage(c: CGContextRef, page: CGPDFPageRef);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    pub(super) fn decode_image_via_imageio(path: &Path, max_dim: u32) -> Option<PreviewImageData> {
        let meta = fs::metadata(path).ok()?;
        if meta.len() == 0 || meta.len() > 32 * 1024 * 1024 {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        let cf_data = CFData::from_buffer(&bytes);
        let src = unsafe {
            CGImageSourceCreateWithData(cf_data.as_concrete_TypeRef() as CFDataRef, ptr::null())
        };
        if src.is_null() {
            return None;
        }
        let image = unsafe { CGImageSourceCreateImageAtIndex(src, 0, ptr::null()) };
        unsafe { CFRelease(src) };
        if image.is_null() {
            return None;
        }

        let orig_w = unsafe { CGImageGetWidth(image) } as u32;
        let orig_h = unsafe { CGImageGetHeight(image) } as u32;
        if orig_w == 0 || orig_h == 0 {
            unsafe { CGImageRelease(image) };
            return None;
        }
        let (tw, th) = fit_dimensions(orig_w, orig_h, max_dim);
        let mut pixels = vec![0u8; (tw * th * 4) as usize];
        let cs = unsafe { CGColorSpaceCreateDeviceRGB() };
        if cs.is_null() {
            unsafe { CGImageRelease(image) };
            return None;
        }
        let raw_ctx = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr() as *mut c_void,
                tw as usize,
                th as usize,
                8,
                (tw * 4) as usize,
                cs,
                kCGImageAlphaPremultipliedLast,
            )
        };
        unsafe { CGColorSpaceRelease(cs) };
        if raw_ctx.is_null() {
            unsafe { CGImageRelease(image) };
            return None;
        }
        unsafe {
            CGContextSetInterpolationQuality(raw_ctx, K_CG_INTERPOLATION_HIGH);
            CGContextDrawImage(
                raw_ctx,
                CGRect::new(&CGPoint::new(0.0, 0.0), &CGSize::new(tw as f64, th as f64)),
                image,
            );
            CGContextRelease(raw_ctx);
            CGImageRelease(image);
        }
        Some(PreviewImageData {
            key: next_image_key(),
            width: tw,
            height: th,
            orig_width: orig_w,
            orig_height: orig_h,
            pixels: Arc::new(pixels),
        })
    }

    pub(super) fn render_pdf_page1(path: &Path, max_dim: u32) -> Option<(PreviewImageData, usize)> {
        let meta = fs::metadata(path).ok()?;
        if meta.len() == 0 || meta.len() > 64 * 1024 * 1024 {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        let cf_data = CFData::from_buffer(&bytes);
        let provider =
            unsafe { CGDataProviderCreateWithCFData(cf_data.as_concrete_TypeRef() as CFDataRef) };
        if provider.is_null() {
            return None;
        }
        let doc = unsafe { CGPDFDocumentCreateWithProvider(provider) };
        unsafe { CGDataProviderRelease(provider) };
        if doc.is_null() {
            return None;
        }

        let pages = unsafe { CGPDFDocumentGetNumberOfPages(doc) };
        if pages == 0 {
            unsafe { CGPDFDocumentRelease(doc) };
            return None;
        }
        let page = unsafe { CGPDFDocumentGetPage(doc, 1) };
        if page.is_null() {
            unsafe { CGPDFDocumentRelease(doc) };
            return None;
        }

        let crop = unsafe { CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX) };
        let rot = unsafe { CGPDFPageGetRotationAngle(page) }.rem_euclid(360);
        let (page_w, page_h) = if rot == 90 || rot == 270 {
            (crop.size.height.abs(), crop.size.width.abs())
        } else {
            (crop.size.width.abs(), crop.size.height.abs())
        };
        let orig_w = page_w.round().max(1.0) as u32;
        let orig_h = page_h.round().max(1.0) as u32;
        let (tw, th) = fit_dimensions(orig_w, orig_h, max_dim);

        let mut pixels = vec![255u8; (tw * th * 4) as usize];
        let cs = unsafe { CGColorSpaceCreateDeviceRGB() };
        if cs.is_null() {
            unsafe { CGPDFDocumentRelease(doc) };
            return None;
        }
        let raw_ctx = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr() as *mut c_void,
                tw as usize,
                th as usize,
                8,
                (tw * 4) as usize,
                cs,
                kCGImageAlphaPremultipliedLast,
            )
        };
        unsafe { CGColorSpaceRelease(cs) };
        if raw_ctx.is_null() {
            unsafe { CGPDFDocumentRelease(doc) };
            return None;
        }
        let target_rect = CGRect::new(&CGPoint::new(0.0, 0.0), &CGSize::new(tw as f64, th as f64));
        unsafe {
            CGContextSetRGBFillColor(raw_ctx, 1.0, 1.0, 1.0, 1.0);
            CGContextFillRect(raw_ctx, target_rect);
            CGContextSetInterpolationQuality(raw_ctx, K_CG_INTERPOLATION_HIGH);
            let transform =
                CGPDFPageGetDrawingTransform(page, K_CG_PDF_CROP_BOX, target_rect, 0, true);
            CGContextConcatCTM(raw_ctx, transform);
            CGContextDrawPDFPage(raw_ctx, page);
            CGContextRelease(raw_ctx);
            CGPDFDocumentRelease(doc);
        }

        Some((
            PreviewImageData {
                key: next_image_key(),
                width: tw,
                height: th,
                orig_width: orig_w,
                orig_height: orig_h,
                pixels: Arc::new(pixels),
            },
            pages,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_embedded_svg_icon_to_rgba_thumbnail() {
        let svg = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons/claude.svg");
        let img = load_image_preview(&svg, 128).expect("svg should rasterize");
        assert_eq!(img.width, 128);
        assert_eq!(img.height, 128);
        assert_eq!(img.pixels.len(), (img.width * img.height * 4) as usize);
        assert!(img.pixels.chunks_exact(4).any(|px| px[3] > 0));
    }

    #[test]
    fn decodes_repo_png_image_to_rgba_thumbnail() {
        let png_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/app-icons.png");
        if !png_path.is_file() {
            return;
        }
        let img = load_image_preview(&png_path, 320).expect("png should decode");
        assert!(img.width > 0 && img.width <= 320);
        assert!(img.height > 0 && img.height <= 320);
        assert!(img.orig_width >= img.width);
        assert_eq!(img.pixels.len(), (img.width * img.height * 4) as usize);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn renders_minimal_pdf_page1_on_macos() {
        // Build a spec-compliant single-page PDF with exact xref offsets and a dark rectangle.
        let stream = b"0.1 0.1 0.1 rg 20 20 160 220 re f\n";
        let objs: [Vec<u8>; 4] = [
            b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
            b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 260] /Contents 4 0 R >>\nendobj\n"
                .to_vec(),
            format!(
                "4 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
                stream.len(),
                std::str::from_utf8(stream).unwrap()
            )
            .into_bytes(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::with_capacity(objs.len());
        for obj in &objs {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj);
        }
        let xref_pos = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
                .as_bytes(),
        );

        let path = std::env::temp_dir().join(format!("rulo-pdf-test-{}.pdf", std::process::id()));
        fs::write(&path, &pdf).unwrap();
        let res = load_pdf_preview(&path, 260);
        let _ = fs::remove_file(&path);
        let (img, pages) = res.expect("PDF page 1 should render via CoreGraphics");
        assert_eq!(pages, 1);
        assert!(img.width > 0 && img.height > 0);
        let has_light = img.pixels.chunks_exact(4).any(|px| px[0] > 240);
        let has_dark = img.pixels.chunks_exact(4).any(|px| px[0] < 60);
        assert!(
            has_light && has_dark,
            "expected rendered PDF ink on white page"
        );
    }

    #[test]
    fn extracts_plist_string_values() {
        let sample = r#"<dict><key>CFBundleShortVersionString</key><string>1.2.3</string><key>CFBundleIdentifier</key><string>dev.rendo.rulo</string></dict>"#;
        assert_eq!(
            extract_plist_string(sample, "CFBundleShortVersionString").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            extract_plist_string(sample, "CFBundleIdentifier").as_deref(),
            Some("dev.rendo.rulo")
        );
    }
}
