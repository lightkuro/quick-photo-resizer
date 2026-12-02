//! Keeps one window per user: when Explorer launches the app once per
//! selected photo, later launches hand their paths to the first and exit.

use crate::core::config::data_dir;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub enum Role {
    /// This process owns the window; paths from later launches arrive here.
    Primary(Receiver<Vec<PathBuf>>),
    /// Another window took the paths; this process should exit.
    Forwarded,
    /// Couldn't coordinate; run as an independent window.
    Standalone,
}

static WAKER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Called when paths arrive so the window can repaint while idle.
pub fn set_waker(wake: impl Fn() + Send + Sync + 'static) {
    let _ = WAKER.set(Box::new(wake));
}

fn port_file() -> PathBuf {
    data_dir().join("instance.port")
}

pub fn acquire(paths: &[PathBuf]) -> Role {
    let dir = data_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return Role::Standalone;
    }
    let Ok(lock) = File::options().create(true).truncate(false).write(true).open(dir.join("instance.lock")) else {
        return Role::Standalone;
    };
    if lock.try_lock().is_ok() {
        // Hold the lock for the life of the process.
        std::mem::forget(lock);
        return serve().map(Role::Primary).unwrap_or(Role::Standalone);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if forward(paths).is_ok() {
            return Role::Forwarded;
        }
        // The first instance may still be starting up.
        std::thread::sleep(Duration::from_millis(60));
    }
    Role::Standalone
}

fn token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}{:x}", std::process::id(), nanos)
}

fn serve() -> std::io::Result<Receiver<Vec<PathBuf>>> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let token = token();
    std::fs::write(port_file(), format!("{}\n{token}", listener.local_addr()?.port()))?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut text = String::new();
            if stream.take(1 << 20).read_to_string(&mut text).is_err() {
                continue;
            }
            let mut lines = text.lines();
            if lines.next() != Some(token.as_str()) {
                continue;
            }
            let paths: Vec<PathBuf> = lines.filter(|l| !l.is_empty()).map(PathBuf::from).collect();
            if tx.send(paths).is_err() {
                return;
            }
            if let Some(wake) = WAKER.get() {
                wake();
            }
        }
    });
    Ok(rx)
}

fn forward(paths: &[PathBuf]) -> std::io::Result<()> {
    let info = std::fs::read_to_string(port_file())?;
    let mut lines = info.lines();
    let invalid = || std::io::Error::other("bad instance file");
    let port: u16 = lines.next().and_then(|p| p.parse().ok()).ok_or_else(invalid)?;
    let token = lines.next().ok_or_else(invalid)?;
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(400))?;
    let mut message = format!("{token}\n");
    for path in paths {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        message.push_str(&absolute.to_string_lossy());
        message.push('\n');
    }
    stream.write_all(message.as_bytes())
}

/// Limits how many windowless jobs decode photos at once when Explorer starts
/// one process per selected file. Hold the returned guard while working.
pub fn work_slot() -> Option<File> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let slots = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8);
    let slot = std::process::id() as usize % slots;
    let file = File::options().create(true).truncate(false).write(true).open(dir.join(format!("slot-{slot}.lock"))).ok()?;
    file.lock().ok()?;
    Some(file)
}
