//! A deck's track overview as an image: one column a waveform bin, drawn
//! once per track (and theme). Slint drew it as 600 rectangles a deck,
//! each coloured by the playhead: all of them re-evaluated and drawn every
//! frame. Now a played and an unplayed copy; the Deck shows the played one
//! clipped to the playhead.

use slint::{Rgba8Pixel, SharedPixelBuffer};

/// Rows of the image (scaled to the tape's height).
pub const HEIGHT: u32 = 192;

/// Peak/RMS bins as a solid loudness body and faint peak envelope. Leave
/// headroom even for limited masters: their peaks must not fill the tape.
/// Width of the track map's lane image (it is stretched to the deck).
pub const LANE_W: u32 = 1200;

/// The track map's lane, 4 px high: per part (0…1 span, kick playing,
/// a mix spot) a hairline on the second row, solid where the kick plays,
/// dotted where it is out, two rows thick in `spot` for a mix spot; a tick
/// the lane's height where a part starts.
pub fn render_lane(
    parts: &[(f32, f32, bool, bool)],
    line: [u8; 4],
    faint: [u8; 4],
    spot: [u8; 4],
) -> SharedPixelBuffer<Rgba8Pixel> {
    let (w, h) = (LANE_W, 4u32);
    let mut img = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let px = img.make_mut_slice();
    let put = |px: &mut [Rgba8Pixel], x: u32, y: u32, c: [u8; 4]| {
        if x < w && y < h {
            px[(y * w + x) as usize] = Rgba8Pixel { r: c[0], g: c[1], b: c[2], a: c[3] };
        }
    };
    for (k, &(from, to, kicked, ranked)) in parts.iter().enumerate() {
        let (a, b) = ((from * w as f32) as u32, (to * w as f32).ceil() as u32);
        for x in a..b.min(w) {
            if ranked {
                put(px, x, 1, spot);
                put(px, x, 2, spot);
            } else if kicked {
                put(px, x, 1, line);
            } else if (x / 3) % 2 == 0 {
                put(px, x, 1, faint);
            }
        }
        if k > 0 {
            for y in 0..h {
                put(px, a, y, faint);
            }
        }
    }
    img
}

pub fn render(wave: &[[f32; 2]], col: [u8; 4]) -> SharedPixelBuffer<Rgba8Pixel> {
    let w = wave.len().max(1) as u32;
    let mut img = SharedPixelBuffer::<Rgba8Pixel>::new(w, HEIGHT);
    let px = img.make_mut_slice();
    let h = HEIGHT as f32;
    for (x, [peak, rms]) in wave.iter().enumerate() {
        let peak_h = (h * 0.78 * peak.clamp(0.0, 1.0)).max(1.0);
        // RMS preserves the differences the peak-only strip hid.
        // A very dense master still has a body below 60% of the tape.
        let body_h = (h * 0.58 * (rms * 1.5).clamp(0.0, 1.0))
            .max(1.0)
            .min(peak_h);
        for y in 0..HEIGHT {
            let cover = |bar: f32| {
                let top = (h - bar) / 2.0;
                ((y as f32 + 1.0).min(top + bar) - (y as f32).max(top)).clamp(0.0, 1.0)
            };
            let alpha = (0.22 * cover(peak_h)).max(cover(body_h));
            if alpha > 0.0 {
                px[(y * w) as usize + x] = Rgba8Pixel {
                    r: col[0],
                    g: col[1],
                    b: col[2],
                    a: (col[3] as f32 * alpha).round() as u8,
                };
            }
        }
    }
    img
}

