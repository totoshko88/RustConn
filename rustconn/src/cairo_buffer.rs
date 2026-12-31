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

/// Maximum surface area in pixels (8192x8192, 256 MB), shared by RDP and VNC.
/// Per-axis clamping alone still admits 16384x16384 (1 GB).
const MAX_AREA: u32 = 64 * 1024 * 1024;

/// Clamps a requested size to [`MAX_DIMENSION`] per axis and [`MAX_AREA`] in
/// total; an over-area request loses height, not width.
fn clamp_size(width: u32, height: u32) -> (u32, u32) {
    let width = width.min(MAX_DIMENSION);
    let height = height.min(MAX_DIMENSION);
    if width == 0 {
        return (0, height);
    }
    (width, height.min(MAX_AREA / width))
}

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
    /// The last frame from before a resize, shown while the new one is painted.
    stale: Option<StaleFrame>,
}

/// How long the last frame from before a resize may stand in for the new one.
/// A server answers a resize in about 200 ms; this only covers one that leaves
/// part of its new desktop unpainted.
pub const STALE_FRAME_LIMIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Side of the square tiles in which the painting of a new frame is counted.
const COVER_TILE: u32 = 64;

/// The frame from before a resize, and how much of the new one is painted.
struct StaleFrame {
    surface: gtk4::cairo::ImageSurface,
    width: u32,
    height: u32,
    since: std::time::Instant,
    /// Size of the new frame.
    new_size: (u32, u32),
    /// Pixels painted in each [`COVER_TILE`] tile of the new frame, row by row,
    /// at most the tile's own size.
    painted: Vec<u32>,
    /// Pixels of the new frame not painted yet.
    remaining: u64,
}

impl StaleFrame {
    fn new(surface: gtk4::cairo::ImageSurface, size: (u32, u32), new_size: (u32, u32)) -> Self {
        let tiles = new_size.0.div_ceil(COVER_TILE) * new_size.1.div_ceil(COVER_TILE);
        Self {
            surface,
            width: size.0,
            height: size.1,
            since: std::time::Instant::now(),
            new_size,
            painted: vec![0; tiles as usize],
            remaining: u64::from(new_size.0) * u64::from(new_size.1),
        }
    }

    /// Counts a painted rectangle of the new frame; returns whether all of it
    /// is painted now. A pixel painted twice is counted once per tile at most,
    /// so overlapping updates can only end the wait slightly early.
    fn paint(&mut self, x: u32, y: u32, w: u32, h: u32) -> bool {
        let (width, height) = self.new_size;
        let (x1, y1) = (
            x.saturating_add(w).min(width),
            y.saturating_add(h).min(height),
        );
        if x >= x1 || y >= y1 {
            return self.remaining == 0;
        }
        let tiles_x = width.div_ceil(COVER_TILE);
        for ty in y / COVER_TILE..=(y1 - 1) / COVER_TILE {
            for tx in x / COVER_TILE..=(x1 - 1) / COVER_TILE {
                let (left, top) = (tx * COVER_TILE, ty * COVER_TILE);
                let (right, bottom) = (
                    (left + COVER_TILE).min(width),
                    (top + COVER_TILE).min(height),
                );
                let tile_area = (right - left) * (bottom - top);
                let overlap = (x1.min(right) - x.max(left)) * (y1.min(bottom) - y.max(top));
                let cell = &mut self.painted[(ty * tiles_x + tx) as usize];
                let before = *cell;
                *cell = before.saturating_add(overlap).min(tile_area);
                self.remaining -= u64::from(*cell - before);
            }
        }
        self.remaining == 0
    }
}

impl CairoBackedBuffer {
    /// Creates a new Cairo-backed buffer with the specified dimensions.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        let (width, height) = clamp_size(width, height);
        let stride = width * 4;
        let mut buf = Self {
            surface: None,
            width,
            height,
            stride,
            has_data: false,
            device_scale: std::cell::Cell::new(1.0),
            stale: None,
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
        self.note_painted(x, y, w, h);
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
        self.note_painted(dst_x, dst_y, w, h);
    }

