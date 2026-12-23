//! Original anime characters for the wallpapers, drawn from curves at any size.
//! Points use the 1280 by 800 design space of the wallpapers. A closed shape
//! runs smoothly through its points. A repeated point makes a sharp corner.
use crate::{
    gfx::{between, floor_rect, rgb, rgba, Canvas, Point},
    rt::{cos, mix, sin, sqrt, unit, Noise},
};

const LIMIT: usize = 640;
const STEPS: usize = 10;

const INK: u32 = rgb(0x1a060b);
const LINE: u32 = rgb(0x7a2430);
const SKIN: u32 = rgb(0xffe8dc);
const WARM: u32 = rgb(0xffd2be);
const SHADE: u32 = rgb(0xe8a79b);

/// Draws in design coordinates that are moved, scaled and turned.
pub struct Pen<'a, 'b> {
    g: &'a mut Canvas<'b>,
    x: f32,
    y: f32,
    scale: f32,
    spin: Point,
}

struct Trace {
    points: [Point; LIMIT],
    used: usize,
}

impl Trace {
    fn push(&mut self, p: Point) {
        if let Some(slot) = self.points.get_mut(self.used) {
            *slot = p;
            self.used += 1;
        }
    }

    fn get(&self) -> &[Point] {
        self.points.get(..self.used).unwrap_or_default()
    }
}

impl<'a, 'b> Pen<'a, 'b> {
    pub fn new(g: &'a mut Canvas<'b>, x: f32, y: f32, scale: f32) -> Self {
        Self { g, x, y, scale, spin: (1.0, 0.0) }
    }

    /// The same pen with its origin at a point, turned and resized there.
    fn turned(&mut self, center: Point, angle: f32, grow: f32) -> Pen<'_, 'b> {
        let (x, y) = self.at(center);
        let (c, s) = (cos(angle), sin(angle));
        let spin = (self.spin.0 * c - self.spin.1 * s, self.spin.1 * c + self.spin.0 * s);
        Pen { g: &mut *self.g, x, y, scale: self.scale * grow, spin }
    }

    fn at(&self, p: Point) -> Point {
        let (c, s) = self.spin;
        (self.x + (p.0 * c - p.1 * s) * self.scale, self.y + (p.0 * s + p.1 * c) * self.scale)
    }

    /// Sample a smooth curve through control points.
    fn trace(&self, control: &[Point], closed: bool) -> Trace {
        let mut trace = Trace { points: [(0.0, 0.0); LIMIT], used: 0 };
        let count = control.len();
        let at = |i: usize| control.get(if closed { i % count.max(1) } else { i.min(count.saturating_sub(1)) }).copied().unwrap_or_default();
        let spans = if closed { count } else { count.saturating_sub(1) };
        for i in 0..spans {
            let before = if i == 0 { if closed { count - 1 } else { 0 } } else { i - 1 };
            let (a, b, c, d) = (at(before), at(i), at(i + 1), at(i + 2));
            if b == c {
                continue;
            }
            let start = if a == b && closed { (0.0, 0.0) } else { ((c.0 - a.0) / 2.0, (c.1 - a.1) / 2.0) };
            let end = if c == d && closed { (0.0, 0.0) } else { ((d.0 - b.0) / 2.0, (d.1 - b.1) / 2.0) };
            for step in 0..STEPS {
                let t = step as f32 / STEPS as f32;
                let (t2, t3) = (t * t, t * t * t);
                let (h1, h2, h3, h4) = (2.0 * t3 - 3.0 * t2 + 1.0, t3 - 2.0 * t2 + t, 3.0 * t2 - 2.0 * t3, t3 - t2);
                trace.push(self.at((
                    h1 * b.0 + h2 * start.0 + h3 * c.0 + h4 * end.0,
                    h1 * b.1 + h2 * start.1 + h3 * c.1 + h4 * end.1,
                )));
            }
        }
        if !closed {
            trace.push(self.at(at(count.saturating_sub(1))));
        }
        trace
    }

    /// Fill a closed shape. The callback gets design coordinates.
    fn fill(&mut self, control: &[Point], mut color: impl FnMut(Point) -> u32) {
        let trace = self.trace(control, true);
        let (x, y, scale, (c, s)) = (self.x, self.y, self.scale.max(0.01), self.spin);
        self.g.polygon(&[trace.get()], |px, py| {
            let (dx, dy) = ((px as f32 + 0.5 - x) / scale, (py as f32 + 0.5 - y) / scale);
            color((dx * c + dy * s, dy * c - dx * s))
        });
    }

    fn flat(&mut self, control: &[Point], color: u32) {
        let trace = self.trace(control, true);
        self.g.polygon(&[trace.get()], |_, _| color);
    }

    /// Outline of a closed shape with round joints.
    fn edge(&mut self, control: &[Point], width: f32, color: u32) {
        let trace = self.trace(control, true);
        let points = trace.get();
        let mut last = points.last().copied().unwrap_or_default();
        for &p in points {
            self.g.line(last, p, width * self.scale, color);
            last = p;
        }
    }

    /// Filled shape with an outline.
    fn part(&mut self, control: &[Point], color: u32, line: u32, width: f32) {
        self.flat(control, color);
        self.edge(control, width, line);
    }

    /// Brush stroke with its width at the start, in the middle and at the end.
    fn stroke(&mut self, control: &[Point], widths: (f32, f32, f32), color: u32) {
        let trace = self.trace(control, false);
        let points = trace.get();
        let count = points.len();
        let mut outline = [(0.0, 0.0); LIMIT * 2];
        let at = |i: usize| points.get(i.min(count.saturating_sub(1))).copied().unwrap_or_default();
        for i in 0..count {
            let (a, p, b) = (at(i.saturating_sub(1)), at(i), at(i + 1));
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length = sqrt(dx * dx + dy * dy).max(0.001);
            let t = i as f32 / count.saturating_sub(1).max(1) as f32;
            let width = if t < 0.5 { mix(widths.0, widths.1, t * 2.0) } else { mix(widths.1, widths.2, t * 2.0 - 1.0) };
            let (nx, ny) = (-dy / length * width * self.scale / 2.0, dx / length * width * self.scale / 2.0);
            if let Some(slot) = outline.get_mut(i) {
                *slot = (p.0 + nx, p.1 + ny);
            }
            if let Some(slot) = outline.get_mut(2 * count - 1 - i) {
                *slot = (p.0 - nx, p.1 - ny);
            }
        }
        self.g.polygon(&[outline.get(..2 * count).unwrap_or_default()], |_, _| color);
    }

