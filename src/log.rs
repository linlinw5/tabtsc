//! A small log file, restarted on every launch. Never pass credentials to it.

use std::{fs::File, io::Write, path::Path, sync::Mutex, time::Instant};

static LOG: Mutex<Option<(File, Instant)>> = Mutex::new(None);

pub fn init(path: &Path) {
    *LOG.lock().unwrap() = File::create(path).ok().map(|f| (f, Instant::now()));
}

pub fn write(msg: std::fmt::Arguments) {
    if let Some((f, start)) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{:>9.3} {msg}", start.elapsed().as_secs_f64());
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::log::write(format_args!($($t)*)) };
}
