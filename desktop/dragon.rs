//! Original dragon artwork, drawn from curves at any resolution.
//! Coordinates use a 1280 by 800 design space that callers scale and place.
use crate::{
    gfx::{between, fade, floor_rect, rgb, rgba, Canvas, Point},
    rt::{cos, mix, sin, smooth, sqrt, unit, Noise, PI},
};

const LIMIT: usize = 300;

const INK: u32 = rgb(0x140306);
const SHADE: u32 = rgb(0x4a0710);
const RED: u32 = rgb(0x9c1222);
const LIVE: u32 = rgb(0xd9263a);
const HOT: u32 = rgb(0xff5a4c);
const GOLD: u32 = rgb(0xe9a63a);
const PALE: u32 = rgb(0xffdf9a);
const BONE: u32 = rgb(0xfff3d6);

/// Maps design coordinates to pixels.
#[derive(Clone, Copy)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

impl Place {
    pub fn at(self, p: Point) -> Point {
        (self.x + p.0 * self.scale, self.y + p.1 * self.scale)
    }
}

/// Sampled smooth curve through a few control points.
struct Curve {
    points: [Point; LIMIT],
    used: usize,
}

impl Curve {
    fn new(place: Place, control: &[Point], steps: usize) -> Self {
        let mut curve = Self { points: [(0.0, 0.0); LIMIT], used: 0 };
        let at = |i: usize| control.get(i.min(control.len().saturating_sub(1))).copied().unwrap_or_default();
        for span in 0..control.len().saturating_sub(1) {
            let (a, b, c, d) = (at(span.saturating_sub(1)), at(span), at(span + 1), at(span + 2));
            for step in 0..steps {
                let t = step as f32 / steps.max(1) as f32;
                let axis = |a: f32, b: f32, c: f32, d: f32| {
                    0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                        + (3.0 * b - a - 3.0 * c + d) * t * t * t)
                };
                curve.push(place.at((axis(a.0, b.0, c.0, d.0), axis(a.1, b.1, c.1, d.1))));
            }
        }
        curve.push(place.at(at(control.len().saturating_sub(1))));
        curve
    }

    fn push(&mut self, p: Point) {
        if let Some(slot) = self.points.get_mut(self.used) {
            *slot = p;
            self.used += 1;
        }
    }

    fn at(&self, i: usize) -> Point {
        self.points.get(i.min(self.used.saturating_sub(1))).copied().unwrap_or_default()
    }

    fn normal(&self, i: usize) -> Point {
        let (a, b) = (self.at(i.saturating_sub(1)), self.at(i + 1));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = sqrt(dx * dx + dy * dy).max(0.001);
        (-dy / length, dx / length)
    }

    fn progress(&self, i: usize) -> f32 {
        i as f32 / self.used.saturating_sub(1).max(1) as f32
    }

    /// Fill a band along the curve. Both callbacks receive progress and the
    /// normal, and return a half width and a sideways shift in pixels.
    fn band(&self, g: &mut Canvas, first: usize, last: usize, shape: impl Fn(f32, Point) -> (f32, f32), color: impl FnMut(i32, i32) -> u32) {
        let mut outline = [(0.0, 0.0); LIMIT * 2];
        let last = last.min(self.used);
        let count = last.saturating_sub(first);
        if count < 2 {
            return;
        }
        for i in 0..count {
            let p = self.at(first + i);
            let n = self.normal(first + i);
            let (half, shift) = shape(self.progress(first + i), n);
            if let Some(slot) = outline.get_mut(i) {
                *slot = (p.0 + n.0 * (shift + half), p.1 + n.1 * (shift + half));
            }
            if let Some(slot) = outline.get_mut(2 * count - 1 - i) {
                *slot = (p.0 + n.0 * (shift - half), p.1 + n.1 * (shift - half));
            }
        }
        g.polygon(&[outline.get(..2 * count).unwrap_or_default()], color);
    }
}