    fn oval(&mut self, center: Point, rx: f32, ry: f32, color: impl FnMut(Point) -> u32) {
        let k = 0.7071;
        let p = |x: f32, y: f32| (center.0 + x * rx, center.1 + y * ry);
        self.fill(&[p(0.0, -1.0), p(k, -k), p(1.0, 0.0), p(k, k), p(0.0, 1.0), p(-k, k), p(-1.0, 0.0), p(-k, -k)], color);
    }

    fn dot(&mut self, center: Point, radius: f32, color: u32) {
        let (x, y) = self.at(center);
        self.g.disc(x, y, radius * self.scale, color);
    }

    /// Light that fades out from a point.
    fn glow(&mut self, center: Point, radius: f32, color: u32, strength: f32) {
        let ((x, y), reach) = (self.at(center), radius * self.scale);
        self.g.shade(floor_rect((x, y), reach), |px, py| {
            let (dx, dy) = (px as f32 + 0.5 - x, py as f32 + 0.5 - y);
            let near = unit(1.0 - sqrt(dx * dx + dy * dy) / reach);
            (color, near * near * strength)
        });
    }
}

/// Mirror image to the left for side -1.
fn side<const N: usize>(side: f32, points: [Point; N]) -> [Point; N] {
    points.map(|(x, y)| (x * side, y))
}

/// What makes one character's head different from the others.
struct Head {
    /// Hair at the crown, in the middle and at the tips.
    crown: u32,
    hair: u32,
    tips: u32,
    /// Lines between strands, light along the outside and gloss.
    line: u32,
    rim: u32,
    shine: u32,
    brow: u32,
    /// Iris from its dark top to the light at the bottom.
    iris: [u32; 3],
    mouth: Mouth,
}

#[derive(Clone, Copy, PartialEq)]
enum Mouth {
    Open,
    Fang,
    Smile,
}

impl Head {
    /// Hair darkens below the crown and takes the color of the tips there.
    fn at(&self, y: f32, from: f32, to: f32) -> u32 {
        let base = between(self.crown, self.hair, (y + 150.0) / 170.0);
        let t = unit((y - from) / (to - from));
        between(base, self.tips, t * t)
    }

    /// Lock of hair with an outline and a few lighter strands.
    fn lock<const N: usize>(&self, pen: &mut Pen, shape: &[Point; N], from: f32, to: f32) {
        pen.fill(shape, |p| self.at(p.1, from, to));
        pen.edge(shape, 2.0, self.line);
    }

    fn strands(&self, pen: &mut Pen, lines: &[[Point; 4]], width: f32, light: bool) {
        let color = if light { rgba(self.shine, 130) } else { rgba(self.line, 215) };
        for line in lines {
            pen.stroke(line, (0.4, width, 0.4), color);
        }
    }

    /// Gloss that follows the crown in broken pieces.
    fn gloss(&self, pen: &mut Pen) {
        const PIECES: [[Point; 8]; 4] = [
            [(-82.0, -62.0), (-82.0, -62.0), (-64.0, -92.0), (-48.0, -102.0), (-50.0, -84.0), (-62.0, -58.0), (-62.0, -58.0), (-70.0, -72.0)],
            [(-44.0, -104.0), (-22.0, -112.0), (-6.0, -114.0), (-12.0, -92.0), (-28.0, -68.0), (-28.0, -68.0), (-32.0, -88.0), (-44.0, -84.0)],
            [(2.0, -114.0), (28.0, -111.0), (40.0, -106.0), (40.0, -88.0), (30.0, -72.0), (30.0, -72.0), (22.0, -92.0), (6.0, -92.0)],
            [(46.0, -103.0), (66.0, -90.0), (84.0, -62.0), (84.0, -62.0), (72.0, -72.0), (64.0, -58.0), (64.0, -58.0), (56.0, -84.0)],
        ];
        for piece in &PIECES {
            pen.fill(piece, |(x, _)| between(self.shine, self.crown, x.abs() / 130.0));
        }
    }

    fn eye(&self, pen: &mut Pen, s: f32) {
        let white = side(s, [(16.0, 27.0), (27.0, 4.0), (45.0, -4.0), (63.0, 5.0), (71.0, 25.0), (63.0, 47.0), (45.0, 56.0), (27.0, 49.0)]);
        pen.fill(&white, |(_, y)| between(rgb(0xe2b4b4), rgb(0xfffaf7), (y + 4.0) / 24.0));
        let (x, [top, middle, light]) = (44.5 * s, self.iris);
        pen.oval((x, 26.5), 20.6, 27.5, |_| rgb(0x26050b));
        pen.oval((x, 26.5), 18.6, 25.5, |(_, y)| {
            if y < 26.0 { between(top, middle, (y - 2.0) / 24.0) } else { between(middle, light, (y - 26.0) / 24.0) }
        });
        pen.oval((x, 25.0), 7.6, 12.0, |_| rgb(0x1c0308));
        pen.oval((x, 43.0), 11.5, 6.0, |_| rgba(0xffe4b8, 120));
        // The light comes from the same direction for both eyes.
        pen.oval((x - 7.5, 13.5), 6.8, 7.8, |_| rgb(0xffffff));
        pen.dot((x + 8.0, 36.0), 3.1, rgba(0xffffff, 235));
        pen.dot((x - 9.0, 39.0), 1.7, rgba(0xffffff, 190));
        // Upper lashes as one shape with a flick at the outer corner.
        let lash = side(s, [
            (12.5, 30.0), (12.5, 30.0), (20.0, 8.0), (43.0, -5.5), (64.0, 4.0), (71.0, 19.0), (75.0, 23.0), (75.0, 23.0),
            (86.0, 11.0), (86.0, 11.0), (77.0, 5.0), (64.0, -11.0), (42.0, -17.0), (20.0, -6.0),
        ]);
        pen.flat(&lash, INK);
        pen.stroke(&side(s, [(23.0, -19.0), (42.0, -27.0), (64.0, -18.0)]), (0.8, 2.0, 0.8), rgba(0xa85a55, 210));
        pen.stroke(&side(s, [(31.0, 56.0), (47.0, 59.0), (63.0, 50.0)]), (0.6, 2.0, 1.2), rgba(0x5a1a20, 220));
    }