    /// Recreates the surface when dimensions change.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = clamp_size(width, height);
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        self.stride = width * 4;
        self.has_data = false;
        self.surface = None;
        self.stale = None;
        self.ensure_surface();
    }

    /// [`Self::resize`] for a remote desktop that changed size: the last frame
    /// stays on screen, scaled by the viewer like any frame, while the new desktop
    /// is painted into the new surface out of sight.
    ///
    /// A server sends the new desktop in many pieces over a few hundred
    /// milliseconds, blank or half-drawn parts included. Shown as they arrive, they
    /// make a patchwork over the old picture; held back, the resize is one change
    /// of picture. The new frame takes over once every part of it has been
    /// painted, or after [`STALE_FRAME_LIMIT`] if a server leaves some unpainted.
    pub fn resize_keeping_content(&mut self, width: u32, height: u32) {
        if (self.width, self.height) == clamp_size(width, height) {
            return;
        }
        // A resize during a resize keeps the picture the user still sees.
        let old = match self.stale.take() {
            Some(stale) => Some((stale.surface, stale.width, stale.height)),
            None if self.has_data => self.surface.take().map(|s| (s, self.width, self.height)),
            None => None,
        };
        self.resize(width, height);
        if let Some((surface, old_width, old_height)) = old
            && old_width > 0
            && old_height > 0
            && self.width > 0
            && self.height > 0
        {
            self.stale = Some(StaleFrame::new(
                surface,
                (old_width, old_height),
                (self.width, self.height),
            ));
            self.has_data = true;
        }
    }

    /// The frame to draw and its size in pixels: the last one from before a
    /// resize while the new desktop is still being painted (see
    /// [`Self::resize_keeping_content`]), the live buffer otherwise.
    #[must_use]
    pub fn shown_frame(&self) -> Option<(&gtk4::cairo::ImageSurface, u32, u32)> {
        if let Some(stale) = &self.stale
            && stale.since.elapsed() < STALE_FRAME_LIMIT
        {
            return Some((&stale.surface, stale.width, stale.height));
        }
        self.surface.as_ref().map(|s| (s, self.width, self.height))
    }

    /// Records that a rectangle of the new frame was painted, and lets the new
    /// frame take over once all of it was.
    fn note_painted(&mut self, x: u32, y: u32, w: u32, h: u32) {
        if let Some(stale) = &mut self.stale
            && (stale.paint(x, y, w, h) || stale.since.elapsed() >= STALE_FRAME_LIMIT)
        {
            self.stale = None;
        }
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

#[cfg(test)]
mod keep_content_tests {
    use super::{COVER_TILE, CairoBackedBuffer};

    fn paint(buf: &mut CairoBackedBuffer, x: u32, y: u32, w: u32, h: u32) {
        let data = vec![0xFF; (w * h * 4) as usize];
        buf.update_region(x, y, w, h, &data, w * 4);
    }

    fn painted(w: u32, h: u32) -> CairoBackedBuffer {
        let mut buf = CairoBackedBuffer::new(w, h);
        paint(&mut buf, 0, 0, w, h);
        buf
    }

    /// The size of the frame a viewer draws now.
    fn shown(buf: &CairoBackedBuffer) -> (u32, u32) {
        let (_, w, h) = buf.shown_frame().expect("a frame");
        (w, h)
    }

    /// The maintainer's VNC session: the new desktop arrives in pieces, and
    /// none of them is shown until all of it is there.
    #[test]
    fn the_old_frame_is_shown_until_the_new_one_is_painted_whole() {
        let mut buf = painted(1443, 1096);
        buf.resize_keeping_content(2304, 1440);
        assert!(buf.has_data());
        assert_eq!(shown(&buf), (1443, 1096));

        paint(&mut buf, 0, 0, 2304, 32); // the panel
        paint(&mut buf, 0, 32, 1200, 1408); // half the wallpaper
        assert_eq!(shown(&buf), (1443, 1096), "half a desktop is not shown");
        // Painting the same part again does not count twice.
        paint(&mut buf, 0, 32, 1200, 1408);
        assert_eq!(shown(&buf), (1443, 1096));

        paint(&mut buf, 1200, 32, 1104, 1408);
        assert_eq!(shown(&buf), (2304, 1440), "the whole desktop takes over");
    }

    /// Tiles at the right and bottom edge are smaller than the others.
    #[test]
    fn edge_tiles_are_complete_at_their_own_size() {
        let (w, h) = (COVER_TILE * 2 + 5, COVER_TILE + 3);
        let mut buf = painted(10, 10);
        buf.resize_keeping_content(w, h);
        for row in 0..h {
            paint(&mut buf, 0, row, w, 1);
        }
        assert_eq!(shown(&buf), (w, h));
    }

    #[test]
    fn a_resize_during_a_resize_keeps_the_first_picture() {
        let mut buf = painted(800, 600);
        buf.resize_keeping_content(1024, 768);
        buf.resize_keeping_content(1280, 1024);
        assert_eq!(shown(&buf), (800, 600));
        paint(&mut buf, 0, 0, 1280, 1024);
        assert_eq!(shown(&buf), (1280, 1024));
    }

    #[test]
    fn nothing_to_keep_is_an_empty_frame() {
        let mut buf = CairoBackedBuffer::new(4, 4);
        buf.resize_keeping_content(16, 8);
        assert!(!buf.has_data());
        assert_eq!(shown(&buf), (16, 8));
    }

    /// A plain resize (a reconnect) drops the old picture.
    #[test]
    fn a_plain_resize_shows_the_new_frame_at_once() {
        let mut buf = painted(4, 4);
        buf.resize_keeping_content(16, 8);
        buf.resize(32, 16);
        assert_eq!(shown(&buf), (32, 16));
    }

    #[test]
    fn the_same_size_leaves_the_frame_alone() {
        let mut buf = painted(4, 4);
        buf.resize_keeping_content(4, 4);
        assert_eq!(shown(&buf), (4, 4));
        assert!(buf.has_data());
    }
}

#[cfg(test)]
mod area_cap_tests {
    use super::{CairoBackedBuffer, MAX_AREA};

    #[test]
    fn oversized_request_stays_within_the_area_cap() {
        let buf = CairoBackedBuffer::new(16384, 16384);
        assert!(u64::from(buf.width()) * u64::from(buf.height()) <= u64::from(MAX_AREA));
        let mut buf = CairoBackedBuffer::new(100, 100);
        buf.resize_keeping_content(16384, 16384);
        assert!(u64::from(buf.width()) * u64::from(buf.height()) <= u64::from(MAX_AREA));
    }

    #[test]
    fn eight_k_square_is_unchanged() {
        let buf = CairoBackedBuffer::new(8192, 8192);
        assert_eq!((buf.width(), buf.height()), (8192, 8192));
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
