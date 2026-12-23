//! Original anime characters for the backgrounds, drawn from curves at any size:
//! flat colors, hard shadows and thin lines, seen from the side under the moon.
//! Points use the 1280 by 800 design space of the wallpapers. A closed shape
//! runs smoothly through its points. A repeated point makes a sharp corner.
use crate::{
    gfx::{between, rgb, rgba, Canvas, Point},
    rt::{cos, mix, sin, sqrt, unit},
};

const LIMIT: usize = 640;
const STEPS: usize = 10;

const INK: u32 = rgb(0x120d11);
const SKIN: u32 = rgb(0xf3dfd6);
const SHADE: u32 = rgb(0xd3a9a6);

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

}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// Long and straight, with a pin.
    Court,
    /// To the shoulders, under a wide hat.
    Hat,
    /// Tied up high.
    Tail,
}

/// What makes one character different from the others.
pub struct Look {
    style: Style,
    hair: u32,
    sheen: u32,
    strand: u32,
    rim: u32,
    /// Iris from its dark top to the light at the bottom.
    iris: [u32; 3],
    lips: [u32; 2],
    coat: u32,
    lapel: [u32; 2],
    tie: u32,
}

/// Night with a moon.
pub const TSUKIYO: Look = Look {
    style: Style::Court,
    hair: rgb(0x131015), sheen: rgb(0x382a35), strand: rgb(0x2c232c), rim: rgb(0xc42c40),
    iris: [rgb(0x2a0710), rgb(0xb0203a), rgb(0xff8f78)], lips: [rgb(0xb0565e), rgb(0xcf7d80)],
    coat: rgb(0x17141a), lapel: [rgb(0xa01d30), rgb(0x741525)], tie: rgb(0x1c181f),
};

/// The new crescent, silver and quiet.
pub const MIKAZUKI: Look = Look {
    style: Style::Hat,
    hair: rgb(0xe4dce3), sheen: rgb(0xfaf7fa), strand: rgb(0xa99dac), rim: rgb(0xc42c40),
    iris: [rgb(0x2a0710), rgb(0xa51d35), rgb(0xff8f78)], lips: [rgb(0xa85a62), rgb(0xc98184)],
    coat: rgb(0x17141a), lapel: [rgb(0x221d25), rgb(0x1b171e)], tie: rgb(0x8f1b2d),
};

/// Deep red, like the sky before the sun.
pub const AKANE: Look = Look {
    style: Style::Tail,
    hair: rgb(0x6e1524), sheen: rgb(0xa23245), strand: rgb(0x430b16), rim: rgb(0xe9ddd6),
    iris: [rgb(0x2b1408), rgb(0xb9782c), rgb(0xffdf9a)], lips: [rgb(0xa94c50), rgb(0xcb7774)],
    coat: rgb(0x17141a), lapel: [rgb(0xa01d30), rgb(0x741525)], tie: rgb(0x1c181f),
};

/// A moon between new and full. The lit side points along the angle.
pub fn crescent(g: &mut Canvas, center: Point, radius: f32, angle: f32, phase: f32, color: u32) {
    const HALF: usize = 20;
    let mut outline = [(0.0, 0.0); HALF * 2];
    let (c, s) = (cos(angle), sin(angle));
    for (i, slot) in outline.iter_mut().enumerate() {
        // Out along the bright edge and back along the border of the shadow.
        let back = i >= HALF;
        let t = (if back { 2 * HALF - 1 - i } else { i }) as f32 / (HALF - 1) as f32 * 3.14159;
        let (x, y) = (sin(t) * radius * if back { 1.0 - 2.0 * phase } else { 1.0 }, -cos(t) * radius);
        *slot = (center.0 + x * c - y * s, center.1 + x * s + y * c);
    }
    g.polygon(&[&outline], |_, _| color);
}

impl Pen<'_, '_> {
    fn moon(&mut self, center: Point, radius: f32, angle: f32, phase: f32, color: u32) {
        let place = self.at(center);
        crescent(self.g, place, radius * self.scale, angle, phase, color);
    }