thread_local! {
    static LINES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Whether the windows draw Blueprint (set every frame from the first
/// window's Theme), for pictures made away from a window: the Library's
/// preview.
pub fn lines() -> bool {
    LINES.with(|l| l.get())
}
pub fn set_lines(on: bool) {
    LINES.with(|l| l.set(on));
}
/// The overview as `lines()` asks: the ink body in Blueprint (the window
/// makes strokes of it, see `strokes`), else the shaded one.
pub fn render_styled(wave: &[[f32; 2]], col: [u8; 4]) -> SharedPixelBuffer<Rgba8Pixel> {
    if lines() { render_ink(wave, col) } else { render(wave, col) }
}

/// Blueprint's strokes in screen pixels: 2 px wide, 5 px apart. Every
/// picture with strokes is drawn at the size it is shown, never scaled: a
/// pitch that is not a whole number of pixels gives strokes of uneven width
/// and brightness (interference), however wide apart they are.
pub const STROKE_PITCH: usize = 5;
pub const STROKE: usize = 2;

/// Blueprint's overview before its strokes: one solid column a bin, its
/// height the stroke's. `strokes` draws it for the size it is shown at.
pub fn render_ink(wave: &[[f32; 2]], col: [u8; 4]) -> SharedPixelBuffer<Rgba8Pixel> {
    let w = wave.len().max(1);
    let mut img = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, HEIGHT);
    let px = img.make_mut_slice();
    for (x, [peak, rms]) in wave.iter().enumerate() {
        // The peak sets the stroke; the loudness keeps quiet parts short.
        let level = 0.55 * peak.clamp(0.0, 1.0) + 0.45 * (rms * 1.5).clamp(0.0, 1.0);
        let half = ((HEIGHT as f32 * 0.43 * level) as usize).max(1);
        let mid = HEIGHT as usize / 2;
        for y in mid - half..mid + half {
            px[y * w + x] = Rgba8Pixel { r: col[0], g: col[1], b: col[2], a: col[3] };
        }
    }
    img
}

/// `ink` (from `render_ink`) as strokes on a picture of exactly `w` × `h`
/// screen pixels, each stroke the highest of the columns in its cell.
pub fn strokes(ink: &SharedPixelBuffer<Rgba8Pixel>, w: u32, h: u32) -> SharedPixelBuffer<Rgba8Pixel> {
    let (w, h) = (w.clamp(1, 8192), h.clamp(1, 2048));
    let mut img = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let (iw, ih) = (ink.width() as usize, ink.height() as usize);
    if iw == 0 || ih == 0 {
        return img;
    }
    let src = ink.as_slice();
    // The bodies are solid and centred: a column's filled rows above the
    // middle are its height.
    let heights: Vec<usize> = (0..iw)
        .map(|x| (0..ih / 2).filter(|y| src[y * iw + x].a > 0).count())
        .collect();
    let Some(col) = src.iter().find(|p| p.a > 0).copied() else {
        return img;
    };
    let px = img.make_mut_slice();
    let (w, h) = (w as usize, h as usize);
    for xa in (0..w).step_by(STROKE_PITCH) {
        let from = (xa * iw / w).min(iw - 1);
        let to = ((xa + STROKE_PITCH).min(w) * iw).div_ceil(w).clamp(from + 1, iw);
        let top = heights[from..to].iter().copied().max().unwrap_or(0);
        if top == 0 {
            continue;
        }
        // Whole pixels, the same above and below the middle.
        let bar = (top as f32 * h as f32 / ih as f32).max(0.5);
        let ya = (h as f32 / 2.0 - bar).round().max(0.0) as usize;
        for y in ya..(h - ya).max(ya + 1).min(h) {
            for x in xa + 1..(xa + 1 + STROKE).min(w) {
                px[y * w + x] = col;
            }
        }
    }
    img
}

/// `DjState.wave-strokes`: `strokes` of an overview picture, kept for the
/// pictures and sizes on screen (the binding runs again whenever anything
/// about its deck changes). The source is held beside the result, so its
/// address names it.
pub fn strokes_of(ink: slint::Image, w: i32, h: i32) -> slint::Image {
    type Kept = (SharedPixelBuffer<Rgba8Pixel>, i32, i32, slint::Image);
    thread_local! {
        static KEPT: std::cell::RefCell<std::collections::VecDeque<Kept>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    }
    if w < 1 || h < 1 {
        return slint::Image::default();
    }
    let Some(src) = ink.to_rgba8() else {
        return slint::Image::default();
    };
    KEPT.with_borrow_mut(|kept| {
        let at = src.as_slice().as_ptr();
        if let Some(k) = kept.iter().find(|k| k.0.as_slice().as_ptr() == at && k.1 == w && k.2 == h) {
            return k.3.clone();
        }
        let img = slint::Image::from_rgba8(strokes(&src, w as u32, h as u32));
        if kept.len() >= 24 {
            kept.pop_front();
        }
        kept.push_back((src, w, h, img.clone()));
        img
    })
}

/// Strokes along the AI timeline: 128 (64 read as dots, not a waveform).
pub const ARC_BINS: usize = 128;
/// Half a stroke's width, as a share of its cell (the rest is the gap).
pub const ARC_STROKE: f32 = 0.34;
/// A full-loudness stroke reaches this far either side of the rail (px).
pub fn arc_reach(compact: bool) -> f32 {
    if compact { 9.0 } else { 12.0 }
}

/// Coarse RMS groups preserve the track's broad dynamics, with deliberate gaps.
pub fn arc_bins(wave: &[[f32; 2]]) -> Vec<f32> {
    if wave.is_empty() {
        return vec![];
    }
    (0..ARC_BINS)
        .map(|i| {
            let lo = i * wave.len() / ARC_BINS;
            let hi = (((i + 1) * wave.len() / ARC_BINS).max(lo + 1)).min(wave.len());
            let bins = &wave[lo.min(wave.len() - 1)..hi];
            ((bins.iter().map(|b| b[1] * b[1]).sum::<f32>() / bins.len() as f32).sqrt() * 1.5)
                .clamp(0.0, 1.0)
        })
        .collect()
}

/// Sparse, taller loudness strokes following the mission rail; cached per track.
pub fn render_arc(wave: &[[f32; 2]], col: [u8; 4], compact: bool) -> SharedPixelBuffer<Rgba8Pixel> {
    let width = 1024u32;
    let height = if compact { 56 } else { 64 };
    let base = if compact { 34.0 } else { 42.0 };
    let rise = if compact { 14.0 } else { 20.0 };
    let mut image = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let bins = arc_bins(wave);
    if bins.is_empty() {
        return image;
    }
    let pixels = image.make_mut_slice();
    for x in 0..width {
        let p = (x as f32 + 0.5) / width as f32;
        let cell = p * bins.len() as f32;
        if (cell.fract() - 0.5).abs() > ARC_STROKE {
            continue;
        }
        let half = 1.0 + arc_reach(compact) * bins[(cell as usize).min(bins.len() - 1)];
        let center = base - 4.0 * rise * p * (1.0 - p);
        for y in (center - half).floor().max(0.0) as u32
            ..=(center + half).ceil().min((height - 1) as f32) as u32
        {
            let cover = ((y as f32 + 1.0).min(center + half) - (y as f32).max(center - half))
                .clamp(0.0, 1.0);
            pixels[(y * width + x) as usize] = Rgba8Pixel {
                r: col[0],
                g: col[1],
                b: col[2],
                a: (col[3] as f32 * cover) as u8,
            };
        }
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_peaks_leave_headroom_and_reveal_loudness_changes() {
        let img = render(&[[1.0, 0.8], [1.0, 0.3], [0.0, 0.0]], [10, 20, 30, 255]);
        let px = img.as_slice();
        let solid = |x: usize| {
            (0..HEIGHT as usize)
                .filter(|y| px[y * 3 + x].a > 127)
                .count()
        };
        assert!(solid(0) > solid(1) * 2, "equal peaks retain RMS contrast");
        assert!(solid(0) < HEIGHT as usize * 3 / 5);
        assert!(solid(2) <= 2, "silence is a hairline");
        for x in 0..3 {
            assert_eq!(px[x].a, 0);
            assert_eq!(px[(HEIGHT as usize - 1) * 3 + x].a, 0);
        }
        assert!(px[HEIGHT as usize / 2 * 3].a > 127);
    }

    /// At any size every stroke is the same whole pixels wide, solid, on
    /// the same pitch: nothing left to interfere.
    #[test]
    fn blueprint_strokes_are_even_at_every_size() {
        let ink = render_ink(&vec![[1.0, 0.8]; 1000], [10, 20, 30, 200]);
        for (w, h) in [(490, 10), (491, 11), (333, 38), (1371, 80), (2600, 192)] {
            let img = strokes(&ink, w, h);
            assert_eq!((img.width(), img.height()), (w, h));
            let row = &img.as_slice()[(h / 2 * w) as usize..][..w as usize];
            for (x, p) in row.iter().enumerate() {
                let on = (1..1 + STROKE).contains(&(x % STROKE_PITCH));
                assert_eq!(p.a, if on { 200 } else { 0 }, "x {x} of {w}");
            }
        }
        // A short loud hit is kept, and silence is a hairline.
        let mut wave = vec![[0.0, 0.0]; 1000];
        wave[500] = [1.0, 1.0];
        let img = strokes(&render_ink(&wave, [1, 2, 3, 255]), 400, 40);
        let tall = |x: usize| (0..40).filter(|y| img.as_slice()[y * 400 + x].a > 0).count();
        assert!(tall(201) > 30);
        assert!((1..=2).contains(&tall(1)));
        assert!(strokes(&render_ink(&[], [0; 4]), 50, 9).as_slice().iter().all(|p| p.a == 0));
    }

    #[test]
    fn strokes_are_drawn_once_for_a_picture_and_size() {
        let src = slint::Image::from_rgba8(render_ink(&[[1.0, 0.8]; 100], [9; 4]));
        let at = |i: slint::Image| i.to_rgba8().unwrap().as_slice().as_ptr();
        assert_eq!(at(strokes_of(src.clone(), 80, 12)), at(strokes_of(src.clone(), 80, 12)));
        assert_ne!(at(strokes_of(src.clone(), 80, 12)), at(strokes_of(src.clone(), 81, 12)));
        assert_eq!(strokes_of(src, 0, 12).size().width, 0);
    }

    #[test]
    fn envelope_is_symmetric_and_empty_tracks_are_safe() {
        let img = render(&[[1.0, 0.5]], [10, 20, 30, 255]);
        let px = img.as_slice();
        for y in 0..HEIGHT as usize {
            assert_eq!(px[y].a, px[HEIGHT as usize - 1 - y].a);
        }
        let empty = render(&[], [255; 4]);
        assert_eq!(empty.width(), 1);
        assert!(empty.as_slice().iter().all(|p| p.a == 0));
    }
}
