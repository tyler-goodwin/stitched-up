//! Compiling the project, on a worker thread when it takes long enough to hold up the UI.

use crate::app::DrawPath;
use eframe::egui::{Color32, Context, Pos2};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;
use stitched_up_core::model::{Geometry, Object, Project, StitchSpec};
use stitched_up_core::{Compiled, Error, compile, preview};

/// Compiles that took longer than this (ms) are moved off the UI thread.
pub const SLOW_MS: f64 = 12.0;

type Triangles = Vec<[[f64; 2]; 3]>;

pub struct Output {
    /// The compiled design and its drawing paths, `None` for an empty design, or the error.
    pub result: Result<Option<(Compiled, Vec<DrawPath>)>, String>,
    /// See `Preview::fills`.
    pub fills: Vec<Option<Triangles>>,
}

/// Triangles for the on-canvas fill of an object, if it needs them (see `Preview::fills`).
fn shape_fill(obj: &Object) -> Option<Triangles> {
    if obj.hidden
        || !matches!(obj.stitch, StitchSpec::Fill { .. })
        || matches!(
            obj.geometry,
            Geometry::Rect { .. } | Geometry::Ellipse { .. }
        )
    {
        return None;
    }
    let rings: Vec<Vec<[f64; 2]>> = obj.geometry.rings().into_iter().map(|(p, _)| p).collect();
    Some(crate::tess::triangulate(&rings))
}

/// Everything the canvas needs to show `project`.
pub fn build(project: &Project) -> Output {
    let result = match compile(project) {
        Ok(c) => {
            let paths = preview::paths(&c.design)
                .into_iter()
                .map(|p| draw_path(&c.design, p))
                .collect();
            Ok(Some((c, paths)))
        }
        Err(Error::Empty) => Ok(None),
        Err(e) => Err(e.to_string()),
    };
    Output {
        result,
        fills: project.objects.iter().map(shape_fill).collect(),
    }
}

/// A stitch path converted for drawing.
pub fn draw_path(design: &jef::Design, p: preview::Path) -> DrawPath {
    let rgb = design
        .threads
        .get(p.thread)
        .and_then(|&t| jef::palette::color(t))
        .map_or(0, |c| c.rgb);
    let pts: Vec<Pos2> = p
        .points
        .iter()
        .map(|q| Pos2::new(q[0] as f32, q[1] as f32))
        .collect();
    let (mut lo, mut hi) = (pts[0], pts[0]);
    for q in &pts {
        lo = lo.min(*q);
        hi = hi.max(*q);
    }
    DrawPath {
        color: Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8),
        pts,
        lo,
        hi,
        block: p.thread,
    }
}

struct Worker {
    jobs: Sender<(u64, Project, Context)>,
    done: Receiver<(u64, f64, Output)>,
}

/// Runs compiles in the background, always for the newest project: requests that pile up while
/// one is running are skipped except the last.
#[derive(Default)]
pub struct Compiler {
    worker: Option<Worker>,
    /// Number of the latest request, and of the latest one finished or dropped.
    asked: u64,
    settled: u64,
    last_ms: f64,
    /// When the inline compile timing was last taken by [`Compiler::time`].
    started: Option<Instant>,
}

impl Compiler {
    /// How long the last compile took.
    pub fn last_ms(&self) -> f64 {
        self.last_ms
    }

    pub fn busy(&self) -> bool {
        self.settled < self.asked
    }

    /// Ignore whatever is still being compiled.
    pub fn forget(&mut self) {
        self.settled = self.asked;
        self.started = Some(Instant::now());
    }

    /// Note that the compile begun at [`Compiler::forget`] is finished.
    pub fn finished(&mut self) {
        if let Some(t) = self.started.take() {
            self.last_ms = t.elapsed().as_secs_f64() * 1000.0;
        }
    }

    /// Compile `project` in the background and repaint when it is done.
    pub fn request(&mut self, project: &Project, ctx: &Context) {
        self.asked += 1;
        let worker = self.worker.get_or_insert_with(spawn);
        let job = (self.asked, project.clone(), ctx.clone());
        if worker.jobs.send(job).is_err() {
            // The worker died (a panic while compiling): start another next time.
            self.worker = None;
            self.settled = self.asked;
            self.last_ms = 0.0;
        }
    }

    /// The newest finished result, if one arrived that is still wanted.
    pub fn poll(&mut self) -> Option<Output> {
        let worker = self.worker.as_ref()?;
        let mut newest = None;
        loop {
            match worker.done.try_recv() {
                Ok((id, ms, out)) => {
                    self.last_ms = ms;
                    if id > self.settled {
                        self.settled = id;
                        newest = Some(out);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.settled = self.asked;
                    self.last_ms = 0.0;
                    break;
                }
            }
        }
        newest
    }
}

fn spawn() -> Worker {
    let (jobs, inbox) = channel::<(u64, Project, Context)>();
    let (outbox, done) = channel();
    std::thread::spawn(move || {
        while let Ok(mut job) = inbox.recv() {
            while let Ok(newer) = inbox.try_recv() {
                job = newer;
            }
            let (id, project, ctx) = job;
            let t = Instant::now();
            let out = build(&project);
            if outbox
                .send((id, t.elapsed().as_secs_f64() * 1000.0, out))
                .is_err()
            {
                return;
            }
            ctx.request_repaint();
        }
    });
    Worker { jobs, done }
}