fn taper(g: &mut Canvas, place: Place, control: &[Point], width: f32, tip: f32, color: u32) {
    let curve = Curve::new(place, control, 14);
    let scale = place.scale;
    curve.band(g, 0, LIMIT, |t, _| (mix(width, tip, t) * scale / 2.0, 0.0), |_, _| color);
}

/// Closed smooth outline through control points, with sharp repeats allowed.
fn blob(g: &mut Canvas, place: Place, control: &[Point], mut color: impl FnMut(i32, i32) -> u32) {
    let mut points = [(0.0, 0.0); LIMIT];
    let mut used = 0;
    let count = control.len().max(1);
    let at = |i: usize| control.get(i % count).copied().unwrap_or_default();
    for i in 0..count {
        let (a, b, c, d) = (at(i + count - 1), at(i), at(i + 1), at(i + 2));
        if b == c {
            continue;
        }
        // A repeated point removes the tangent there and leaves a corner.
        let start = if a == b { (0.0, 0.0) } else { ((c.0 - a.0) / 2.0, (c.1 - a.1) / 2.0) };
        let end = if c == d { (0.0, 0.0) } else { ((d.0 - b.0) / 2.0, (d.1 - b.1) / 2.0) };
        for step in 0..8 {
            let t = step as f32 / 8.0;
            let (t2, t3) = (t * t, t * t * t);
            let (h1, h2, h3, h4) = (2.0 * t3 - 3.0 * t2 + 1.0, t3 - 2.0 * t2 + t, 3.0 * t2 - 2.0 * t3, t3 - t2);
            let p = (
                h1 * b.0 + h2 * start.0 + h3 * c.0 + h4 * end.0,
                h1 * b.1 + h2 * start.1 + h3 * c.1 + h4 * end.1,
            );
            if let Some(slot) = points.get_mut(used) {
                *slot = place.at(p);
                used += 1;
            }
        }
    }
    g.polygon(&[points.get(..used).unwrap_or_default()], &mut color);
}

const BODY: [Point; 17] = [
    (1262.0, 742.0), (1190.0, 768.0), (1122.0, 716.0), (1040.0, 690.0), (930.0, 734.0), (806.0, 744.0),
    (706.0, 676.0), (688.0, 574.0), (768.0, 498.0), (890.0, 486.0), (1016.0, 480.0), (1118.0, 408.0),
    (1140.0, 286.0), (1066.0, 186.0), (942.0, 158.0), (836.0, 196.0), (772.0, 262.0),
];

fn girth(t: f32) -> f32 {
    // Thin tail, full middle, slightly slimmer neck.
    let rise = smooth(t / 0.42);
    let neck = 1.0 - 0.22 * smooth((t - 0.72) / 0.28);
    2.0 + 40.0 * rise * neck
}

/// Side of the body that carries the belly. The dragon rolls over on the way
/// up its last coil, so its spines follow the outside of every bend.
fn roll(t: f32) -> f32 {
    1.0 - 2.0 * smooth((t - 0.62) / 0.15)
}

/// Flat spiral ornament used on joints, cheeks and clouds.
fn swirl(g: &mut Canvas, place: Place, center: Point, radius: f32, turn: f32, width: f32, color: u32) {
    let mut previous = None;
    for i in 0..26 {
        let t = i as f32 / 25.0;
        let angle = PI * (turn + 2.5 * t);
        let reach = radius * (1.0 - 0.8 * t);
        let p = place.at((center.0 + cos(angle) * reach, center.1 + sin(angle) * reach));
        if let Some(before) = previous.replace(p) {
            g.line(before, p, width * (1.0 - 0.45 * t) * place.scale, color);
        }
    }
}