    fn face(&self, pen: &mut Pen) {
        const OUTLINE: [Point; 14] = [
            (0.0, -96.0), (58.0, -84.0), (84.0, -40.0), (83.0, 14.0), (75.0, 52.0), (50.0, 90.0), (20.0, 112.0),
            (0.0, 117.0), (-20.0, 112.0), (-50.0, 90.0), (-75.0, 52.0), (-83.0, 14.0), (-84.0, -40.0), (-58.0, -84.0),
        ];
        pen.fill(&OUTLINE, |(x, y)| {
            // Shadow of the hair, then a soft turn of the cheeks.
            let cheek = unit((x.abs() - 52.0) / 40.0);
            between(between(SKIN, WARM, cheek), SHADE, unit((26.0 - y) / 46.0) * 0.55)
        });
        pen.edge(&OUTLINE, 2.2, LINE);
        for s in [-1.0, 1.0] {
            pen.glow((55.0 * s, 68.0), 25.0, rgb(0xff5a55), 0.55);
            for i in 0..3 {
                let x = (47.0 + 7.0 * i as f32) * s;
                pen.stroke(&[(x + 2.0, 65.0), (x - 2.0, 73.0)], (1.4, 1.6, 0.8), rgba(0xe0554f, 150));
            }
            self.eye(pen, s);
        }
        pen.stroke(&[(-1.0, 64.0), (2.0, 68.0)], (1.6, 2.4, 1.0), rgb(0xc9776a));
        if self.mouth == Mouth::Smile {
            pen.stroke(&[(-14.0, 84.0), (-6.0, 90.0), (0.0, 87.0), (6.0, 90.0), (14.0, 84.0)], (1.2, 2.6, 1.2), rgb(0x8a2a2c));
            return;
        }
        pen.flat(&[(-15.0, 82.0), (-15.0, 82.0), (0.0, 86.0), (15.0, 82.0), (15.0, 82.0), (9.0, 97.0), (0.0, 101.0), (-9.0, 97.0)], rgb(0x8f1626));
        pen.oval((0.0, 98.0), 7.5, 4.6, |_| rgb(0xff8d85));
        if self.mouth == Mouth::Fang {
            pen.flat(&[(6.0, 84.0), (6.0, 84.0), (12.0, 83.0), (12.0, 83.0), (9.0, 91.0), (9.0, 91.0)], rgb(0xffffff));
        }
        pen.stroke(&[(-17.0, 81.0), (0.0, 86.0), (17.0, 81.0)], (1.4, 2.4, 1.4), rgb(0x5a1018));
    }

    /// Brows stay visible through the fringe, as is usual in this style.
    fn brows(&self, pen: &mut Pen, lift: f32) {
        for s in [-1.0, 1.0] {
            pen.stroke(&side(s, [(24.0, -36.0 - lift), (45.0, -45.0 - lift), (69.0, -34.0 - lift)]), (2.2, 3.8, 1.2), rgba(self.brow, 200));
        }
    }
}

/// Camellia with five petals and gold stamens.
fn camellia(pen: &mut Pen, center: Point, radius: f32) {
    for i in 0..5 {
        let mut petal = pen.turned(center, i as f32 * 1.2566 + 0.3, radius / 30.0);
        let shape = [(0.0, 4.0), (-15.0, -8.0), (-19.0, -24.0), (-8.0, -33.0), (0.0, -29.0), (8.0, -33.0), (19.0, -24.0), (15.0, -8.0)];
        petal.fill(&shape, |(_, y)| between(rgb(0xff5464), rgb(0xa80f26), (y + 34.0) / 36.0));
        petal.edge(&shape, 1.5, rgb(0x5c0a16));
        petal.stroke(&[(0.0, -4.0), (1.0, -16.0), (0.0, -25.0)], (1.4, 1.0, 0.3), rgba(0x7c0c1c, 180));
    }
    pen.dot(center, radius * 0.27, rgb(0xb06a12));
    for i in 0..8 {
        let turn = i as f32 * 0.785;
        pen.dot((center.0 + cos(turn) * radius * 0.2, center.1 + sin(turn) * radius * 0.2), radius * 0.075, rgb(0xffd66b));
    }
}

/// Round paper lantern with ribs, caps, a flower crest and a tassel.
fn lantern(pen: &mut Pen, center: Point, size: f32, lit: f32) {
    pen.glow(center, size * 3.2, rgb(0xff6a2a), 0.5 * lit);
    let mut pen = pen.turned(center, 0.03, size / 50.0);
    let shell = [
        (0.0, -46.0), (28.0, -42.0), (47.0, -22.0), (50.0, 0.0), (47.0, 22.0), (28.0, 42.0),
        (0.0, 46.0), (-28.0, 42.0), (-47.0, 22.0), (-50.0, 0.0), (-47.0, -22.0), (-28.0, -42.0),
    ];
    let (heart, paper) = (between(rgb(0xc03028), rgb(0xffe79a), lit), between(rgb(0x4c0a14), rgb(0xd81f2c), lit));
    pen.fill(&shell, |(x, y)| {
        let d = sqrt(x * x + y * y) / 52.0;
        between(heart, paper, d * d * 1.15)
    });
    for y in [-30.0, -15.0, 0.0, 15.0, 30.0f32] {
        let half = 50.0 * sqrt(unit(1.0 - y * y / 2300.0));
        pen.stroke(&[(-half, y), (0.0, y + 6.0), (half, y)], (1.0, 1.8, 1.0), rgba(0x7c0c18, 170));
    }
    pen.edge(&shell, 2.0, rgb(0x5a0c14));
    for i in 0..5 {
        let turn = i as f32 * 1.2566 - 1.5708;
        pen.dot((cos(turn) * 12.0, 2.0 + sin(turn) * 12.0), 7.6, rgb(0x8a0f1c));
    }
    pen.dot((0.0, 2.0), 4.4, rgb(0x8a0f1c));
    for y in [-51.0, 45.0] {
        let cap = [(-20.0, y), (-20.0, y), (20.0, y), (20.0, y), (18.0, y + 7.0), (18.0, y + 7.0), (-18.0, y + 7.0), (-18.0, y + 7.0)];
        pen.part(&cap, rgb(0x1c0a0e), rgb(0xe0a23a), 1.4);
    }
    for i in 0..5 {
        let x = -6.0 + 3.0 * i as f32;
        pen.stroke(&[(x * 0.4, 52.0), (x, 72.0), (x * 1.3, 90.0)], (1.8, 1.6, 0.8), rgb(0xd62f45));
    }
}

