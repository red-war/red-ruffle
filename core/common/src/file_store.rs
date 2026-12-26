//! Keeps large data that doesn't change in files, instead of in memory.
//!
//! The system only loads the parts of a file that are used, and can let go of them again whenever it
//! needs the memory. Players with the same folder share all of that, also if they run in different
//! processes. The files are still there the next time, which saves the work of making their contents.
//!
//! Everything stays in memory without the feature `file_store`, and as long as there's no folder.

use std::fmt::{Debug, Formatter};
use std::ops::{Deref, Range};

/// Data that doesn't change.
pub enum Bytes {
    Memory(Vec<u8>),
    File(FileData),
}

impl Bytes {
    /// Returns what was made from the same sources before, or else what `make` returns. The kind has
    /// to be another one if something else is made from them, and `len` is about how much it is.
    pub fn find_or_make<E>(
        kind: &str,
        sources: &[&[u8]],
        len: usize,
        make: impl FnOnce() -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let key = Key::new(kind, sources, len);
        if let Some(data) = key.as_ref().and_then(find) {
            return Ok(Self::File(data));
        }
        let bytes = make()?;
        Ok(match key.and_then(|key| store(Some(key), &[&bytes])) {
            Some(data) => Self::File(data),
            None => Self::Memory(bytes),
        })
    }

    /// Lets go of the memory for this, if it can be loaded again.
    pub fn release(&self) {
        if let Self::File(data) = self {
            data.release(0..data.len());
        }
    }
}

impl Deref for Bytes {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            Self::Memory(bytes) => bytes,
            Self::File(data) => data,
        }
    }
}

impl Debug for Bytes {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let place = match self {
            Self::Memory(_) => "memory",
            Self::File(_) => "a file",
        };
        write!(f, "{} bytes in {place}", self.len())
    }
}

pub use files::*;