fn leg(g: &mut Canvas, place: Place, joints: &[Point; 4], spread: f32) {
    let [hip, knee, ankle, toe] = *joints;
    let h = place.at(hip);
    g.disc(h.0, h.1, 38.5 * place.scale, INK);
    for (grow, color) in [(5.0, INK), (0.0, SHADE), (-7.0, RED)] {
        let curve = Curve::new(place, &[hip, knee, ankle], 16);
        curve.band(g, 0, LIMIT, |t, _| ((mix(27.0, 10.0, smooth(t)) + grow / 2.0) * place.scale, if grow < 0.0 { -3.0 * place.scale } else { 0.0 }), |_, _| color);
    }
    // Round shoulder with a curl hides where the limb meets the body.
    g.disc(h.0, h.1, 35.0 * place.scale, SHADE);
    g.disc(h.0 - 2.0 * place.scale, h.1 - 3.0 * place.scale, 30.0 * place.scale, RED);
    swirl(g, place, hip, 25.0, 0.2, 4.0, GOLD);
    // Flame tuft at the elbow.
    for i in 0..3 {
        let k = i as f32 - 1.0;
        let out = (knee.0 + (knee.0 - ankle.0) * 0.5 + k * 12.0, knee.1 - 34.0 + k * k * 12.0);
        taper(g, place, &[knee, ((knee.0 + out.0) / 2.0 + 5.0, (knee.1 + out.1) / 2.0), out], 15.0, 0.5, if i == 1 { GOLD } else { LIVE });
    }
    let (dx, dy) = (toe.0 - ankle.0, toe.1 - ankle.1);
    let length = sqrt(dx * dx + dy * dy).max(1.0);
    let (ux, uy) = (dx / length, dy / length);
    for i in 0..4 {
        let k = (i as f32 - 1.5) * spread;
        let turn = |amount: f32, reach: f32| {
            let (s, c) = (sin(amount), cos(amount));
            (ankle.0 + (ux * c - uy * s) * reach, ankle.1 + (ux * s + uy * c) * reach)
        };
        let (mid, tip) = (turn(k, length * 0.62), turn(k * 1.15 + 0.2, length * 1.04));
        let hook = turn(k * 1.15 + 0.62, length * 1.2);
        taper(g, place, &[ankle, mid, tip], 21.0, 11.0, INK);
        taper(g, place, &[ankle, mid, tip], 15.0, 8.0, RED);
        taper(g, place, &[tip, ((tip.0 + hook.0) / 2.0 + ux * 5.0, (tip.1 + hook.1) / 2.0 + uy * 5.0), hook], 11.0, 0.6, INK);
        taper(g, place, &[tip, ((tip.0 + hook.0) / 2.0 + ux * 5.0, (tip.1 + hook.1) / 2.0 + uy * 5.0), hook], 8.0, 0.4, BONE);
    }
}