/// Lanterns on a cord that sags between two points.
pub fn lanterns(pen: &mut Pen, from: Point, to: Point, sag: f32, sizes: &[f32]) {
    let on = |t: f32| (mix(from.0, to.0, t), mix(from.1, to.1, t) + sag * 4.0 * t * (1.0 - t));
    pen.stroke(&[on(0.0), on(0.2), on(0.4), on(0.6), on(0.8), on(1.0)], (2.4, 2.4, 2.4), rgb(0x3a1218));
    for (i, &size) in sizes.iter().enumerate() {
        let (x, y) = on((i as f32 + 0.5) / sizes.len() as f32);
        pen.stroke(&[(x, y), (x, y + size * 0.35)], (1.8, 1.8, 1.8), rgb(0x3a1218));
        lantern(pen, (x, y + size * 1.35), size, 1.0);
    }
}

fn neck(pen: &mut Pen) {
    let shape = [(-20.0, 96.0), (-20.0, 96.0), (-22.0, 136.0), (-44.0, 170.0), (0.0, 220.0), (44.0, 170.0), (22.0, 136.0), (20.0, 96.0), (20.0, 96.0)];
    pen.fill(&shape, |(_, y)| between(SHADE, SKIN, (y - 126.0) / 40.0));
    pen.edge(&shape, 2.0, LINE);
}

/// Kimono with crossed lapels under an open jacket.
fn kimono(pen: &mut Pen, robe: [u32; 2], lapel: [u32; 2], coat: [u32; 3], trim: u32) {
    let body = [
        (-46.0, 150.0), (-46.0, 150.0), (-96.0, 178.0), (-112.0, 480.0), (112.0, 480.0), (96.0, 178.0), (46.0, 150.0), (46.0, 150.0),
        (30.0, 190.0), (0.0, 238.0), (0.0, 238.0), (-30.0, 190.0),
    ];
    pen.fill(&body, |(_, y)| between(robe[0], robe[1], (y - 150.0) / 200.0));
    for s in [1.0, -1.0] {
        let shape = side(s, [
            (-40.0, 142.0), (-40.0, 142.0), (-20.0, 190.0), (24.0, 262.0), (24.0, 262.0), (4.0, 288.0), (4.0, 288.0), (-46.0, 212.0), (-60.0, 154.0), (-60.0, 154.0),
        ]);
        pen.fill(&shape, |(_, y)| between(lapel[0], lapel[1], (y - 140.0) / 150.0));
        pen.edge(&shape, 2.0, rgb(0x3a0710));
        pen.stroke(&side(s, [(-42.0, 146.0), (-22.0, 194.0), (20.0, 262.0)]), (2.6, 2.6, 2.6), rgb(0xfff0e2));
    }
    // Sash with a gold cord.
    let sash = [(-90.0, 330.0), (-90.0, 330.0), (0.0, 338.0), (90.0, 330.0), (90.0, 330.0), (92.0, 420.0), (92.0, 420.0), (0.0, 430.0), (-92.0, 420.0), (-92.0, 420.0)];
    pen.part(&sash, lapel[1], rgb(0x3a0710), 2.0);
    pen.stroke(&[(-92.0, 372.0), (0.0, 380.0), (92.0, 372.0)], (6.0, 6.0, 6.0), trim);
    for s in [-1.0, 1.0] {
        let shape = side(s, [
            (50.0, 146.0), (50.0, 146.0), (104.0, 164.0), (146.0, 200.0), (170.0, 290.0), (192.0, 480.0), (192.0, 480.0), (62.0, 480.0), (62.0, 480.0), (66.0, 320.0), (60.0, 220.0),
        ]);
        pen.fill(&shape, |(x, y)| {
            let fold = unit(0.5 + 0.5 * sin(x.abs() * 0.075 - y * 0.012));
            between(between(coat[0], coat[1], fold), coat[2], (y - 250.0) / 260.0)
        });
        pen.edge(&shape, 2.4, rgb(0x2a060c));
        pen.stroke(&side(s, [(52.0, 148.0), (62.0, 222.0), (68.0, 320.0), (64.0, 480.0)]), (6.0, 7.0, 7.0), rgb(0x14080b));
        pen.stroke(&side(s, [(57.0, 150.0), (67.0, 222.0), (73.0, 320.0), (69.0, 480.0)]), (1.6, 1.8, 1.8), trim);
        pen.stroke(&side(s, [(118.0, 196.0), (128.0, 280.0), (122.0, 380.0)]), (0.6, 3.0, 1.0), rgba(0x2a060c, 220));
        pen.stroke(&side(s, [(146.0, 214.0), (160.0, 300.0), (176.0, 400.0)]), (0.6, 2.2, 0.6), rgba(0xff8a92, 110));
        // Cloud marks along the hem.
        for (x, y, size) in [(108.0, 330.0, 0.9), (146.0, 392.0, 1.1), (96.0, 430.0, 0.8)] {
            let mut mark = pen.turned((x * s, y), 0.0, size);
            for (points, wide) in [
                ([(-20.0, 8.0), (-26.0, -4.0), (-14.0, -12.0), (-4.0, -4.0), (-12.0, 2.0)], 2.6),
                ([(-22.0, 9.0), (2.0, 11.0), (24.0, 8.0), (22.0, -6.0), (9.0, -8.0)], 2.6),
            ] {
                mark.stroke(&points, (1.0, wide, 0.8), rgba(trim, 210));
            }
        }
    }
}

