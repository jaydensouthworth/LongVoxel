//! Atomic renames replace the slot's inode. All processes therefore lock a
//! stable directory identity for the duration of generation selection or publication.
use anyhow::{Context, Result};
use std::path::Path;

#[cfg(unix)]
use std::fs::File as Guard;
#[cfg(windows)]
use windows::Guard;

pub(super) fn directory(path: &Path, writing: bool) -> Result<Guard> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    acquire(parent, writing).with_context(|| format!("locking save directory {}", parent.display()))
}

#[cfg(unix)]
fn acquire(parent: &Path, writing: bool) -> Result<std::fs::File> {
    let file = std::fs::File::open(parent)?;
    if writing {
        file.lock()?;
    } else {
        file.lock_shared()?;
    }
    Ok(file)
}

#[cfg(windows)]
use windows::acquire;

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        io,
        marker::PhantomData,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        rc::Rc,
    };
    use windows_sys::Win32::{
        Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject, INFINITE},
    };

    // The owning thread must release a Windows mutex. Drop always runs on
    // that thread, including error returns while verifying or publishing.
    pub(in crate::game::slot) struct Guard(OwnedHandle, PhantomData<Rc<()>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { ReleaseMutex(self.0.as_raw_handle()) };
        }
    }

    pub(super) fn acquire(parent: &Path, _writing: bool) -> Result<Guard> {
        let parent = parent.canonicalize()?;
        let key = u64::from_le_bytes(super::super::hash(
            parent.to_string_lossy().to_lowercase().as_bytes(),
        ));
        let name: Vec<u16> = format!("Global\\LongVoxel-Walking-Saves-{key:016x}")
            .encode_utf16()
            .chain([0])
            .collect();
        let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), INFINITE) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Guard(handle, PhantomData)),
            _ => Err(io::Error::last_os_error().into()),
        }
    }
}
