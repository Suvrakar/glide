//! Pure-Rust template locator: zero-mean normalized cross-correlation,
//! coarse-to-fine.
use crate::{SkillError, StepTarget};
use glide_core::Point;

/// An 8-bit grayscale image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gray {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

/// Largest template side, in shot-space pixels.
pub const TEMPLATE_SIDE: u32 = 64;
/// Minimum NCC score for a match.
pub const MATCH_THRESHOLD: f32 = 0.80;
/// Peaks further apart than this (shot px) both above threshold are ambiguous.
pub const AMBIGUITY_DISTANCE: i32 = 8;

/// Coarse pass: sample every 4th pixel...
const COARSE: u32 = 4;
/// ...of an 8x8 box average. The overlapping window makes the coarse pass
/// tolerant of the up-to-2-px phase error between the template's and the
/// shot's 4-px grids, which matters for thin (1-px) strokes such as text.
const COARSE_WINDOW: u32 = 8;
/// Template phases tried in the coarse pass: offsets 0, PHASE_STEP, ... < 4
/// on each axis, so the residual phase error is below PHASE_STEP px.
const PHASE_STEP: u32 = 2;
/// An unrefined coarse maximum within this of the winner's coarse score
/// counts as a possible duplicate (→ Ambiguous).
const UNEXAMINED_TIE_MARGIN: f32 = 0.03;
/// Coarse candidates refined at full resolution.
const CANDIDATES: usize = 16;
/// The coarse template is "uninformative" when its per-pixel variance is
/// below this fraction of the full template's (fine textures blur to flat).
const COARSE_MIN_VARIANCE_RATIO: f64 = 0.01;
/// Cap on positions scored by the full-resolution fallback; the stride grows
/// (from 2) until the grid fits. Bounds the fallback to ~40k x 4096 MACs.
const MAX_FALLBACK_POSITIONS: u64 = 40_000;
const CANDIDATE_SPACING: i32 = 2;
const REFINE_RADIUS: i32 = 6;
/// Per-pixel variance below which an image patch is "flat".
const FLAT_VARIANCE: f64 = 1e-3;
/// Longest base64 template string accepted (a 64x64 grayscale PNG of pure
/// noise is about 5.6 KiB in base64).
pub const MAX_TEMPLATE_B64: usize = 16 * 1024;

impl Gray {
    /// A `w`x`h` image; `px` must hold exactly `w * h` bytes, row-major.
    pub fn new(w: u32, h: u32, px: Vec<u8>) -> Result<Gray, SkillError> {
        if px.len() as u64 != w as u64 * h as u64 {
            return Err(SkillError::Invalid(format!(
                "gray image {w}x{h} needs {} bytes, got {}",
                w as u64 * h as u64,
                px.len()
            )));
        }
        Ok(Gray { w, h, px })
    }

    pub fn w(&self) -> u32 {
        self.w
    }

    pub fn h(&self) -> u32 {
        self.h
    }

    pub fn px(&self) -> &[u8] {
        &self.px
    }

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

    /// Mean of every `k`x`k` window whose top-left is a multiple of `step`
    /// (only windows fully inside the image).
    fn box_sample(&self, k: u32, step: u32) -> Gray {
        if self.w < k || self.h < k {
            return Gray {
                w: 0,
                h: 0,
                px: Vec::new(),
            };
        }
        let (w, h) = ((self.w - k) / step + 1, (self.h - k) / step + 1);
        let integral = Integral::new(self);
        let n = (k * k) as f64;
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let sum = integral.rect(
                    (x * step) as usize,
                    (y * step) as usize,
                    k as usize,
                    k as usize,
                );
                px.push((sum / n).round() as u8);
            }
        }
        Gray { w, h, px }
    }
}

/// (w+1)x(h+1) integral image of pixel values.
struct Integral {
    stride: usize,
    sum: Vec<f64>,
}

impl Integral {
    fn new(g: &Gray) -> Integral {
        let (w, h) = (g.w as usize, g.h as usize);
        let mut sum = vec![0.0; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0.0;
            for x in 0..w {
                row += g.px[y * w + x] as f64;
                sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + row;
            }
        }
        Integral { stride: w + 1, sum }
    }

