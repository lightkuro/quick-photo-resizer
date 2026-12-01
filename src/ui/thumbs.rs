//! Background thumbnail loading so the window never blocks on decoding.

use crate::core::pipeline::{self, Edit};
use eframe::egui;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

pub const THUMB_SIZE: u32 = 320;

struct Request {
    id: u64,
    generation: u32,
    path: PathBuf,
    edit: Edit,
}

pub struct Loaded {
    pub id: u64,
    pub generation: u32,
    /// Thumbnail pixels and the photo's full size (orientation applied, before edits).
    pub result: Result<(egui::ColorImage, (u32, u32)), String>,
}

type Queue = Arc<(Mutex<VecDeque<Request>>, Condvar)>;

pub struct Loader {
    queue: Queue,
    rx: Receiver<Loaded>,
}

impl Loader {
    pub fn new(ctx: &egui::Context) -> Self {
        let queue: Queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let (tx, rx) = channel();
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).saturating_sub(1).clamp(1, 4);
        for _ in 0..workers {
            let (queue, tx, ctx) = (queue.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || worker(queue, tx, ctx));
        }
        Self { queue, rx }
    }

    /// Newest requests are served first: they are what is on screen now.
    pub fn request(&self, id: u64, generation: u32, path: PathBuf, edit: Edit) {
        let (lock, signal) = &*self.queue;
        lock.lock().unwrap().push_front(Request { id, generation, path, edit });
        signal.notify_one();
    }

    pub fn forget(&self, id: u64) {
        self.queue.0.lock().unwrap().retain(|r| r.id != id);
    }

    pub fn clear(&self) {
        self.queue.0.lock().unwrap().clear();
    }

    pub fn poll(&self) -> Vec<Loaded> {
        self.rx.try_iter().collect()
    }
}

fn worker(queue: Queue, tx: Sender<Loaded>, ctx: egui::Context) {
    loop {
        let request = {
            let (lock, signal) = &*queue;
            let mut pending = lock.lock().unwrap();
            loop {
                if let Some(request) = pending.pop_front() {
                    break request;
                }
                pending = signal.wait(pending).unwrap();
            }
        };
        let result = render(&request).map_err(|e| format!("{e:#}"));
        if tx.send(Loaded { id: request.id, generation: request.generation, result }).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn render(request: &Request) -> anyhow::Result<(egui::ColorImage, (u32, u32))> {
    let loaded = pipeline::load(&request.path)?;
    let natural = (loaded.image.width(), loaded.image.height());
    // Shrink first: rotating and cropping a small image is much cheaper.
    let has_crop = request.edit.crop.is_some();
    let working = pipeline::thumbnail(&loaded.image, if has_crop { 1600 } else { THUMB_SIZE });
    drop(loaded);
    let scale = working.width() as f64 / natural.0.max(1) as f64;
    let mut image = pipeline::apply_ops(working, &request.edit.ops);
    if let Some(c) = request.edit.crop {
        let s = |v: u32| (v as f64 * scale).round() as u32;
        let c = pipeline::clamp_crop(
            pipeline::CropRect { x: s(c.x), y: s(c.y), w: s(c.w).max(1), h: s(c.h).max(1) },
            image.width(),
            image.height(),
        );
        image = pipeline::thumbnail(&image.crop_imm(c.x, c.y, c.w, c.h), THUMB_SIZE);
    }
    Ok((to_color_image(&image), natural))
}

pub fn to_color_image(image: &image::DynamicImage) -> egui::ColorImage {
    let rgba = image.to_rgba8();
    egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}
