// WO0092 Stage 2 — XComposite readback and explicit ARGB conversion.
//
// This module does not change presentation. It captures the redirected X window
// pixmap, converts it to tightly packed ARGB8888 (B,G,R,A bytes) and zeroes
// every channel outside the normalized ShapeBounding region.
//
// A diagnostic dump can be enabled with XWS_SHAPE_DUMP=<dir>; it is only used
// for Stage 2 verification.

use xcb::{composite, render, x, Xid};

#[derive(Debug)]
pub struct SourceVisual {
    pub depth: u8,
    pub bits_per_pixel: u8,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
    /// True only when the XRender format for this visual has a real alpha
    /// channel. Depth 32 alone is not sufficient evidence.
    pub has_alpha: bool,
}

#[derive(Debug)]
pub struct MaskedFrame {
    pub width: u16,
    pub height: u16,
    pub visual: SourceVisual,
    pub bytes: Vec<u8>,
    pub source_digest: u64,
    pub masked_digest: u64,
}

/// Ask XRender whether the visual's picture format has a real alpha channel.
///
/// X11 depth 32 is not by itself proof of an alpha channel. Xwayland exposes
/// ARGB visuals through XRender; if the query fails for a 32-bit visual we
/// refuse the capture and let the caller use the explicit passthrough/retain
/// policy instead of guessing.
fn visual_has_alpha(connection: &xcb::Connection, visual_id: u32) -> Option<bool> {
    let reply = connection
        .wait_for_reply(connection.send_request(&render::QueryPictFormats {}))
        .ok()?;
    for screen in reply.screens() {
        for depth in screen.depths() {
            for pict_visual in depth.visuals() {
                if pict_visual.visual == visual_id {
                    let format = reply
                        .formats()
                        .iter()
                        .find(|f| f.id() == pict_visual.format)?;
                    return Some(
                        format.r#type() == render::PictType::Direct
                            && format.direct().alpha_mask != 0,
                    );
                }
            }
        }
    }
    Some(false)
}

fn find_visual(connection: &xcb::Connection, visual_id: u32) -> Option<SourceVisual> {
    let setup = connection.get_setup();
    for screen in setup.roots() {
        for depth in screen.allowed_depths() {
            for visual in depth.visuals() {
                if visual.visual_id() == visual_id {
                    let bits_per_pixel = setup
                        .pixmap_formats()
                        .iter()
                        .find(|f| f.depth() == depth.depth())
                        .map(|f| f.bits_per_pixel())
                        .unwrap_or(0);
                    let has_alpha = if depth.depth() >= 32 {
                        match visual_has_alpha(connection, visual_id) {
                            Some(value) => value,
                            None => {
                                log::warn!(
                                    "could not query XRender format for 32-bit visual 0x{visual_id:x}; refusing shape capture"
                                );
                                return None;
                            }
                        }
                    } else {
                        false
                    };
                    return Some(SourceVisual {
                        depth: depth.depth(),
                        bits_per_pixel,
                        red_mask: visual.red_mask(),
                        green_mask: visual.green_mask(),
                        blue_mask: visual.blue_mask(),
                        has_alpha,
                    });
                }
            }
        }
    }
    None
}

fn channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    ((value & mask) >> shift) as u8
}

/// Convert a ZPixmap source image into ARGB8888 and apply the shape.
///
/// `data` is the raw X GetImage payload; `stride` is its row stride.
/// Outside the region all four channels are zeroed. Inside, source RGB is
/// preserved. Alpha is preserved only when XRender reports a real alpha
/// channel; otherwise it is set to 0xff. Source pixels are expected to already
/// be premultiplied (Wayland ARGB8888 and Windows `AC_SRC_ALPHA`); they are
/// not premultiplied a second time here.
pub fn convert_and_mask(
    data: &[u8],
    width: u16,
    height: u16,
    stride: usize,
    visual: &SourceVisual,
    region: &[x::Rectangle],
) -> Vec<u8> {
    let mut out = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height as usize {
        for x in 0..width as usize {
            let offset = y * stride + x * 4;
            if offset + 4 > data.len() {
                continue;
            }
            let inside = region.iter().any(|r| {
                let rx = i32::from(r.x);
                let ry = i32::from(r.y);
                (x as i32) >= rx
                    && (x as i32) < rx + i32::from(r.width)
                    && (y as i32) >= ry
                    && (y as i32) < ry + i32::from(r.height)
            });
            if !inside {
                continue;
            }
            let pixel = u32::from_le_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]);
            let r = channel(pixel, visual.red_mask);
            let g = channel(pixel, visual.green_mask);
            let b = channel(pixel, visual.blue_mask);
            let a = if visual.has_alpha {
                (pixel >> 24) as u8
            } else {
                0xff
            };
            let o = (y * width as usize + x) * 4;
            out[o] = b;
            out[o + 1] = g;
            out[o + 2] = r;
            out[o + 3] = a;
        }
    }
    out
}