    fn eye(&mut self, look: &Look, white: &[Point], iris: (Point, f32, f32), lash: &[Point]) {
        self.fill(white, |(_, y)| between(rgb(0xb7a3ac), rgb(0xf6f1f1), (y + 12.0) / 14.0));
        let ((cx, cy), rx, ry) = iris;
        self.oval(iris.0, rx, ry, |(x, y)| {
            let (dx, dy) = ((x - cx) / rx, (y - cy) / ry);
            let d = sqrt(dx * dx + dy * dy);
            // The light in the eye is a crescent, like the moon.
            let lower = sqrt(dx * dx + (dy + 0.34) * (dy + 0.34));
            let base = between(look.iris[0], look.iris[1], (dy + 0.75) / 1.3);
            let lit = between(base, look.iris[2], unit((0.74 - d) * 9.0) * unit((lower - 0.76) * 9.0) * 0.8);
            let pupil = sqrt(dx * dx * 7.0 + (dy + 0.08) * (dy + 0.08) * 4.6);
            between(between(lit, look.iris[0], unit((d - 0.8) * 8.0)), rgb(0x12040a), unit((1.02 - pupil) * 6.0))
        });
        self.dot((cx - rx * 0.36, cy - ry * 0.36), rx * 0.21, rgb(0xffffff));
        self.dot((cx + rx * 0.42, cy + ry * 0.36), rx * 0.1, rgba(0xffffff, 210));
        self.flat(lash, INK);
    }
}

/// Long hair that falls over the shoulders.
const BACK: [Point; 18] = [
    (0.0, -188.0), (76.0, -180.0), (132.0, -138.0), (162.0, -62.0), (173.0, 30.0), (184.0, 140.0), (206.0, 260.0), (226.0, 370.0), (236.0, 480.0), (236.0, 480.0),
    (-160.0, 480.0), (-160.0, 480.0), (-154.0, 340.0), (-143.0, 220.0), (-138.0, 110.0), (-134.0, 0.0), (-128.0, -80.0), (-88.0, -150.0),
];

