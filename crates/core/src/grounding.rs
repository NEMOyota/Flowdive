//! Coarse screen search followed by independent views of the same local region.
//! All model coordinates are relative to the exact raster in that request.
use crate::{automation::Point, guard::Surface, live::jpeg};

pub const UNCERTAIN: &str = "目标不明确，未操作";
pub const RANGE: &str = "定位超过画面范围";
pub const RETRIES: usize = 3;

pub fn overview(rgb: &[u8], dims: (usize, usize)) -> Option<Vec<u8>> {
    let hd = jpeg(rgb, dims, (1536, 1536), 90)?;
    if hd.len() <= 650_000 {
        Some(hd)
    } else {
        jpeg(rgb, dims, (1280, 1280), 80)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Crop {
    dims: (usize, usize),
    left: usize,
    top: usize,
    w: usize,
    h: usize,
}
impl Crop {
    pub fn around(dims: (usize, usize), seed: Point, attempt: usize) -> Option<Self> {
        let (width, height) = dims;
        if !(1..=65535).contains(&width)
            || !(1..=65535).contains(&height)
            || seed.iter().any(|&p| p > 999)
        {
            return None;
        }
        // Change the amount of neighboring context on each pass. Shift the
        // region at screen edges instead of padding it or cutting off a tab.
        let (cw, ch) = [(600, 360), (400, 240), (800, 480)][attempt % RETRIES];
        let (w, h) = (width.min(cw), height.min(ch));
        let origin = |p: u16, size: usize, span: usize| {
            (usize::from(p) * size / 1000)
                .saturating_sub(span / 2)
                .min(size - span)
        };
        Some(Self {
            dims,
            left: origin(seed[0], width, w),
            top: origin(seed[1], height, h),
            w,
            h,
        })
    }
    pub fn project(self, local: Point) -> Option<Point> {
        if local.iter().any(|&p| p > 999) {
            return None;
        }
        let axis = |start: usize, span: usize, full: usize, p: u16| {
            ((start * 1000 + span * usize::from(p) + full / 2) / full).min(999) as u16
        };
        Some([
            axis(self.left, self.w, self.dims.0, local[0]),
            axis(self.top, self.h, self.dims.1, local[1]),
        ])
    }
    pub fn encode(self, rgb: &[u8]) -> Option<Vec<u8>> {
        let (width, height) = self.dims;
        if width.checked_mul(height)?.checked_mul(3)? != rgb.len() {
            return None;
        }
        // Keep sharp text and icon edges. Avoid stretching wide or tall crops.
        let scale = if self.w.max(self.h) <= 600 { 2 } else { 1 };
        let (w, h) = (self.w * scale, self.h * scale);
        let mut out = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let start = ((self.top + y / scale) * width + self.left) * 3;
            for pixel in rgb[start..start + self.w * 3].as_chunks::<3>().0 {
                out.extend_from_slice(pixel);
                if scale == 2 {
                    out.extend_from_slice(pixel);
                }
            }
        }
        jpeg(&out, (w, h), (w, h), 94)
    }
}
fn within(a: Point, b: Point, surface: Surface, dip: u64) -> bool {
    let (Some((x, y)), Some((u, v))) = (surface.map(a[0], a[1]), surface.map(b[0], b[1])) else {
        return false;
    };
    let tolerance = (dip * u64::from(surface.dpi.clamp(96, 240))).div_ceil(96);
    u64::from(x.abs_diff(u)) <= tolerance && u64::from(y.abs_diff(v)) <= tolerance
}
/// Coarse results only anchor the search. Never dispatch the anchor itself.
pub fn nearby(seed: Point, p: Point, surface: Surface) -> bool {
    within(seed, p, surface, 40)
}
pub fn agree(a: Point, b: Point, surface: Surface) -> bool {
    within(a, b, surface, 6)
}

/// The top bar is invisible to capture but still owns mouse hits. Use
/// physical primary-monitor coordinates, including both ends of a drag.
pub fn bar_top(
    rect: [i32; 4],
    screen_height: i32,
    from: (i32, i32),
    to: Option<(i32, i32)>,
) -> Option<i32> {
    let [left, top, right, bottom] = rect;
    let height = bottom.checked_sub(top)?;
    if height <= 0 || right <= left {
        return None;
    }
    let positions = [from, to.unwrap_or(from)];
    (0..=2)
        .filter_map(|row: i32| top.checked_add(row.checked_mul(height.checked_add(10)?)?))
        .find(|&y| {
            y >= 0
                && y.saturating_add(height) <= screen_height
                && positions
                    .iter()
                    .all(|&(px, py)| px < left || px >= right || py < y || py >= y + height)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scope;
    fn surface() -> Surface {
        Surface {
            scope: Scope::Monitor(0),
            left: -1920,
            top: -30,
            width: 1920,
            height: 1080,
            dpi: 96,
            foreground: 3,
            pid: 4,
            process_start: 1,
            roi: 1,
        }
    }
    #[test]
    fn overlay_avoids_tabs_and_drag_end_without_leaving_display() {
        let rect = [662, 10, 1258, 64];
        assert_eq!(bar_top(rect, 1080, (276, 24), None), Some(10));
        assert_eq!(bar_top(rect, 1080, (778, 24), None), Some(74));
        assert_eq!(bar_top(rect, 1080, (1025, 24), Some((1040, 80))), Some(138));
        assert_eq!(bar_top(rect, 1080, (-400, 24), None), Some(10));
        assert_eq!(bar_top(rect, 80, (800, 20), None), None);
    }
    #[test]
    fn maps_clamped_top_bar_and_bottom_corner() {
        for pass in 0..RETRIES {
            let c = Crop::around((1920, 1080), [3, 8], pass).unwrap();
            assert_eq!((c.left, c.top), (0, 0));
            assert_eq!(c.project([0, 0]), Some([0, 0]));
            let other = Crop::around((1920, 1080), [998, 999], pass).unwrap();
            assert_eq!(other.project([999, 999]), Some([999, 999]));
            assert!(other.project([0, 1000]).is_none());
        }
        assert!(Crop::around((0, 0), [0, 0], 0).is_none());
        assert!(Crop::around((1920, 1080), [1000, 0], 0).is_none());
    }
    #[test]
    fn browser_plus_with_coarse_error_does_not_use_coarse_as_click() {
        let s = surface();
        let seed = [165, 31];
        let a = Crop::around((1920, 1080), seed, 0)
            .unwrap()
            .project([470, 55])
            .unwrap();
        let b = Crop::around((1920, 1080), seed, 1)
            .unwrap()
            .project([455, 83])
            .unwrap();
        assert!(!crate::automation::close(seed, a));
        assert!(nearby(seed, a, s) && nearby(seed, b, s) && agree(a, b, s));
        let (x, y) = s.map(a[0], a[1]).unwrap();
        assert!((x + 1622).abs() <= 2 && (y + 10).abs() <= 2);
        assert!(!agree(a, [a[0] + 10, a[1]], s));
        assert!(!nearby(seed, [500, 500], s));
    }
    #[test]
    fn handles_mixed_scale_and_corrupt_rasters() {
        let mut s = surface();
        assert!(!agree([500, 500], [505, 500], s));
        s.dpi = 192;
        assert!(agree([500, 500], [505, 500], s));
        let c = Crop::around((80, 65), [500, 500], 0).unwrap();
        assert!(c.encode(&[0; 1024]).is_none());
        assert!(
            c.encode(&vec![255; 80 * 65 * 3])
                .unwrap()
                .starts_with(&[255, 216])
        );
        assert_eq!(c.project([303, 100]), Some([303, 100]));
    }
}