/// Read the redirected window pixmap and return a masked ARGB8888 frame.
pub fn capture_masked(
    connection: &xcb::Connection,
    window: x::Window,
    region: &[x::Rectangle],
) -> Result<MaskedFrame, String> {
    let attrs = connection
        .wait_for_reply(
            connection.send_request(&x::GetWindowAttributes { window }),
        )
        .map_err(|e| format!("GetWindowAttributes: {e:?}"))?;
    let visual = find_visual(connection, attrs.visual())
        .ok_or_else(|| format!("visual 0x{:x} not found", attrs.visual()))?;

    let geom = connection
        .wait_for_reply(connection.send_request(&x::GetGeometry {
            drawable: x::Drawable::Window(window),
        }))
        .map_err(|e| format!("GetGeometry: {e:?}"))?;
    let width = geom.width();
    let height = geom.height();
    if width == 0 || height == 0 {
        return Err("empty window geometry".into());
    }
    if visual.bits_per_pixel != 32 || visual.depth < 24 {
        return Err(format!(
            "unsupported visual depth={} bpp={}",
            visual.depth, visual.bits_per_pixel
        ));
    }

    let pixmap: x::Pixmap = connection.generate_id();
    connection
        .send_and_check_request(&composite::NameWindowPixmap { window, pixmap })
        .map_err(|e| format!("NameWindowPixmap: {e:?}"))?;

    let geom = connection
        .wait_for_reply(connection.send_request(&x::GetGeometry {
            drawable: x::Drawable::Pixmap(pixmap),
        }))
        .map_err(|e| format!("pixmap GetGeometry: {e:?}"))?;
    let width = geom.width();
    let height = geom.height();

    let image = connection
        .wait_for_reply(connection.send_request(&x::GetImage {
            format: x::ImageFormat::ZPixmap,
            drawable: x::Drawable::Pixmap(pixmap),
            x: 0,
            y: 0,
            width,
            height,
            plane_mask: u32::MAX,
        }))
        .map_err(|e| format!("GetImage: {e:?}"));

    let _ = connection.send_and_check_request(&x::FreePixmap { pixmap });

    let image = image?;
    let data = image.data();
    let stride = ((width as usize * 4) + 3) & !3;
    let expected = stride * height as usize;
    if data.len() < expected {
        return Err(format!(
            "short image data: got {} expected {}",
            data.len(),
            expected
        ));
    }

    let bytes = convert_and_mask(data, width, height, stride, &visual, region);
    let source_digest = crate::server::trace::digest_if_enabled(data);
    let masked_digest = crate::server::trace::digest_if_enabled(&bytes);

    // Diagnostic: dump the pre-mask converted source for the exact window.
    if let Ok(dir) = std::env::var("XWS_SHAPE_SOURCE_DUMP") {
        let full = [x::Rectangle {
            x: 0,
            y: 0,
            width,
            height,
        }];
        let unmasked = convert_and_mask(data, width, height, stride, &visual, &full);
        let _ = std::fs::create_dir_all(&dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = format!(
            "{dir}/xcomp-{:x}-{}x{}-{stamp}",
            window.resource_id(),
            width,
            height
        );
        let raw = format!("{base}.raw");
        let meta = format!("{base}.txt");
        if std::fs::write(&raw, &unmasked).is_ok() {
            let text = format!(
                "window=0x{:x}\nwidth={}\nheight={}\ndepth={}\nbpp={}\nred_mask=0x{:x}\ngreen_mask=0x{:x}\nblue_mask=0x{:x}\ndigest=0x{:016x}\nsamples={:08x},{:08x},{:08x}\nraw={}\n",
                window.resource_id(),
                width,
                height,
                visual.depth,
                visual.bits_per_pixel,
                visual.red_mask,
                visual.green_mask,
                visual.blue_mask,
                crate::server::trace::digest(&unmasked),
                crate::server::trace::sample_bgra(&unmasked, width, height, 0, 0),
                crate::server::trace::sample_bgra(&unmasked, width, height, width / 2, height / 2),
                crate::server::trace::sample_bgra(&unmasked, width, height, width.saturating_sub(1), height.saturating_sub(1)),
                raw
            );
            let _ = std::fs::write(meta, text);
        }
    }

    Ok(MaskedFrame {
        width,
        height,
        visual,
        bytes,
        source_digest,
        masked_digest,
    })
}

fn region_hash(region: &[x::Rectangle]) -> u64 {
    let mut h = 1469598103934665603u64;
    for r in region {
        for v in [r.x, r.y, r.width as i16, r.height as i16] {
            h ^= v as u16 as u64;
            h = h.wrapping_mul(1099511628211);
        }
    }
    h
}

/// Stage 2 diagnostic: dump the masked frame plus metadata. Never changes the
/// presentation path.
pub fn dump_capture(
    connection: &xcb::Connection,
    window: x::Window,
    region: &[x::Rectangle],
    dir: &str,
) {
    let frame = match capture_masked(connection, window, region) {
        Ok(frame) => frame,
        Err(err) => {
            log::warn!("shape dump failed for {window:?}: {err}");
            return;
        }
    };
    let _ = std::fs::create_dir_all(dir);
    let name = format!(
        "shape-{:x}-{:016x}",
        window.resource_id(),
        region_hash(region)
    );
    let raw = format!("{dir}/{name}.raw");
    let meta = format!("{dir}/{name}.txt");
    if let Err(err) = std::fs::write(&raw, &frame.bytes) {
        log::warn!("shape dump write failed: {err}");
        return;
    }
    let info = format!(
        "window=0x{:x}\nwidth={}\nheight={}\ndepth={}\nbpp={}\nred_mask=0x{:x}\ngreen_mask=0x{:x}\nblue_mask=0x{:x}\nrects={}\nregion_hash=0x{:016x}\nraw={}\n",
        window.resource_id(),
        frame.width,
        frame.height,
        frame.visual.depth,
        frame.visual.bits_per_pixel,
        frame.visual.red_mask,
        frame.visual.green_mask,
        frame.visual.blue_mask,
        region.len(),
        region_hash(region),
        raw,
    );
    let _ = std::fs::write(&meta, info);
    log::info!(
        "shape dump: window={window:?} {}x{} rects={} raw={raw}",
        frame.width,
        frame.height,
        region.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visual() -> SourceVisual {
        SourceVisual {
            depth: 32,
            bits_per_pixel: 32,
            red_mask: 0x00ff0000,
            green_mask: 0x0000ff00,
            blue_mask: 0x000000ff,
            has_alpha: true,
        }
    }

    fn rect(x: i16, y: i16, w: u16, h: u16) -> x::Rectangle {
        x::Rectangle { x, y, width: w, height: h }
    }

    // premultiplied-ish sample: A=0x40, R=0x20, G=0x10, B=0x08
    fn pixel() -> u32 {
        (0x40 << 24) | (0x20 << 16) | (0x10 << 8) | 0x08
    }

    fn buf(w: u16, h: u16) -> (Vec<u8>, usize) {
        let stride = w as usize * 4;
        let mut data = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                data[y * stride + x * 4..y * stride + x * 4 + 4]
                    .copy_from_slice(&pixel().to_le_bytes());
            }
        }
        (data, stride)
    }

    #[test]
    fn preserves_inside_shape() {
        let (data, stride) = buf(2, 2);
        let out = convert_and_mask(&data, 2, 2, stride, &visual(), &[rect(0, 0, 2, 2)]);
        assert_eq!(&out[0..4], &[0x08, 0x10, 0x20, 0x40]);
    }

    #[test]
    fn zeros_all_channels_outside() {
        let (data, stride) = buf(2, 2);
        let out = convert_and_mask(&data, 2, 2, stride, &visual(), &[rect(0, 0, 1, 1)]);
        assert_eq!(&out[0..4], &[0x08, 0x10, 0x20, 0x40]);
        assert_eq!(&out[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn empty_region_is_transparent() {
        let (data, stride) = buf(2, 2);
        let out = convert_and_mask(&data, 2, 2, stride, &visual(), &[]);
        assert!(out.iter().all(|b| *b == 0));
    }

    #[test]
    fn xrgb_gets_opaque_alpha() {
        let (data, stride) = buf(1, 1);
        let mut v = visual();
        v.depth = 24;
        v.has_alpha = false;
        let out = convert_and_mask(&data, 1, 1, stride, &v, &[rect(0, 0, 1, 1)]);
        assert_eq!(out[3], 0xff);
    }

    #[test]
    fn depth_32_without_alpha_is_forced_opaque() {
        let (data, stride) = buf(1, 1);
        let mut v = visual();
        v.has_alpha = false;
        let out = convert_and_mask(&data, 1, 1, stride, &v, &[rect(0, 0, 1, 1)]);
        assert_eq!(out[3], 0xff);
    }

    #[test]
    fn real_alpha_preserves_partial_value() {
        let (data, stride) = buf(1, 1);
        let out = convert_and_mask(&data, 1, 1, stride, &visual(), &[rect(0, 0, 1, 1)]);
        assert_eq!(&out[0..4], &[0x08, 0x10, 0x20, 0x40]);
    }

    #[test]
    fn mixed_interior_pixels_are_preserved() {
        let stride = 2 * 4;
        let mut data = vec![0u8; stride * 2];
        let opaque = 0xffff_ffffu32;
        let partial: u32 = (0x80 << 24) | (0x40 << 16) | (0x20 << 8) | 0x10;
        data[0..4].copy_from_slice(&opaque.to_le_bytes());
        data[4..8].copy_from_slice(&partial.to_le_bytes());
        let out = convert_and_mask(&data, 2, 2, stride, &visual(), &[rect(0, 0, 2, 1)]);
        assert_eq!(&out[0..4], &[0xff, 0xff, 0xff, 0xff]);
        assert_eq!(&out[4..8], &[0x10, 0x20, 0x40, 0x80]);
        assert!(out[8..].iter().all(|b| *b == 0));
    }
}