/// Head in profile, facing left. The origin is the joint with the neck.
pub fn head(g: &mut Canvas, place: Place, whiskers: bool) {
    // Mane, back to front.
    const LOCKS: [([Point; 4], f32, u32); 9] = [
        ([(6.0, -26.0), (62.0, -70.0), (120.0, -66.0), (176.0, -104.0)], 30.0, SHADE),
        ([(8.0, 34.0), (60.0, 58.0), (108.0, 48.0), (152.0, 78.0)], 28.0, SHADE),
        ([(0.0, -38.0), (44.0, -92.0), (94.0, -100.0), (134.0, -146.0)], 28.0, RED),
        ([(10.0, -8.0), (74.0, -34.0), (128.0, -22.0), (190.0, -50.0)], 32.0, LIVE),
        ([(8.0, 14.0), (72.0, 16.0), (120.0, 6.0), (178.0, 28.0)], 30.0, RED),
        ([(-6.0, 36.0), (32.0, 74.0), (74.0, 78.0), (104.0, 118.0)], 24.0, LIVE),
        ([(2.0, -22.0), (54.0, -58.0), (98.0, -50.0), (142.0, -78.0)], 15.0, GOLD),
        ([(6.0, 4.0), (60.0, -8.0), (104.0, -8.0), (150.0, -10.0)], 15.0, GOLD),
        ([(0.0, 28.0), (40.0, 50.0), (78.0, 42.0), (112.0, 62.0)], 13.0, GOLD),
    ];
    for (points, width, color) in &LOCKS {
        taper(g, place, points, width + 6.0, 0.6, INK);
        taper(g, place, points, *width, 0.4, *color);
    }
    // Antlers, far one first.
    for (dx, dy, shade) in [(16.0, 4.0, true), (0.0, 0.0, false)] {
        let p = |x: f32, y: f32| (x + dx, y + dy);
        let stem = [p(-34.0, -48.0), p(-14.0, -92.0), p(26.0, -122.0), p(74.0, -164.0)];
        let prongs = [
            [p(-10.0, -92.0), p(-20.0, -122.0), p(-12.0, -150.0)],
            [p(24.0, -120.0), p(22.0, -146.0), p(38.0, -174.0)],
        ];
        let color = if shade { rgb(0x9a6a26) } else { GOLD };
        taper(g, place, &stem, 21.0, 2.0, INK);
        for prong in &prongs {
            taper(g, place, prong, 15.0, 2.0, INK);
        }
        taper(g, place, &stem, 15.0, 1.0, color);
        for prong in &prongs {
            taper(g, place, prong, 10.0, 1.0, color);
        }
        if !shade {
            taper(g, place, &[p(-32.0, -52.0), p(-14.0, -94.0), p(24.0, -125.0), p(68.0, -163.0)], 5.0, 0.6, PALE);
        }
    }
    // Lower jaw and mouth interior.
    let jaw: [Point; 11] = [
        (10.0, 34.0), (-28.0, 50.0), (-70.0, 60.0), (-108.0, 62.0), (-132.0, 50.0), (-134.0, 38.0),
        (-134.0, 38.0), (-104.0, 42.0), (-70.0, 34.0), (-34.0, 18.0), (6.0, 2.0),
    ];
    blob(g, place, &[(-8.0, 22.0), (-60.0, 44.0), (-122.0, 40.0), (-128.0, 12.0), (-60.0, 2.0), (0.0, 0.0)], |_, _| rgb(0x2a0308));
    // Tongue.
    taper(g, place, &[(-20.0, 22.0), (-66.0, 30.0), (-100.0, 22.0), (-128.0, 30.0)], 13.0, 1.0, HOT);
    outline(g, place, &jaw, SHADE, RED);
    // Lower teeth.
    for (x, y, tall) in [(-122.0, 42.0, 20.0), (-98.0, 43.0, 13.0), (-78.0, 38.0, 12.0), (-58.0, 30.0, 11.0)] {
        fang(g, place, (x, y), -tall, 8.0);
    }
    // Beard.
    for i in 0..4 {
        let x = -24.0 - i as f32 * 26.0;
        let color = if i % 2 == 0 { GOLD } else { LIVE };
        let points = [(x, 52.0), (x + 4.0, 74.0), (x + 20.0, 88.0), (x + 18.0, 108.0 - i as f32 * 5.0)];
        taper(g, place, &points, 15.0, 0.6, INK);
        taper(g, place, &points, 10.0, 0.4, color);
    }
    // Skull: crown, brow, long snout, curled nose, then the upper lip.
    let skull: [Point; 20] = [
        (30.0, -30.0), (4.0, -54.0), (-26.0, -60.0), (-52.0, -54.0), (-66.0, -40.0), (-88.0, -32.0),
        (-114.0, -34.0), (-134.0, -48.0), (-156.0, -46.0), (-168.0, -28.0), (-166.0, -8.0), (-150.0, 6.0),
        (-150.0, 6.0), (-122.0, 6.0), (-94.0, 0.0), (-62.0, 8.0), (-30.0, 20.0), (-4.0, 40.0),
        (24.0, 40.0), (38.0, 6.0),
    ];
    outline(g, place, &skull, RED, LIVE);
    // Cheek plates and snout ridge.
    blob(g, place, &[(24.0, -22.0), (-8.0, -30.0), (-36.0, -14.0), (-34.0, 8.0), (-6.0, 24.0), (22.0, 22.0)], |_, _| rgba(0x7a0c1a, 170));
    swirl(g, place, (2.0, -2.0), 19.0, 0.7, 4.0, GOLD);
    const FRINGE: [([Point; 3], f32, u32); 6] = [
        ([(8.0, -46.0), (42.0, -58.0), (80.0, -50.0)], 20.0, LIVE),
        ([(20.0, -30.0), (54.0, -30.0), (88.0, -20.0)], 18.0, GOLD),
        ([(26.0, -14.0), (56.0, -8.0), (84.0, 8.0)], 19.0, LIVE),
        ([(26.0, 2.0), (52.0, 14.0), (74.0, 32.0)], 17.0, HOT),
        ([(22.0, 18.0), (42.0, 34.0), (58.0, 56.0)], 17.0, GOLD),
        ([(10.0, 32.0), (22.0, 52.0), (30.0, 76.0)], 17.0, LIVE),
    ];
    for (points, width, color) in &FRINGE {
        taper(g, place, points, width + 5.0, 1.0, INK);
        taper(g, place, points, *width, 0.4, *color);
    }
    taper(g, place, &[(-60.0, -42.0), (-90.0, -25.0), (-118.0, -24.0), (-146.0, -34.0)], 9.0, 2.0, HOT);
    for i in 0..4 {
        let x = -84.0 - i as f32 * 15.0;
        taper(g, place, &[(x, -26.0), (x - 4.0, -14.0), (x - 1.0, -3.0)], 3.0, 0.5, SHADE);
    }
    // Upper teeth hang below the lip.
    for (x, y, tall) in [(-146.0, 3.0, 26.0), (-126.0, 5.0, 15.0), (-106.0, 2.0, 14.0), (-86.0, 1.0, 14.0), (-66.0, 6.0, 12.0), (-48.0, 12.0, 11.0)] {
        fang(g, place, (x, y), tall, 9.0);
    }
    // Nostril with a small flare.
    let nose = place.at((-149.0, -24.0));
    g.disc(nose.0, nose.1, 7.5 * place.scale, INK);
    taper(g, place, &[(-140.0, -36.0), (-152.0, -36.0), (-162.0, -24.0)], 6.0, 1.0, PALE);
    // Eye under a heavy brow.
    blob(g, place, &[(-24.0, -32.0), (-24.0, -32.0), (-42.0, -41.0), (-62.0, -30.0), (-62.0, -30.0), (-44.0, -22.0)], |_, _| INK);
    let eye = place.at((-43.0, -31.0));
    g.disc(eye.0, eye.1, 8.6 * place.scale, rgb(0xffb52e));
    g.disc(eye.0, eye.1, 5.6 * place.scale, rgb(0xffec8a));
    taper(g, place, &[(-43.0, -39.0), (-45.0, -31.0), (-43.0, -23.0)], 4.6, 2.0, INK);
    taper(g, place, &[(-10.0, -44.0), (-36.0, -52.0), (-60.0, -42.0), (-76.0, -28.0)], 17.0, 3.0, INK);
    taper(g, place, &[(-10.0, -46.0), (-36.0, -54.0), (-60.0, -44.0), (-75.0, -30.0)], 11.0, 1.5, GOLD);
    for i in 0..3 {
        let x = -14.0 - i as f32 * 17.0;
        taper(g, place, &[(x, -50.0), (x + 8.0, -64.0), (x + 24.0, -72.0 + i as f32 * 3.0)], 10.0, 0.5, if i == 1 { PALE } else { GOLD });
    }
    if whiskers {
        for points in [
            [(-158.0, -14.0), (-214.0, 4.0), (-236.0, 62.0), (-196.0, 104.0), (-220.0, 158.0)],
            [(-152.0, -38.0), (-196.0, -78.0), (-256.0, -74.0), (-286.0, -118.0), (-342.0, -112.0)],
        ] {
            taper(g, place, &points, 9.0, 1.0, INK);
            taper(g, place, &points, 5.6, 0.6, GOLD);
        }
    }
}

