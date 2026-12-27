//! Persistent Cairo-backed pixel buffer for zero-copy rendering.
//!
//! Instead of cloning pixel data on every draw call, this struct owns
//! the underlying byte buffer via Cairo's `ImageSurface::create_for_data()`
//! and provides mutable access through `surface.data()` for in-place updates.
//!
//! The Cairo surface is created once and reused across frames.
//! Only `surface.mark_dirty_rectangle()` is needed to tell Cairo
//! which regions changed.
//!
//! Used by embedded RDP, VNC, and SPICE widgets.

/// Maximum surface dimension per axis. A remote server controls the requested
/// resolution (RDP/VNC resize events), so this clamps the allocation to guard
/// against OOM from an absurd or malicious size (16384×16384×4 B ≈ 1 GB max).
const MAX_DIMENSION: u32 = 16384;

/// A pixel buffer backed by a persistent Cairo `ImageSurface`.
pub struct CairoBackedBuffer {
    surface: Option<gtk4::cairo::ImageSurface>,
    width: u32,
    height: u32,
    stride: u32,
    has_data: bool,
    /// Device scale applied to every surface this buffer creates. `resize()`
    /// drops the surface, and a new `ImageSurface` starts at 1.0, so the scale
    /// must live here and not only in the draw function (issue #439).
    device_scale: std::cell::Cell<f64>,
}