/// Akari carries the light: long black hair, a camellia and a red jacket.
pub fn akari(pen: &mut Pen) {
    let look = Head {
        crown: rgb(0x3a1620), hair: rgb(0x150a0e), tips: rgb(0xc01c34), line: rgb(0x5e1522), rim: rgb(0xd62f45), shine: rgb(0xff6472),
        brow: rgb(0x2b0c12), iris: [rgb(0x4a0512), rgb(0xc8142e), rgb(0xff9a5a)], mouth: Mouth::Open,
    };
    const BACK: [Point; 25] = [
        (0.0, -140.0), (60.0, -130.0), (100.0, -92.0), (116.0, -20.0), (122.0, 70.0), (134.0, 150.0), (156.0, 240.0), (152.0, 300.0),
        (178.0, 368.0), (178.0, 368.0), (136.0, 340.0), (118.0, 392.0), (118.0, 392.0), (84.0, 340.0), (0.0, 330.0),
        (-84.0, 340.0), (-118.0, 392.0), (-118.0, 392.0), (-136.0, 340.0), (-178.0, 368.0), (-178.0, 368.0), (-152.0, 300.0),
        (-150.0, 220.0), (-126.0, 90.0), (-114.0, -20.0),
    ];
    pen.fill(&BACK, |p| look.at(p.1, 60.0, 360.0));
    pen.edge(&BACK, 2.4, look.rim);
    look.strands(pen, &[
        [(108.0, 40.0), (114.0, 140.0), (136.0, 240.0), (134.0, 330.0)], [(98.0, 60.0), (102.0, 160.0), (112.0, 260.0), (112.0, 370.0)],
        [(-106.0, 40.0), (-114.0, 140.0), (-134.0, 240.0), (-134.0, 330.0)], [(-98.0, 60.0), (-100.0, 160.0), (-110.0, 260.0), (-112.0, 370.0)],
    ], 2.2, true);
    neck(pen);
    kimono(pen, [rgb(0x2a1118), rgb(0x12080b)], [rgb(0xe03048), rgb(0x9a1228)], [rgb(0xc41a34), rgb(0x8c1026), rgb(0x3c0812)], rgb(0xe9a63a));
    let mut pen = pen.turned((0.0, 0.0), -0.05, 1.0);
    look.face(&mut pen);
    for s in [-1.0, 1.0] {
        look.lock(&mut pen, &side(s, [
            (72.0, -40.0), (98.0, -20.0), (106.0, 40.0), (104.0, 100.0), (112.0, 158.0), (96.0, 204.0), (96.0, 204.0), (86.0, 150.0), (78.0, 96.0), (86.0, 30.0),
        ]), 30.0, 215.0);
        look.strands(&mut pen, &[side(s, [(88.0, 0.0), (94.0, 60.0), (92.0, 120.0), (97.0, 190.0)])], 2.0, true);
    }
    const FRINGE: [Point; 33] = [
        (-88.0, 50.0), (-88.0, 50.0), (-104.0, 0.0), (-106.0, -60.0), (-84.0, -112.0), (-44.0, -144.0), (6.0, -154.0), (56.0, -142.0),
        (92.0, -108.0), (108.0, -56.0), (104.0, 4.0), (90.0, 48.0), (90.0, 48.0), (84.0, 6.0), (74.0, -30.0), (66.0, -6.0), (52.0, 6.0),
        (52.0, 6.0), (50.0, -26.0), (38.0, -60.0), (26.0, -28.0), (4.0, -4.0), (4.0, -4.0), (6.0, -36.0), (2.0, -64.0), (-14.0, -32.0), (-40.0, 2.0), (-40.0, 2.0),
        (-34.0, -30.0), (-36.0, -54.0), (-58.0, -20.0), (-72.0, 14.0), (-78.0, 24.0),
    ];
    pen.fill(&FRINGE, |p| look.at(p.1, 900.0, 901.0));
    look.gloss(&mut pen);
    pen.edge(&FRINGE, 2.2, look.line);
    look.strands(&mut pen, &[
        [(4.0, -150.0), (18.0, -112.0), (22.0, -70.0), (10.0, -14.0)], [(8.0, -150.0), (46.0, -118.0), (60.0, -66.0), (54.0, -4.0)],
        [(12.0, -151.0), (70.0, -118.0), (90.0, -60.0), (90.0, 20.0)], [(0.0, -150.0), (-26.0, -112.0), (-22.0, -66.0), (-34.0, -10.0)],
        [(-4.0, -150.0), (-56.0, -118.0), (-66.0, -66.0), (-66.0, -6.0)], [(-8.0, -150.0), (-78.0, -112.0), (-94.0, -56.0), (-86.0, 20.0)],
    ], 1.8, false);
    look.brows(&mut pen, 0.0);
    // A small curl on top.
    pen.stroke(&[(2.0, -150.0), (10.0, -176.0), (34.0, -184.0), (48.0, -170.0)], (7.0, 5.0, 0.6), look.crown);
    pen.stroke(&[(0.0, -152.0), (8.0, -178.0), (34.0, -187.0), (49.0, -171.0)], (1.2, 1.6, 0.6), look.rim);
    camellia(&mut pen, (88.0, -88.0), 29.0);
}

