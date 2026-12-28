use crate::descriptors::Descriptors;
use crate::globals::Globals;
use crate::utils::create_texture;
use fnv::FnvHashMap;
use std::collections::VecDeque;
use std::fmt::{Debug, Formatter};
use std::ops::Deref;
use std::sync::{Arc, Mutex, Weak};

/// Check for resources that went unused for a full period of this many frames.
const FRAMES_TO_KEEP: u32 = 120;

/// Enough to reuse a 2048 by 2048 RGBA bitmap. Buffers in use don't count towards this.
pub const MAX_IDLE_READBACK_BYTES: u64 = 16 << 20;

struct PoolInner<Type, Description> {
    /// The ones that were used last are at the end.
    available: VecDeque<(Type, Description)>,

    /// How many at the front weren't needed since `remove_unused` was last called.
    unused: usize,
    available_bytes: u64,
    max_bytes: u64,
}

impl<Type, Description: BufferDescription> PoolInner<Type, Description> {
    fn remove(&mut self, index: usize) -> (Type, Description) {
        // Swapping with the last entry could move a recently used buffer into the unused prefix.
        let entry = self.available.remove(index).expect("Buffer must exist");
        if index < self.unused {
            self.unused -= 1;
        }
        self.available_bytes -= entry.1.retained_bytes();
        entry
    }

    fn put(&mut self, item: Type, description: Description) {
        let bytes = description.retained_bytes();
        if bytes > self.max_bytes {
            return;
        }
        while self.available_bytes > self.max_bytes - bytes {
            self.remove(0);
        }
        self.available_bytes += bytes;
        self.available.push_back((item, description));
    }
}

type Constructor<Type, Description> = Box<dyn Fn(&Descriptors, &Description) -> Type + Send + Sync>;

#[derive(Debug, Default)]
pub struct TexturePool {
    pools: FnvHashMap<TextureKey, BufferPool<(wgpu::Texture, wgpu::TextureView), AlwaysCompatible>>,
    globals_cache: FnvHashMap<GlobalsKey, CachedGlobals>,
    frames: u32,
}

#[derive(Debug)]
struct CachedGlobals {
    globals: Arc<Globals>,
    is_used: bool,
}

impl TexturePool {
    pub fn new() -> Self {
        Default::default()
    }

    /// Has to be called after every frame. Returns whether it's time to collect unused resources.
    pub fn end_frame(&mut self) -> bool {
        self.frames += 1;
        if self.frames < FRAMES_TO_KEEP {
            return false;
        }
        self.frames = 0;
        self.pools.retain(|_, pool| pool.remove_unused());
        self.globals_cache
            .retain(|_, cached| std::mem::take(&mut cached.is_used));
        true
    }

    pub fn get_texture(
        &mut self,
        descriptors: &Descriptors,
        size: wgpu::Extent3d,
        usage: wgpu::TextureUsages,
        format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> PoolEntry<(wgpu::Texture, wgpu::TextureView), AlwaysCompatible> {
        let key = TextureKey {
            size,
            usage,
            format,
            sample_count,
        };
        let pool = self.pools.entry(key).or_insert_with(|| {
            let label = if cfg!(feature = "render_debug_labels") {
                use std::sync::atomic::{AtomicU32, Ordering};
                static ID_COUNT: AtomicU32 = AtomicU32::new(0);
                let id = ID_COUNT.fetch_add(1, Ordering::Relaxed);
                create_debug_label!("Pooled texture {}", id)
            } else {
                None
            };
            BufferPool::new(Box::new(move |descriptors, _description| {
                let texture = create_texture(
                    &descriptors.device,
                    &wgpu::TextureDescriptor {
                        label: label.as_deref(),
                        size,
                        mip_level_count: 1,
                        sample_count,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        view_formats: &[format],
                        usage,
                    },
                );
                let view = texture.create_view(&Default::default());
                (texture, view)
            }))
        });
        pool.take(descriptors, AlwaysCompatible)
    }

    pub fn get_globals(
        &mut self,
        descriptors: &Descriptors,
        viewport_width: u32,
        viewport_height: u32,
    ) -> Arc<Globals> {
        let cached = self
            .globals_cache
            .entry(GlobalsKey {
                viewport_width,
                viewport_height,
            })
            .or_insert_with(|| CachedGlobals {
                globals: Arc::new(Globals::new(
                    &descriptors.device,
                    &descriptors.bind_layouts.globals,
                    viewport_width,
                    viewport_height,
                )),
                is_used: true,
            });
        cached.is_used = true;
        cached.globals.clone()
    }
}

#[derive(Copy, Clone, Debug, Hash, Eq, PartialEq)]
struct TextureKey {
    size: wgpu::Extent3d,
    usage: wgpu::TextureUsages,
    format: wgpu::TextureFormat,
    sample_count: u32,
}

#[derive(Copy, Clone, Debug, Hash, Eq, PartialEq)]
struct GlobalsKey {
    viewport_width: u32,
    viewport_height: u32,
}

pub trait BufferDescription: Clone + Debug {
    type Cost: Ord;

