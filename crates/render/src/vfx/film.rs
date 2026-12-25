//! Film Emulation: grain, halation, bloom, film breath, damage, gate weave and overscan in one
//! effect, applied in the order a film chain adds them: light scatters in the lens and emulsion
//! (bloom, halation), the print's density drifts (breath), the strip collects dirt (damage), moves
//! in the gate (weave, overscan), and every frame has its own grain.
//!
//! All of it is procedural. Sizes are relative to a 1920×1080 frame (see [`Film::unit`]) rather
//! than to clip pixels, so 4K media, proxies and reduced playback resolutions share one look.

use filmcraft_color::{linear_to_srgb, srgb_to_linear};
use filmcraft_project::EffectInstance;
use rayon::prelude::*;

use super::{bv, chv, cv, fbm, fv, hash_u, hash01, lin, luma, noise1, smoothstep};
use crate::effects::{FxCtx, gaussian};
use crate::image::Image;

/// What differs between film widths. Lengths are millimetres on the strip, x from the picture's centre.
struct Gauge {
    grain_size: f32,
    grain_amount: f32,
    weave: f32,
    picture_w: f32,
    left: f32,
    right: f32,
    /// Perforation centres across the strip, and their size.
    perf_x: &'static [f32],
    perf: [f32; 2],
    advance: Advance,
}

/// How the picture height maps to a frame's length on the strip, and where its perforations are.
enum Advance {
    /// Whole perforations of this pitch along each frame (35mm, 65mm).
    Perfs(f32),
    /// One perforation per frame of at least this length: at the frame line, or beside the picture.
    Single { pitch: f32, at_line: bool },
}

const GAUGES: [Gauge; 4] = [
    Gauge {
        grain_size: 2.1,
        grain_amount: 1.45,
        weave: 1.8,
        picture_w: 5.79,
        left: -4.395,
        right: 3.605,
        perf_x: &[-3.43],
        perf: [0.91, 1.14],
        advance: Advance::Single { pitch: 4.23, at_line: false },
    },
    Gauge {
        grain_size: 1.5,
        grain_amount: 1.2,
        weave: 1.35,
        picture_w: 12.52,
        left: -9.21,
        right: 6.79,
        perf_x: &[-7.395],
        perf: [1.83, 1.27],
        advance: Advance::Single { pitch: 7.62, at_line: true },
    },
    Gauge {
        grain_size: 1.0,
        grain_amount: 1.0,
        weave: 1.0,
        picture_w: 24.89,
        left: -17.5,
        right: 17.5,
        perf_x: &[-14.09, 14.09],
        perf: [2.8, 1.98],
        advance: Advance::Perfs(4.75),
    },
    Gauge {
        grain_size: 0.65,
        grain_amount: 0.75,
        weave: 0.6,
        picture_w: 52.5,
        left: -32.5,
        right: 32.5,
        perf_x: &[-28.6, 28.6],
        perf: [2.8, 1.98],
        advance: Advance::Perfs(4.75),
    },
];

/// The per-frame state every stage shares.
struct Film<'a> {
    e: &'a EffectInstance,
    cx: &'a FxCtx<'a>,
    gauge: &'static Gauge,
    /// Working pixels per pixel of a 1920×1080 frame of the same area.
    unit: f32,
    /// Frames since the clip's start; every random draw is a function of it, so renders repeat.
    frame: i64,
    seed: u64,
}

impl Film<'_> {
    fn f(&self, id: &str) -> f32 {
        fv(self.e, id, self.cx)
    }
    /// A percentage as 0..1.
    fn k(&self, id: &str) -> f32 {
        self.f(id).clamp(0.0, 100.0) / 100.0
    }
    fn on(&self, id: &str) -> bool {
        bv(self.e, id)
    }
    /// Smooth wander in −1..1 with a slow drift under movement at `hz`.
    fn drift(&self, hz: f32, channel: u64) -> f32 {
        let (t, hz) = (self.cx.seconds, f64::from(hz.max(0.0)));
        let n = |rate: f64, ch: u64| noise1(t * rate + 0.31 + ch as f64 * 3.7, ch, self.seed);
        ((0.5 * n(hz * 0.23, channel * 2) + 0.7 * n(hz, channel * 2 + 1)) * 1.4).clamp(-1.0, 1.0)
    }
}

