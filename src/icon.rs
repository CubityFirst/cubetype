//! CubeType's mark, drawn in code at whatever size it's wanted: three
//! characters as tiles, growing and firming up on their way to a caret, in
//! snapr's blue. The tray shows the seconds left while it counts down, and
//! fills the tiles in as it types. `build.rs` uses this file too, for the
//! icon in cubetype.exe.

/// snapr's blue.
pub const BLUE: [u8; 4] = [0x3d, 0x9b, 0xff, 0xff];

/// The tiles and the caret, as `[left, top, right, bottom]` on a 32-unit
/// grid. `assets/icon.svg` is the same shapes.
const TILES: [[f32; 4]; 3] = [[0.0, 14.0, 4.0, 18.0], [6.0, 12.0, 14.0, 20.0], [16.0, 10.0, 28.0, 22.0]];
const CARET: [f32; 4] = [30.0, 4.0, 32.0, 28.0];

/// How solid each tile is when idle.
const IDLE: [f32; 3] = [0.3, 0.6, 1.0];

/// How much of a tile not yet typed shows while typing.
const FAINT: f32 = 0.3;

/// Samples across and down each pixel, so the rounded corners are smooth.
const SAMPLES: u32 = 4;

/// Digits 3 pixels wide and 5 high, a row of 3 bits at a time, top first.
const DIGITS: [u16; 10] = [
    0b111_101_101_101_111,
    0b010_110_010_010_111,
    0b111_001_111_100_111,
    0b111_001_111_001_111,
    0b101_101_111_001_001,
    0b111_100_111_001_111,
    0b111_100_111_101_111,
    0b111_001_001_001_001,
    0b111_101_111_101_111,
    0b111_101_111_001_111,
];

/// What the icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Idle,
    /// Seconds until typing starts.
    Countdown(u8),
    /// Typing, this many percent of the way through.
    Typing(u8),
}

/// The icon as RGBA, `size` pixels square.
pub fn rgba(size: u32, look: Look) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let alpha = match look {
                Look::Idle => mark(size, x, y, None),
                Look::Typing(percent) => mark(size, x, y, Some(f32::from(percent.min(100)) / 100.0)),
                Look::Countdown(n) => digit(size, n.min(9), x, y),
            };
            let [r, g, b, a] = BLUE;
            rgba.extend_from_slice(&[r, g, b, (f32::from(a) * alpha).round() as u8]);
        }
    }
    rgba
}

/// How opaque the mark is at pixel `(x, y)`, averaged over samples inside
/// the pixel. Edges on the grid land on whole pixels, so they stay crisp at
/// 16px; only the rounded corners come out partly covered.
fn mark(size: u32, x: u32, y: u32, typed: Option<f32>) -> f32 {
    let unit = size as f32 / 32.0;
    let step = 1.0 / SAMPLES as f32;
    let mut sum = 0.0;
    for sy in 0..SAMPLES {
        for sx in 0..SAMPLES {
            let fx = (x as f32 + (sx as f32 + 0.5) * step) / unit;
            let fy = (y as f32 + (sy as f32 + 0.5) * step) / unit;
            sum += mark_at(fx, fy, typed);
        }
    }
    sum / (SAMPLES * SAMPLES) as f32
}

/// How opaque the mark is at `(x, y)` on the grid. With `typed`, the tiles
/// are faint past that fraction of their widths, read left to right.
fn mark_at(x: f32, y: f32, typed: Option<f32>) -> f32 {
    let [l, _, r, _] = CARET;
    if inside(CARET, (r - l) / 2.0, x, y) {
        return 1.0;
    }
    let total: f32 = TILES.iter().map(|[l, _, r, _]| r - l).sum();
    let mut before = 0.0;
    for (tile, idle) in TILES.into_iter().zip(IDLE) {
        let [l, _, r, _] = tile;
        if inside(tile, (r - l) / 4.0, x, y) {
            let Some(typed) = typed else { return idle };
            return if before + (x - l) < typed * total { 1.0 } else { FAINT };
        }
        before += r - l;
    }
    0.0
}

/// Whether `(x, y)` is in `rect` once its corners are rounded off to
/// `radius`.
fn inside([l, t, r, b]: [f32; 4], radius: f32, x: f32, y: f32) -> bool {
    let dx = (l + radius - x).max(x - (r - radius)).max(0.0);
    let dy = (t + radius - y).max(y - (b - radius)).max(0.0);
    dx * dx + dy * dy <= radius * radius
}

/// How opaque digit `n` is at pixel `(x, y)`, drawn in the middle.
fn digit(size: u32, n: u8, x: u32, y: u32) -> f32 {
    let scale = (size / 8).max(1);
    let (x0, y0) = (size.saturating_sub(3 * scale) / 2, size.saturating_sub(5 * scale) / 2);
    let (Some(dx), Some(dy)) = (x.checked_sub(x0), y.checked_sub(y0)) else {
        return 0.0;
    };
    let (dx, dy) = (dx / scale, dy / scale);
    if dx >= 3 || dy >= 5 {
        return 0.0;
    }
    let bits = DIGITS[usize::from(n)];
    if bits >> ((4 - dy) * 3 + (2 - dx)) & 1 == 1 { 1.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which pixels of a 16px icon are drawn, a row per string: `#` solid,
    /// `+` faint.
    fn rows(look: Look) -> Vec<String> {
        rgba(16, look)
            .chunks_exact(16 * 4)
            .map(|row| {
                row.chunks_exact(4)
                    .map(|p| match p[3] {
                        0 => '.',
                        255 => '#',
                        _ => '+',
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn draws_three_tiles_and_a_caret() {
        let idle = rows(Look::Idle);
        assert_eq!(idle[1], "................");
        // The caret's rounded ends.
        assert_eq!(idle[2], "...............+");
        assert_eq!(idle[13], "...............+");
        // The big tile's rounded corners.
        assert_eq!(idle[5], "........+####+.#");
        // The smaller tiles are faint even when idle.
        assert_eq!(idle[7], "++.++++.######.#");
        assert_eq!(idle[14], "................");
    }

    #[test]
    fn fills_the_tiles_in_as_it_types() {
        let none = rows(Look::Typing(0));
        assert_eq!(none[7], "++.++++.++++++.#");
        let half = rows(Look::Typing(50));
        assert_eq!(half[7], "++.####.++++++.#");
        let all = rows(Look::Typing(100));
        assert_eq!(all[7], "++.####.######.#");
        // A tile fills from the left.
        assert_eq!(rgba(32, Look::Typing(75))[(16 * 32 + 20) * 4 + 3], 255);
        assert!(rgba(32, Look::Typing(75))[(16 * 32 + 26) * 4 + 3] < 255);
    }

    #[test]
    fn counts_down_in_the_middle() {
        let three = rows(Look::Countdown(3));
        assert_eq!(three[2], "................");
        assert_eq!(three[3], ".....######.....");
        assert_eq!(three[5], ".........##.....");
        assert_eq!(three[7], ".....######.....");
        assert_eq!(three[12], ".....######.....");
        assert_eq!(three[13], "................");
    }
}