/// Head and shoulders, turned to the left, with the eyes on the viewer.
pub fn lady(pen: &mut Pen, look: &Look) {
    // Hair behind everything.
    match look.style {
        Style::Court => pen.flat(&BACK, look.hair),
        Style::Hat => {
            let bob = [
                (0.0, -188.0), (76.0, -180.0), (134.0, -138.0), (168.0, -62.0), (184.0, 20.0), (190.0, 90.0), (180.0, 148.0), (150.0, 182.0), (150.0, 182.0), (142.0, 160.0), (112.0, 178.0), (112.0, 178.0),
                (60.0, 120.0), (-60.0, 120.0), (-112.0, 162.0), (-112.0, 162.0), (-118.0, 138.0), (-146.0, 150.0), (-146.0, 150.0), (-152.0, 80.0), (-142.0, 0.0), (-130.0, -80.0), (-88.0, -150.0),
            ];
            pen.part(&bob, between(look.hair, look.strand, 0.45), rgb(0x5d5162), 1.6);
        }
        Style::Tail => {
            let tail = [
                (60.0, -178.0), (120.0, -214.0), (200.0, -196.0), (252.0, -110.0), (262.0, 20.0), (244.0, 140.0), (262.0, 250.0), (300.0, 330.0), (300.0, 330.0), (232.0, 300.0), (240.0, 360.0), (240.0, 360.0),
                (190.0, 280.0), (180.0, 170.0), (196.0, 60.0), (190.0, -50.0), (150.0, -120.0), (100.0, -140.0),
            ];
            pen.part(&tail, look.hair, look.strand, 1.8);
            for line in [[(120.0, -190.0), (206.0, -130.0), (224.0, 10.0), (212.0, 160.0)], [(130.0, -200.0), (236.0, -120.0), (246.0, 30.0), (228.0, 190.0)], [(112.0, -172.0), (186.0, -110.0), (206.0, 20.0), (196.0, 150.0)]] {
                pen.stroke(&line, (0.6, 2.0, 0.6), look.strand);
            }
            pen.stroke(&[(150.0, -196.0), (224.0, -130.0), (238.0, -40.0)], (0.6, 5.0, 0.6), look.sheen);
            pen.flat(&[(0.0, -188.0), (76.0, -180.0), (132.0, -138.0), (158.0, -62.0), (150.0, 20.0), (120.0, 70.0), (60.0, 90.0), (-60.0, 60.0), (-128.0, 60.0), (-134.0, 0.0), (-128.0, -80.0), (-88.0, -150.0)], look.hair);
        }
    }
    // Neck with the shadow of the head.
    pen.flat(&[(-14.0, 88.0), (28.0, 80.0), (68.0, 50.0), (71.0, 104.0), (80.0, 164.0), (56.0, 214.0), (0.0, 214.0), (-24.0, 176.0), (-13.0, 132.0)], SHADE);
    pen.flat(&[(-14.0, 98.0), (0.0, 106.0), (3.0, 130.0), (-4.0, 164.0), (4.0, 206.0), (4.0, 206.0), (-24.0, 180.0), (-13.0, 134.0)], SKIN);
    pen.stroke(&[(32.0, 108.0), (30.0, 146.0), (18.0, 186.0)], (0.5, 1.6, 0.5), rgb(0xa87a7a));

    // Coat, shirt and tie.
    let mut body = pen.turned((0.0, -28.0), 0.0, 1.0);
    let sleeve = [(104.0, 180.0), (172.0, 212.0), (250.0, 244.0), (290.0, 326.0), (306.0, 520.0), (306.0, 520.0), (20.0, 520.0), (20.0, 520.0), (24.0, 300.0), (60.0, 250.0)];
    for half in [
        &[(-40.0, 206.0), (-90.0, 228.0), (-160.0, 252.0), (-204.0, 318.0), (-222.0, 520.0), (-222.0, 520.0), (30.0, 520.0), (30.0, 520.0), (30.0, 300.0), (-10.0, 250.0)][..],
        &sleeve[..],
    ] {
        body.flat(half, look.coat);
    }
    for fold in [[(-150.0, 262.0), (-136.0, 330.0), (-142.0, 420.0)], [(236.0, 256.0), (216.0, 330.0), (222.0, 420.0)], [(176.0, 226.0), (160.0, 300.0), (150.0, 400.0)]] {
        body.stroke(&fold, (0.6, 2.2, 0.6), rgb(0x2a232d));
    }
    body.stroke(&[(150.0, 200.0), (214.0, 226.0), (256.0, 250.0), (288.0, 322.0), (302.0, 430.0)], (0.4, 2.4, 1.6), look.rim);
    body.flat(&[(-40.0, 190.0), (0.0, 206.0), (30.0, 228.0), (70.0, 200.0), (104.0, 170.0), (110.0, 230.0), (60.0, 330.0), (24.0, 380.0), (-10.0, 320.0), (-46.0, 230.0)], rgb(0xb9aeb9));
    let tie = [(12.0, 238.0), (36.0, 238.0), (36.0, 238.0), (32.0, 260.0), (32.0, 260.0), (52.0, 400.0), (52.0, 400.0), (6.0, 400.0), (6.0, 400.0), (16.0, 260.0), (16.0, 260.0)];
    body.part(&tie, look.tie, rgb(0x3a3039), 1.2);
    let left = [(-38.0, 178.0), (-38.0, 178.0), (-10.0, 200.0), (22.0, 238.0), (22.0, 238.0), (-8.0, 274.0), (-8.0, 274.0), (-46.0, 226.0), (-48.0, 198.0)];
    let right = [(98.0, 158.0), (98.0, 158.0), (118.0, 186.0), (104.0, 236.0), (54.0, 280.0), (54.0, 280.0), (24.0, 238.0), (24.0, 238.0), (66.0, 206.0)];
    body.part(&left, rgb(0xf4f0f3), rgb(0x3a2f39), 1.6);
    body.part(&right, rgb(0xf4f0f3), rgb(0x3a2f39), 1.6);
    body.flat(&[(98.0, 160.0), (98.0, 160.0), (66.0, 206.0), (24.0, 238.0), (24.0, 238.0), (38.0, 250.0), (80.0, 220.0), (106.0, 186.0)], rgb(0xcfc5d0));
    for (lapel, shade) in [
        (&[(-47.0, 206.0), (-47.0, 206.0), (-8.0, 274.0), (-8.0, 274.0), (16.0, 372.0), (16.0, 372.0), (-34.0, 330.0), (-34.0, 330.0), (-58.0, 312.0), (-58.0, 312.0), (-84.0, 236.0), (-84.0, 236.0)][..], look.lapel[0]),
        (&[(116.0, 186.0), (116.0, 186.0), (104.0, 236.0), (54.0, 280.0), (54.0, 280.0), (36.0, 376.0), (36.0, 376.0), (104.0, 336.0), (104.0, 336.0), (118.0, 306.0), (118.0, 306.0), (152.0, 208.0), (152.0, 208.0)][..], look.lapel[1]),
    ] {
        body.part(lapel, shade, rgb(0x210a10), 1.6);
    }
    body.dot((24.0, 249.0), 11.0, rgb(0x1a161d));
    body.moon((24.0, 249.0), 9.0, 2.6, 0.3, rgb(0xe9e2ea));

    // The head leans a little.
    let mut pen = pen.turned((0.0, 0.0), 0.05, 1.0);
    let face = [
        (-66.0, -120.0), (-94.0, -70.0), (-98.0, -34.0), (-92.0, -4.0), (-95.0, 22.0), (-88.0, 52.0), (-71.0, 83.0), (-51.0, 107.0), (-37.0, 115.0), (-21.0, 112.0),
        (18.0, 92.0), (56.0, 60.0), (86.0, 24.0), (100.0, -14.0), (104.0, -70.0), (60.0, -130.0), (0.0, -140.0),
    ];
    pen.part(&face, SKIN, rgb(0x5a333a), 1.6);
    // Shadow of the fringe and of the long lock beside the face.
    pen.flat(&[
        (-95.0, -70.0), (-97.0, -34.0), (-94.0, -18.0), (-72.0, -27.0), (-40.0, -22.0), (-8.0, -30.0), (28.0, -26.0), (60.0, -26.0), (72.0, 4.0), (70.0, 38.0), (52.0, 64.0), (52.0, 64.0),
        (85.0, 24.0), (99.0, -14.0), (103.0, -70.0), (40.0, -110.0), (-40.0, -110.0),
    ], SHADE);

    pen.eye(look, &[(-18.0, 13.0), (-18.0, 13.0), (-6.0, -6.0), (18.0, -17.0), (44.0, -13.0), (66.0, 6.0), (66.0, 6.0), (50.0, 20.0), (22.0, 25.0), (0.0, 21.0)],
        ((25.0, 3.0), 20.0, 22.5),
        &[(-25.0, 16.0), (-25.0, 16.0), (-13.0, -4.0), (12.0, -20.0), (44.0, -20.0), (68.0, -7.0), (95.0, -17.0), (95.0, -17.0), (79.0, 5.0), (66.0, 10.0), (66.0, 10.0), (46.0, -5.0), (18.0, -7.0), (-4.0, 2.0), (-15.0, 14.0)]);
    pen.eye(look, &[(-47.0, 11.0), (-47.0, 11.0), (-55.0, -7.0), (-69.0, -14.0), (-83.0, -9.0), (-91.0, 4.0), (-91.0, 4.0), (-83.0, 17.0), (-68.0, 21.0), (-54.0, 17.0)],
        ((-66.0, 3.0), 14.0, 20.5),
        &[(-43.0, 15.0), (-43.0, 15.0), (-49.0, -1.0), (-59.0, -13.0), (-73.0, -17.0), (-88.0, -13.0), (-103.0, -13.0), (-103.0, -13.0), (-94.0, 2.0), (-90.0, 6.0), (-90.0, 6.0), (-82.0, -3.0), (-70.0, -7.0), (-58.0, -3.0), (-49.0, 7.0)]);
    for lash in [[(62.0, -10.0), (72.0, -18.0), (79.0, -28.0)], [(48.0, -18.0), (55.0, -25.0), (59.0, -34.0)], [(-85.0, -13.0), (-92.0, -19.0), (-96.0, -27.0)]] {
        pen.stroke(&lash, (2.6, 1.5, 0.3), INK);
    }
    pen.stroke(&[(66.0, 10.0), (49.0, 23.0), (22.0, 27.0)], (2.4, 1.4, 0.4), INK);
    pen.stroke(&[(-90.0, 6.0), (-82.0, 19.0), (-67.0, 23.0)], (1.8, 1.2, 0.4), INK);
    pen.stroke(&[(-9.0, -18.0), (14.0, -30.0), (42.0, -30.0), (58.0, -23.0)], (0.5, 1.3, 0.4), rgb(0x94666a));
    pen.stroke(&[(-55.0, -20.0), (-70.0, -26.0), (-84.0, -23.0)], (0.4, 1.1, 0.4), rgb(0x94666a));
    pen.stroke(&[(-14.0, -50.0), (14.0, -61.0), (50.0, -58.0), (80.0, -43.0)], (3.0, 2.8, 0.8), look.hair);
    pen.stroke(&[(-52.0, -50.0), (-70.0, -58.0), (-92.0, -48.0)], (2.8, 2.4, 0.8), look.hair);
    // Nose and mouth.
    pen.flat(&[(-60.0, 27.0), (-60.0, 27.0), (-67.0, 43.0), (-60.0, 49.0), (-50.0, 46.0), (-50.0, 46.0), (-56.0, 39.0)], rgb(0xe6c8bf));
    pen.stroke(&[(-63.0, 35.0), (-68.0, 43.0), (-61.0, 48.5)], (0.5, 1.7, 0.8), rgb(0x8c5054));
    pen.stroke(&[(-57.0, 49.5), (-51.0, 48.0)], (1.1, 1.5, 0.5), rgb(0x8c5054));
    pen.flat(&[(-72.0, 72.5), (-72.0, 72.5), (-64.0, 68.5), (-57.0, 66.5), (-52.5, 68.0), (-46.0, 66.0), (-29.0, 69.5), (-29.0, 69.5), (-46.0, 75.5), (-54.0, 74.0), (-62.0, 75.5)], look.lips[0]);
    pen.flat(&[(-68.0, 74.0), (-68.0, 74.0), (-54.0, 75.0), (-33.0, 71.5), (-33.0, 71.5), (-41.0, 80.0), (-54.0, 83.0), (-64.0, 79.5)], look.lips[1]);
    pen.stroke(&[(-74.0, 71.5), (-62.0, 75.6), (-54.0, 74.0), (-46.0, 75.6), (-25.0, 67.0)], (0.7, 1.9, 0.7), rgb(0x54202a));
    pen.stroke(&[(-60.0, 78.8), (-54.0, 79.8), (-49.0, 78.8)], (0.4, 1.5, 0.4), rgba(0xffffff, 170));
    pen.stroke(&[(-59.0, 91.0), (-51.0, 93.0), (-43.0, 90.5)], (0.4, 1.5, 0.4), rgb(0xd9b0aa));

    // Locks beside the face, then the fringe with its uneven points.
    let near = [
        (66.0, -80.0), (66.0, -80.0), (120.0, -88.0), (144.0, -20.0), (148.0, 50.0), (142.0, 122.0), (142.0, 122.0), (122.0, 112.0), (116.0, 130.0), (116.0, 130.0), (106.0, 110.0),
        (86.0, 118.0), (86.0, 118.0), (92.0, 66.0), (90.0, 18.0), (78.0, -26.0),
    ];
    let far = [(-102.0, -70.0), (-102.0, -70.0), (-92.0, -36.0), (-94.0, 6.0), (-98.0, 48.0), (-101.0, 96.0), (-101.0, 96.0), (-112.0, 84.0), (-124.0, 104.0), (-124.0, 104.0), (-132.0, 40.0), (-124.0, -30.0)];
    let line = if look.style == Style::Court { look.hair } else { look.strand };
    for lock in [&near[..], &far[..]] {
        pen.part(lock, look.hair, line, 1.4);
    }
    let fringe = [
        (-108.0, -24.0), (-108.0, -24.0), (-122.0, -70.0), (-108.0, -126.0), (-66.0, -172.0), (0.0, -192.0), (70.0, -184.0), (126.0, -144.0), (156.0, -78.0), (160.0, -10.0), (152.0, 30.0), (152.0, 30.0),
        (92.0, 16.0), (84.0, -16.0), (74.0, -58.0), (74.0, -58.0), (72.0, -40.0), (57.0, -25.0), (57.0, -25.0), (50.0, -42.0), (43.0, -74.0), (43.0, -74.0), (40.0, -48.0), (27.0, -31.0), (27.0, -31.0), (20.0, -44.0),
        (17.0, -58.0), (17.0, -58.0), (14.0, -44.0), (2.0, -30.0), (2.0, -30.0), (-6.0, -48.0), (-9.0, -80.0), (-9.0, -80.0), (-14.0, -50.0), (-26.0, -34.0), (-26.0, -34.0), (-32.0, -46.0), (-34.0, -60.0), (-34.0, -60.0),
        (-38.0, -46.0), (-49.0, -31.0), (-49.0, -31.0), (-56.0, -48.0), (-58.0, -76.0), (-58.0, -76.0), (-62.0, -48.0), (-72.0, -34.0), (-72.0, -34.0), (-79.0, -46.0), (-82.0, -60.0), (-82.0, -60.0), (-87.0, -44.0), (-96.0, -30.0), (-96.0, -30.0),
    ];
    pen.part(&fringe, look.hair, line, 1.4);
    pen.flat(&[(74.0, -70.0), (120.0, -90.0), (148.0, -40.0), (150.0, 24.0), (150.0, 24.0), (96.0, 12.0), (96.0, 12.0), (84.0, -30.0)], look.hair);
    for wisp in [[(66.0, -60.0), (66.0, -34.0), (74.0, -6.0)], [(36.0, -70.0), (36.0, -40.0), (42.0, -18.0)], [(-16.0, -66.0), (-18.0, -40.0), (-12.0, -22.0)], [(-66.0, -66.0), (-65.0, -40.0), (-60.0, -24.0)]] {
        pen.stroke(&wisp, (2.2, 1.4, 0.3), look.hair);
    }
    // Light on the hair in short strokes along the curve of the head.
    for (x, top, bottom, width) in [
        (-86.0, -106.0, -78.0, 3.0), (-70.0, -126.0, -86.0, 5.0), (-52.0, -138.0, -104.0, 3.4), (-34.0, -147.0, -96.0, 6.0), (-12.0, -152.0, -112.0, 3.6), (8.0, -153.0, -100.0, 6.4),
        (30.0, -151.0, -114.0, 3.4), (50.0, -145.0, -96.0, 5.6), (72.0, -134.0, -100.0, 3.4), (90.0, -120.0, -78.0, 4.4),
    ] {
        pen.stroke(&[(x * 0.84 + 1.0, top), (x * 0.96, (top + bottom) / 2.0), (x * 1.02, bottom)], (0.6, width, 0.4), look.sheen);
    }
    for strand in [
        [(4.0, -190.0), (24.0, -150.0), (40.0, -110.0), (43.0, -74.0)], [(6.0, -190.0), (50.0, -156.0), (70.0, -110.0), (76.0, -58.0)], [(8.0, -190.0), (82.0, -160.0), (114.0, -110.0), (122.0, -30.0)],
        [(0.0, -190.0), (-8.0, -150.0), (-10.0, -110.0), (-9.0, -80.0)], [(-4.0, -190.0), (-38.0, -152.0), (-56.0, -112.0), (-58.0, -76.0)], [(-8.0, -190.0), (-68.0, -154.0), (-98.0, -100.0), (-104.0, -40.0)],
        [(106.0, -40.0), (118.0, 10.0), (120.0, 60.0), (116.0, 118.0)], [(94.0, -30.0), (102.0, 20.0), (104.0, 60.0), (100.0, 108.0)],
    ] {
        pen.stroke(&strand, (0.6, 1.3, 0.5), look.strand);
    }
    match look.style {
        // A pin in the shape of the moon.
        Style::Court => {
            pen.moon((112.0, -80.0), 18.0, -0.5, 0.26, rgb(0xe9e2ea));
            pen.stroke(&[(118.0, -63.0), (121.0, -44.0), (120.0, -28.0)], (1.1, 1.1, 1.1), rgb(0xb9aeb9));
            pen.dot((120.0, -22.0), 4.6, look.rim);
        }
        Style::Hat => {
            let mut pen = pen.turned((14.0, -120.0), 0.1, 1.0);
            let cone = [
                (-112.0, 0.0), (-112.0, 0.0), (-84.0, -70.0), (-30.0, -128.0), (28.0, -186.0), (90.0, -214.0), (150.0, -196.0), (150.0, -196.0), (118.0, -178.0), (100.0, -130.0), (112.0, -60.0), (128.0, 0.0), (128.0, 0.0),
                (60.0, 20.0), (-50.0, 20.0),
            ];
            pen.part(&cone, rgb(0x18141b), rgb(0x3a3039), 1.6);
            pen.stroke(&[(20.0, -170.0), (44.0, -120.0), (40.0, -60.0)], (0.6, 2.2, 0.6), rgb(0x2f2731));
            pen.flat(&[(-110.0, -8.0), (-110.0, -8.0), (-98.0, -40.0), (-98.0, -40.0), (0.0, -22.0), (114.0, -44.0), (114.0, -44.0), (126.0, -6.0), (126.0, -6.0), (10.0, 14.0)], rgb(0x8f1b2d));
            let brim = [(-232.0, 34.0), (-160.0, -4.0), (-60.0, -14.0), (60.0, -16.0), (170.0, -10.0), (246.0, 24.0), (190.0, 34.0), (80.0, 30.0), (0.0, 34.0), (-90.0, 36.0), (-180.0, 52.0)];
            pen.part(&brim, rgb(0x18141b), rgb(0x3a3039), 1.6);
            pen.stroke(&[(246.0, 24.0), (170.0, -10.0), (60.0, -16.0)], (0.4, 2.6, 0.4), look.rim);
            pen.moon((60.0, -26.0), 17.0, 2.6, 0.24, rgb(0xe9e2ea));
        }
        Style::Tail => {
            // A ribbon holds the hair.
            for wing in [
                &[(104.0, -166.0), (104.0, -166.0), (120.0, -214.0), (162.0, -232.0), (162.0, -232.0), (158.0, -196.0), (122.0, -160.0)][..],
                &[(104.0, -160.0), (104.0, -160.0), (150.0, -150.0), (176.0, -112.0), (176.0, -112.0), (138.0, -118.0), (108.0, -146.0)][..],
            ] {
                pen.part(wing, rgb(0x1a161d), rgb(0x3a3039), 1.4);
            }
            pen.dot((110.0, -160.0), 9.0, rgb(0x2a232d));
        }
    }
}