/// Hotaru is the dragon's friend: white hair, small horns and a black hoodie.
pub fn hotaru(pen: &mut Pen) {
    let look = Head {
        crown: rgb(0xfff6f4), hair: rgb(0xf3dfe0), tips: rgb(0xe0304a), line: rgb(0xa8606c), rim: rgb(0xffffff), shine: rgb(0xffffff),
        brow: rgb(0x9a5560), iris: [rgb(0x5a0a10), rgb(0xe02a30), rgb(0xffc25a)], mouth: Mouth::Fang,
    };
    const BACK: [Point; 21] = [
        (0.0, -142.0), (64.0, -132.0), (108.0, -92.0), (126.0, -20.0), (134.0, 50.0), (150.0, 104.0), (150.0, 104.0), (126.0, 96.0), (130.0, 146.0), (130.0, 146.0),
        (92.0, 118.0), (0.0, 124.0), (-92.0, 118.0), (-130.0, 146.0), (-130.0, 146.0), (-126.0, 96.0), (-150.0, 104.0), (-150.0, 104.0), (-134.0, 50.0), (-126.0, -20.0), (-108.0, -92.0),
    ];
    pen.fill(&BACK, |p| between(look.at(p.1, 20.0, 150.0), rgb(0x9a4a5a), 0.35));
    pen.edge(&BACK, 2.2, look.line);
    // The hood lies around the neck.
    let hood = [(0.0, 112.0), (70.0, 106.0), (122.0, 130.0), (128.0, 172.0), (70.0, 204.0), (0.0, 214.0), (-70.0, 204.0), (-128.0, 172.0), (-122.0, 130.0), (-70.0, 106.0)];
    pen.fill(&hood, |(_, y)| between(rgb(0x8c1026), rgb(0x3a0812), (y - 110.0) / 90.0));
    pen.edge(&hood, 2.4, rgb(0x14070b));
    neck(pen);
    let body = [
        (-62.0, 172.0), (-62.0, 172.0), (-124.0, 190.0), (-160.0, 240.0), (-178.0, 330.0), (-196.0, 480.0), (-196.0, 480.0), (196.0, 480.0), (196.0, 480.0),
        (178.0, 330.0), (160.0, 240.0), (124.0, 190.0), (62.0, 172.0), (62.0, 172.0), (34.0, 206.0), (0.0, 218.0), (-34.0, 206.0),
    ];
    pen.fill(&body, |(x, y)| {
        let fold = unit(0.5 + 0.5 * sin(x.abs() * 0.06 + y * 0.02));
        between(between(rgb(0x2c1a20), rgb(0x1a0d12), fold), rgb(0x0e0709), (y - 220.0) / 240.0)
    });
    pen.edge(&body, 2.4, rgb(0xb0243a));
    let shirt = [(-46.0, 170.0), (-46.0, 170.0), (-24.0, 180.0), (0.0, 183.0), (24.0, 180.0), (46.0, 170.0), (46.0, 170.0), (36.0, 204.0), (0.0, 219.0), (-36.0, 204.0)];
    pen.fill(&shirt, |(_, y)| between(rgb(0xfff1ea), rgb(0xd9b3ac), (y - 172.0) / 44.0));
    pen.edge(&shirt, 1.8, rgb(0x5c1a24));
    let (x, y) = pen.at((0.0, 318.0));
    crate::icons::emblem(pen.g, (x, y), 30.0 * pen.scale);
    for s in [-1.0, 1.0] {
        // Red sleeves with two white stripes.
        let sleeve = side(s, [(118.0, 192.0), (118.0, 192.0), (158.0, 236.0), (178.0, 330.0), (196.0, 480.0), (196.0, 480.0), (124.0, 480.0), (124.0, 480.0), (120.0, 330.0)]);
        pen.fill(&sleeve, |(_, y)| between(rgb(0xc81e36), rgb(0x52101c), (y - 200.0) / 280.0));
        pen.edge(&sleeve, 2.0, rgb(0x3a0812));
        for shift in [0.0, 11.0] {
            pen.stroke(&side(s, [(138.0 + shift, 212.0 + shift), (158.0 + shift, 320.0), (168.0 + shift, 470.0)]), (3.4, 3.8, 3.8), rgba(0xfff0ea, 220));
        }
        // Drawstrings with gold ends.
        pen.stroke(&side(s, [(30.0, 204.0), (34.0, 250.0), (30.0, 300.0)]), (3.4, 3.4, 3.4), rgb(0xf6e6e0));
        pen.stroke(&side(s, [(30.0, 298.0), (29.6, 314.0)]), (6.0, 6.0, 6.0), rgb(0xe9a63a));
        let collar = side(s, [(20.0, 208.0), (58.0, 170.0), (92.0, 158.0), (104.0, 176.0), (66.0, 214.0), (24.0, 232.0)]);
        pen.fill(&collar, |(_, y)| between(rgb(0x43222b), rgb(0x1c0f14), (y - 160.0) / 70.0));
        pen.edge(&collar, 2.2, rgb(0xb0243a));
    }
    let mut pen = pen.turned((0.0, 0.0), 0.06, 1.0);
    // Horns grow out of the crown behind the fringe.
    for s in [-1.0, 1.0] {
        let horn = side(s, [(46.0, -128.0), (46.0, -128.0), (62.0, -168.0), (98.0, -194.0), (98.0, -194.0), (100.0, -158.0), (84.0, -112.0), (84.0, -112.0)]);
        pen.fill(&horn, |(_, y)| between(rgb(0xffd98a), rgb(0xa3142a), (y + 194.0) / 76.0));
        pen.edge(&horn, 2.2, rgb(0x4a0c16));
        for i in 0..3 {
            let y = -132.0 - 13.0 * i as f32;
            let x = 54.0 + 7.0 * i as f32;
            pen.stroke(&side(s, [(x, y - 4.0), (x + 14.0, y + 1.0), (x + 26.0 - 4.0 * i as f32, y + 3.0)]), (0.8, 1.8, 0.8), rgba(0x5c0c16, 190));
        }
    }
    look.face(&mut pen);
    for s in [-1.0, 1.0] {
        look.lock(&mut pen, &side(s, [
            (70.0, -44.0), (100.0, -26.0), (112.0, 24.0), (112.0, 74.0), (124.0, 118.0), (124.0, 118.0), (98.0, 100.0), (92.0, 140.0), (92.0, 140.0), (78.0, 88.0), (84.0, 30.0),
        ]), 10.0, 140.0);
        look.strands(&mut pen, &[side(s, [(90.0, -6.0), (98.0, 34.0), (94.0, 74.0), (94.0, 122.0)])], 1.8, false);
    }
    const FRINGE: [Point; 35] = [
        (-90.0, 36.0), (-90.0, 36.0), (-108.0, -10.0), (-110.0, -66.0), (-86.0, -116.0), (-46.0, -146.0), (0.0, -154.0), (50.0, -145.0),
        (90.0, -112.0), (110.0, -62.0), (106.0, -6.0), (90.0, 40.0), (90.0, 40.0), (86.0, 0.0), (76.0, 12.0), (76.0, 12.0), (72.0, -26.0), (60.0, -52.0),
        (52.0, -20.0), (32.0, 6.0), (32.0, 6.0), (34.0, -28.0), (28.0, -58.0), (14.0, -26.0), (-10.0, 4.0), (-10.0, 4.0), (-6.0, -30.0), (-12.0, -60.0),
        (-30.0, -28.0), (-54.0, 6.0), (-54.0, 6.0), (-52.0, -28.0), (-60.0, -46.0), (-74.0, -14.0), (-84.0, 6.0),
    ];
    pen.fill(&FRINGE, |(x, y)| {
        let shade = unit((y + 40.0) / 60.0) * 0.4 + unit((x.abs() - 70.0) / 50.0) * 0.25;
        between(rgb(0xfff8f6), rgb(0xe6b8bf), shade)
    });
    // Rosy shadow bands instead of gloss, because white hair cannot shine brighter.
    for (points, width) in [
        ([(-90.0, -58.0), (-66.0, -92.0), (-34.0, -108.0), (-6.0, -112.0)], 7.0),
        ([(4.0, -112.0), (36.0, -107.0), (66.0, -90.0), (90.0, -56.0)], 7.0),
    ] {
        pen.stroke(&points, (0.8, width, 0.8), rgba(0xf0a8b4, 150));
    }
    pen.edge(&FRINGE, 2.2, look.line);
    look.strands(&mut pen, &[
        [(2.0, -150.0), (20.0, -114.0), (30.0, -72.0), (24.0, -8.0)], [(6.0, -150.0), (50.0, -120.0), (70.0, -70.0), (66.0, -6.0)],
        [(8.0, -151.0), (74.0, -118.0), (96.0, -60.0), (94.0, 12.0)], [(-2.0, -150.0), (-20.0, -112.0), (-18.0, -70.0), (-20.0, -10.0)],
        [(-6.0, -150.0), (-52.0, -118.0), (-62.0, -70.0), (-60.0, -8.0)], [(-8.0, -150.0), (-80.0, -112.0), (-98.0, -56.0), (-92.0, 12.0)],
    ], 1.6, false);
    look.brows(&mut pen, 2.0);
    // One red streak in the fringe.
    pen.fill(&[(-30.0, -28.0), (-30.0, -28.0), (-24.0, -78.0), (-8.0, -130.0), (-8.0, -130.0), (-34.0, -96.0), (-52.0, -40.0), (-54.0, 4.0), (-54.0, 4.0)], |(_, y)| {
        between(rgba(0xff5a6a, 120), rgb(0xe0304a), (y + 130.0) / 100.0)
    });
}