    fn rect(&self, x: usize, y: usize, w: usize, h: usize) -> f64 {
        Searchable::rect(&self.sum, self.stride, x, y, w, h)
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
///
/// Errors on an empty shot (nothing to crop).
pub fn make_target(shot: &Gray, p: Point) -> Result<StepTarget, SkillError> {
    if shot.w == 0 || shot.h == 0 {
        return Err(SkillError::Invalid(
            "cannot make a target from an empty shot".into(),
        ));
    }
    let tw = TEMPLATE_SIDE.min(shot.w);
    let th = TEMPLATE_SIDE.min(shot.h);
    let px = p.x.clamp(0, shot.w.saturating_sub(1) as i32);
    let py = p.y.clamp(0, shot.h.saturating_sub(1) as i32);
    let x0 = (px - (tw / 2) as i32).clamp(0, (shot.w - tw) as i32);
    let y0 = (py - (th / 2) as i32).clamp(0, (shot.h - th) as i32);
    Ok(StepTarget {
        template: encode_template(&shot.crop(x0, y0, tw, th)),
        anchor: [(px - x0) as u32, (py - y0) as u32],
        fallback_point: [px, py],
        shot_size: [shot.w, shot.h],
    })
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
    /// Per-pixel variance.
    fn variance(&self) -> f64 {
        self.energy / self.zero_mean.len() as f64
    }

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

/// Coarse grid width, height, best score per cell and the phase it came from.
type PhaseGrid = (u32, u32, Vec<f32>, Vec<(u32, u32)>);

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

/// Score every `stride`-th position; grid cell (i, j) is position
/// (i * stride, j * stride).
fn score_grid(img: &Searchable, t: &Prepared, stride: u32) -> Option<(u32, u32, Vec<f32>)> {
    let (mx, my) = img.max_xy(t)?;
    let (gw, gh) = (mx / stride + 1, my / stride + 1);
    let mut grid = Vec::with_capacity((gw * gh) as usize);
    for y in 0..gh {
        for x in 0..gw {
            grid.push(img.ncc(t, x * stride, y * stride));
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
/// Coarse-to-fine zero-mean NCC:
/// 1. Coarse: 8x8 box means sampled every 4 px, for both images; score every
///    coarse position; keep the best 16 local maxima at least 2 coarse px
///    apart.
/// 2. Refine each candidate at full resolution within ±6 px.
/// 3. Best refined score ≥ 0.80 → Found, unless another refined peak more
///    than 8 px away also scores ≥ 0.80 → Ambiguous. If more coarse maxima
///    within 0.03 of the winner's coarse score were left unrefined (a highly
///    repetitive screen), the answer is Ambiguous too: an unexamined
///    duplicate could be the real one.
///
/// If the template has no usable coarse structure (too small, or a fine
/// texture that blurs flat), the full-resolution image is scanned on a grid
/// of stride ≥ 2, grown so that at most 40k positions are scored, and the
/// best grid points are refined within ±stride.
///
/// Bad input (undecodable or flat template, anchor outside the template,
/// template larger than the shot) is `NotFound { best: 0.0 }`.
pub fn locate(shot: &Gray, target: &StepTarget) -> Located {
    let not_found = Located::NotFound { best: 0.0 };
    let Ok(tpl) = decode_template(&target.template) else {
        return not_found;
    };
    if target.anchor[0] >= tpl.w || target.anchor[1] >= tpl.h {
        return not_found;
    }
    let Some(full_t) = Prepared::new(&tpl) else {
        return not_found;
    };
    let full = Searchable::new(shot);
    let Some((mx, my)) = full.max_xy(&full_t) else {
        return not_found;
    };

    let coarse_t = Prepared::new(&tpl.box_sample(COARSE_WINDOW, COARSE)).filter(|ct| {
        ct.w >= 3 && ct.h >= 3 && ct.variance() >= COARSE_MIN_VARIANCE_RATIO * full_t.variance()
    });
    let (mut refined, unexamined) = match coarse_t {
        Some(_) => {
            let coarse = Searchable::new(&shot.box_sample(COARSE_WINDOW, COARSE));
            // Score each template phase; per coarse cell keep the best phase.
            // Cell (i, j) of phase (ox, oy) means template top-left at
            // (4i - ox, 4j - oy).
            let mut best_grid: Option<PhaseGrid> = None;
            for oy in (0..COARSE).step_by(PHASE_STEP as usize) {
                for ox in (0..COARSE).step_by(PHASE_STEP as usize) {
                    let shifted = tpl.crop(ox as i32, oy as i32, tpl.w, tpl.h);
                    let Some(pt) = Prepared::new(&shifted.box_sample(COARSE_WINDOW, COARSE))
                        .filter(|t| t.w >= 3 && t.h >= 3)
                    else {
                        continue;
                    };
                    let Some((gw, gh, grid)) = score_grid(&coarse, &pt, 1) else {
                        continue;
                    };
                    match &mut best_grid {
                        None => {
                            let phases = vec![(ox, oy); grid.len()];
                            best_grid = Some((gw, gh, grid, phases));
                        }
                        Some((bw, bh, bgrid, phases)) => {
                            for y in 0..gh.min(*bh) {
                                for x in 0..gw.min(*bw) {
                                    let (a, b) = ((y * *bw + x) as usize, (y * gw + x) as usize);
                                    if grid[b] > bgrid[a] {
                                        bgrid[a] = grid[b];
                                        phases[a] = (ox, oy);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let Some((gw, _gh, grid, phases)) = best_grid else {
                return not_found;
            };
            let gh = grid.len() as u32 / gw;
            let mut picked = pick_spread(
                local_maxima(gw, gh, &grid),
                CANDIDATES + 1,
                CANDIDATE_SPACING,
            );
            let extra = (picked.len() > CANDIDATES).then(|| picked.remove(CANDIDATES));
            let refined: Vec<(Peak, f32)> = picked
                .iter()
                .filter_map(|c| {
                    let (ox, oy) = phases[(c.y as u32 * gw + c.x as u32) as usize];
                    let p = refine(
                        &full,
                        &full_t,
                        c.x * COARSE as i32 - ox as i32,
                        c.y * COARSE as i32 - oy as i32,
                        REFINE_RADIUS,
                    )?;
                    Some((p, c.score))
                })
                .collect();
            (refined, extra)
        }
        None => {
            let positions = (mx as u64 + 1) * (my as u64 + 1);
            let mut stride = 2u32;
            while positions / (stride as u64 * stride as u64) > MAX_FALLBACK_POSITIONS {
                stride += 1;
            }
            let Some((gw, gh, grid)) = score_grid(&full, &full_t, stride) else {
                return not_found;
            };
            let s = stride as i32;
            let refined = pick_spread(local_maxima(gw, gh, &grid), CANDIDATES, CANDIDATE_SPACING)
                .iter()
                .filter_map(|c| {
                    let p = refine(&full, &full_t, c.x * s, c.y * s, s)?;
                    Some((p, c.score))
                })
                .collect();
            (refined, None)
        }
    };

    refined.sort_by(|a, b| b.0.score.total_cmp(&a.0.score));
    let Some(&(best, best_coarse)) = refined.first() else {
        return not_found;
    };
    if best.score < MATCH_THRESHOLD {
        return Located::NotFound { best: best.score };
    }
    // Refined peaks sorted best-first: the first one more than 8 px from the
    // best is the second-best distinct peak.
    if let Some((rival, _)) = refined
        .iter()
        .skip(1)
        .find(|(p, _)| far_apart(p, &best, AMBIGUITY_DISTANCE + 1))
    {
        if rival.score >= MATCH_THRESHOLD {
            return Located::Ambiguous {
                best: best.score,
                second: rival.score,
            };
        }
    }
    if let Some(extra) = unexamined {
        if extra.score >= best_coarse - UNEXAMINED_TIE_MARGIN {
            return Located::Ambiguous {
                best: best.score,
                second: extra.score,
            };
        }
    }
    Located::Found {
        // anchor < 64 (checked above), so these cannot overflow; saturate anyway.
        point: Point {
            x: best.x.saturating_add(target.anchor[0] as i32),
            y: best.y.saturating_add(target.anchor[1] as i32),
        },
        score: best.score,
    }
}

/// Synthetic grayscale screens shared by the locator and replay tests.
#[cfg(test)]
pub(crate) mod test_images {
    use super::Gray;

    /// Deterministic xorshift noise.
    pub struct Rng(pub u64);
    impl Rng {
        pub fn next(&mut self) -> u8 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 24) as u8
        }
    }

    /// A UI-ish synthetic screen: blocky value noise, fine grain, rectangles.
    pub fn scene(w: u32, h: u32, seed: u64) -> Gray {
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

    pub fn fill(g: &mut Gray, x: u32, y: u32, w: u32, h: u32, v: u8) {
        for yy in y..(y + h).min(g.h) {
            for xx in x..(x + w).min(g.w) {
                g.px[(yy * g.w + xx) as usize] = v;
            }
        }
    }

    /// Paste `src` into `dst` with its top-left at (x, y).
    pub fn paste(dst: &mut Gray, src: &Gray, x: u32, y: u32) {
        for yy in 0..src.h {
            for xx in 0..src.w {
                dst.px[((y + yy) * dst.w + x + xx) as usize] = src.px[(yy * src.w + xx) as usize];
            }
        }
    }

    /// A "button": bordered box with a label-like stripe pattern.
    pub fn button() -> Gray {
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

    /// `shot` moved by (dx, dy); uncovered pixels are filled with noise.
    pub fn shifted(shot: &Gray, dx: i32, dy: i32, seed: u64) -> Gray {
        let mut filler = Rng(seed | 1);
        let mut px = vec![0; shot.px.len()];
        for y in 0..shot.h as i32 {
            for x in 0..shot.w as i32 {
                let (sx, sy) = (x - dx, y - dy);
                px[(y as u32 * shot.w + x as u32) as usize] =
                    if sx >= 0 && sy >= 0 && sx < shot.w as i32 && sy < shot.h as i32 {
                        shot.px[(sy as u32 * shot.w + sx as u32) as usize]
                    } else {
                        filler.next()
                    };
            }
        }
        Gray {
            w: shot.w,
            h: shot.h,
            px,
        }
    }

    /// An opaque gray RGBA frame whose luma is exactly `g`.
    pub fn to_frame(g: &Gray) -> glide_capture::Frame {
        let rgba = g.px.iter().flat_map(|&v| [v, v, v, 255]).collect();
        glide_capture::Frame::new(g.w, g.h, rgba).expect("matching buffer")
    }
}

#[cfg(test)]
mod tests {
    use super::test_images::*;
    use super::*;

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
            let t = make_target(&shot, p).unwrap();
            assert_found_near(locate(&shot, &t), p);
        }
    }

    #[test]
    fn finds_template_after_frame_shift() {
        let shot = scene(640, 360, 7);
        let p = Point { x: 222, y: 141 };
        let t = make_target(&shot, p).unwrap();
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
        let t = make_target(&b, Point { x: 320, y: 180 }).unwrap();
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
        let t = make_target(&shot, Point { x: 140, y: 100 }).unwrap();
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
        let t = make_target(&shot, Point { x: 102, y: 72 }).unwrap();
        assert_found_near(locate(&shot, &t), Point { x: 102, y: 72 });
    }

    #[test]
    fn flat_template_is_not_found() {
        let mut shot = scene(640, 360, 3);
        fill(&mut shot, 200, 100, 100, 100, 128);
        let t = make_target(&shot, Point { x: 250, y: 150 }).unwrap();
        assert!(matches!(locate(&shot, &t), Located::NotFound { .. }));
    }

    #[test]
    fn make_target_clamps_near_edges() {
        let shot = scene(200, 100, 11);
        let t = make_target(&shot, Point { x: 5, y: 98 }).unwrap();
        let g = decode_template(&t.template).unwrap();
        assert_eq!((g.w, g.h), (64, 64));
        assert_eq!(t.anchor, [5, 62]);
        assert_eq!(g, shot.crop(0, 36, 64, 64));
        assert_eq!(t.fallback_point, [5, 98]);
        assert_eq!(t.shot_size, [200, 100]);

        let t = make_target(&shot, Point { x: 197, y: 2 }).unwrap();
        assert_eq!(t.anchor, [197 - 136, 2]);

        // A shot smaller than the template size yields a smaller template.
        let tiny = scene(40, 30, 2);
        let t = make_target(&tiny, Point { x: 20, y: 15 }).unwrap();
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
        let mut t = make_target(&shot, Point { x: 50, y: 50 }).unwrap();
        t.template = "!!".into();
        assert!(matches!(locate(&shot, &t), Located::NotFound { .. }));
    }

    #[test]
    #[ignore = "timing benchmark; run with --release -- --ignored --nocapture"]
    fn bench_locate_1280x720() {
        let shot = scene(1280, 720, 2024);
        let t = make_target(&shot, Point { x: 911, y: 433 }).unwrap();
        let n = 10;
        let start = std::time::Instant::now();
        for _ in 0..n {
            assert_found_near(locate(&shot, &t), Point { x: 911, y: 433 });
        }
        println!(
            "locate 1280x720 / 64x64: {:.1} ms per call",
            start.elapsed().as_secs_f64() * 1000.0 / n as f64
        );
        let text = text_scene(1280, 720);
        let t = make_target(&text, Point { x: 777, y: 301 }).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..n {
            // The synthetic text layout repeats at this size, so Ambiguous is
            // a legitimate answer here; this only measures time.
            assert!(!matches!(locate(&text, &t), Located::NotFound { .. }));
        }
        println!(
            "locate 1280x720 text / 64x64: {:.1} ms per call",
            start.elapsed().as_secs_f64() * 1000.0 / n as f64
        );
        let mut fine = scene(1280, 720, 8);
        let mut checker = Gray::new(64, 64, vec![0; 64 * 64]).unwrap();
        for y in 0..64 {
            for x in 0..64 {
                checker.px[(y * 64 + x) as usize] = if (x + y) % 2 == 0 { 30 } else { 220 };
            }
        }
        paste(&mut fine, &checker, 701, 333);
        let t = make_target(&fine, Point { x: 733, y: 365 }).unwrap();
        let start = std::time::Instant::now();
        assert_found_near(locate(&fine, &t), Point { x: 733, y: 365 });
        println!(
            "locate 1280x720 fine-texture fallback: {:.1} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }

    // ---- Fix round 1 ----

    #[test]
    fn gray_new_checks_buffer_length() {
        assert!(Gray::new(3, 2, vec![0; 6]).is_ok());
        assert!(Gray::new(3, 2, vec![0; 5]).is_err());
        let g = Gray::new(3, 2, vec![7; 6]).unwrap();
        assert_eq!((g.w(), g.h(), g.px().len()), (3, 2, 6));
    }

    #[test]
    fn make_target_on_empty_shot_is_an_error() {
        let empty = Gray::new(0, 0, vec![]).unwrap();
        assert!(make_target(&empty, Point { x: 0, y: 0 }).is_err());
        let line = Gray::new(5, 0, vec![]).unwrap();
        assert!(make_target(&line, Point { x: 1, y: 0 }).is_err());
    }

    #[test]
    fn hostile_anchor_does_not_panic() {
        let shot = scene(200, 120, 4);
        let mut t = make_target(&shot, Point { x: 100, y: 60 }).unwrap();
        for anchor in [[u32::MAX, 0], [i32::MAX as u32, 3], [64, 64]] {
            t.anchor = anchor;
            assert!(
                matches!(locate(&shot, &t), Located::NotFound { .. }),
                "{anchor:?}"
            );
        }
    }

    /// 5x7 bitmap glyphs, 1-px strokes: rows top to bottom, '#' = ink.
    fn glyph(c: char) -> [&'static str; 7] {
        match c {
            'a' => [
                ".....", ".....", ".###.", "....#", ".####", "#...#", ".####",
            ],
            'e' => [
                ".....", ".....", ".###.", "#...#", "#####", "#....", ".###.",
            ],
            'f' => [
                "..##.", ".#...", "####.", ".#...", ".#...", ".#...", ".#...",
            ],
            'i' => [
                "..#..", ".....", ".##..", "..#..", "..#..", "..#..", ".###.",
            ],
            'l' => [
                ".##..", "..#..", "..#..", "..#..", "..#..", "..#..", ".###.",
            ],
            'n' => [
                ".....", ".....", "#.##.", "##..#", "#...#", "#...#", "#...#",
            ],
            'o' => [
                ".....", ".....", ".###.", "#...#", "#...#", "#...#", ".###.",
            ],
            's' => [
                ".....", ".....", ".####", "#....", ".###.", "....#", "####.",
            ],
            't' => [
                ".#...", ".#...", "####.", ".#...", ".#...", ".#..#", "..##.",
            ],
            'v' => [
                ".....", ".....", "#...#", "#...#", "#...#", ".#.#.", "..#..",
            ],
            'w' => [
                ".....", ".....", "#...#", "#...#", "#.#.#", "#.#.#", ".#.#.",
            ],
            'd' => [
                "....#", "....#", ".####", "#...#", "#...#", "#...#", ".####",
            ],
            _ => ["....."; 7],
        }
    }

    fn text(g: &mut Gray, x: u32, y: u32, s: &str, ink: u8) {
        for (k, c) in s.chars().enumerate() {
            for (row, bits) in glyph(c).iter().enumerate() {
                for (col, b) in bits.bytes().enumerate() {
                    if b == b'#' {
                        let (px, py) = (x + k as u32 * 6 + col as u32, y + row as u32);
                        if px < g.w && py < g.h {
                            g.px[(py * g.w + px) as usize] = ink;
                        }
                    }
                }
            }
        }
    }

    /// A text-heavy "editor" window: white background, 1-px panel borders,
    /// a menu bar and lines of words.
    fn text_scene(w: u32, h: u32) -> Gray {
        let mut g = Gray {
            w,
            h,
            px: vec![242; (w * h) as usize],
        };
        fill(&mut g, 0, 0, w, 18, 225);
        fill(&mut g, 0, 18, w, 1, 160);
        fill(&mut g, 150, 19, 1, h - 19, 170);
        let menu = ["file", "edit", "view", "tools"];
        for (i, m) in menu.iter().enumerate() {
            text(&mut g, 6 + i as u32 * 45, 6, m, 20);
        }
        let words = [
            "lane", "stone", "fade", "inlet", "vista", "tide", "solid", "wave", "dent", "lost",
        ];
        let mut k = 0;
        for line in 0..((h - 40) / 13) {
            let mut x = 160 + (line * 7) % 23;
            while x + 40 < w {
                let wd = words[(k * 7 + line as usize) % words.len()];
                text(&mut g, x, 30 + line * 13, wd, 25);
                x += wd.len() as u32 * 6 + 6 + (k as u32 % 3) * 2;
                k += 1;
            }
        }
        for i in 0..((h - 40) / 18) {
            text(&mut g, 8, 30 + i * 18, words[i as usize % words.len()], 60);
        }
        g
    }

    fn shift(g: &Gray, dx: i32, dy: i32, fill_v: u8) -> Gray {
        let mut out = Gray {
            w: g.w,
            h: g.h,
            px: vec![fill_v; g.px.len()],
        };
        for y in 0..g.h as i32 {
            for x in 0..g.w as i32 {
                let (sx, sy) = (x - dx, y - dy);
                if sx >= 0 && sy >= 0 && sx < g.w as i32 && sy < g.h as i32 {
                    out.px[(y as u32 * g.w + x as u32) as usize] =
                        g.px[(sy as u32 * g.w + sx as u32) as usize];
                }
            }
        }
        out
    }

    #[test]
    fn finds_thin_text_after_unaligned_shift() {
        let shot = text_scene(640, 360);
        for p in [
            Point { x: 333, y: 101 },
            Point { x: 517, y: 223 },
            Point { x: 30, y: 9 },
            Point { x: 251, y: 290 },
        ] {
            let t = make_target(&shot, p).unwrap();
            assert_found_near(locate(&shot, &t), p);
            let (tx, ty) = (p.x - t.anchor[0] as i32, p.y - t.anchor[1] as i32);
            for (dx, dy) in [(37, 13), (37, -12), (5, 3), (-2, 1)] {
                // Skip shifts that push part of the template off-screen.
                if tx + dx < 0 || ty + dy < 0 || tx + dx + 64 > 640 || ty + dy + 64 > 360 {
                    continue;
                }
                let moved = shift(&shot, dx, dy, 242);
                assert_found_near(
                    locate(&moved, &t),
                    Point {
                        x: p.x + dx,
                        y: p.y + dy,
                    },
                );
            }
        }
    }

    /// A grid of identical "file" icons; one carries `mark`.
    fn icon_grid(mark: impl Fn(&mut Gray, u32, u32)) -> (Gray, Point) {
        let mut g = Gray {
            w: 640,
            h: 360,
            px: vec![240; 640 * 360],
        };
        let mut target = Point { x: 0, y: 0 };
        for row in 0..7u32 {
            for col in 0..14u32 {
                let (x, y) = (13 + col * 44, 21 + row * 47);
                fill(&mut g, x, y, 24, 1, 70);
                fill(&mut g, x, y + 29, 24, 1, 70);
                fill(&mut g, x, y, 1, 30, 70);
                fill(&mut g, x + 23, y, 1, 30, 70);
                text(&mut g, x + 3, y + 36, "file", 40);
                if (row, col) == (4, 9) {
                    mark(&mut g, x, y);
                    target = Point {
                        x: x as i32 + 12,
                        y: y as i32 + 15,
                    };
                }
            }
        }
        (g, target)
    }

    fn not_wrongly_found(l: Located, want: Point) {
        if let Located::Found { point, score } = l {
            assert!(
                (point.x - want.x).abs() <= 1 && (point.y - want.y).abs() <= 1,
                "wrong match at {point:?} (score {score}), want {want:?}"
            );
        }
    }

    #[test]
    fn near_duplicates_never_match_the_wrong_one() {
        // A tiny mark: the others are near-identical, so Ambiguous is fine,
        // but a confident match elsewhere is not.
        let (g, p) = icon_grid(|g, x, y| fill(g, x + 10, y + 12, 3, 3, 20));
        let t = make_target(&g, p).unwrap();
        not_wrongly_found(locate(&g, &t), p);
        not_wrongly_found(
            locate(&shift(&g, 37, 13, 240), &t),
            Point {
                x: p.x + 37,
                y: p.y + 13,
            },
        );
    }

    #[test]
    fn distinctive_mark_is_found_among_near_duplicates() {
        // A clearly different icon body: must be found exactly.
        let (g, p) = icon_grid(|g, x, y| {
            text(g, x + 3, y + 8, "dvd", 15);
            text(g, x + 3, y + 17, "now", 15);
        });
        let t = make_target(&g, p).unwrap();
        assert_found_near(locate(&g, &t), p);
        assert_found_near(
            locate(&shift(&g, 37, 13, 240), &t),
            Point {
                x: p.x + 37,
                y: p.y + 13,
            },
        );
    }

    #[test]
    fn plain_duplicates_are_ambiguous() {
        let (g, p) = icon_grid(|_, _, _| {});
        let t = make_target(&g, p).unwrap();
        assert!(
            matches!(locate(&g, &t), Located::Ambiguous { .. }),
            "{:?}",
            locate(&g, &t)
        );
    }

    #[test]
    fn fine_grained_fallback_on_large_shot_is_bounded() {
        let mut shot = scene(1280, 720, 8);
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
        fill(&mut checker, 20, 20, 9, 9, 128);
        paste(&mut shot, &checker, 701, 333);
        let t = make_target(&shot, Point { x: 733, y: 365 }).unwrap();
        let start = std::time::Instant::now();
        assert_found_near(locate(&shot, &t), Point { x: 733, y: 365 });
        // Generous for debug builds; the bound is on positions searched.
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }
}