/// Dark contour, base color and a lit upper half.
fn outline(g: &mut Canvas, place: Place, shape: &[Point], base: u32, lit: u32) {
    let (mut low, mut high) = (f32::MAX, f32::MIN);
    let mut center = (0.0, 0.0);
    for p in shape {
        low = low.min(p.1);
        high = high.max(p.1);
        center = (center.0 + p.0 / shape.len().max(1) as f32, center.1 + p.1 / shape.len().max(1) as f32);
    }
    // Stroke the contour with short round lines, then cover the inside half.
    for i in 0..shape.len() {
        let mut span = [(0.0, 0.0); 2];
        for (k, slot) in span.iter_mut().enumerate() {
            *slot = shape.get((i + k) % shape.len().max(1)).copied().unwrap_or_default();
        }
        g.line(place.at(span[0]), place.at(span[1]), 6.5 * place.scale, INK);
    }
    let (top, bottom) = (place.at((0.0, low)).1, place.at((0.0, high)).1);
    blob(g, place, shape, |_, y| between(lit, base, unit((y as f32 - top) / (bottom - top).max(1.0) * 1.25)));
}

fn fang(g: &mut Canvas, place: Place, root: Point, tall: f32, wide: f32) {
    let tip = (root.0 + wide * 0.45, root.1 + tall);
    let shape = [place.at((root.0 - wide / 2.0, root.1)), place.at((root.0 + wide / 2.0, root.1)), place.at(tip)];
    for i in 0..3 {
        if let (Some(&a), Some(&b)) = (shape.get(i), shape.get((i + 1) % 3)) {
            g.line(a, b, 3.0 * place.scale, INK);
        }
    }
    g.polygon(&[&shape], |_, _| BONE);
}

