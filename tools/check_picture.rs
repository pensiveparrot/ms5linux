//! Host check for desktop/picture.rs: draws a file at some size, or many
//! damaged copies of it.
#![allow(dead_code)]
#[path = "../desktop/gfx.rs"]
mod gfx;
#[path = "../desktop/picture.rs"]
mod picture;
#[path = "../desktop/rt.rs"]
mod rt;
mod wallpaper {
    pub fn grain(_: usize, _: usize) -> f32 { 0.5 }
}
use std::io::Write;

fn draw(file: &[u8], w: i32, h: i32) -> Option<Vec<u32>> {
    let (mut pixels, mut work) = (vec![0; (w * h) as usize], vec![7; 400_000]);
    picture::cover(&mut gfx::Canvas::new(&mut pixels, w, h), file, &mut work, (0.0, 0.0)).map(|()| pixels)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let file = std::fs::read(&args[1]).unwrap();
    if args[2] == "damage" {
        let mut state = 0x1234_5678_9abc_def1u64;
        let mut below = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let mut drawn = 0;
        for round in 0..600 {
            let mut copy = file.clone();
            for _ in 0..1 + round % 5 {
                // The tables at the start matter most.
                let end = if round % 2 == 0 { 700.min(copy.len()) } else { copy.len() };
                let at = below(end);
                copy[at] = below(256) as u8;
            }
            if round % 7 == 0 { copy.truncate(below(file.len())) }
            drawn += draw(&copy, 40 + below(90) as i32, 30 + below(70) as i32).is_some() as u32;
        }
        println!("PASS damaged files drawn={drawn}");
        return;
    }
    if args[2] == "time" {
        // The background, a preview in Settings and the part in the welcome window.
        let mut work = vec![7; 400_000];
        let mut time = |w: i32, h: i32, part: Option<((f32, f32), f32)>| {
            let mut pixels = vec![0; (w * h) as usize];
            let start = std::time::Instant::now();
            for _ in 0..5 {
                let mut g = gfx::Canvas::new(&mut pixels, w, h);
                match part {
                    Some((corner, wide)) => picture::draw(&mut g, &file, &mut work, corner, wide).unwrap(),
                    None => picture::cover(&mut g, &file, &mut work, (1.0, 0.3)).unwrap(),
                }
            }
            start.elapsed().as_secs_f64() * 200.0
        };
        println!("ms: 1280x800 {:.0}, 1920x1080 {:.0}, preview {:.0}, face {:.0}", time(1280, 800, None), time(1920, 1080, None), time(240, 150, None), time(440, 212, Some(((966.0, 132.0), 660.0))));
        return;
    }
    let (w, h) = (args[2].parse().unwrap(), args[3].parse().unwrap());
    let pixels = draw(&file, w, h).expect("not drawn");
    let bytes: Vec<u8> = pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    std::io::stdout().write_all(&bytes).unwrap();
}