#[cfg(feature = "file_store")]
mod files {
    use super::*;
    use memmap2::Mmap;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::fmt::Write as _;
    use std::fs::{self, File};
    use std::io::{self, Write as _};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex, OnceLock, Weak};
    use std::time::{Duration, SystemTime};

    /// Smaller data isn't worth a file.
    const MIN_LEN: usize = 1 << 16;

    /// When there's more than this at the start, what hasn't been used for the longest time goes.
    const MAX_FOLDER_LEN: u64 = 512 << 20;

    /// How exactly to remember when a file was last used.
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    static STORE: OnceLock<Store> = OnceLock::new();

    struct Store {
        folder: PathBuf,

        /// What is in use at the moment. New files are only here at first.
        open: Mutex<HashMap<Key, Weak<Mmap>>>,

        /// Gets the new files.
        writer: Sender<NewFile>,
    }

    struct NewFile {
        file: File,
        path: PathBuf,
        key: Key,
    }

    /// Identifies data by what it was made from.
    #[derive(Clone, Eq, Hash, PartialEq)]
    pub struct Key(String);

    impl Key {
        /// Returns `None` if data of that length doesn't belong into a file.
        pub fn new(kind: &str, sources: &[&[u8]], len: usize) -> Option<Self> {
            if len < MIN_LEN || STORE.get().is_none() {
                return None;
            }
            let mut hasher = Sha256::new();
            for source in sources {
                hasher.update((source.len() as u64).to_le_bytes());
                hasher.update(source);
            }
            let mut name = format!("{kind}-");
            for byte in &hasher.finalize()[..16] {
                write!(name, "{byte:02x}").expect("strings take everything");
            }
            Some(Self(name))
        }
    }

    /// What's in a file.
    #[derive(Clone)]
    pub struct FileData(Arc<Mmap>);

    impl FileData {
        /// Lets go of the memory for some of the data. It's loaded again if it's needed.
        pub fn release(&self, range: Range<usize>) {
            #[cfg(unix)]
            {
                let advice = memmap2::UncheckedAdvice::DontNeed;
                // SAFETY: Nothing is lost, since this is a file that isn't written to.
                let result = unsafe {
                    self.0
                        .unchecked_advise_range(advice, range.start, range.len())
                };
                if let Err(e) = result {
                    tracing::warn!("Can't release the memory for a file: {e}");
                }
            }
            #[cfg(not(unix))]
            let _ = range;
        }
    }

    impl Deref for FileData {
        type Target = [u8];

        #[inline]
        fn deref(&self) -> &[u8] {
            &self.0
        }
    }

    /// Has large data put into this folder from now on. It must not contain anything else. This only
    /// has an effect the first time.
    pub fn set_folder(folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        let (writer, new_files) = mpsc::channel();
        let store = Store {
            folder: folder.to_owned(),
            open: Default::default(),
            writer,
        };
        if STORE.set(store).is_err() {
            return Ok(());
        }
        let folder = folder.to_owned();
        std::thread::Builder::new()
            .name("file store".into())
            .spawn(move || {
                if let Err(e) = remove_old_files(&folder, MAX_FOLDER_LEN) {
                    tracing::warn!("Can't clean up {}: {e}", folder.display());
                }
                for new_file in new_files {
                    let NewFile { file, path, key } = new_file;
                    // The name promises that everything is there, even after the device has lost power
                    let result = file
                        .sync_all()
                        .and_then(|()| fs::rename(&path, folder.join(&key.0)));
                    if let Err(e) = result {
                        tracing::warn!("Can't keep {}: {e}", key.0);
                        let _ = fs::remove_file(path);
                    }
                }
            })?;
        Ok(())
    }

    fn remove_old_files(folder: &Path, max_len: u64) -> io::Result<()> {
        let now = SystemTime::now();
        let mut files = Vec::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let age = metadata
                .modified()
                .ok()
                .and_then(|time| now.duration_since(time).ok())
                .unwrap_or_default();
            let path = entry.path();
            if path.extension().is_none() {
                files.push((age, metadata.len(), path));
            } else if age > DAY {
                // Its player has ended while it was being written
                fs::remove_file(path)?;
            }
        }
        let mut len: u64 = files.iter().map(|(_, len, _)| len).sum();
        files.sort_unstable();
        while len > max_len
            && let Some((_, file_len, path)) = files.pop()
        {
            // Players that use the file still can afterwards
            fs::remove_file(path)?;
            len -= file_len;
        }
        Ok(())
    }

    /// Returns what was stored with this key.
    pub fn find(key: &Key) -> Option<FileData> {
        let store = STORE.get()?;
        let mut open = store.open.lock().unwrap();
        if let Some(map) = open.get(key).and_then(Weak::upgrade) {
            return Some(FileData(map));
        }
        let file = File::open(store.folder.join(&key.0)).ok()?;
        let used_at = file.metadata().and_then(|metadata| metadata.modified());
        if used_at.is_ok_and(|time| time.elapsed().is_ok_and(|age| age > DAY)) {
            let _ = file.set_modified(SystemTime::now());
        }
        // SAFETY: Nobody writes to files that have this name.
        let map = Arc::new(unsafe { Mmap::map(&file) }.ok()?);
        open.insert(key.clone(), Arc::downgrade(&map));
        Some(FileData(map))
    }

    /// Puts data into a file. Without a key, the file is only there until the data isn't used any
    /// more. Returns `None` if the data has to stay in memory.
    pub fn store(key: Option<Key>, parts: &[&[u8]]) -> Option<FileData> {
        static COUNT: AtomicU32 = AtomicU32::new(0);

        let store = STORE.get()?;
        if parts.iter().map(|part| part.len()).sum::<usize>() < MIN_LEN {
            return None;
        }
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = store
            .folder
            .join(format!("{}-{number}.new", std::process::id()));
        let write = || {
            let mut file = File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)?;
            for part in parts {
                file.write_all(part)?;
            }
            // SAFETY: Nobody writes to it from here on.
            let map = unsafe { Mmap::map(&file) }?;
            io::Result::Ok((file, Arc::new(map)))
        };
        let (file, map) = match write() {
            Ok(result) => result,
            Err(e) => {
                tracing::warn!("Can't write to {}: {e}", store.folder.display());
                let _ = fs::remove_file(&path);
                return None;
            }
        };
        if let Some(key) = key {
            let mut open = store.open.lock().unwrap();
            if open.len() == open.capacity() {
                open.retain(|_, map| map.strong_count() > 0);
            }
            open.insert(key.clone(), Arc::downgrade(&map));
            let _ = store.writer.send(NewFile { file, path, key });
        } else {
            let _ = fs::remove_file(&path);
        }
        Some(FileData(map))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::convert::Infallible;

        fn new_folder(name: &str) -> PathBuf {
            let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            folder
        }

        fn names(folder: &Path) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        /// Returns data made from these sources, and whether it wasn't there yet.
        fn get(kind: &str, sources: &[&[u8]], len: usize) -> (Bytes, bool) {
            let mut is_new = false;
            let Ok(bytes) = Bytes::find_or_make(kind, sources, len, || {
                is_new = true;
                Ok::<_, Infallible>((0..len).map(|i| i as u8).collect())
            });
            assert_eq!(bytes.len(), len);
            assert!(bytes.iter().enumerate().all(|(i, byte)| *byte == i as u8));
            (bytes, is_new)
        }

        /// There can only be a single folder, so this has to be a single test.
        #[test]
        fn stores_data() {
            assert!(matches!(
                get("test", &[b"abc"], MIN_LEN),
                (Bytes::Memory(_), true)
            ));

            let folder = new_folder("file_store");
            set_folder(&folder).unwrap();
            assert!(matches!(
                get("test", &[b"abc"], MIN_LEN - 1),
                (Bytes::Memory(_), true)
            ));
            assert!(names(&folder).is_empty());

            // The same data is only made once, also while it's still being written
            let first = get("test", &[b"abc"], MIN_LEN);
            assert!(matches!(first, (Bytes::File(_), true)));
            let second = get("test", &[b"abc"], MIN_LEN);
            assert!(matches!(second, (Bytes::File(_), false)));
            assert_eq!(first.0.as_ptr(), second.0.as_ptr());
            first.0.release();
            assert_eq!(second.0[..3], [0, 1, 2]);

            // Anything else isn't the same
            assert!(get("other", &[b"abc"], MIN_LEN).1);
            assert!(get("test", &[b"ab", b"c"], MIN_LEN).1);
            assert!(get("test", &[b"a", b"bc"], MIN_LEN).1);

            // Files get their names once everything is in them, and are still there afterwards
            for _ in 0..1000 {
                if names(&folder)
                    .iter()
                    .filter(|name| !name.ends_with(".new"))
                    .count()
                    == 4
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(names(&folder).len(), 4);
            assert!(names(&folder).iter().all(|name| !name.contains('.')));
            drop((first, second));
            assert!(!get("test", &[b"abc"], MIN_LEN).1);

            // Nothing is kept of what can't be made
            let result = Bytes::find_or_make("test", &[b"error"], MIN_LEN, || Err("error"));
            assert_eq!(result.err(), Some("error"));
            assert!(get("test", &[b"error"], MIN_LEN).1);

            // Without a key, there's nothing to find the data by
            let data = store(None, &[&[1; MIN_LEN], &[2; 2]]).unwrap();
            assert_eq!(data[MIN_LEN - 1..], [1, 2, 2]);
            assert!(store(None, &[&[1; 2]]).is_none());

            drop(data);
            let _ = fs::remove_dir_all(folder);
        }

        #[test]
        fn removes_old_files() {
            let folder = new_folder("file_store_old");
            let add = |name: &str, days: u32| {
                fs::write(folder.join(name), [0; 10]).unwrap();
                let file = File::options().write(true).open(folder.join(name)).unwrap();
                file.set_modified(SystemTime::now() - days * DAY).unwrap();
            };
            add("oldest", 9);
            add("old", 8);
            add("newer", 7);
            add("newest", 0);
            add("1-1.new", 2);
            add("2-1.new", 0);

            remove_old_files(&folder, 40).unwrap();
            assert_eq!(
                names(&folder),
                ["2-1.new", "newer", "newest", "old", "oldest"]
            );
            remove_old_files(&folder, 25).unwrap();
            assert_eq!(names(&folder), ["2-1.new", "newer", "newest"]);
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// Has the same functions, but never any files.
#[cfg(not(feature = "file_store"))]
mod files {
    use super::*;
    use std::convert::Infallible;

    pub struct Key(Infallible);

    impl Key {
        pub fn new(_kind: &str, _sources: &[&[u8]], _len: usize) -> Option<Self> {
            None
        }
    }

    #[derive(Clone)]
    pub struct FileData(Infallible);

    impl FileData {
        pub fn release(&self, _range: Range<usize>) {
            match self.0 {}
        }
    }

    impl Deref for FileData {
        type Target = [u8];

        fn deref(&self) -> &[u8] {
            match self.0 {}
        }
    }

    pub fn find(key: &Key) -> Option<FileData> {
        match key.0 {}
    }

    pub fn store(_key: Option<Key>, _parts: &[&[u8]]) -> Option<FileData> {
        None
    }
}
