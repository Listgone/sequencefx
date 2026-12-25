use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use sequencefx_core::decode_preview;

pub struct PreviewDecoder {
    requests: Sender<PreviewRequest>,
    results: Receiver<PreviewResult>,
    generation: Arc<AtomicU64>,
}

struct PreviewRequest {
    generation: u64,
    index: usize,
    path: PathBuf,
}

pub struct PreviewResult {
    pub generation: u64,
    pub index: usize,
    pub image: ColorImage,
}

impl PreviewDecoder {
    pub fn new() -> Self {
        let (request_tx, request_rx) = mpsc::channel::<PreviewRequest>();
        let (result_tx, result_rx) = mpsc::channel::<PreviewResult>();
        let generation = Arc::new(AtomicU64::new(0));
        let worker_generation = Arc::clone(&generation);
        thread::Builder::new()
            .name("sequencefx-preview".into())
            .spawn(move || {
                while let Ok(request) = request_rx.recv() {
                    if worker_generation.load(Ordering::Relaxed) != request.generation {
                        continue;
                    }
                    let Ok(rgba) = decode_preview(&request.path, 1024) else {
                        continue;
                    };
                    if worker_generation.load(Ordering::Relaxed) != request.generation {
                        continue;
                    }
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let image = ColorImage::from_rgba_unmultiplied(size, &rgba.into_raw());
                    if result_tx
                        .send(PreviewResult {
                            generation: request.generation,
                            index: request.index,
                            image,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .expect("preview decoder thread");
        Self {
            requests: request_tx,
            results: result_rx,
            generation,
        }
    }

    pub fn reset(&mut self) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        while self.results.try_recv().is_ok() {}
        generation
    }

    pub fn request(&self, generation: u64, index: usize, path: PathBuf) {
        let _ = self.requests.send(PreviewRequest {
            generation,
            index,
            path,
        });
    }

    pub fn try_recv(&self) -> Option<PreviewResult> {
        self.results.try_recv().ok()
    }
}

pub struct PreviewSession {
    pub generation: u64,
    pub paths: Vec<PathBuf>,
    pub textures: HashMap<usize, TextureHandle>,
    pub requested: HashSet<usize>,
    pub recent: VecDeque<usize>,
    pub current: usize,
    pub playing: bool,
    pub elapsed: f32,
    pub fps: f32,
    pub looping: bool,
    pub zoom: f32,
    pub pan: egui::Vec2,
    pub stage_background: StageBackground,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageBackground {
    Checker,
    Dark,
    Light,
}

impl StageBackground {
    pub const ALL: [Self; 3] = [Self::Checker, Self::Dark, Self::Light];

    pub fn label(self) -> &'static str {
        match self {
            Self::Checker => "棋盘格",
            Self::Dark => "深色背景",
            Self::Light => "浅色背景",
        }
    }
}

impl PreviewSession {
    pub fn new(generation: u64, paths: Vec<PathBuf>, fps: f32) -> Self {
        Self {
            generation,
            paths,
            textures: HashMap::new(),
            requested: HashSet::new(),
            recent: VecDeque::new(),
            current: 0,
            playing: false,
            elapsed: 0.0,
            fps,
            looping: true,
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            stage_background: StageBackground::Dark,
        }
    }

    pub fn length(&self) -> usize {
        self.paths.len()
    }

    pub fn accept(&mut self, ctx: &egui::Context, result: PreviewResult) -> bool {
        if result.generation != self.generation {
            return false;
        }
        self.requested.remove(&result.index);
        let texture = ctx.load_texture(
            format!("preview-{}-{}", self.generation, result.index),
            result.image,
            TextureOptions::LINEAR,
        );
        self.textures.insert(result.index, texture);
        self.recent.retain(|index| *index != result.index);
        self.recent.push_front(result.index);
        // Bound GPU memory to 16 preview textures. Keep the visible window pinned.
        while self.textures.len() > 16 {
            let Some(oldest) = self.recent.pop_back() else {
                break;
            };
            if self.is_near_current(oldest) {
                self.recent.push_front(oldest);
                break;
            }
            self.textures.remove(&oldest);
        }
        true
    }

    fn is_near_current(&self, index: usize) -> bool {
        let length = self.length().max(1);
        (0..=8).any(|offset| {
            let candidate = (self.current + offset) % length;
            candidate == index
        })
    }

    pub fn move_to(&mut self, index: usize) {
        if self.paths.is_empty() {
            return;
        }
        self.current = index % self.paths.len();
        self.elapsed = 0.0;
    }

    pub fn step(&mut self, delta: i32) {
        let length = self.paths.len() as i32;
        if length == 0 {
            return;
        }
        let next = (self.current as i32 + delta).rem_euclid(length) as usize;
        self.move_to(next);
    }

    pub fn advance(&mut self, dt: f32) {
        if !self.playing || self.paths.is_empty() {
            return;
        }
        self.elapsed += dt;
        let frame_time = 1.0 / self.fps.max(1.0);
        let mut advanced = false;
        while self.elapsed >= frame_time {
            self.elapsed -= frame_time;
            if self.current + 1 < self.paths.len() {
                self.current += 1;
                advanced = true;
            } else if self.looping {
                self.current = 0;
                advanced = true;
            } else {
                self.playing = false;
                self.elapsed = 0.0;
                break;
            }
        }
        if advanced {
            self.recent.retain(|index| *index != self.current);
            self.recent.push_front(self.current);
        }
    }
}

pub struct ThumbnailLoader {
    requests: Sender<ThumbnailRequest>,
    results: Receiver<ThumbnailResult>,
}

struct ThumbnailRequest {
    effect_id: i64,
    path: PathBuf,
}

pub struct ThumbnailResult {
    pub effect_id: i64,
    pub image: ColorImage,
}

impl ThumbnailLoader {
    pub fn new() -> Self {
        let (request_tx, request_rx) = mpsc::channel::<ThumbnailRequest>();
        let (result_tx, result_rx) = mpsc::channel::<ThumbnailResult>();
        thread::Builder::new()
            .name("sequencefx-thumbnails".into())
            .spawn(move || {
                while let Ok(request) = request_rx.recv() {
                    let Ok(rgba) = decode_preview(&request.path, 320) else {
                        continue;
                    };
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let image = ColorImage::from_rgba_unmultiplied(size, &rgba.into_raw());
                    if result_tx
                        .send(ThumbnailResult {
                            effect_id: request.effect_id,
                            image,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .expect("thumbnail thread");
        Self {
            requests: request_tx,
            results: result_rx,
        }
    }

    pub fn request(&self, effect_id: i64, path: PathBuf) {
        let _ = self.requests.send(ThumbnailRequest { effect_id, path });
    }

    pub fn try_recv(&self) -> Option<ThumbnailResult> {
        self.results.try_recv().ok()
    }
}