/// Tsubaki waits under an umbrella: red twin tails, gold eyes, a black jacket.
pub fn tsubaki(pen: &mut Pen) {
    let look = Head {
        crown: rgb(0xd62a40), hair: rgb(0x8e1226), tips: rgb(0xff8a5a), line: rgb(0x4a0813), rim: rgb(0xff6a78), shine: rgb(0xffa3a0),
        brow: rgb(0x6a0e1c), iris: [rgb(0x5a2606), rgb(0xe08a1a), rgb(0xffe08a)], mouth: Mouth::Smile,
    };
    for s in [-1.0, 1.0] {
        // Twin tails fall in front of the umbrella and behind the shoulders.
        let tail = side(s, [
            (92.0, -78.0), (132.0, -96.0), (176.0, -60.0), (192.0, 20.0), (186.0, 110.0), (206.0, 190.0), (196.0, 262.0), (196.0, 262.0), (180.0, 214.0), (162.0, 286.0), (162.0, 286.0),
            (156.0, 206.0), (136.0, 128.0), (140.0, 40.0), (124.0, -26.0), (98.0, -44.0),
        ]);
        pen.fill(&tail, |p| look.at(p.1, 40.0, 290.0));
        pen.edge(&tail, 2.2, look.line);
        look.strands(pen, &[
            side(s, [(120.0, -78.0), (160.0, -30.0), (166.0, 70.0), (176.0, 200.0)]), side(s, [(112.0, -64.0), (144.0, -10.0), (150.0, 90.0), (160.0, 240.0)]),
        ], 2.4, true);
    }
    const BACK: [Point; 10] = [(0.0, -140.0), (70.0, -128.0), (108.0, -80.0), (110.0, 0.0), (96.0, 92.0), (0.0, 116.0), (-96.0, 92.0), (-110.0, 0.0), (-108.0, -80.0), (-70.0, -128.0)];
    pen.fill(&BACK, |p| between(look.at(p.1, 400.0, 401.0), rgb(0x30060e), 0.4));
    neck(pen);
    kimono(pen, [rgb(0x6a0f1e), rgb(0x3a0812)], [rgb(0xf4e2d6), rgb(0xd9b8ae)], [rgb(0x2c161c), rgb(0x160b0f), rgb(0x0c0608)], rgb(0xe9a63a));
    let mut pen = pen.turned((0.0, 0.0), 0.04, 1.0);
    look.face(&mut pen);
    for s in [-1.0, 1.0] {
        look.lock(&mut pen, &side(s, [
            (72.0, -44.0), (96.0, -26.0), (102.0, 30.0), (98.0, 84.0), (90.0, 130.0), (90.0, 130.0), (82.0, 84.0), (84.0, 30.0),
        ]), 20.0, 150.0);
        // Black ribbons hold the tails.
        let mut bow = pen.turned((104.0 * s, -84.0), 0.35 * s, 1.0);
        for t in [-1.0, 1.0] {
            let loop_ = side(t, [(2.0, 0.0), (2.0, 0.0), (20.0, -22.0), (42.0, -20.0), (42.0, 14.0), (20.0, 14.0)]);
            bow.part(&loop_, rgb(0x1a0c10), rgb(0xe9a63a), 1.6);
            bow.stroke(&side(t, [(4.0, 4.0), (16.0, 28.0), (12.0, 52.0)]), (4.0, 9.0, 7.0), rgb(0x1a0c10));
        }
        bow.dot((0.0, 0.0), 8.0, rgb(0x2a1218));
        bow.dot((0.0, 0.0), 4.0, rgb(0xe9a63a));
    }
    const FRINGE: [Point; 31] = [
        (-90.0, 34.0), (-90.0, 34.0), (-106.0, -10.0), (-106.0, -64.0), (-84.0, -114.0), (-44.0, -144.0), (0.0, -153.0), (46.0, -144.0),
        (86.0, -114.0), (108.0, -62.0), (106.0, -8.0), (90.0, 34.0), (90.0, 34.0), (84.0, -10.0), (72.0, 6.0), (72.0, 6.0), (62.0, -34.0),
        (40.0, -8.0), (12.0, 2.0), (12.0, 2.0), (22.0, -34.0), (24.0, -62.0), (2.0, -38.0), (-34.0, -6.0), (-60.0, 4.0), (-60.0, 4.0), (-52.0, -28.0), (-50.0, -46.0),
        (-66.0, -22.0), (-80.0, 6.0), (-86.0, 16.0),
    ];
    pen.fill(&FRINGE, |p| look.at(p.1, 900.0, 901.0));
    look.gloss(&mut pen);
    pen.edge(&FRINGE, 2.2, look.line);
    look.strands(&mut pen, &[
        [(20.0, -148.0), (32.0, -112.0), (34.0, -72.0), (18.0, -10.0)], [(26.0, -147.0), (62.0, -116.0), (74.0, -70.0), (70.0, -6.0)],
        [(18.0, -148.0), (0.0, -110.0), (-10.0, -66.0), (-46.0, -8.0)], [(14.0, -149.0), (-40.0, -120.0), (-62.0, -72.0), (-70.0, -8.0)],
        [(10.0, -150.0), (-70.0, -118.0), (-94.0, -58.0), (-90.0, 8.0)], [(28.0, -146.0), (80.0, -112.0), (98.0, -56.0), (92.0, 10.0)],
    ], 1.8, false);
    look.brows(&mut pen, -1.0);
}

