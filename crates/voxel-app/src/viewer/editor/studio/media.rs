//! File-backed asset previews. One background reader per open document
//! decodes only the visible revisions. Pending requests hold weak handles
//! so scrolling away or closing a document can retire them.
use super::{
    super::assets::Media,
    draw::*,
    icons::Icon,
    thumbnail::{albedo, Thumbnail, HEIGHT, WIDTH},
    Editor, Focus,
};
use anyhow::{ensure, Result};
use glam::Vec3;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, OnceLock, Weak,
    },
};
use voxel_scene::{import::MediaKind, mesh::Asset, Bounds, Scene};

struct Preview {
    thumbnail: Thumbnail,
    bounds: Bounds,
    clips: Vec<String>,
    description: String,
}

struct Ticket {
    kind: MediaKind,
    path: PathBuf,
    data: OnceLock<Result<Preview, String>>,
}

impl Ticket {
    fn load(&self) -> &Result<Preview, String> {
        self.data.get_or_init(|| {
            match self.kind {
                MediaKind::Mesh => mesh(&self.path),
                MediaKind::Sound => sound(&self.path),
            }
            .map_err(|e| format!("{e:#}"))
        })
    }
}

#[derive(Default)]
pub(super) struct Library {
    images: HashMap<MediaKind, HashMap<String, Arc<Ticket>>>,
    requests: Option<mpsc::Sender<Weak<Ticket>>>,
    updated: Arc<AtomicBool>,
}

impl Library {
    pub fn changed(&self) -> bool {
        self.updated.swap(false, Ordering::Relaxed)
    }
    pub fn clear(&mut self) {
        self.images.clear();
    }
    pub fn shrink(&mut self, visible: usize) {
        if self.images.values().map(HashMap::len).sum::<usize>() > 128.max(2 * visible) {
            self.clear();
        }
    }

    fn queue(&mut self, ticket: &Arc<Ticket>) {
        if self.requests.is_none() {
            let (tx, rx) = mpsc::channel::<Weak<Ticket>>();
            let flag = self.updated.clone();
            let worker = std::thread::Builder::new()
                .name("asset-tiles".into())
                .spawn(move || {
                    voxel_engine::stream::background_priority();
                    for job in rx {
                        if let Some(ticket) = job.upgrade() {
                            let _ = ticket.load();
                            flag.store(true, Ordering::Relaxed);
                        }
                    }
                });
            if let Err(e) = worker {
                log::warn!("thumbnail worker: {e}");
                return;
            }
            self.requests = Some(tx);
        }
        if self
            .requests
            .as_ref()
            .is_some_and(|tx| tx.send(Arc::downgrade(ticket)).is_err())
        {
            self.requests = None;
        }
    }

    fn ticket(&mut self, scene: &Scene, kind: MediaKind, name: &str) -> Result<Arc<Ticket>> {
        let path = scene.media_file(kind, name)?;
        let table = self.images.entry(kind).or_default();
        if let Some(old) = table.get(name).filter(|t| t.path == path) {
            return Ok(old.clone());
        }
        let next = Arc::new(Ticket {
            kind,
            path,
            data: OnceLock::new(),
        });
        table.insert(name.into(), next.clone());
        Ok(next)
    }

    pub fn request(&mut self, scene: &Scene, kind: MediaKind, name: &str) {
        if let Ok(ticket) = self.ticket(scene, kind, name) {
            if ticket.data.get().is_none()
                && Arc::weak_count(&ticket) == 0
                && Arc::strong_count(&ticket) == 2
            {
                self.queue(&ticket);
            }
        }
    }

    /// A typed :place can precede the tile's first paint. Only an
    /// explicit choice needs to wait for exact rest-pose support.
    pub fn choice(&mut self, scene: &Scene, kind: MediaKind, name: &str) -> Result<Media> {
        let ticket = self.ticket(scene, kind, name)?;
        let data = ticket.load().as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Media {
            name: name.into(),
            kind,
            file: ticket.path.clone(),
            bounds: data.bounds,
            description: data.description.clone(),
            clips: data.clips.clone(),
            choice: 0,
        })
    }

    pub fn draw(&self, ui: &mut Ui, kind: MediaKind, name: &str, x: f32, y: f32, h: f32) {
        let data = self
            .images
            .get(&kind)
            .and_then(|m| m.get(name))
            .and_then(|t| t.data.get());
        match data {
            Some(Ok(preview)) => preview.thumbnail.draw(ui, x, y, h),
            Some(Err(_)) => ui.center(x - 28., y, 56., Bold, 19., "!", RED),
            None => ui.icon(
                if kind == MediaKind::Mesh {
                    Icon::Walker
                } else {
                    Icon::Sound
                },
                x,
                y,
                24.,
                DIM,
            ),
        }
    }
}

fn sound(path: &Path) -> Result<Preview> {
    let clip = voxel_audio::Clip::read(path)?;
    let samples = clip.samples();
    let seconds = samples.len() as f64 / clip.sample_rate() as f64;
    let mut image = vec![[0; 4]; WIDTH * HEIGHT];
    let mut peaks = [0f32; WIDTH];
    for (x, v) in peaks.iter_mut().enumerate() {
        let from = x * samples.len() / WIDTH;
        let end = ((x + 1) * samples.len() / WIDTH).max(from + 1);
        *v = samples[from..end]
            .iter()
            .map(|s| s.abs())
            .fold(0., f32::max);
    }
    let gain = 29. / peaks.iter().copied().fold(0.02, f32::max);
    let mid = HEIGHT / 2;
    for (x, v) in peaks.into_iter().enumerate() {
        let extent = (v * gain).round() as usize;
        for y in mid - extent..=mid + extent {
            let [r, g, b] = if extent == 0 {
                DIM
            } else if y > mid {
                BLUE
            } else {
                ACCENT
            };
            image[y * WIDTH + x] = [r, g, b, 255];
        }
    }
    Ok(Preview {
        thumbnail: Thumbnail { image },
        bounds: Bounds {
            lo: [-0.125, 0., -0.125],
            hi: [0.125, 0.25, 0.125],
        },
        clips: vec![],
        description: format!("{seconds:.3} s   {} Hz", clip.sample_rate()),
    })
}