pub fn film_emulation(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let name = cx.clip_name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let fps = if cx.frame_rate.is_finite() && cx.frame_rate > 0.0 { cx.frame_rate } else { 24.0 };
    let film = Film {
        e,
        cx,
        gauge: &GAUGES[chv(e, "gauge").min(3) as usize],
        unit: ((img.w as f32 * img.h as f32) / (1920.0 * 1080.0)).sqrt(),
        frame: (cx.seconds * fps).round() as i64,
        // the clip's name keeps two clips from sharing the same dust and weave
        seed: hash_u(fv(e, "seed", cx).max(0.0) as i64, 0, 0, name),
    };
    // both glows read the picture the lens saw, not each other
    let halo = if film.on("halation_on") { halation(img, &film) } else { None };
    let bloom = if film.on("bloom_on") { bloom(img, &film) } else { None };
    for (light, tint, gain) in [bloom, halo].into_iter().flatten() {
        screen(img, &light, tint.map(|c| c * gain));
    }
    if film.on("breath_on") {
        breath(img, &film);
    }
    if film.on("damage_on") {
        damage(img, &film);
    }
    let emulsion = transport(img, &film);
    if film.on("grain_on") {
        grain(img, &film, emulsion.as_deref());
    }
}

// ------------------------------------------------------------------ halation and bloom

type Glow = (Image, [f32; 3], f32);

/// Gaussian blur that runs at a reduced size once `sigma` is large enough for that not to show.
fn wide_blur(src: &Image, mut sigma: f32) -> Image {
    let (mut small, mut scale) = (src.clone(), 1.0f32);
    while sigma > 5.0 && small.w >= 32 && small.h >= 32 {
        small = small.downsample2();
        sigma *= 0.5;
        scale *= 0.5;
    }
    gaussian(&mut small, sigma, sigma, true);
    if scale == 1.0 {
        return small;
    }
    let mut out = Image::new(src.w, src.h);
    out.px.par_chunks_mut(src.w * 4).enumerate().for_each(|(y, row)| {
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *p = small.sample_bilinear_clamped((x as f32 + 0.5) * scale, (y as f32 + 0.5) * scale);
        }
    });
    out
}

/// Light above `threshold`. Clipped highlights were brighter than the file can say, so the top of
/// the range is pushed up to let small lamps glow as much as they would on film.
fn bright(img: &Image, threshold: f32) -> Image {
    let mut out = img.clone();
    let top = (threshold + 0.3).min(1.0).max(threshold + 0.02);
    out.px.as_chunks_mut::<4>().0.par_iter_mut().for_each(|p| {
        let a = p[3].max(1e-6);
        let l = linear_to_srgb((luma([p[0], p[1], p[2]]) / a).max(0.0));
        let k = smoothstep(threshold, top, l);
        let k = k * (1.0 + 2.0 * k * k);
        *p = p.map(|v| v.max(0.0) * k);
    });
    out
}

/// The sum of a tight core and a wide tail, as scattered light falls off.
fn two_scale(src: &Image, sigma: f32, tail: f32) -> Image {
    let mut near = wide_blur(src, sigma);
    let far = wide_blur(src, sigma * tail);
    near.px.par_iter_mut().zip(far.px.par_iter()).for_each(|(n, f)| *n = *n * 0.6 + *f * 0.4);
    near
}

