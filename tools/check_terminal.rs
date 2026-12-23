//! The terminal on the computer that builds the system: the language of
//! programs, the sheet of cells that they change, and the signs for frames.
//! Compile with `rustc --test` and run. The kernel and the desktop build the
//! same files.
#![allow(dead_code)]

#[path = "../boot/font.rs"]
mod font;
#[path = "../boot/grid.rs"]
mod grid;
#[path = "../boot/sheet.rs"]
mod sheet;
#[path = "../boot/term.rs"]
mod term;
#[path = "../boot/text.rs"]
mod text;
#[path = "../desktop/tty.rs"]
mod tty;