/// Oil-paper umbrella seen from the inside, with ribs and a black ring.
pub fn umbrella(pen: &mut Pen, center: Point, radius: f32) {
    pen.glow(center, radius * 1.5, rgb(0xc01c34), 0.42);
    let mut pen = pen.turned(center, 0.16, radius / 100.0);
    const RIBS: usize = 20;
    let mut rim = [(0.0, 0.0); RIBS];
    for (i, slot) in rim.iter_mut().enumerate() {
        let turn = i as f32 * 6.2832 / RIBS as f32;
        *slot = (cos(turn) * 100.0, sin(turn) * 100.0);
    }
    pen.fill(&rim, |(x, y)| {
        let d = sqrt(x * x + y * y);
        let paper = between(rgb(0xff5a4a), rgb(0xa50f24), d / 96.0);
        let ring = unit(3.0 - (d - 70.0).abs());
        let hem = unit((d - 91.0) / 2.0);
        between(between(paper, rgb(0x1a070b), ring * 0.85), rgb(0x1a070b), hem * 0.9)
    });
    for &(x, y) in &rim {
        pen.stroke(&[(x * 0.08, y * 0.08), (x * 0.5, y * 0.5), (x, y)], (0.9, 0.7, 0.8), rgba(0x3a0610, 200));
        pen.dot((x, y), 1.5, rgb(0xe9a63a));
    }
    pen.edge(&rim, 0.8, rgb(0xd62f45));
    pen.dot((0.0, 0.0), 9.0, rgb(0x1a070b));
}

/// Shrine gate as a dark shape against the glow.
pub fn gate(pen: &mut Pen, color: u32, rim: u32) {
    let roof = [
        (-226.0, -196.0), (-226.0, -196.0), (-120.0, -180.0), (0.0, -174.0), (120.0, -180.0), (226.0, -196.0), (226.0, -196.0), (212.0, -164.0), (212.0, -164.0),
        (120.0, -150.0), (0.0, -146.0), (-120.0, -150.0), (-212.0, -164.0), (-212.0, -164.0),
    ];
    for s in [-1.0, 1.0] {
        let post = side(s, [(118.0, -156.0), (118.0, -156.0), (142.0, -156.0), (142.0, -156.0), (158.0, 420.0), (158.0, 420.0), (128.0, 420.0), (128.0, 420.0)]);
        pen.part(&post, color, rim, 1.6);
    }
    let beam = [(-176.0, -104.0), (-176.0, -104.0), (176.0, -104.0), (176.0, -104.0), (176.0, -80.0), (176.0, -80.0), (-176.0, -80.0), (-176.0, -80.0)];
    pen.part(&beam, color, rim, 1.6);
    let plate = [(-18.0, -148.0), (-18.0, -148.0), (18.0, -148.0), (18.0, -148.0), (16.0, -100.0), (16.0, -100.0), (-16.0, -100.0), (-16.0, -100.0)];
    pen.part(&plate, color, rim, 1.6);
    pen.part(&roof, color, rim, 1.8);
}

/// Bamboo stems with a few leaves, darker with distance.
pub fn bamboo(pen: &mut Pen, x: f32, width: f32, lean: f32, color: u32, rim: u32) {
    let on = |t: f32| (x + lean * t * t, 820.0 - 860.0 * t);
    for i in 0..7 {
        let (a, b) = (on(i as f32 / 7.0), on((i as f32 + 0.96) / 7.0));
        pen.stroke(&[a, b], (width, width * 0.92, width), color);
        pen.stroke(&[(a.0 + width * 0.42, a.1), (b.0 + width * 0.42, b.1)], (1.0, 1.4, 1.0), rim);
        if i % 2 == 1 {
            for (dx, dy) in [(58.0, 26.0), (74.0, -10.0), (46.0, 52.0)] {
                let s = if i % 4 == 1 { 1.0 } else { -1.0 };
                pen.stroke(&[b, (b.0 + s * dx * 0.5, b.1 + dy * 0.3), (b.0 + s * dx, b.1 + dy)], (0.8, width * 0.55, 0.2), color);
            }
        }
    }
}

/// Petals drift down across the picture.
pub fn petals(pen: &mut Pen, count: u32) {
    let mut noise = Noise(0x51ed_270b);
    for _ in 0..count {
        let (x, y) = (noise.range(0.0, 1280.0), noise.range(-10.0, 800.0));
        let (turn, size) = (noise.range(0.0, 6.28), noise.range(0.25, 0.75));
        let light = noise.next();
        let mut petal = pen.turned((x, y), turn, size);
        petal.fill(&[(0.0, 12.0), (0.0, 12.0), (-10.0, 0.0), (-6.0, -14.0), (0.0, -10.0), (6.0, -14.0), (10.0, 0.0)], |(_, y)| {
            between(rgb(0xff7a86), rgb(0x8a1020), (y + 14.0) / 34.0 + 0.4 * light)
        });
    }
}
