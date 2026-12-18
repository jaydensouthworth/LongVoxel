//! On-demand readback of the composited image. Record the copy before
//! presentation, consume it after the frame's normal fence, encode on a
//! worker. The ordinary frame loop owns no extra render target.
use super::{editor, SurfaceImages, COLOR_SUBRANGE};
use anyhow::{ensure, Context, Result};
use ash::vk::{self, AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
use gpu_allocator::MemoryLocation;
use std::{
    path::{Path, PathBuf},
    thread::JoinHandle,
    time::{SystemTime, UNIX_EPOCH},
};
use voxel_engine::{
    gpu::{Buffer, Gpu},
    headless::save_png,
};
use voxel_scene::{Project, Scene};

#[derive(Default)]
pub(super) struct Shots {
    request: Option<bool>,
    copy: Option<Copy>,
    encoding: Option<JoinHandle<Result<PathBuf>>>,
}

struct Copy {
    area: vk::Rect2D,
    format: vk::Format,
    bytes: Buffer,
    slot: usize,
    submitted: bool,
    project_file: PathBuf,
    scene: String,
    window: bool,
}

fn label(name: &str) -> String {
    let label: String = name
        .chars()
        .take(80)
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if label.is_empty() {
        "scene".to_owned()
    } else {
        label
    }
}

fn save(mut data: Vec<u8>, copy: CopyInfo) -> Result<PathBuf> {
    let root = Project::find(&copy.project_file)
        .map(|p| p.root)
        .or_else(|_| std::env::current_dir())?;
    let dir = root.join("screenshots").join(label(&copy.scene));
    std::fs::create_dir_all(&dir)?;
    let prefix = if copy.window { "window" } else { "viewport" };
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = dir.join(format!("{prefix}-{stamp}.png"));
    ensure!(!path.exists(), "Screenshot already exists");
    rgba(copy.format, &mut data);
    save_png(&path, copy.extent.width, copy.extent.height, &data)?;
    Ok(path)
}
struct CopyInfo {
    format: vk::Format,
    extent: vk::Extent2D,
    project_file: PathBuf,
    scene: String,
    window: bool,
}

fn rgba(format: vk::Format, bytes: &mut [u8]) {
    use vk::Format as F;
    let packed = matches!(
        format,
        F::A2B10G10R10_UNORM_PACK32 | F::A2R10G10B10_UNORM_PACK32
    );
    let reverse = matches!(
        format,
        F::B8G8R8A8_UNORM | F::B8G8R8A8_SRGB | F::A2R10G10B10_UNORM_PACK32
    );
    for b in bytes.chunks_exact_mut(4) {
        if packed {
            let word = u32::from_ne_bytes([b[0], b[1], b[2], b[3]]);
            for (i, c) in b[..3].iter_mut().enumerate() {
                *c = ((((word >> (10 * i)) & 1023) * 255 + 511) / 1023) as u8;
            }
        }
        if reverse {
            b.swap(0, 2);
        }
        b[3] = 255;
    }
}

impl Shots {
    pub fn request(&mut self, window: bool) -> Result<()> {
        ensure!(
            self.request.is_none() && self.copy.is_none() && self.encoding.is_none(),
            "Screenshot in progress"
        );
        self.request = Some(window);
        Ok(())
    }
    pub fn wanted(&self) -> bool {
        self.request.is_some()
    }
    pub fn prepare(
        &mut self,
        gpu: &mut Gpu,
        surface: &SurfaceImages,
        view: vk::Rect2D,
        scene: &Scene,
        slot: usize,
    ) -> Result<()> {
        let Some(window) = self.request.take() else {
            return Ok(());
        };
        ensure!(
            surface.capture && editor::supports_format(surface.format),
            "Surface does not support screenshot readback"
        );
        let area = if window {
            vk::Rect2D {
                offset: Default::default(),
                extent: surface.extent,
            }
        } else {
            view
        };
        let size = 4 * u64::from(area.extent.width) * u64::from(area.extent.height);
        ensure!(size > 0, "Empty viewport");
        let bytes = gpu.create_buffer(
            "screenshot",
            size,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        self.copy = Some(Copy {
            area,
            format: surface.format,
            bytes,
            slot,
            submitted: false,
            project_file: scene.root_file().to_owned(),
            scene: scene.name().to_owned(),
            window,
        });
        Ok(())
    }
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        image: vk::Image,
        shown: &mut (Layout, Stage, Access),
    ) {
        let Some(c) = self.copy.as_ref().filter(|c| !c.submitted) else {
            return;
        };
        // The scene, graphics overlays and dock copies can have different
        // last writers in different regions of this image.
        let read = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(Stage::ALL_COMMANDS)
            .src_access_mask(Access::MEMORY_WRITE)
            .dst_stage_mask(Stage::COPY)
            .dst_access_mask(Access::TRANSFER_READ)
            .old_layout(shown.0)
            .new_layout(Layout::TRANSFER_SRC_OPTIMAL)
            .image(image)
            .subresource_range(COLOR_SUBRANGE);
        let area = vk::BufferImageCopy::default()
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1),
            )
            .image_offset(vk::Offset3D {
                x: c.area.offset.x,
                y: c.area.offset.y,
                z: 0,
            })
            .image_extent(c.area.extent.into());
        let host = vk::MemoryBarrier2::default()
            .src_stage_mask(Stage::COPY)
            .src_access_mask(Access::TRANSFER_WRITE)
            .dst_stage_mask(Stage::HOST)
            .dst_access_mask(Access::HOST_READ);
        unsafe {
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(&[read]),
            );
            d.cmd_copy_image_to_buffer(
                cb,
                image,
                Layout::TRANSFER_SRC_OPTIMAL,
                c.bytes.raw,
                &[area],
            );
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&[host]));
        }
        *shown = (
            Layout::TRANSFER_SRC_OPTIMAL,
            Stage::COPY,
            Access::TRANSFER_READ,
        );
    }
    pub fn submitted(&mut self, slot: usize) {
        if let Some(c) = self.copy.as_mut().filter(|c| c.slot == slot) {
            c.submitted = true;
        }
    }

    /// Only poll a slot after its fence has signalled. None drains all
    /// slots after waiting for device idle during shutdown.
    pub fn ready(&mut self, gpu: &mut Gpu, slot: Option<usize>) -> Option<Result<PathBuf>> {
        if self
            .copy
            .as_ref()
            .is_some_and(|c| slot.is_none_or(|s| s == c.slot))
        {
            let c = self.copy.take().unwrap();
            let pixels = c
                .bytes
                .mapped_slice()
                .and_then(|v| v.get(..c.bytes.size as usize))
                .map(<[u8]>::to_vec);
            gpu.destroy_buffer(c.bytes);
            if !c.submitted {
                return Some(Err(anyhow::anyhow!("Frame was not submitted")));
            }
            let info = CopyInfo {
                format: c.format,
                extent: c.area.extent,
                project_file: c.project_file,
                scene: c.scene,
                window: c.window,
            };
            match std::thread::Builder::new()
                .name("save-screenshot".into())
                .spawn(move || {
                    voxel_engine::stream::background_priority();
                    save(pixels.context("Screenshot buffer unmapped")?, info)
                }) {
                Ok(worker) => self.encoding = Some(worker),
                Err(error) => return Some(Err(error.into())),
            }
        }
        if slot.is_some() && !self.encoding.as_ref()?.is_finished() {
            return None;
        }
        let result = self
            .encoding
            .take()?
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Screenshot encoding failed")));
        Some(result)
    }
}