/// Light that passed through the emulsion and came back from the film base: it exposes the
/// red-sensitive layer around a highlight more than under it.
fn halation(img: &Image, film: &Film) -> Option<Glow> {
    let (amount, radius) = (film.k("halation_amount"), film.f("halation_radius") * film.unit);
    if amount <= 0.0 || radius <= 0.0 {
        return None;
    }
    let mut src = bright(img, film.k("halation_threshold"));
    src.px.as_chunks_mut::<4>().0.par_iter_mut().for_each(|p| {
        let l = luma([p[0], p[1], p[2]]).max(p[0] * 0.6);
        *p = [l, l, l, 0.0];
    });
    let mut halo = two_scale(&src, radius * 0.6, 2.6);
    halo.px.par_iter_mut().zip(src.px.par_iter()).for_each(|(h, s)| *h = (*h - *s * 0.35).max(0.0));
    Some((halo, lin(cv(film.e, "halation_color", film.cx)), amount * 1.6))
}

fn bloom(img: &Image, film: &Film) -> Option<Glow> {
    let (amount, radius) = (film.k("bloom_amount"), film.f("bloom_radius") * film.unit);
    if amount <= 0.0 || radius <= 0.0 {
        return None;
    }
    Some((two_scale(&bright(img, film.k("bloom_threshold")), radius * 0.4, 3.0), [1.0, 0.97, 0.92], amount * 0.9))
}

/// Screen `light` × `gain` over the picture; it rolls off towards white instead of clipping, and
/// makes transparent pixels it lands on visible.
fn screen(img: &mut Image, light: &Image, gain: [f32; 3]) {
    img.px.as_chunks_mut::<4>().0.par_iter_mut().zip(light.px.as_chunks::<4>().0.par_iter()).for_each(|(p, l)| {
        let mut most = 0.0f32;
        for k in 0..3 {
            let add = 1.0 - (-l[k] * gain[k]).exp();
            p[k] += add * (1.0 - p[k].clamp(0.0, 1.0));
            most = most.max(add);
        }
        p[3] += (1.0 - p[3]) * most;
    });
}

// ------------------------------------------------------------------ breath

/// Density drifting from frame to frame: exposure, contrast around mid grey, and colour balance.
fn breath(img: &mut Image, film: &Film) {
    let hz = film.f("breath_speed");
    let stops = film.k("breath_exposure") * 0.7 * film.drift(hz, 10);
    let gamma = 1.0 + film.k("breath_contrast") * 0.35 * film.drift(hz, 11);
    let color = film.k("breath_color") * 0.25;
    let gain = [12, 13, 14].map(|ch| 2f32.powf(stops + color * film.drift(hz, ch)));
    img.map_rgb(|c, _, _| {
        let mut o = [0.0; 3];
        for k in 0..3 {
            o[k] = if gamma == 1.0 { c[k] } else { 0.18 * (c[k].max(0.0) / 0.18).powf(gamma) } * gain[k];
        }
        o
    });
}

// ------------------------------------------------------------------ damage

/// Coverage of dirt that blocks light (`dark`) and of emulsion loss that lets it through (`light`).
struct Marks {
    w: usize,
    h: usize,
    dark: Vec<f32>,
    light: Vec<f32>,
}

impl Marks {
    /// Raise coverage inside a box around (`x`, `y`) to `cover(dx, dy)`.
    fn stamp(&mut self, light: bool, x: f32, y: f32, reach: f32, cover: impl Fn(f32, f32) -> f32) {
        let plane = if light { &mut self.light } else { &mut self.dark };
        let range = |c: f32, max: usize| ((c - reach).floor().max(0.0) as usize)..((c + reach).ceil().max(0.0) as usize).min(max);
        for py in range(y, self.h) {
            for px in range(x, self.w) {
                let v = cover(px as f32 + 0.5 - x, py as f32 + 0.5 - y);
                let p = &mut plane[py * self.w + px];
                *p = p.max(v);
            }
        }
    }
}