    /// If the potential buffer represented by this description (`self`)
    /// fits another existing buffer and its description (`other`),
    /// return the cost to use that buffer instead of making a new one.
    ///
    /// Cost is an arbitrary unit, but lower is better.
    /// None means that the other buffer cannot be used in place of this one.
    fn cost_to_use(&self, other: &Self) -> Option<Self::Cost>;

    /// Size of the allocation for pools with a byte limit. Texture pools don't count bytes.
    fn retained_bytes(&self) -> u64 {
        0
    }
}

#[derive(Clone, Debug)]
pub struct AlwaysCompatible;

impl BufferDescription for AlwaysCompatible {
    type Cost = ();

    fn cost_to_use(&self, _other: &Self) -> Option<()> {
        Some(())
    }
}

pub struct BufferPool<Type, Description: BufferDescription> {
    inner: Arc<Mutex<PoolInner<Type, Description>>>,
    constructor: Constructor<Type, Description>,
}

impl<Type, Description: BufferDescription> Debug for BufferPool<Type, Description> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BufferPool").finish()
    }
}

impl<Type, Description: BufferDescription> BufferPool<Type, Description> {
    pub fn new(constructor: Constructor<Type, Description>) -> Self {
        Self::with_byte_limit(u64::MAX, constructor)
    }

    pub fn with_byte_limit(max_bytes: u64, constructor: Constructor<Type, Description>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(PoolInner {
                available: VecDeque::new(),
                unused: 0,
                available_bytes: 0,
                max_bytes,
            })),
            constructor,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PoolInner<Type, Description>> {
        self.inner
            .lock()
            .expect("Should not be able to lock recursively")
    }

    pub fn take(
        &self,
        descriptors: &Descriptors,
        description: Description,
    ) -> PoolEntry<Type, Description> {
        self.take_with(description, |d| (self.constructor)(descriptors, d))
    }

    fn take_with(
        &self,
        description: Description,
        create: impl FnOnce(&Description) -> Type,
    ) -> PoolEntry<Type, Description> {
        let mut guard = self.lock();
        let mut best: Option<(Description::Cost, usize)> = None;
        for (i, (_, available)) in guard.available.iter().enumerate() {
            if let Some(cost) = description.cost_to_use(available) {
                if let Some(best) = &mut best {
                    // The last one of equal ones, so that the first ones turn out to be unused
                    if best.0 >= cost {
                        *best = (cost, i);
                    }
                } else if best.is_none() {
                    best = Some((cost, i));
                }
            }
        }

        // On reuse the allocation can be larger than the request. Keep its original description.
        let (item, used_description) = if let Some((_, best)) = best {
            guard.remove(best)
        } else {
            (create(&description), description)
        };
        PoolEntry {
            item: Some(item),
            description: used_description,
            pool: Arc::downgrade(&self.inner),
        }
    }

    /// Lets go of what wasn't needed since the last time that this was called. Returns `false` if
    /// there's nothing left.
    pub fn remove_unused(&self) -> bool {
        let mut guard = self.lock();
        while guard.unused > 0 {
            guard.remove(0);
        }
        guard.unused = guard.available.len();
        !guard.available.is_empty() || Arc::weak_count(&self.inner) > 0
    }

    /// Keep the pool itself alive for outstanding entries and deferred copies.
    pub fn clear(&self) {
        let mut guard = self.lock();
        guard.unused = 0;
        guard.available_bytes = 0;
        let available = std::mem::take(&mut guard.available);
        drop(guard);
        drop(available);
    }
}

pub struct PoolEntry<Type, Description: BufferDescription> {
    item: Option<Type>,
    description: Description,
    pool: Weak<Mutex<PoolInner<Type, Description>>>,
}

impl<Type: PartialEq, Description: BufferDescription> PartialEq for PoolEntry<Type, Description> {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.pool, &other.pool) && self.item.eq(&other.item)
    }
}

impl<Type, Description: BufferDescription> Debug for PoolEntry<Type, Description>
where
    Type: Debug,
{
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PoolEntry").field(&self.item).finish()
    }
}

impl<Type, Description: BufferDescription> Drop for PoolEntry<Type, Description> {
    fn drop(&mut self) {
        if let Some(item) = self.item.take()
            && let Some(pool) = self.pool.upgrade()
        {
            pool.lock()
                .expect("Should not be able to lock recursively")
                .put(item, self.description.clone());
        }
    }
}