/// The moon behind her lights the edge of the hair. Not turned with the head.
pub fn glint(pen: &mut Pen, look: &Look) {
    if look.style != Style::Court {
        return;
    }
    pen.stroke(&[(0.0, -188.0), (76.0, -180.0), (132.0, -138.0), (162.0, -62.0), (173.0, 30.0), (182.0, 128.0)], (0.0, 3.0, 0.6), look.rim);
}

/// A circle of thin lines with the phases of the moon, ticks and a star.
pub fn circle(g: &mut Canvas, center: Point, radius: f32, color: u32, scale: f32) {
    let at = |angle: f32, r: f32| (center.0 + sin(angle) * radius * r, center.1 - cos(angle) * radius * r);
    for (r, width) in [(1.0, 1.6), (0.965, 0.8), (0.8, 0.8), (0.775, 1.6)] {
        g.ring(center.0, center.1, radius * r, width * scale, color);
    }
    for i in 0..72 {
        let angle = i as f32 / 72.0 * 6.28319;
        g.line(at(angle, if i % 6 == 0 { 0.935 } else { 0.95 }), at(angle, 0.965), 0.8 * scale, color);
    }
    for i in 0..8 {
        let (x, y) = at(i as f32 / 8.0 * 6.28319, 0.868);
        let r = radius * 0.042;
        g.ring(x, y, r, 1.2 * scale, color);
        let (angle, phase) = if i <= 4 { (0.0, i as f32 / 4.0) } else { (3.14159, (8 - i) as f32 / 4.0) };
        crescent(g, (x, y), r, angle, phase, color);
    }
}

/// A star with seven points, drawn in one line.
pub fn star(g: &mut Canvas, center: Point, radius: f32, width: f32, color: u32) {
    let at = |i: usize| {
        let angle = i as f32 / 7.0 * 6.28319;
        (center.0 + sin(angle) * radius, center.1 - cos(angle) * radius)
    };
    for i in 0..7 {
        g.line(at(i), at(i + 3), width, color);
    }
}