impl CairoBackedBuffer {
    /// Creates a new Cairo-backed buffer with the specified dimensions.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        let width = width.min(MAX_DIMENSION);
        let height = height.min(MAX_DIMENSION);
        let stride = width * 4;
        let mut buf = Self {
            surface: None,
            width,
            height,
            stride,
            has_data: false,
            device_scale: std::cell::Cell::new(1.0),
        };
        buf.ensure_surface();
        buf
    }

    /// Lazily creates the Cairo `ImageSurface` if it doesn't exist yet.
    fn ensure_surface(&mut self) {
        if self.surface.is_some() || self.width == 0 || self.height == 0 {
            return;
        }
        let size = (self.stride * self.height) as usize;
        let data = vec![0u8; size];
        match gtk4::cairo::ImageSurface::create_for_data(
            data,
            gtk4::cairo::Format::ARgb32,
            crate::utils::dimension_to_i32(self.width),
            crate::utils::dimension_to_i32(self.height),
            crate::utils::stride_to_i32(self.stride),
        ) {
            Ok(s) => {
                let scale = self.device_scale.get();
                if (scale - 1.0).abs() > f64::EPSILON {
                    s.set_device_scale(scale, scale);
                }
                self.surface = Some(s);
            }
            Err(e) => {
                tracing::warn!("Failed to create Cairo surface: {e}");
            }
        }
    }

    /// Sets the device scale of the current and every future surface.
    ///
    /// Cheap when the value is unchanged, so it can be called on each draw
    /// (Cairo drops its pattern caches on every `set_device_scale` call).
    pub fn set_device_scale(&self, scale: f64) {
        if (self.device_scale.get() - scale).abs() > f64::EPSILON {
            self.device_scale.set(scale);
            if let Some(ref surface) = self.surface {
                surface.set_device_scale(scale, scale);
            }
        }
    }

    /// Returns the buffer width.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Returns the buffer height.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Returns the stride (bytes per row).
    #[must_use]
    pub const fn stride(&self) -> u32 {
        self.stride
    }

    /// Returns whether the buffer has received any frame data.
    #[must_use]
    pub const fn has_data(&self) -> bool {
        self.has_data
    }

    /// Returns a reference to the underlying `ImageSurface`, if available.
    #[must_use]
    pub fn surface(&self) -> Option<&gtk4::cairo::ImageSurface> {
        self.surface.as_ref()
    }

    /// Updates a rectangular region of the surface's pixel data in-place.
    ///
    /// After writing, calls `mark_dirty_rectangle` so Cairo knows which
    /// area needs to be re-composited.
    #[expect(
        clippy::many_single_char_names,
        reason = "matrix/vector arithmetic uses canonical short names from the linear algebra literature"
    )]
    pub fn update_region(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        src_data: &[u8],
        src_stride: u32,
    ) {
        let Some(ref mut surface) = self.surface else {
            return;
        };

        let mut data = match surface.data() {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("Failed to lock surface data: {e}");
                return;
            }
        };

        let dst_stride = self.stride as usize;
        let src_stride_usize = src_stride as usize;
        let bpp = 4;

        for row in 0..h {
            let dst_y = (y + row) as usize;
            if dst_y >= self.height as usize {
                break;
            }

            let x_off = x as usize * bpp;
            if x_off >= dst_stride {
                continue;
            }

            let dst_off = dst_y * dst_stride + x_off;
            let src_off = row as usize * src_stride_usize;
            let copy_w = (w as usize * bpp).min(dst_stride - x_off);

            if copy_w > 0 && src_off + copy_w <= src_data.len() && dst_off + copy_w <= data.len() {
                data[dst_off..dst_off + copy_w]
                    .copy_from_slice(&src_data[src_off..src_off + copy_w]);
            }
        }

        drop(data);
        surface.mark_dirty_rectangle(x as i32, y as i32, w as i32, h as i32);
        self.has_data = true;
    }

    /// Copies a rectangular region within the surface (VNC/RDP `CopyRect`).
    ///
    /// Keeps the Cairo fast-path in sync after a server-side scroll/move: the
    /// source region is staged into a temporary buffer first, so overlapping
    /// source and destination rectangles copy correctly regardless of
    /// direction. Rows and columns that fall outside the surface are skipped.
    pub fn copy_rect(&mut self, src_x: u32, src_y: u32, dst_x: u32, dst_y: u32, w: u32, h: u32) {
        let Some(ref mut surface) = self.surface else {
            return;
        };
        let mut data = match surface.data() {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("Failed to lock surface data: {e}");
                return;
            }
        };

        let stride = self.stride as usize;
        let bpp = 4;
        let row_bytes = w as usize * bpp;

        // Stage the source region so overlapping copies stay correct.
        let mut temp = vec![0u8; row_bytes * h as usize];
        for row in 0..h as usize {
            let src_off = (src_y as usize + row) * stride + src_x as usize * bpp;
            let temp_off = row * row_bytes;
            if src_off + row_bytes <= data.len() {
                temp[temp_off..temp_off + row_bytes]
                    .copy_from_slice(&data[src_off..src_off + row_bytes]);
            }
        }
        for row in 0..h as usize {
            let dst_off = (dst_y as usize + row) * stride + dst_x as usize * bpp;
            let temp_off = row * row_bytes;
            if dst_off + row_bytes <= data.len() {
                data[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&temp[temp_off..temp_off + row_bytes]);
            }
        }

        drop(data);
        surface.mark_dirty_rectangle(dst_x as i32, dst_y as i32, w as i32, h as i32);
        self.has_data = true;
    }

    /// Recreates the surface when dimensions change.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.min(MAX_DIMENSION);
        let height = height.min(MAX_DIMENSION);
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        self.stride = width * 4;
        self.has_data = false;
        self.surface = None;
        self.ensure_surface();
    }

    /// [`Self::resize`] for a remote desktop that changed size: the new surface
    /// starts as the old frame, scaled to fit and centred on the letterbox colour
    /// the viewers draw around a frame.
    ///
    /// The server then repaints the new desktop over it. Until it has, the viewer
    /// keeps showing the last picture instead of a blank one, so a resize shows one
    /// change of picture, not a blank frame between two.
    pub fn resize_keeping_content(&mut self, width: u32, height: u32) {
        if self.width == width.min(MAX_DIMENSION) && self.height == height.min(MAX_DIMENSION) {
            return;
        }
        let (old_width, old_height) = (self.width, self.height);
        let had_data = self.has_data;
        let old = if had_data { self.surface.take() } else { None };
        self.resize(width, height);
        let (Some(old), Some(new)) = (old, self.surface.as_ref()) else {
            return;
        };
        if old_width == 0 || old_height == 0 || self.width == 0 || self.height == 0 {
            return;
        }
        if let Err(e) = paint_fitted(
            new,
            &old,
            (old_width, old_height),
            (self.width, self.height),
        ) {
            tracing::warn!(error = %e, "Could not keep the frame across a resize");
            return;
        }
        self.has_data = true;
    }

    /// Clears the buffer to black (zeros) and marks the entire surface dirty.
    pub fn clear(&mut self) {
        if let Some(ref mut surface) = self.surface {
            {
                if let Ok(mut data) = surface.data() {
                    data.fill(0);
                }
            }
            surface.mark_dirty();
        }
        self.has_data = false;
    }
}

/// The letterbox colour the RDP and VNC viewers paint around a fitted frame.
const LETTERBOX_RGB: (f64, f64, f64) = (0.12, 0.12, 0.14);

