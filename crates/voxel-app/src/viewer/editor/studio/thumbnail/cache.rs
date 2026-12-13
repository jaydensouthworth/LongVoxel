//! One background reader for voxel assets. Only the current page holds
//! pending tiles alive. A bounded pool of completed tiles avoids repeat
//! work when paging back or editing a filter.
use super::super::gallery::Filter;
use super::Thumbnail;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, OnceLock, Weak,
    },
};
use voxel_scene::{
    assets::{AssetScan, ModelBaker, ModelSource},
    Scene,
};

type Image = OnceLock<Option<Thumbnail>>;
struct Tile {
    image: Arc<Image>,
    last_page: u64,
}

enum Job {
    #[cfg(test)]
    Drain(mpsc::Sender<()>),
    Model(Arc<ModelBaker>, ModelSource, Weak<Image>),
    Document(Box<AssetScan>),
    Composite(Filter, String, Weak<Image>),
}

fn worker(rx: mpsc::Receiver<Job>, dirty: Arc<AtomicBool>) {
    voxel_engine::stream::background_priority();
    let mut scene = None;
    for job in rx {
        let (tile, result) = match job {
            #[cfg(test)]
            Job::Drain(done) => {
                let _ = done.send(());
                continue;
            }
            Job::Model(baker, source, target) => {
                let Some(tile) = target.upgrade() else {
                    continue;
                };
                let result = baker
                    .preview(source, 8 << 20)
                    .ok()
                    .and_then(|m| Thumbnail::render(baker.materials(), m));
                (tile, result)
            }
            Job::Document(plan) => {
                scene = plan.preview_scene().ok();
                continue;
            }
            Job::Composite(kind, name, target) => {
                let Some(tile) = target.upgrade() else {
                    continue;
                };
                let image = scene.as_ref().and_then(|s| match kind {
                    Filter::Rigs => Thumbnail::rig(s, &name),
                    Filter::Prefabs => Thumbnail::template(s, &name),
                    _ => None,
                });
                (tile, image)
            }
        };
        let _ = tile.set(result);
        dirty.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(in crate::viewer::editor::studio) struct Cache {
    tiles: HashMap<Filter, HashMap<String, Tile>>,
    tx: Option<mpsc::Sender<Job>>,
    dirty: Arc<AtomicBool>,
    page: u64,
    revision: Option<(u64, u64)>,
    baker: Option<Arc<ModelBaker>>,
    has_document: bool,
}

impl Cache {
    pub fn clear(&mut self) {
        self.tiles.clear();
        self.baker = None;
        self.has_document = false;
        self.tx = None;
    }

    #[cfg(test)]
    pub fn wait_for_page(&self) -> anyhow::Result<()> {
        if let Some(queue) = &self.tx {
            let (tx, rx) = mpsc::channel();
            queue
                .send(Job::Drain(tx))
                .map_err(|_| anyhow::anyhow!("thumbnail worker stopped"))?;
            rx.recv_timeout(std::time::Duration::from_secs(5))?;
        }
        Ok(())
    }

    pub fn changed(&self) -> bool {
        self.dirty.swap(false, Ordering::Acquire)
    }

    pub fn remove_model(&mut self, name: &str) {
        if let Some(images) = self.tiles.get_mut(&Filter::Models) {
            images.remove(name);
        }
    }

    pub fn get(&self, kind: Filter, name: &str) -> Option<&Thumbnail> {
        self.tiles.get(&kind)?.get(name)?.image.get()?.as_ref()
    }

    pub fn begin(&mut self, scene: &Scene) {
        let revision = (scene.definitions_revision(), scene.materials_version());
        if self.revision != Some(revision) {
            self.clear();
            self.revision = Some(revision);
        }
        self.page = self.page.wrapping_add(1);
    }

    fn send(&mut self, job: Job) -> bool {
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel();
            let dirty = self.dirty.clone();
            if let Err(e) = std::thread::Builder::new()
                .name("voxel-tiles".into())
                .spawn(move || worker(rx, dirty))
            {
                log::warn!("thumbnail worker: {e}");
                return false;
            }
            self.tx = Some(tx);
        }
        if self.tx.as_ref().unwrap().send(job).is_err() {
            self.clear();
            return false;
        }
        true
    }

    pub fn request(&mut self, scene: &Scene, kind: Filter, name: &str) {
        if !matches!(kind, Filter::Models | Filter::Rigs | Filter::Prefabs) {
            return;
        }
        let images = self.tiles.entry(kind).or_default();
        if let Some(tile) = images.get_mut(name) {
            tile.last_page = self.page;
            return;
        }
        let image = Arc::new(Image::new());
        images.insert(
            name.to_owned(),
            Tile {
                image: image.clone(),
                last_page: self.page,
            },
        );
        let weak = Arc::downgrade(&image);
        let sent = if kind == Filter::Models {
            match scene.plan_model_preview(name) {
                Ok(source) => {
                    let baker = self
                        .baker
                        .get_or_insert_with(|| Arc::new(scene.model_baker()))
                        .clone();
                    self.send(Job::Model(baker, source, weak))
                }
                Err(_) => false,
            }
        } else {
            if !self.has_document {
                self.has_document = self.send(Job::Document(Box::new(scene.plan_asset_index())));
            }
            self.has_document && self.send(Job::Composite(kind, name.into(), weak))
        };
        if !sent {
            let _ = image.set(None);
        }
    }

    pub fn end(&mut self, slots: usize) {
        let mut completed = 128.max(slots * 2).saturating_sub(slots);
        for images in self.tiles.values_mut() {
            images.retain(|_, tile| {
                if tile.last_page == self.page {
                    return true;
                }
                if completed > 0 && tile.image.get().is_some() {
                    completed -= 1;
                    true
                } else {
                    false
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{ensure, Result};
    use std::{
        path::Path,
        time::{Duration, Instant},
    };
    use voxel_scene::Registry;

    #[test]
    fn worker_matches_exact_model_pixels_and_invalidates_on_switch() -> Result<()> {
        let read = |name: &str| {
            Scene::read(
                &Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("../../assets/scenes/{name}/{name}.scene.ron")),
                &Registry::core(),
                &Default::default(),
            )
        };
        let s = read("waystation")?;
        let mut cache = Cache::default();
        let wait = |cache: &Cache, kind, name: &str| -> Result<()> {
            let end = Instant::now() + Duration::from_secs(8);
            while cache.tiles[&kind][name].image.get().is_none() {
                ensure!(Instant::now() < end, "timeout for {name}");
                std::thread::yield_now();
            }
            ensure!(cache.get(kind, name).is_some(), "missing {name}");
            Ok(())
        };
        cache.begin(&s);
        cache.request(&s, Filter::Models, "cap");
        cache.request(&s, Filter::Prefabs, "gate");
        cache.end(2);
        wait(&cache, Filter::Models, "cap")?;
        wait(&cache, Filter::Prefabs, "gate")?;
        assert_eq!(
            cache.get(Filter::Models, "cap").unwrap().image,
            Thumbnail::new(&s, "cap").unwrap().image
        );
        assert!(cache.changed());
        let other = read("walker")?;
        cache.begin(&other);
        assert!(cache.get(Filter::Models, "cap").is_none());
        cache.request(&other, Filter::Rigs, "worker");
        cache.end(1);
        wait(&cache, Filter::Rigs, "worker")?;
        Ok(())
    }
}
