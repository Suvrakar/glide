//! Pure-Rust template locator: zero-mean normalized cross-correlation,
//! coarse-to-fine.
use crate::{SkillError, StepTarget};
use glide_core::Point;

/// An 8-bit grayscale image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gray {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// Largest template side, in shot-space pixels.
pub const TEMPLATE_SIDE: u32 = 64;
/// Minimum NCC score for a match.
pub const MATCH_THRESHOLD: f32 = 0.80;
/// Peaks further apart than this (shot px) both above threshold are ambiguous.
pub const AMBIGUITY_DISTANCE: i32 = 8;

const COARSE: u32 = 4;
const CANDIDATES: usize = 5;
const CANDIDATE_SPACING: i32 = 2;
const REFINE_RADIUS: i32 = 6;
/// Per-pixel variance below which an image patch is "flat".
const FLAT_VARIANCE: f64 = 1e-3;
/// Longest base64 template string accepted (a 64x64 PNG is far smaller).
const MAX_TEMPLATE_B64: usize = 64 * 1024;

impl Gray {
    /// ITU-R BT.601 luma.
    pub fn from_rgba(frame: &glide_capture::Frame) -> Gray {
        let px = frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                ((299 * c[0] as u32 + 587 * c[1] as u32 + 114 * c[2] as u32 + 500) / 1000) as u8
            })
            .collect();
        Gray {
            w: frame.width,
            h: frame.height,
            px,
        }
    }

    /// The part of the `w`x`h` rectangle at (`x`, `y`) that lies inside the
    /// image (possibly empty).
    pub fn crop(&self, x: i32, y: i32, w: u32, h: u32) -> Gray {
        let x0 = (x as i64).clamp(0, self.w as i64) as u32;
        let y0 = (y as i64).clamp(0, self.h as i64) as u32;
        let x1 = (x as i64 + w as i64).clamp(0, self.w as i64) as u32;
        let y1 = (y as i64 + h as i64).clamp(0, self.h as i64) as u32;
        let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if cw == 0 || ch == 0 {
            return Gray {
                w: 0,
                h: 0,
                px: Vec::new(),
            };
        }
        let mut px = Vec::with_capacity((cw * ch) as usize);
        for row in y0..y1 {
            let start = (row * self.w + x0) as usize;
            px.extend_from_slice(&self.px[start..start + cw as usize]);
        }
        Gray { w: cw, h: ch, px }
    }

    fn at(&self, x: u32, y: u32) -> u8 {
        self.px[(y * self.w + x) as usize]
    }

    /// Box-filter downscale by an integer factor (partial edge blocks dropped).
    fn downscale(&self, f: u32) -> Gray {
        let (w, h) = (self.w / f, self.h / f);
        let mut px = Vec::with_capacity((w * h) as usize);
        let n = f * f;
        for by in 0..h {
            for bx in 0..w {
                let mut sum = 0u32;
                for y in by * f..(by + 1) * f {
                    for x in bx * f..(bx + 1) * f {
                        sum += self.at(x, y) as u32;
                    }
                }
                px.push(((sum + n / 2) / n) as u8);
            }
        }
        Gray { w, h, px }
    }
}

/// Grayscale PNG, base64 (standard alphabet).
pub fn encode_template(g: &Gray) -> String {
    use base64::Engine;
    let img = image::GrayImage::from_raw(g.w, g.h, g.px.clone())
        .expect("Gray invariant: buffer length matches dimensions");
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("PNG encoding into memory cannot fail");
    base64::engine::general_purpose::STANDARD.encode(out.into_inner())
}

/// Decode a template. Skill files are untrusted, so size is bounded.
pub fn decode_template(s: &str) -> Result<Gray, SkillError> {
    use base64::Engine;
    let bad = |m: String| SkillError::Invalid(format!("bad template: {m}"));
    if s.len() > MAX_TEMPLATE_B64 {
        return Err(bad("too long".into()));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|e| bad(e.to_string()))?;
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(TEMPLATE_SIDE);
    limits.max_image_height = Some(TEMPLATE_SIDE);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| bad(e.to_string()))?.to_luma8();
    if img.width() == 0 || img.height() == 0 {
        return Err(bad("empty image".into()));
    }
    Ok(Gray {
        w: img.width(),
        h: img.height(),
        px: img.into_raw(),
    })
}