/// Paints `old` (`old_size` pixels) into `new` (`new_size` pixels), scaled to fit,
/// centred, on the letterbox colour.
fn paint_fitted(
    new: &gtk4::cairo::ImageSurface,
    old: &gtk4::cairo::ImageSurface,
    old_size: (u32, u32),
    new_size: (u32, u32),
) -> Result<(), gtk4::cairo::Error> {
    let (old_w, old_h) = (f64::from(old_size.0), f64::from(old_size.1));
    let (new_w, new_h) = (f64::from(new_size.0), f64::from(new_size.1));
    let factor = (new_w / old_w).min(new_h / old_h);
    // Both surfaces carry the same device scale, so drawing happens in user units
    // of 1/scale pixel: the factor is the same, the offsets are divided by it.
    let scale = new.device_scale().0;
    let cr = gtk4::cairo::Context::new(new)?;
    cr.set_source_rgb(LETTERBOX_RGB.0, LETTERBOX_RGB.1, LETTERBOX_RGB.2);
    cr.paint()?;
    cr.translate(
        old_w.mul_add(-factor, new_w) / 2.0 / scale,
        old_h.mul_add(-factor, new_h) / 2.0 / scale,
    );
    cr.scale(factor, factor);
    cr.set_source_surface(old, 0.0, 0.0)?;
    cr.source().set_filter(gtk4::cairo::Filter::Good);
    // Filling only the frame, with its edge pixels extended, keeps the filter
    // from blending the border rows with the transparent outside.
    cr.source().set_extend(gtk4::cairo::Extend::Pad);
    cr.rectangle(0.0, 0.0, old_w / scale, old_h / scale);
    cr.fill()?;
    drop(cr);
    new.flush();
    new.mark_dirty();
    Ok(())
}

#[cfg(test)]
mod keep_content_tests {
    use super::CairoBackedBuffer;

    /// One BGRA pixel of the buffer.
    fn pixel(buf: &mut CairoBackedBuffer, x: usize, y: usize) -> [u8; 4] {
        let stride = buf.stride() as usize;
        let surface = buf.surface.as_mut().expect("surface");
        let data = surface.data().expect("data");
        let at = y * stride + x * 4;
        [data[at], data[at + 1], data[at + 2], data[at + 3]]
    }

    fn white(w: u32, h: u32) -> CairoBackedBuffer {
        let mut buf = CairoBackedBuffer::new(w, h);
        let data = vec![0xFF; (w * h * 4) as usize];
        buf.update_region(0, 0, w, h, &data, w * 4);
        buf
    }

    #[test]
    fn a_resized_frame_keeps_the_old_picture_fitted_and_centred() {
        // Wider than before: the old frame is scaled by the height and centred,
        // with letterbox columns either side.
        let mut buf = white(4, 4);
        buf.resize_keeping_content(16, 8);
        assert!(buf.has_data());
        assert_eq!(
            pixel(&mut buf, 8, 4),
            [0xFF; 4],
            "the middle is the old frame"
        );
        assert_ne!(
            pixel(&mut buf, 0, 4),
            [0xFF; 4],
            "the left edge is letterbox"
        );
        assert_ne!(
            pixel(&mut buf, 15, 4),
            [0xFF; 4],
            "the right edge is letterbox"
        );
        assert_eq!(
            pixel(&mut buf, 8, 0),
            [0xFF; 4],
            "the frame reaches the top"
        );
    }

    #[test]
    fn nothing_to_keep_is_an_empty_frame() {
        let mut buf = CairoBackedBuffer::new(4, 4);
        buf.resize_keeping_content(16, 8);
        assert!(!buf.has_data());
        assert_eq!(pixel(&mut buf, 8, 4), [0; 4]);
    }

    #[test]
    fn the_same_size_leaves_the_frame_alone() {
        let mut buf = white(4, 4);
        buf.resize_keeping_content(4, 4);
        assert_eq!((buf.width(), buf.height()), (4, 4));
        assert_eq!(pixel(&mut buf, 0, 0), [0xFF; 4]);
    }
}

#[cfg(test)]
mod device_scale_tests {
    use super::CairoBackedBuffer;

    #[test]
    fn device_scale_survives_resize() {
        let mut buf = CairoBackedBuffer::new(100, 100);
        buf.set_device_scale(1.5);
        buf.resize(200, 120);
        let s = buf.surface().expect("surface");
        assert!((s.device_scale().0 - 1.5).abs() < f64::EPSILON);
    }
}