// Diagnostic for tearing, ghosting and frame pacing. Read the completed
// swap image before presentation, including the GPU overlays. LV_DUMP_FRAMES
// points at a directory. While its "record" file exists, dump one raw
// RGBA8 frame per submission. Each file names its frame, elapsed microseconds
// and extent. Never enable this I/O during a performance measurement.
pub(super) struct Sequence {
    dir: PathBuf,
    trigger: PathBuf,
    start: std::time::Instant,
    slots: [Sample; super::FRAMES_IN_FLIGHT],
}

#[derive(Default)]
struct Sample {
    shots: Shots,
    output: Option<PathBuf>,
}

impl Sequence {
    pub fn configured() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("LV_DUMP_FRAMES")?);
        Some(Self {
            trigger: dir.join("record"),
            dir,
            start: std::time::Instant::now(),
            slots: Default::default(),
        })
    }

    pub fn prepare(
        &mut self,
        gpu: &mut Gpu,
        surface: &SurfaceImages,
        scene: &Scene,
        slot: usize,
        frame: u64,
    ) -> Result<()> {
        if !self.trigger.is_file() {
            return Ok(());
        }
        let sample = &mut self.slots[slot];
        let extent = surface.extent;
        if let Some(c) = &sample.shots.copy {
            if c.area.extent != extent || c.format != surface.format {
                gpu.destroy_buffer(sample.shots.copy.take().unwrap().bytes);
            }
        }
        if let Some(c) = &mut sample.shots.copy {
            c.submitted = false;
        } else {
            sample.shots.request(true)?;
            sample
                .shots
                .prepare(gpu, surface, vk::Rect2D::default(), scene, slot)?;
        }
        let elapsed = self.start.elapsed().as_micros();
        sample.output = Some(self.dir.join(format!(
            "{frame:012}-{elapsed:012}-{}x{}.rgba",
            extent.width, extent.height
        )));
        Ok(())
    }

    pub fn record(
        &self,
        slot: usize,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        image: vk::Image,
        shown: &mut (Layout, Stage, Access),
    ) {
        let sample = &self.slots[slot];
        if sample.output.is_some() {
            sample.shots.record(d, cb, image, shown);
        }
    }

    pub fn submitted(&mut self, slot: usize) {
        self.slots[slot].shots.submitted(slot);
    }

    /// A frame is being read back, or waits to be written out.
    pub fn in_flight(&self) -> bool {
        self.slots.iter().any(|s| s.output.is_some())
    }

    // Called only on a signalled slot or with the device idle.
    pub fn ready(&mut self, slot: usize) -> Result<()> {
        use std::io::Write;
        let sample = &mut self.slots[slot];
        let Some(path) = sample.output.take() else {
            return Ok(());
        };
        let Some(c) = sample.shots.copy.as_mut().filter(|c| c.submitted) else {
            return Ok(());
        };
        let size = c.bytes.size as usize;
        let data = c
            .bytes
            .mapped_slice_mut()
            .context("Frame buffer unmapped")?;
        let pixels = &mut data[..size];
        rgba(c.format, pixels);
        std::fs::File::create_new(&path)
            .and_then(|mut f| f.write_all(pixels))
            .with_context(|| format!("Dumping frame to {}", path.display()))
    }

    pub fn destroy(mut self, gpu: &mut Gpu) {
        for i in 0..self.slots.len() {
            if let Err(e) = self.ready(i) {
                log::warn!("{e:#}");
            }
            if let Some(c) = self.slots[i].shots.copy.take() {
                gpu.destroy_buffer(c.bytes);
            }
        }
    }
}

pub(super) fn report(result: Result<PathBuf>) -> String {
    match result {
        Ok(path) => {
            log::info!("Screenshot saved to {}", path.display());
            let short = path
                .ancestors()
                .nth(3)
                .and_then(|p| path.strip_prefix(p).ok())
                .unwrap_or(Path::new(&path));
            format!("Saved {}", short.display())
        }
        Err(error) => {
            log::warn!("Screenshot failed: {error:#}");
            format!("Screenshot failed: {error}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_order_and_ten_bit_rounding() {
        let mut a = [16, 128, 255, 0];
        rgba(vk::Format::B8G8R8A8_UNORM, &mut a);
        assert_eq!(a, [255, 128, 16, 255]);
        let mut b = (1023u32 << 20 | 512 << 10 | 64).to_ne_bytes();
        rgba(vk::Format::A2R10G10B10_UNORM_PACK32, &mut b);
        assert_eq!(b, a);
        assert!(!label("../demo/level").contains('/'));
        assert!(!label("..").contains('.'));
        assert_eq!(label(""), "scene");
        let mut shots = Shots::default();
        assert!(shots.request(false).is_ok());
        assert!(shots.request(true).is_err());
    }
}