/// Stylized cloud: overlapping curls with a flowing tail.
pub fn cloud(g: &mut Canvas, place: Place, line: u32, body: u32) {
    let curls = [(0.0, 0.0, 34.0), (46.0, -22.0, 42.0), (104.0, -8.0, 36.0), (150.0, 10.0, 26.0)];
    for &(x, y, r) in &curls {
        let p = place.at((x, y));
        g.disc(p.0, p.1, (r + 2.2) * place.scale, line);
    }
    let tail = Curve::new(place, &[(-150.0, 30.0), (-40.0, 31.0), (80.0, 28.0), (270.0, 36.0)], 20);
    let swell = |t: f32| sin(PI * t).max(0.0) * 10.0 * place.scale;
    tail.band(g, 0, LIMIT, |t, _| (swell(t) + 2.0 * place.scale, 0.0), |_, _| line);
    for &(x, y, r) in &curls {
        let p = place.at((x, y));
        g.disc(p.0, p.1, r * place.scale, body);
    }
    tail.band(g, 0, LIMIT, |t, _| (swell(t), 0.0), |_, _| body);
    // Cover the gaps between the curls and the tail.
    taper(g, place, &[(10.0, 20.0), (70.0, 16.0), (140.0, 22.0)], 26.0, 20.0, body);
    for &(x, y, r) in &curls {
        swirl(g, place, (x, y), r * 0.76, 0.9, 2.8, line);
    }
}

