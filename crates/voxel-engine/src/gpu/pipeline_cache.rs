//! One internally synchronized Vulkan cache for this device. Its opaque
//! bytes never belong to a project. Only reload data from this user's
//! cache directory after checking the device, driver, length and checksum.
use ash::{vk, Device};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const LIMIT: usize = 64 * 1024 * 1024;
const HEADER: usize = 24;
const VK_HEADER: usize = 32;
const MAGIC: &[u8; 8] = b"LVPIPE01";

pub(super) struct Cache {
    pub raw: vk::PipelineCache,
    path: Option<PathBuf>,
    original: Option<(usize, u32)>,
}

fn directory() -> Option<PathBuf> {
    use std::env::var_os;
    if let Some(location) = var_os("LV_PIPELINE_CACHE") {
        return (!location.is_empty() && location != "off").then(|| location.into());
    }
    let root: PathBuf = if cfg!(windows) {
        var_os("LOCALAPPDATA")?.into()
    } else if cfg!(target_os = "macos") {
        PathBuf::from(var_os("HOME")?).join("Library/Caches")
    } else {
        var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?
    };
    root.is_absolute().then(|| root.join("longvoxel/pipelines"))
}

fn cache_path(root: &Path, props: &vk::PhysicalDeviceProperties) -> PathBuf {
    root.join(format!(
        "{:08x}-{:08x}-{}.bin",
        props.vendor_id,
        props.device_id,
        usize::BITS
    ))
}

