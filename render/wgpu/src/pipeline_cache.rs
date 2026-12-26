//! Keeps compiled pipelines for the next start
//!
//! The drivers of phones can take more than a second to compile all shaders, and leave it to the
//! app to keep the results. Nothing is kept as long as there's no folder for that.

use fnv::FnvHasher;
use std::fs;
use std::hash::Hasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;

static FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);
static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

struct Current {
    cache: wgpu::PipelineCache,
    file: PathBuf,

    /// Whether there could be a new pipeline since the last time that they were saved.
    is_used: bool,
    saved_len: usize,
}

/// Has compiled pipelines be kept in the given folder. This applies to devices made afterwards.
pub fn set_folder(folder: PathBuf) {
    *FOLDER.lock().expect("never locked for long") = Some(folder);
}

/// Loads what has been kept for a new device.
pub(crate) fn open(device: &wgpu::Device, adapter: &wgpu::AdapterInfo) {
    let folder = FOLDER.lock().expect("never locked for long").clone();
    let key = wgpu::util::pipeline_cache_key(adapter);
    let mut current = CURRENT.lock().expect("never locked for long");
    *current = None;
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return;
    }
    let (Some(folder), Some(key)) = (folder, key) else {
        return;
    };

    let file = folder.join(key);
    let data = load(&file);
    let descriptor = wgpu::PipelineCacheDescriptor {
        label: None,
        data: data.as_deref(),
        fallback: true,
    };
    // SAFETY: The data is what `save` has got from another one, unless somebody else writes to the
    // app's private files.
    let cache = unsafe { device.create_pipeline_cache(&descriptor) };
    *current = Some(Current {
        cache,
        file,
        is_used: false,
        saved_len: data.map_or(0, |data| data.len()),
    });
}

/// What to make a new pipeline with.
pub(crate) fn current() -> Option<wgpu::PipelineCache> {
    let mut current = CURRENT.lock().expect("never locked for long");
    let current = current.as_mut()?;
    current.is_used = true;
    Some(current.cache.clone())
}

/// Keeps what has been compiled until now, if there's something new. Has to be called every now
/// and then.
pub fn save() {
    let mut current = CURRENT.lock().expect("never locked for long");
    let Some(current) = current.as_mut().filter(|current| current.is_used) else {
        return;
    };
    current.is_used = false;
    let data = current.cache.get_data().unwrap_or_default();
    let file = current.file.clone();
    let is_new = data.len() != current.saved_len;
    current.saved_len = data.len();
    // This would take too long in between two pictures
    thread::spawn(move || {
        if is_new && let Err(e) = write(&file, &data) {
            tracing::warn!("Can't keep the compiled pipelines: {e}");
        }
        let _ = fs::remove_file(marker(&file));
    });
}

/// This file is there from when the data gets used until it's sure that the driver can deal with it.
fn marker(file: &Path) -> PathBuf {
    file.with_extension("trying")
}

fn load(file: &Path) -> Option<Vec<u8>> {
    let marker = marker(file);
    let has_failed = marker.exists();
    let content = fs::read(file).ok()?;
    let data = match content.split_first_chunk() {
        Some((sum, data)) if !has_failed && *sum == checksum(data) => data.to_vec(),
        _ => {
            let _ = fs::remove_file(file);
            let _ = fs::remove_file(marker);
            return None;
        }
    };
    fs::write(marker, []).is_ok().then_some(data)
}

fn write(file: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new_file = file.with_extension("new");
    fs::write(&new_file, [&checksum(data)[..], data].concat())?;
    fs::rename(new_file, file)
}

fn checksum(data: &[u8]) -> [u8; 8] {
    let mut hasher = FnvHasher::default();
    hasher.write(data);
    hasher.finish().to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_is_only_used_if_nothing_is_wrong_with_it() {
        let folder = std::env::temp_dir().join(format!("pipelines_{}", std::process::id()));
        let file = folder.join("vulkan_1_2");
        assert_eq!(load(&file), None);

        write(&file, b"compiled").unwrap();
        assert_eq!(load(&file).as_deref(), Some(&b"compiled"[..]));
        // The app has ended without having said that all is well
        assert_eq!(load(&file), None);
        assert_eq!(load(&file), None);

        write(&file, b"compiled").unwrap();
        assert!(load(&file).is_some());
        fs::remove_file(marker(&file)).unwrap();
        assert!(load(&file).is_some());
        fs::remove_file(marker(&file)).unwrap();

        let mut content = fs::read(&file).unwrap();
        *content.last_mut().unwrap() ^= 1;
        fs::write(&file, &content).unwrap();
        assert_eq!(load(&file), None);
        fs::write(&file, b"abc").unwrap();
        assert_eq!(load(&file), None);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        fs::remove_dir(&folder).unwrap();
    }
}