fn pearl(g: &mut Canvas, place: Place, center: Point) {
    let c = place.at(center);
    let reach = 88.0 * place.scale;
    g.shade(floor_rect(c, reach), |x, y| {
        let (dx, dy) = (x as f32 - c.0, y as f32 - c.1);
        let t = unit(1.0 - sqrt(dx * dx + dy * dy) / reach);
        (rgb(0xffa03c), t * t * 0.7)
    });
    for i in 0..7 {
        let angle = -PI * (0.12 + 0.13 * i as f32);
        let long = 50.0 + 16.0 * ((i * 5 % 7) as f32 / 6.0);
        let (s, k) = (sin(angle), cos(angle));
        let root = (center.0 + k * 20.0, center.1 + s * 20.0);
        let bend = (center.0 + k * long * 0.75 + 9.0, center.1 + s * long * 0.75);
        taper(g, place, &[root, bend, (center.0 + k * long + 4.0, center.1 + s * long - 9.0)], 16.0, 0.6, if i % 2 == 0 { LIVE } else { GOLD });
    }
    let r = 24.0 * place.scale;
    g.disc(c.0, c.1, r + 2.5 * place.scale, INK);
    g.shade(floor_rect(c, r + 2.0), |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - c.0, y as f32 + 0.5 - c.1);
        let d = sqrt(dx * dx + dy * dy);
        let (lx, ly) = (dx + r * 0.35, dy + r * 0.4);
        let light = unit(1.0 - sqrt(lx * lx + ly * ly) / (r * 1.5));
        (between(rgb(0xff7a1e), rgb(0xfffbe8), light * 1.5), unit(r + 0.5 - d))
    });
}