fn damage(img: &mut Image, film: &Film) {
    let (w, h) = (img.w as f32, img.h as f32);
    let size = film.f("damage_size").clamp(0.2, 5.0) * film.unit;
    let tone = chv(film.e, "damage_tone");
    let is_light = |r: f32| tone == 2 || (tone == 0 && r < 0.45);
    let mut marks = Marks { w: img.w, h: img.h, dark: vec![0.0; img.w * img.h], light: vec![0.0; img.w * img.h] };
    let r = |i: i64, what: i64| hash01(film.frame, i, what, film.seed);
    // some frames are nearly clean and some are filthy
    let count = |amount: f32, most: f32, what: i64| (amount.powf(1.5) * most * 2.0 * r(-1, what) + r(-2, what)).floor() as i64;

    let dust = film.k("damage_dust");
    for i in 0..if dust > 0.0 { count(dust, 70.0, 1) } else { 0 } {
        let radius = (0.7 + 5.0 * r(i, 12).powi(4)) * size;
        let (squash, turn) = (0.5 + 0.5 * r(i, 13), r(i, 14) * std::f32::consts::TAU);
        let (sin, cos) = turn.sin_cos();
        let (lobes, wobble) = (2.0 + (r(i, 15) * 2.0).floor(), 0.22 * r(i, 16));
        let opacity = 0.45 + 0.55 * r(i, 17);
        marks.stamp(is_light(r(i, 18)), r(i, 10) * w, r(i, 11) * h, radius * 1.4 + 1.0, |dx, dy| {
            let (a, b) = (dx * cos + dy * sin, (dy * cos - dx * sin) / squash);
            let angle = b.atan2(a);
            let edge = radius * (1.0 + wobble * (angle * lobes).sin() + wobble * 0.4 * (angle * (lobes + 1.0) + turn).cos());
            opacity * (1.0 - smoothstep(edge - 0.7, edge + 0.7, a.hypot(b)))
        });
    }

    let hairs = film.k("damage_hairs");
    for i in 0..if hairs > 0.0 { count(hairs, 6.0, 2) } else { 0 } {
        let light = is_light(r(i, 28));
        let (mut x, mut y, mut turn) = (r(i, 20) * w, r(i, 21) * h, r(i, 22) * std::f32::consts::TAU);
        let half = (0.45 + 0.4 * r(i, 23)) * size;
        let length = (25.0 + 150.0 * r(i, 24)) * size;
        let step = half.max(0.6);
        let (curl, opacity) = ((r(i, 25) - 0.5) * 5.0, 0.5 + 0.4 * r(i, 26));
        let steps = (length / step).min(4000.0) as usize;
        for s in 0..steps {
            let t = s as f32 / steps.max(1) as f32;
            turn += (curl + 5.0 * noise1(f64::from(t * 3.0), i as u64, film.seed ^ film.frame as u64)) / steps as f32;
            x += turn.cos() * step;
            y += turn.sin() * step;
            marks.stamp(light, x, y, half + 1.0, |dx, dy| opacity * (half + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0));
        }
    }

    // scratches run along the strip, so one stays at the same place for many frames
    let scratches = film.k("damage_scratches");
    for slot in 0..(scratches * 12.0).ceil() as i64 {
        let hs = |a: i64, what: i64| hash01(slot, a, what, film.seed ^ 0x5c7a);
        let life = 0.4 + 2.2 * f64::from(hs(0, 1));
        let run = (film.cx.seconds / life + f64::from(hs(0, 2))).floor() as i64;
        if hs(run, 3) > 0.25 + 0.45 * scratches {
            continue;
        }
        let light = is_light(hs(run, 4) * 0.65);
        let x = hs(run, 5) * w + noise1(film.cx.seconds * 2.0, slot as u64, film.seed) * 4.0 * size;
        let half = (0.25 + 0.6 * hs(run, 6).powi(2)) * size;
        let opacity = 0.12 + 0.5 * hs(run, 7).powi(2);
        for y in 0..img.h {
            // position along the strip, continuous from one frame to the next
            let along = (film.frame as f64 + f64::from(y as f32 / h)) * 2.3;
            let broken = smoothstep(-0.1, 0.35, noise1(along, slot as u64 + 40, film.seed)) * (0.7 + 0.6 * noise1(along * 9.0, slot as u64 + 120, film.seed));
            let sway = noise1(along * 0.6, slot as u64 + 80, film.seed) * 5.0 * size;
            marks.stamp(light, x + sway, y as f32 + 0.5, half + 1.0, |dx, dy| {
                if dy.abs() < 0.5 { opacity * broken * (half + 0.5 - dx.abs()).clamp(0.0, 1.0) } else { 0.0 }
            });
        }
    }

    img.px.as_chunks_mut::<4>().0.par_iter_mut().zip(marks.dark.par_iter().zip(&marks.light)).for_each(|(p, (&dark, &light))| {
        for k in 0..3 {
            let v = p[k] * (1.0 - dark * 0.92);
            p[k] = v + (0.85 * p[3] - v).max(0.0) * light;
        }
    });
}