/// Crop a template of up to 64x64 centred on `p` (shot space), shifted to stay
/// inside the shot. The anchor is where `p` falls inside the template.
pub fn make_target(shot: &Gray, p: Point) -> StepTarget {
    let tw = TEMPLATE_SIDE.min(shot.w);
    let th = TEMPLATE_SIDE.min(shot.h);
    let px = p.x.clamp(0, shot.w.saturating_sub(1) as i32);
    let py = p.y.clamp(0, shot.h.saturating_sub(1) as i32);
    let x0 = (px - (tw / 2) as i32).clamp(0, (shot.w - tw) as i32);
    let y0 = (py - (th / 2) as i32).clamp(0, (shot.h - th) as i32);
    StepTarget {
        template: encode_template(&shot.crop(x0, y0, tw, th)),
        anchor: [(px - x0) as u32, (py - y0) as u32],
        fallback_point: [p.x, p.y],
        shot_size: [shot.w, shot.h],
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Located {
    Found { point: Point, score: f32 },
    Ambiguous { best: f32, second: f32 },
    NotFound { best: f32 },
}

/// A template prepared for NCC: zero-mean values and their energy.
struct Prepared {
    w: u32,
    h: u32,
    zero_mean: Vec<f32>,
    energy: f64,
}

impl Prepared {
    /// `None` when the template is flat (nothing to match).
    fn new(t: &Gray) -> Option<Prepared> {
        let n = t.px.len() as f64;
        if n == 0.0 {
            return None;
        }
        let mean = t.px.iter().map(|&v| v as f64).sum::<f64>() / n;
        let zero_mean: Vec<f32> = t.px.iter().map(|&v| (v as f64 - mean) as f32).collect();
        let energy: f64 = zero_mean.iter().map(|&v| (v as f64) * (v as f64)).sum();
        (energy / n >= FLAT_VARIANCE).then_some(Prepared {
            w: t.w,
            h: t.h,
            zero_mean,
            energy,
        })
    }
}

/// An image prepared for NCC: f32 pixels plus integral sums for window stats.
struct Searchable {
    w: u32,
    h: u32,
    px: Vec<f32>,
    /// (w+1)x(h+1) integral images of values and squared values.
    sum: Vec<f64>,
    sum_sq: Vec<f64>,
}

impl Searchable {
    fn new(g: &Gray) -> Searchable {
        let (w, h) = (g.w as usize, g.h as usize);
        let mut sum = vec![0.0; (w + 1) * (h + 1)];
        let mut sum_sq = vec![0.0; (w + 1) * (h + 1)];
        for y in 0..h {
            let (mut row, mut row_sq) = (0.0, 0.0);
            for x in 0..w {
                let v = g.px[y * w + x] as f64;
                row += v;
                row_sq += v * v;
                sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + row;
                sum_sq[(y + 1) * (w + 1) + x + 1] = sum_sq[y * (w + 1) + x + 1] + row_sq;
            }
        }
        Searchable {
            w: g.w,
            h: g.h,
            px: g.px.iter().map(|&v| v as f32).collect(),
            sum,
            sum_sq,
        }
    }

    fn rect(table: &[f64], stride: usize, x: usize, y: usize, w: usize, h: usize) -> f64 {
        table[(y + h) * stride + x + w] - table[y * stride + x + w] - table[(y + h) * stride + x]
            + table[y * stride + x]
    }

    /// NCC of `t` with its top-left at (x, y); caller keeps it in bounds.
    fn ncc(&self, t: &Prepared, x: u32, y: u32) -> f32 {
        let (x, y, tw, th) = (x as usize, y as usize, t.w as usize, t.h as usize);
        let stride = self.w as usize + 1;
        let n = (tw * th) as f64;
        let s = Self::rect(&self.sum, stride, x, y, tw, th);
        let s2 = Self::rect(&self.sum_sq, stride, x, y, tw, th);
        let var = s2 - s * s / n;
        if var / n < FLAT_VARIANCE {
            return 0.0;
        }
        let mut dot = 0.0f64;
        for row in 0..th {
            let img = &self.px[(y + row) * self.w as usize + x..][..tw];
            let tpl = &t.zero_mean[row * tw..][..tw];
            let r: f32 = img.iter().zip(tpl).map(|(a, b)| a * b).sum();
            dot += r as f64;
        }
        // Σ I·(T-mean T) equals Σ (I-mean I)(T-mean T) because Σ(T-mean T) = 0.
        (dot / (var * t.energy).sqrt()) as f32
    }

    fn max_xy(&self, t: &Prepared) -> Option<(u32, u32)> {
        (self.w >= t.w && self.h >= t.h).then(|| (self.w - t.w, self.h - t.h))
    }
}

/// A scored position (template top-left).
#[derive(Debug, Clone, Copy)]
struct Peak {
    x: i32,
    y: i32,
    score: f32,
}

fn far_apart(a: &Peak, b: &Peak, d: i32) -> bool {
    (a.x - b.x).abs().max((a.y - b.y).abs()) >= d
}

/// Best-first, keep up to `k` peaks at least `spacing` apart.
fn pick_spread(mut peaks: Vec<Peak>, k: usize, spacing: i32) -> Vec<Peak> {
    peaks.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Peak> = Vec::with_capacity(k);
    for p in peaks {
        if kept.len() == k {
            break;
        }
        if kept.iter().all(|q| far_apart(&p, q, spacing)) {
            kept.push(p);
        }
    }
    kept
}

/// Coarse pass: every position, return the score grid.
fn score_grid(img: &Searchable, t: &Prepared) -> Option<(u32, u32, Vec<f32>)> {
    let (mx, my) = img.max_xy(t)?;
    let (gw, gh) = (mx + 1, my + 1);
    let mut grid = Vec::with_capacity((gw * gh) as usize);
    for y in 0..gh {
        for x in 0..gw {
            grid.push(img.ncc(t, x, y));
        }
    }
    Some((gw, gh, grid))
}

/// Local maxima (3x3) of a score grid.
fn local_maxima(gw: u32, gh: u32, grid: &[f32]) -> Vec<Peak> {
    let mut out = Vec::new();
    for y in 0..gh as i32 {
        for x in 0..gw as i32 {
            let v = grid[(y as u32 * gw + x as u32) as usize];
            let is_max = (-1..=1).all(|dy| {
                (-1..=1).all(|dx| {
                    let (nx, ny) = (x + dx, y + dy);
                    (dx == 0 && dy == 0)
                        || nx < 0
                        || ny < 0
                        || nx >= gw as i32
                        || ny >= gh as i32
                        || grid[(ny as u32 * gw + nx as u32) as usize] <= v
                })
            });
            if is_max {
                out.push(Peak { x, y, score: v });
            }
        }
    }
    out
}

/// Best full-resolution score within ±`r` of (cx, cy).
fn refine(img: &Searchable, t: &Prepared, cx: i32, cy: i32, r: i32) -> Option<Peak> {
    let (mx, my) = img.max_xy(t)?;
    let mut best: Option<Peak> = None;
    for y in (cy - r).max(0)..=(cy + r).min(my as i32) {
        for x in (cx - r).max(0)..=(cx + r).min(mx as i32) {
            let score = img.ncc(t, x as u32, y as u32);
            if best.is_none_or(|b| score > b.score) {
                best = Some(Peak { x, y, score });
            }
        }
    }
    best
}

/// Find the template in `shot` (shot space); returns the action point (match
/// top-left + anchor).
///
/// Coarse-to-fine zero-mean NCC: search every position at 1/4 scale, keep the
/// top 5 spread-out local maxima, refine each at full scale within ±6 px.
pub fn locate(shot: &Gray, target: &StepTarget) -> Located {
    let not_found = Located::NotFound { best: 0.0 };
    let Ok(tpl) = decode_template(&target.template) else {
        return not_found;
    };
    let Some(full_t) = Prepared::new(&tpl) else {
        return not_found;
    };
    let full = Searchable::new(shot);
    if full.max_xy(&full_t).is_none() {
        return not_found;
    }

    let coarse_t = Prepared::new(&tpl.downscale(COARSE)).filter(|t| t.w >= 3 && t.h >= 3);
    let refined: Vec<Peak> = match coarse_t {
        Some(ct) => {
            let coarse = Searchable::new(&shot.downscale(COARSE));
            let Some((gw, gh, grid)) = score_grid(&coarse, &ct) else {
                return not_found;
            };
            let candidates =
                pick_spread(local_maxima(gw, gh, &grid), CANDIDATES, CANDIDATE_SPACING);
            candidates
                .iter()
                .filter_map(|c| {
                    refine(
                        &full,
                        &full_t,
                        c.x * COARSE as i32,
                        c.y * COARSE as i32,
                        REFINE_RADIUS,
                    )
                })
                .collect()
        }
        // Template too small or too fine-grained to survive downscaling:
        // search every full-resolution position instead.
        None => {
            let Some((gw, gh, grid)) = score_grid(&full, &full_t) else {
                return not_found;
            };
            pick_spread(local_maxima(gw, gh, &grid), CANDIDATES, CANDIDATE_SPACING)
        }
    };

    let mut refined = refined;
    refined.sort_by(|a, b| b.score.total_cmp(&a.score));
    let Some(best) = refined.first().copied() else {
        return not_found;
    };
    if best.score < MATCH_THRESHOLD {
        return Located::NotFound { best: best.score };
    }
    // Refined peaks sorted best-first: the first one more than 8 px from the
    // best is the second-best distinct peak.
    if let Some(rival) = refined
        .iter()
        .skip(1)
        .find(|p| far_apart(p, &best, AMBIGUITY_DISTANCE + 1))
    {
        if rival.score >= MATCH_THRESHOLD {
            return Located::Ambiguous {
                best: best.score,
                second: rival.score,
            };
        }
    }
    Located::Found {
        point: Point {
            x: best.x + target.anchor[0] as i32,
            y: best.y + target.anchor[1] as i32,
        },
        score: best.score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic xorshift noise.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u8 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 24) as u8
        }
    }

    /// A UI-ish synthetic screen: blocky value noise, fine grain, rectangles.
    fn scene(w: u32, h: u32, seed: u64) -> Gray {
        let mut rng = Rng(seed | 1);
        let bw = w.div_ceil(6);
        let blocks: Vec<u8> = (0..bw * h.div_ceil(6)).map(|_| rng.next()).collect();
        let mut px = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let b = blocks[((y / 6) * bw + x / 6) as usize] as i32;
                let grain = (rng.next() as i32 - 128) / 8;
                px[(y * w + x) as usize] = (b + grain).clamp(0, 255) as u8;
            }
        }
        let mut g = Gray { w, h, px };
        for i in 0..12u32 {
            let rx = (rng.next() as u32 * 7 + i * 31) % w.saturating_sub(40).max(1);
            let ry = (rng.next() as u32 * 5 + i * 17) % h.saturating_sub(30).max(1);
            fill(&mut g, rx, ry, 30 + i, 12 + i, rng.next());
        }
        g
    }

    fn fill(g: &mut Gray, x: u32, y: u32, w: u32, h: u32, v: u8) {
        for yy in y..(y + h).min(g.h) {
            for xx in x..(x + w).min(g.w) {
                g.px[(yy * g.w + xx) as usize] = v;
            }
        }
    }

    /// Paste `src` into `dst` with its top-left at (x, y).
    fn paste(dst: &mut Gray, src: &Gray, x: u32, y: u32) {
        for yy in 0..src.h {
            for xx in 0..src.w {
                dst.px[((y + yy) * dst.w + x + xx) as usize] = src.px[(yy * src.w + xx) as usize];
            }
        }
    }

    /// A "button": bordered box with a label-like stripe pattern.
    fn button() -> Gray {
        let mut g = Gray {
            w: 60,
            h: 28,
            px: vec![230; 60 * 28],
        };
        fill(&mut g, 0, 0, 60, 2, 40);
        fill(&mut g, 0, 26, 60, 2, 40);
        fill(&mut g, 0, 0, 2, 28, 40);
        fill(&mut g, 58, 0, 2, 28, 40);
        for (i, x) in [10u32, 16, 19, 25, 33, 36, 44].iter().enumerate() {
            fill(&mut g, *x, 9, 2 + (i as u32 % 3), 10, 20);
        }
        fill(&mut g, 8, 21, 40, 1, 90);
        g
    }

    fn assert_found_near(l: Located, want: Point) {
        match l {
            Located::Found { point, score } => {
                assert!(
                    (point.x - want.x).abs() <= 1 && (point.y - want.y).abs() <= 1,
                    "found {point:?}, want {want:?} (score {score})"
                );
                assert!(score >= 0.8);
            }
            other => panic!("expected Found near {want:?}, got {other:?}"),
        }
    }

    #[test]
    fn finds_template_at_its_exact_spot() {
        let shot = scene(640, 360, 42);
        for p in [
            Point { x: 301, y: 177 },
            Point { x: 50, y: 40 },
            Point { x: 603, y: 333 },
        ] {
            let t = make_target(&shot, p);
            assert_found_near(locate(&shot, &t), p);
        }
    }

    #[test]
    fn finds_template_after_frame_shift() {
        let shot = scene(640, 360, 7);
        let p = Point { x: 222, y: 141 };
        let t = make_target(&shot, p);
        let (dx, dy) = (37i32, -12i32);
        let mut filler = Rng(99);
        let mut shifted = Gray {
            w: shot.w,
            h: shot.h,
            px: vec![0; shot.px.len()],
        };
        for y in 0..shot.h as i32 {
            for x in 0..shot.w as i32 {
                let (sx, sy) = (x - dx, y - dy);
                let v = if sx >= 0 && sy >= 0 && sx < shot.w as i32 && sy < shot.h as i32 {
                    shot.px[(sy as u32 * shot.w + sx as u32) as usize]
                } else {
                    filler.next()
                };
                shifted.px[(y as u32 * shot.w + x as u32) as usize] = v;
            }
        }
        assert_found_near(
            locate(&shifted, &t),
            Point {
                x: p.x + dx,
                y: p.y + dy,
            },
        );
    }

    #[test]
    fn template_from_another_image_is_not_found() {
        let a = scene(640, 360, 1234);
        let b = scene(640, 360, 98765);
        let t = make_target(&b, Point { x: 320, y: 180 });
        assert!(
            matches!(locate(&a, &t), Located::NotFound { .. }),
            "{:?}",
            locate(&a, &t)
        );
    }

    #[test]
    fn duplicated_pattern_is_ambiguous() {
        let mut shot = scene(640, 360, 5);
        // A button on a plain toolbar-like panel larger than the template,
        // so both copies match the whole 64x64 crop.
        let mut panel = Gray {
            w: 80,
            h: 80,
            px: vec![235; 80 * 80],
        };
        paste(&mut panel, &button(), 10, 26);
        paste(&mut shot, &panel, 100, 60);
        paste(&mut shot, &panel, 420, 250);
        let t = make_target(&shot, Point { x: 140, y: 100 });
        match locate(&shot, &t) {
            Located::Ambiguous { best, second } => {
                assert!(best >= 0.8 && second >= 0.8, "{best} {second}");
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
    }

    #[test]
    fn fine_grained_template_falls_back_to_full_search() {
        // A 1-px checkerboard is flat after 4x box filtering.
        let mut shot = scene(200, 150, 8);
        let mut checker = Gray {
            w: 64,
            h: 64,
            px: vec![0; 64 * 64],
        };
        for y in 0..64 {
            for x in 0..64 {
                checker.px[(y * 64 + x) as usize] = if (x + y) % 2 == 0 { 30 } else { 220 };
            }
        }
        paste(&mut shot, &checker, 70, 40);
        let t = make_target(&shot, Point { x: 102, y: 72 });
        assert_found_near(locate(&shot, &t), Point { x: 102, y: 72 });
    }

    #[test]
    fn flat_template_is_not_found() {
        let mut shot = scene(640, 360, 3);
        fill(&mut shot, 200, 100, 100, 100, 128);
        let t = make_target(&shot, Point { x: 250, y: 150 });
        assert!(matches!(locate(&shot, &t), Located::NotFound { .. }));
    }

    #[test]
    fn make_target_clamps_near_edges() {
        let shot = scene(200, 100, 11);
        let t = make_target(&shot, Point { x: 5, y: 98 });
        let g = decode_template(&t.template).unwrap();
        assert_eq!((g.w, g.h), (64, 64));
        assert_eq!(t.anchor, [5, 62]);
        assert_eq!(g, shot.crop(0, 36, 64, 64));
        assert_eq!(t.fallback_point, [5, 98]);
        assert_eq!(t.shot_size, [200, 100]);

        let t = make_target(&shot, Point { x: 197, y: 2 });
        assert_eq!(t.anchor, [197 - 136, 2]);

        // A shot smaller than the template size yields a smaller template.
        let tiny = scene(40, 30, 2);
        let t = make_target(&tiny, Point { x: 20, y: 15 });
        let g = decode_template(&t.template).unwrap();
        assert_eq!((g.w, g.h, t.anchor), (40, 30, [20, 15]));
    }

    #[test]
    fn crop_is_clamped_to_bounds() {
        let shot = scene(50, 40, 9);
        let c = shot.crop(-10, 30, 20, 20);
        assert_eq!((c.w, c.h), (10, 10));
        assert_eq!(c.px[0], shot.px[(30 * 50) as usize]);
        let empty = shot.crop(60, 0, 5, 5);
        assert_eq!((empty.w, empty.h), (0, 0));
    }

    #[test]
    fn from_rgba_uses_luma() {
        let f = glide_capture::Frame::new(2, 1, vec![255, 0, 0, 255, 255, 255, 255, 255]).unwrap();
        let g = Gray::from_rgba(&f);
        assert_eq!((g.w, g.h), (2, 1));
        assert!((g.px[0] as i32 - 76).abs() <= 1, "{}", g.px[0]);
        assert_eq!(g.px[1], 255);
    }

    #[test]
    fn encode_decode_round_trips() {
        let g = scene(64, 48, 77).crop(0, 0, 64, 48);
        let s = encode_template(&g);
        assert_eq!(decode_template(&s).unwrap(), g);
    }

    #[test]
    fn decode_rejects_garbage_and_oversized() {
        assert!(decode_template("not base64 !!").is_err());
        assert!(decode_template("aGVsbG8=").is_err());
        let big = scene(65, 10, 1);
        assert!(decode_template(&encode_template(&big)).is_err());
    }

    #[test]
    fn undecodable_template_is_not_found() {
        let shot = scene(100, 100, 1);
        let mut t = make_target(&shot, Point { x: 50, y: 50 });
        t.template = "!!".into();
        assert!(matches!(locate(&shot, &t), Located::NotFound { .. }));
    }

    #[test]
    #[ignore = "timing benchmark; run with --release -- --ignored --nocapture"]
    fn bench_locate_1280x720() {
        let shot = scene(1280, 720, 2024);
        let t = make_target(&shot, Point { x: 911, y: 433 });
        let n = 10;
        let start = std::time::Instant::now();
        for _ in 0..n {
            assert_found_near(locate(&shot, &t), Point { x: 911, y: 433 });
        }
        println!(
            "locate 1280x720 / 64x64: {:.1} ms per call",
            start.elapsed().as_secs_f64() * 1000.0 / n as f64
        );
    }
}