fn mesh(path: &Path) -> Result<Preview> {
    let asset = Asset::read(path)?;
    let geometry = asset.geometry();
    let joints = asset.rest_joints()?;
    let forward = Vec3::new(-0.95, -0.37, -1.).normalize();
    let right = forward.cross(Vec3::Y).normalize();
    let up = right.cross(forward);
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    let mut left = lo;
    let mut rightmost = hi;
    let mut projected = Vec::with_capacity(geometry.vertices.len());
    for v in &geometry.vertices {
        let p = v.skinned(&joints);
        ensure!(p.is_finite(), "Nonfinite mesh coordinates");
        lo = lo.min(p);
        hi = hi.max(p);
        let r = Vec3::new(p.dot(right), -p.dot(up), p.dot(forward));
        left = left.min(r);
        rightmost = rightmost.max(r);
        projected.push(r);
    }
    let span = rightmost - left;
    ensure!(span.is_finite(), "Mesh bounds too large");
    let scale = (span.x / (WIDTH - 6) as f32)
        .max(span.y / (HEIGHT - 6) as f32)
        .max(1e-8);
    let mid = left + span * 0.5;
    for p in &mut projected {
        *p = (*p - mid) / scale + Vec3::new(WIDTH as f32 * 0.5, HEIGHT as f32 * 0.5, 0.);
    }
    let mut z = vec![f32::INFINITY; WIDTH * HEIGHT];
    let mut image = vec![[0; 4]; WIDTH * HEIGHT];
    let sun = Vec3::new(-0.4, -0.8, -0.58).normalize();
    for tri in geometry.indices.chunks_exact(3) {
        let idx = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        let [a, b, c] = idx.map(|i| projected[i]);
        let ab = b - a;
        let ac = c - a;
        let n = ab.cross(ac);
        if n.z.abs() < 1e-7 {
            continue;
        }
        let normal = n.normalize_or_zero() * -n.z.signum();
        let tint = 0.38 + 0.62 * normal.dot(sun).max(0.);
        let [ca, cb, cc] = idx.map(|i| Vec3::from(geometry.vertices[i].albedo));
        let min = a.min(b).min(c);
        let max = a.max(b).max(c);
        for y in min.y as usize..=(max.y as usize).min(HEIGHT - 1) {
            for x in min.x as usize..=(max.x as usize).min(WIDTH - 1) {
                let dx = x as f32 + 0.5 - a.x;
                let dy = y as f32 + 0.5 - a.y;
                let u = (dx * ac.y - dy * ac.x) / n.z;
                let v = (dy * ab.x - dx * ab.y) / n.z;
                if u < 0. || v < 0. || u + v > 1. {
                    continue;
                }
                let i = y * WIDTH + x;
                let depth = a.z + ab.z * u + ac.z * v;
                if depth < z[i] {
                    z[i] = depth;
                    let color = ca * (1. - u - v) + cb * u + cc * v;
                    let [r, g, b] = albedo(color.to_array(), tint);
                    image[i] = [r, g, b, 255];
                }
            }
        }
    }
    let clips: Vec<_> = asset.clips().map(|(name, _)| name.into()).collect();
    let description = format!(
        "{} triangles   {} clips",
        geometry.indices.len() / 3,
        clips.len()
    );
    Ok(Preview {
        thumbnail: Thumbnail { image },
        clips,
        description,
        bounds: Bounds {
            lo: lo.as_dvec3().to_array(),
            hi: hi.as_dvec3().to_array(),
        },
    })
}

impl Editor {
    pub(in crate::viewer::editor) fn reveal_dock_media(&mut self, kind: MediaKind, name: &str) {
        let state = &mut self.studio.state;
        state.timeline = None;
        state.detail = None;
        state.focus = Focus::Assets;
        state.gallery.reveal_media(kind, name);
        state.dirty = true;
    }
}

impl Editor {
    pub(super) fn listen(&mut self, scene: &Scene, name: &str) -> Result<()> {
        let state = &mut self.studio.state;
        state.dirty = true;
        if state.listening.as_deref() == Some(name) || name.is_empty() {
            state.audition.stop();
            state.listening = None;
        } else {
            let file = scene.media_file(MediaKind::Sound, name)?;
            state.listening = None;
            state.audition.play(file, 0.4)?;
            state.listening = Some(name.to_owned());
        }
        self.status(None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_reflect_geometry_and_decaying_wave_samples() -> Result<()> {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes");
        let fox = mesh(&base.join("courier/courier.glb"))?;
        assert!(fox.clips.iter().any(|name| name == "stride"));
        let colors = fox
            .thumbnail
            .image
            .iter()
            .filter(|c| c[3] != 0)
            .collect::<std::collections::HashSet<_>>();
        assert!(colors.len() > 25);
        let filled = fox.thumbnail.image.iter().filter(|c| c[3] != 0).count();
        assert!((400..WIDTH * HEIGHT * 3 / 4).contains(&filled));
        let wav = sound(&base.join("audio/chime.wav"))?;
        let height = |x: usize| {
            wav.thumbnail.image[x..]
                .iter()
                .step_by(WIDTH)
                .filter(|c| c[3] != 0)
                .count()
        };
        assert!(height(1) > height(WIDTH - 2) * 2);
        assert!(height(WIDTH - 1) > 0);
        Ok(())
    }
}