fn checksum(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

fn compatible(data: &[u8], props: &vk::PhysicalDeviceProperties) -> bool {
    // VkPipelineCacheHeaderVersionOne has a fixed little-endian layout.
    // A driver may return a header with no saved pipelines.
    data.len() > VK_HEADER
        && data.len() <= LIMIT
        && data[..4] == (VK_HEADER as u32).to_le_bytes()
        && data[4..8] == 1u32.to_le_bytes()
        && data[8..12] == props.vendor_id.to_le_bytes()
        && data[12..16] == props.device_id.to_le_bytes()
        && data[16..32] == props.pipeline_cache_uuid
}

fn header(props: &vk::PhysicalDeviceProperties, size: usize, crc: u32) -> [u8; HEADER] {
    let mut buf = [0; HEADER];
    buf[..8].copy_from_slice(MAGIC);
    buf[8..12].copy_from_slice(&props.driver_version.to_le_bytes());
    buf[12..16].copy_from_slice(&usize::BITS.to_le_bytes());
    buf[16..20].copy_from_slice(&(size as u32).to_le_bytes());
    buf[20..24].copy_from_slice(&crc.to_le_bytes());
    buf
}

fn read(path: &Path, props: &vk::PhysicalDeviceProperties) -> Option<(Vec<u8>, u32)> {
    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let len = usize::try_from(meta.len()).ok()?.checked_sub(HEADER)?;
    if !meta.is_file() || !(VK_HEADER + 1..=LIMIT).contains(&len) {
        return None;
    }
    let mut stored = [0; HEADER];
    file.read_exact(&mut stored).ok()?;
    let mut data = vec![0; len];
    file.read_exact(&mut data).ok()?;
    if !compatible(&data, props) {
        return None;
    }
    let crc = checksum(&data);
    (stored == header(props, len, crc)).then_some((data, crc))
}

fn store(
    path: &Path,
    props: &vk::PhysicalDeviceProperties,
    data: &[u8],
    crc: u32,
) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!(
        "{}-{}.writing",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = File::create_new(&tmp)?;
    let result = (|| {
        f.write_all(&header(props, data.len(), crc))?;
        f.write_all(data)?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

// Driver blobs are opaque. Once an old shader generation plus new
// pipelines outgrow our cap, retaining that old file forces *every*
// subsequent run to recompile the same missing pipelines. Retire only
// our own loaded generation. The next process builds a fresh small file.
// Keep using the atomic writer, including for the empty marker.
fn retire_full(
    path: &Path,
    props: &vk::PhysicalDeviceProperties,
    original: Option<(usize, u32)>,
) -> io::Result<()> {
    let Some((len, crc)) = original else {
        return Ok(());
    };
    let mut prior = [0; HEADER];
    File::open(path)?.read_exact(&mut prior)?;
    if prior == header(props, len, crc) {
        store(path, props, &[], 0)?;
    }
    Ok(())
}

impl Cache {
    pub(super) fn new(device: &Device, props: &vk::PhysicalDeviceProperties) -> Self {
        let path = directory().map(|dir| cache_path(&dir, props));
        if let Some((data, crc)) = path.as_ref().and_then(|p| read(p, props)) {
            let info = vk::PipelineCacheCreateInfo::default().initial_data(&data);
            if let Ok(raw) = unsafe { device.create_pipeline_cache(&info, None) } {
                log::debug!("loaded {} bytes of Vulkan pipelines", data.len());
                return Self {
                    raw,
                    path,
                    original: Some((data.len(), crc)),
                };
            }
        }
        let raw =
            unsafe { device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }
                .unwrap_or_else(|e| {
                    log::debug!("Vulkan pipeline cache unavailable: {e}");
                    vk::PipelineCache::null()
                });
        Self {
            raw,
            path,
            original: None,
        }
    }

    // Called after the device is idle, with exclusive ownership.
    pub(super) fn destroy(&mut self, device: &Device, props: &vk::PhysicalDeviceProperties) {
        if self.raw == vk::PipelineCache::null() {
            return;
        }
        if let Some(path) = &self.path {
            let mut len = 0;
            let result = unsafe {
                (device.fp_v1_0().get_pipeline_cache_data)(
                    device.handle(),
                    self.raw,
                    &mut len,
                    std::ptr::null_mut(),
                )
            };
            log::debug!("Vulkan pipeline cache has {len} bytes");
            if result == vk::Result::SUCCESS && len > LIMIT {
                if let Err(e) = retire_full(path, props, self.original) {
                    log::debug!("leaving overfull pipeline cache at {}: {e}", path.display());
                }
            } else if result == vk::Result::SUCCESS && len > VK_HEADER {
                if let Ok(data) = unsafe { device.get_pipeline_cache_data(self.raw) } {
                    let crc = checksum(&data);
                    if self.original != Some((data.len(), crc)) && compatible(&data, props) {
                        if let Err(err) = store(path, props, &data, crc) {
                            log::debug!(
                                "skipping pipeline cache write at {}: {err}",
                                path.display()
                            );
                        }
                    }
                }
            }
        }
        unsafe { device.destroy_pipeline_cache(self.raw, None) };
        self.raw = vk::PipelineCache::null();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_foreign_truncated_malformed_or_corrupt_pipeline_data() -> io::Result<()> {
        let props = vk::PhysicalDeviceProperties {
            vendor_id: 19,
            device_id: 22,
            driver_version: 17,
            pipeline_cache_uuid: [72; 16],
            ..Default::default()
        };
        let mut data = vec![0; VK_HEADER + 139];
        data[0..4].copy_from_slice(&32u32.to_le_bytes());
        data[4..8].copy_from_slice(&1u32.to_le_bytes());
        data[8..12].copy_from_slice(&props.vendor_id.to_le_bytes());
        data[12..16].copy_from_slice(&props.device_id.to_le_bytes());
        data[16..32].copy_from_slice(&props.pipeline_cache_uuid);
        let dir = std::env::temp_dir().join(format!("lv-pipeline-test-{}", std::process::id()));
        let path = cache_path(&dir, &props);
        assert!(!compatible(&data[..VK_HEADER], &props));
        for i in [0, 4, 8, 12, 16, 31] {
            data[i] ^= 1;
            assert!(!compatible(&data, &props));
            data[i] ^= 1;
        }
        store(&path, &props, &data, checksum(&data))?;
        assert_eq!(read(&path, &props).unwrap().0, data);
        let other = vk::PhysicalDeviceProperties {
            driver_version: 18,
            ..props
        };
        assert!(read(&path, &other).is_none());
        let file = fs::read(&path)?;
        for n in [0, 7, HEADER - 1, HEADER + 31, file.len() - 1] {
            fs::write(&path, &file[..n])?;
            assert!(read(&path, &props).is_none());
        }
        for i in [0, 8, 12, 16, 20, HEADER + 12, file.len() - 1] {
            let mut broken = file.clone();
            broken[i] ^= 1;
            fs::write(&path, &broken)?;
            assert!(read(&path, &props).is_none());
        }
        store(&path, &props, &data, checksum(&data))?;
        assert_eq!(read(&path, &props).unwrap().0, data);
        // A later writer can replace the generation between startup
        // and shutdown. Don't invalidate an unrelated generation.
        let crc = checksum(&data);
        retire_full(&path, &props, Some((data.len(), crc ^ 1)))?;
        assert!(read(&path, &props).is_some());
        retire_full(&path, &props, Some((data.len(), crc)))?;
        assert_eq!(fs::metadata(&path)?.len(), HEADER as u64);
        assert!(read(&path, &props).is_none());
        store(&path, &props, &data, crc)?;
        assert!(read(&path, &props).is_some());
        fs::remove_file(path)?;
        fs::remove_dir(dir)
    }
}