impl<Type, Description: BufferDescription> Deref for PoolEntry<Type, Description> {
    type Target = Type;

    fn deref(&self) -> &Self::Target {
        self.item.as_ref().expect("Item should exist until dropped")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::BufferDimensions;

    // Use the allocation size in place of a GPU buffer, but take and return real pool entries.
    type ReadbackPool = BufferPool<u64, BufferDimensions>;
    const ROW: u64 = 1024 * 4;

    fn pool(max_bytes: u64) -> ReadbackPool {
        BufferPool::with_byte_limit(max_bytes, Box::new(|_, _| unreachable!()))
    }

    fn readback(pool: &ReadbackPool, height: usize) -> PoolEntry<u64, BufferDimensions> {
        let dimensions = BufferDimensions::new(1024, height, wgpu::TextureFormat::Rgba8Unorm);
        pool.take_with(dimensions, BufferDimensions::size)
    }

    fn idle_bytes(pool: &ReadbackPool) -> u64 {
        let inner = pool.lock();
        let bytes = inner.available.iter().map(|(size, _)| *size).sum::<u64>();
        assert_eq!(inner.available_bytes, bytes);
        bytes
    }

    #[test]
    fn growing_readbacks_keep_only_the_newest_that_fit() {
        let unlimited = pool(u64::MAX);
        let limited = pool(MAX_IDLE_READBACK_BYTES);
        for height in 1024..=1055 {
            drop(readback(&unlimited, height));
            drop(readback(&limited, height));
            assert!(idle_bytes(&limited) <= MAX_IDLE_READBACK_BYTES);
        }
        assert_eq!(idle_bytes(&unlimited), ROW * (1024..=1055).sum::<u64>());
        assert_eq!(idle_bytes(&limited), ROW * (1053 + 1054 + 1055));
    }

    #[test]
    fn row_padding_counts_towards_the_limit() {
        let pool = pool(1024);
        // 780 bytes of pixels, but three 512-byte rows in the readback buffer.
        let dimensions = BufferDimensions::new(65, 3, wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(dimensions.size(), 3 * 512);
        drop(pool.take_with(dimensions, BufferDimensions::size));
        assert_eq!(idle_bytes(&pool), 0);
    }

    #[test]
    fn oversized_readbacks_dont_displace_smaller_buffers() {
        let pool = pool(MAX_IDLE_READBACK_BYTES);
        drop(readback(&pool, 1));
        let oversized = readback(&pool, 4097);
        assert!(*oversized > MAX_IDLE_READBACK_BYTES);
        drop(oversized);
        assert_eq!(idle_bytes(&pool), ROW);
        drop(readback(&pool, 4096));
        assert_eq!(idle_bytes(&pool), MAX_IDLE_READBACK_BYTES);
    }

    #[test]
    fn clearing_keeps_outstanding_buffers_and_their_allocation_sizes() {
        let pool = Arc::new(pool(MAX_IDLE_READBACK_BYTES));
        let deferred = pool.clone();
        drop(readback(&pool, 4));
        drop(readback(&pool, 8));
        assert!(pool.remove_unused());
        let in_use = readback(&pool, 2);
        assert_eq!(idle_bytes(&pool), 8 * ROW);
        pool.clear();
        assert_eq!(idle_bytes(&deferred), 0);
        assert!(pool.remove_unused());
        assert_eq!(*in_use, 4 * ROW);
        drop(in_use);
        assert_eq!(idle_bytes(&pool), 4 * ROW);
        assert_eq!(*readback(&deferred, 3), 4 * ROW);
    }

    #[test]
    fn readbacks_expire_after_a_full_unused_period() {
        let mut textures = TexturePool::new();
        let pool = pool(ROW);
        drop(readback(&pool, 1));
        for _ in 0..2 * FRAMES_TO_KEEP {
            assert_eq!(idle_bytes(&pool), ROW);
            if textures.end_frame() {
                pool.remove_unused();
            }
        }
        assert_eq!(idle_bytes(&pool), 0);
    }

    #[test]
    fn eviction_and_best_fit_preserve_recently_used_buffers() {
        let pool = pool(14 * ROW);
        for height in [1, 2, 4] {
            drop(readback(&pool, height));
        }
        assert!(pool.remove_unused());
        // The budget evicts the first entry. Taking the best fit out of the remaining old
        // entries must not move the newest one (8 rows) into the unused prefix.
        drop(readback(&pool, 8));
        assert_eq!(*readback(&pool, 1), 2 * ROW);
        assert_eq!(idle_bytes(&pool), 14 * ROW);
        assert!(pool.remove_unused());
        assert_eq!(idle_bytes(&pool), 10 * ROW);
        assert!(!pool.remove_unused());
        assert_eq!(idle_bytes(&pool), 0);
    }
}