/// Full dragon from tail to head.
pub fn dragon(g: &mut Canvas, place: Place) {
    let s = place.scale;
    let body = Curve::new(place, &BODY, 16);
    leg(g, place, &[(1100.0, 236.0), (1188.0, 188.0), (1218.0, 262.0), (1206.0, 330.0)], 0.42);
    leg(g, place, &[(690.0, 612.0), (636.0, 640.0), (566.0, 604.0), (506.0, 590.0)], 0.4);
    // Tail flame.
    for (i, (dx, dy)) in [(30.0, -86.0), (62.0, -44.0), (44.0, 6.0), (4.0, -60.0)].into_iter().enumerate() {
        let color = [LIVE, GOLD, RED, HOT].get(i).copied().unwrap_or(LIVE);
        let (x, y) = (1256.0, 744.0);
        taper(g, place, &[(x - 24.0, y + 8.0), (x + dx * 0.4 + 12.0, y + dy * 0.5), (x + dx, y + dy)], 22.0, 0.6, color);
    }
    // Dorsal flames follow the outer edge of each coil.
    for i in (4..body.used).step_by(4) {
        let (p, side, t) = (body.at(i), body.normal(i), body.progress(i));
        let turn = roll(t);
        if turn.abs() < 0.55 {
            continue; // the spine faces away while the body rolls
        }
        let n = (side.0 * turn, side.1 * turn);
        let back = body.at(i.saturating_sub(5));
        let size = (8.0 + 24.0 * smooth(t * 2.2)) * s;
        let root = girth(t) * s;
        let tip = (p.0 + n.0 * -(root + size) + (back.0 - p.0) * 0.5, p.1 + n.1 * -(root + size) + (back.1 - p.1) * 0.5);
        let fore = body.at(i + 3);
        let base = (p.0 - n.0 * root * 0.8, p.1 - n.1 * root * 0.8);
        let next = (fore.0 - n.0 * root * 0.8, fore.1 - n.1 * root * 0.8);
        g.polygon(&[&[base, next, tip]], |_, _| if i % 8 == 0 { GOLD } else { LIVE });
    }
    let whole = LIMIT;
    body.band(g, 0, whole, |t, _| (girth(t) * s + 3.4 * s, 0.0), |_, _| INK);
    body.band(g, 0, whole, |t, _| (girth(t) * s, 0.0), |_, _| SHADE);
    body.band(g, 0, whole, |t, _| (girth(t) * s * 0.78, -girth(t) * s * 0.1 * roll(t)), |_, _| RED);
    // Light from the upper left moves across the back as the body turns.
    body.band(g, 0, whole, |t, n| {
        let facing = -(n.0 * 0.45 + n.1 * 0.89);
        (girth(t) * s * 0.34, -girth(t) * s * 0.34 * facing.max(-1.0).min(1.0) - girth(t) * s * 0.12 * roll(t))
    }, |_, _| fade(LIVE, 150));
    // Overlapping scales in staggered rows.
    for i in (6..body.used.saturating_sub(4)).step_by(2) {
        let (p, n, t) = (body.at(i), body.normal(i), body.progress(i));
        let half = girth(t) * s;
        if half < 9.0 * s {
            continue;
        }
        let turn = roll(t);
        let ahead = body.at(i + 1);
        let (ux, uy) = (ahead.0 - p.0, ahead.1 - p.1);
        let length = sqrt(ux * ux + uy * uy).max(0.01);
        let (ux, uy) = (ux / length, uy / length);
        let size = half * 0.3;
        for lane in 0..5 {
            let across = -0.78 + 0.3 * lane as f32 + if i / 2 % 2 == 0 { 0.0 } else { 0.15 };
            // Leave the belly free, wherever the roll puts it.
            let across = if turn < 0.0 { -across } else { across };
            if (across - 0.76 * turn).abs() < 0.26 + 0.24 * (1.0 - turn.abs()) {
                continue;
            }
            let c = (p.0 + n.0 * half * across, p.1 + n.1 * half * across);
            let mut previous = None;
            for k in 0..7 {
                let angle = PI * (k as f32 / 6.0 - 0.5);
                let (a, b) = (cos(angle) * size * 0.95, sin(angle) * size * 0.62);
                let q = (c.0 - ux * a + n.0 * b, c.1 - uy * a + n.1 * b);
                if let Some(before) = previous.replace(q) {
                    g.line(before, q, 1.7 * s, rgba(0x2a040a, 215));
                }
            }
            g.dot(c.0 as i32, c.1 as i32, HOT, 0.5);
        }
    }
    // Belly plates widen while that side faces the viewer.
    let belly = |t: f32| (0.175 + 0.24 * (1.0 - roll(t).abs()), 0.76 * roll(t));
    body.band(g, 0, whole, |t, _| (girth(t) * s * (belly(t).0 + 0.035), girth(t) * s * belly(t).1), |_, _| INK);
    body.band(g, 0, whole, |t, _| (girth(t) * s * belly(t).0, girth(t) * s * belly(t).1), |_, _| rgb(0xc98a35));
    body.band(g, 0, whole, |t, _| (girth(t) * s * belly(t).0 * 0.42, girth(t) * s * (belly(t).1 * 0.93)), |_, _| PALE);
    for i in (4..body.used).step_by(2) {
        let (p, n, t) = (body.at(i), body.normal(i), body.progress(i));
        let half = girth(t) * s;
        let (wide, middle) = belly(t);
        let q = |k: f32| (p.0 + n.0 * half * k, p.1 + n.1 * half * k);
        g.line(q(middle - wide), q(middle + wide), 1.8 * s, INK);
    }
    leg(g, place, &[(1010.0, 470.0), (980.0, 566.0), (892.0, 586.0), (828.0, 602.0)], 0.42);
    leg(g, place, &[(1006.0, 178.0), (1002.0, 290.0), (922.0, 330.0), (862.0, 366.0)], 0.42);
    pearl(g, place, (536.0, 398.0));
    let joint = place.at((764.0, 268.0));
    head(g, Place { x: joint.0, y: joint.1, scale: s * 1.12 }, true);
}

/// Drifting sparks with a soft halo.
pub fn embers(g: &mut Canvas, place: Place, count: u32) {
    let mut noise = Noise(0x5eed_0005);
    for _ in 0..count {
        let p = place.at((noise.range(-40.0, 1320.0), noise.range(20.0, 800.0)));
        let r = noise.range(0.7, 2.3) * place.scale;
        let glow = noise.range(0.25, 0.95);
        g.shade(floor_rect(p, r * 5.0), |x, y| {
            let (dx, dy) = (x as f32 + 0.5 - p.0, y as f32 + 0.5 - p.1);
            let d = sqrt(dx * dx + dy * dy);
            let halo = unit(1.0 - d / (r * 5.0));
            (between(rgb(0xff3a24), rgb(0xffd27a), unit(1.6 - d / r)), glow * (unit(r - d + 0.5) + halo * halo * 0.4).min(1.0))
        });
    }
}
