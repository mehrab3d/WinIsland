//! Development-only counters. Keep all file I/O outside the frame loop.
//! No text, pointer coordinates or identifiers are recorded.
use crate::idle::Shape;
use std::{
    io::{BufWriter, Write},
    time::Instant,
};
struct Frame {
    start_us: u128,
    end_us: u128,
    open: bool,
    moving: bool,
    width: f32,
    messages: u64,
}

pub struct Trace {
    epoch: Instant,
    pub messages: u64,
    frames: Vec<Frame>,
}

impl Trace {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            messages: 0,
            frames: Vec::with_capacity(16384),
        }
    }

    pub fn frame(&mut self, start: Instant, shape: Shape, moving: bool) {
        if self.frames.len() < self.frames.capacity() {
            self.frames.push(Frame {
                start_us: start.duration_since(self.epoch).as_micros(),
                end_us: self.epoch.elapsed().as_micros(),
                open: shape.open,
                moving,
                width: shape.width,
                messages: self.messages,
            });
        }
    }
}

impl Drop for Trace {
    fn drop(&mut self) {
        let Some(path) = std::env::var_os("WINISLAND_METRICS") else {
            return;
        };
        let Ok(file) = std::fs::File::create_new(path) else {
            return;
        };
        let mut out = BufWriter::new(file);
        let _ = writeln!(out, "start_us,end_us,expanded,animating,width,messages");
        for f in &self.frames {
            let _ = writeln!(
                out,
                "{},{},{},{},{:.3},{}",
                f.start_us, f.end_us, f.open, f.moving, f.width, f.messages
            );
        }
    }
}