// ------------------------------------------------------------------ gate weave and overscan

/// Signed distance to a rounded rectangle centred on the origin (negative inside).
fn rounded_rect(x: f32, y: f32, half_w: f32, half_h: f32, r: f32) -> f32 {
    let (dx, dy) = (x.abs() - half_w + r, y.abs() - half_h + r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// Catmull-Rom sample with edges repeated, held within the four nearest pixels so it can't ring.
/// Bilinear sampling would soften the picture by a different amount on every frame of weave.
fn sharp_sample(img: &Image, x: f32, y: f32) -> [f32; 4] {
    let (fx, fy) = (x - 0.5, y - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let weights =
        |t: f32| [((2.0 - t) * t - 1.0) * t * 0.5, ((3.0 * t - 5.0) * t * t + 2.0) * 0.5, ((4.0 - 3.0 * t) * t + 1.0) * t * 0.5, (t - 1.0) * t * t * 0.5];
    let (wx, wy) = (weights(fx - x0), weights(fy - y0));
    let (mut o, mut lo, mut hi) = ([0.0f32; 4], [f32::MAX; 4], [f32::MIN; 4]);
    for (j, wj) in wy.iter().enumerate() {
        for (i, wi) in wx.iter().enumerate() {
            let p = img.get_clamped(x0 as isize + i as isize - 1, y0 as isize + j as isize - 1);
            let near = (1..=2).contains(&i) && (1..=2).contains(&j);
            for k in 0..4 {
                o[k] += p[k] * wi * wj;
                if near {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
    }
    for k in 0..4 {
        o[k] = o[k].clamp(lo[k], hi[k]);
    }
    o
}

/// Move the strip in the gate and pull back to show its edges. With overscan, returns how much of
/// each pixel is emulsion: perforations and the empty gate have no grain.
fn transport(img: &mut Image, film: &Film) -> Option<Vec<f32>> {
    let weave = film.on("weave_on");
    let overscan = film.on("overscan_on") && film.f("overscan_amount") > 0.0;
    let amp = |id: &str| if weave { film.k(id) * film.gauge.weave } else { 0.0 };
    let (w, h) = (img.w as f32, img.h as f32);
    let (ax, ay) = (amp("weave_horizontal") * 0.006 * w, amp("weave_vertical") * 0.006 * w);
    let ar = (amp("weave_rotation") * 0.35).to_radians();
    if !overscan && ax == 0.0 && ay == 0.0 && ar == 0.0 {
        return None;
    }
    let hz = film.f("weave_speed");
    let (ox, oy) = (ax * film.drift(hz, 20), ay * film.drift(hz, 21));
    let (sin, cos) = (ar * film.drift(hz, 22)).sin_cos();
    let zoom = if overscan {
        1.0 / (1.0 + film.k("overscan_amount") * 0.5)
    } else if film.on("weave_cover") {
        // the largest excursion, not this frame's, so the zoom itself never moves
        1.0 + 2.0 * ((ax + ar * h * 0.5 + 1.0) / w).max((ay + ar * w * 0.5 + 1.0) / h)
    } else {
        1.0
    };
    // output pixel → picture pixel, both from the centre
    let locate = |x: usize, y: usize| {
        let (dx, dy) = (x as f32 + 0.5 - w * 0.5 - ox, y as f32 + 0.5 - h * 0.5 - oy);
        ((dx * cos + dy * sin) / zoom, (dy * cos - dx * sin) / zoom)
    };
    let src = std::mem::replace(img, Image::new(img.w, img.h));
    let row_len = src.w * 4;
    if !overscan {
        img.px.par_chunks_mut(row_len).enumerate().for_each(|(y, row)| {
            for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (u, v) = locate(x, y);
                let inside = (w * 0.5 - u.abs() + 0.5).clamp(0.0, 1.0) * (h * 0.5 - v.abs() + 0.5).clamp(0.0, 1.0);
                if inside > 0.0 {
                    *p = sharp_sample(&src, u + w * 0.5, v + h * 0.5).map(|c| c * inside);
                }
            }
        });
        return None;
    }

    let g = film.gauge;
    let mm = g.picture_w / w;
    let picture_h = h * mm;
    let (pitch, perfs, first) = match g.advance {
        Advance::Perfs(p) => {
            let n = ((picture_h + 0.2) / p).ceil().max(1.0);
            (n * p, p, 0.5 * p - n * p * 0.5)
        }
        Advance::Single { pitch, at_line } => {
            let pitch = pitch.max(picture_h * 1.03);
            (pitch, pitch, if at_line { pitch * 0.5 } else { 0.0 })
        }
    };
    let light = film.k("overscan_light");
    let rough = film.k("overscan_roughness") * g.picture_w * 0.004;
    let corner = g.picture_w * 0.012;
    let aa = mm / zoom;
    let edge = |d: f32| (0.5 - d / aa).clamp(0.0, 1.0);
    let mut emulsion = vec![0.0f32; src.w * src.h];
    img.px.par_chunks_mut(row_len).zip(emulsion.par_chunks_mut(src.w)).enumerate().for_each(|(y, (row, mask))| {
        for (x, (p, m)) in row.as_chunks_mut::<4>().0.iter_mut().zip(mask).enumerate() {
            let (u, v) = locate(x, y);
            let (sx, sy) = (u * mm, v * mm);
            // neighbouring frames of the strip repeat this one: only a sliver of them shows
            let fy = sy - (sy / pitch).round() * pitch;
            let strip = edge((g.left - sx).max(sx - g.right));
            let mut d = rounded_rect(sx, fy, g.picture_w * 0.5, picture_h * 0.5, corner);
            if rough > 0.0 && d.abs() < rough * 2.0 {
                // the gate is part of the camera, so its burrs are the same on every frame
                let q = 14.0 / g.picture_w;
                d += rough * (fbm(sx * q * 4.0, fy * q * 4.0, 0.5, 3.0, film.seed) + 0.4);
            }
            let picture = edge(d);
            let along = sy - first;
            let py = along - (along / perfs).round() * perfs;
            let hole = g.perf_x.iter().map(|c| rounded_rect(sx - c, py, g.perf[0] * 0.5, g.perf[1] * 0.5, g.perf[1] * 0.25)).fold(f32::MAX, f32::min);
            let open = edge(hole) * strip;
            // the lamp behind the strip shines through the holes and bleeds a little into the base
            let bleed = light * 0.07 * (-hole.max(0.0) / (g.perf[1] * 0.2)).exp();
            let base = [0.0035 + bleed, 0.0025 + bleed * 0.4, 0.002 + bleed * 0.15];
            let lamp = [0.95 * light, 0.93 * light, 0.88 * light];
            let pic = if picture > 0.0 { sharp_sample(&src, u + w * 0.5, fy / mm + h * 0.5) } else { [0.0; 4] };
            for k in 0..3 {
                let film_side = (base[k] + (pic[k] + base[k] * (1.0 - pic[3]) - base[k]) * picture) * strip;
                p[k] = film_side + (lamp[k] - film_side) * open;
            }
            p[3] = 1.0;
            *m = strip * (1.0 - open) * (0.4 + 0.6 * picture);
        }
    });
    Some(emulsion)
}

// ------------------------------------------------------------------ grain

/// Noise with unit variance and a Gaussian spectrum of `sigma` pixels: colour layers in the first
/// three channels, the grain they share in the fourth. Wraps at the edges.
fn grain_field(w: usize, h: usize, sigma: f32, seed: u64) -> Vec<f32> {
    let mut white = vec![0.0f32; w * h * 4];
    white.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (i, v) in row.iter_mut().enumerate() {
            // four uniform draws from one hash: close enough to a normal distribution
            let bits = hash_u(i as i64, y as i64, 0, seed);
            let sum: f32 = (0..4).map(|k| ((bits >> (k * 16)) & 0xffff) as f32 / 65535.0 - 0.5).sum();
            *v = sum * 1.732;
        }
    });
    let reach = ((sigma * 2.5).ceil() as usize).min(w.min(h) / 2);
    if reach == 0 || sigma < 0.2 {
        return white;
    }
    let mut kernel: Vec<f32> = (0..=2 * reach).map(|i| (-(i as f32 - reach as f32).powi(2) / (2.0 * sigma * sigma)).exp()).collect();
    let norm = kernel.iter().map(|k| k * k).sum::<f32>().sqrt();
    kernel.iter_mut().for_each(|k| *k /= norm);
    let mut across = vec![0.0f32; w * h * 4];
    across.par_chunks_mut(w * 4).zip(white.par_chunks(w * 4)).for_each(|(out, row)| {
        for (i, k) in kernel.iter().enumerate() {
            // shift the row by whole pixels, in two runs around the wrap
            let shift = ((i + w - reach) % w) * 4;
            let (head, tail) = out.split_at_mut(w * 4 - shift);
            head.iter_mut().zip(&row[shift..]).for_each(|(o, v)| *o += v * k);
            tail.iter_mut().zip(row).for_each(|(o, v)| *o += v * k);
        }
    });
    white.par_chunks_mut(w * 4).enumerate().for_each(|(y, out)| {
        out.fill(0.0);
        for (i, k) in kernel.iter().enumerate() {
            let from = ((y + i + h - reach) % h) * w * 4;
            out.iter_mut().zip(&across[from..from + w * 4]).for_each(|(o, v)| *o += v * k);
        }
    });
    white
}

fn grain(img: &mut Image, film: &Film, emulsion: Option<&[f32]>) {
    let sigma = 0.55 * film.f("grain_size").clamp(0.2, 6.0) * film.gauge.grain_size * film.unit;
    // grain finer than a pixel averages out inside it
    let amount = film.k("grain_amount") * 0.12 * film.gauge.grain_amount * (sigma / 0.4).min(1.0);
    if amount <= 0.0 {
        return;
    }
    let seed = hash_u(film.frame, 1, 0, film.seed);
    let fine = grain_field(img.w, img.h, sigma, seed);
    let clumps = grain_field(img.w, img.h, sigma * 2.2, seed ^ 0xa5a5);
    let color = film.k("grain_color") * 0.8;
    let norm = 1.0 / (color * color + (1.0 - color) * (1.0 - color)).sqrt();
    let (shadows, mids, highlights) = (film.k("grain_shadows"), film.k("grain_mids"), film.k("grain_highlights"));
    let noise = fine.as_chunks::<4>().0.par_iter().zip(clumps.as_chunks::<4>().0.par_iter());
    img.px.as_chunks_mut::<4>().0.par_iter_mut().zip(noise).enumerate().for_each(|(i, (p, (a, b)))| {
        let alpha = p[3];
        if alpha <= 1e-6 {
            return;
        }
        let c = [p[0], p[1], p[2]].map(|v| linear_to_srgb((v / alpha).max(0.0)));
        let l = luma(c);
        let (dark, lit) = (1.0 - smoothstep(0.0, 0.45, l), smoothstep(0.55, 1.0, l));
        // unexposed film has little silver, so pure black stays almost clean
        let response = (dark * shadows + lit * highlights + (1.0 - dark - lit) * mids) * (0.25 + 0.75 * smoothstep(0.0, 0.12, l));
        let gain = amount * response * norm * emulsion.map_or(1.0, |m| m[i]);
        for k in 0..3 {
            let n = |f: &[f32; 4]| f[k] * color + f[3] * (1.0 - color);
            p[k] = srgb_to_linear((c[k] + (n(a) * 0.8 + n(b) * 0.6) * gain).max(0.0)) * alpha;
        }
    });
}
