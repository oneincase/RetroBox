//! 封面缩略图与首页背景高斯模糊的后台解码与进程内 LRU 缓存。

use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
    path::Path,
    sync::{Mutex, OnceLock},
};

/// 列表/最近游玩行数据（后台线程解码产物，`SharedPixelBuffer` 可跨线程传递）。
pub(crate) struct GameRowData {
    pub(crate) game_id: String,
    pub(crate) lan_supported: bool,
    pub(crate) title: String,
    pub(crate) platform: String,
    pub(crate) rgb: [u8; 3],
    pub(crate) buffer: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    pub(crate) backdrop: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    pub(crate) favorite: bool,
    pub(crate) last_played_at: i32,
    pub(crate) save_count: i32,
    pub(crate) has_auto: bool,
    pub(crate) bios_missing: bool,
    pub(crate) core_missing: bool,
}

/// 轻量通用定界 LRU 缓存（同时约束条目数与字节总量，O(1) 哈希查找 + 尾部提升）。
#[derive(Debug)]
pub(crate) struct BoundedLru<K, V> {
    cap: usize,
    max_bytes: usize,
    total_bytes: usize,
    map: HashMap<K, (V, usize)>,
    order: VecDeque<K>,
}

impl<K: Eq + Hash + Clone, V: Clone> BoundedLru<K, V> {
    pub(crate) fn new(cap: usize, max_bytes: usize) -> Self {
        Self {
            cap: cap.max(1),
            max_bytes: max_bytes.max(1),
            total_bytes: 0,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        let val = self.map.get(key)?.0.clone();
        self.touch_back(key);
        Some(val)
    }

    pub(crate) fn insert_with_bytes(&mut self, key: K, val: V, bytes: usize) {
        if let Some(old) = self.map.get_mut(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.1).saturating_add(bytes);
            *old = (val, bytes);
            self.touch_back(&key);
            self.evict_excess();
            return;
        }
        self.order.push_back(key.clone());
        self.map.insert(key, (val, bytes));
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.evict_excess();
    }

    pub(crate) fn trim_to(&mut self, max_items: usize, max_bytes: usize) {
        while self.order.len() > max_items || self.total_bytes > max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, b)) = self.map.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(b);
            }
        }
    }

    fn evict_excess(&mut self) {
        let cap = self.cap;
        let max_bytes = self.max_bytes;
        self.trim_to(cap, max_bytes);
    }

    pub(crate) fn remove_if(&mut self, mut pred: impl FnMut(&K) -> bool) {
        let map = &mut self.map;
        let total = &mut self.total_bytes;
        self.order.retain(|k| {
            let rm = pred(k);
            if rm {
                if let Some((_, b)) = map.remove(k) {
                    *total = total.saturating_sub(b);
                }
            }
            !rm
        });
    }

    fn touch_back(&mut self, key: &K) {
        if self.order.back() == Some(key) {
            return;
        }
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }
}

/// 封面解码缓存上限：按条目与 64 MiB 字节预算共同约束。
const COVER_CACHE_LIMIT: usize = 320;
const COVER_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
const GAMEPLAY_COVER_LIMIT: usize = 48;
const GAMEPLAY_COVER_BYTES: usize = 16 * 1024 * 1024;
static COVER_BUFFER_CACHE: OnceLock<
    Mutex<BoundedLru<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
> = OnceLock::new();

fn cover_cache(
) -> &'static Mutex<BoundedLru<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>> {
    COVER_BUFFER_CACHE
        .get_or_init(|| Mutex::new(BoundedLru::new(COVER_CACHE_LIMIT, COVER_CACHE_MAX_BYTES)))
}

/// backdrop 模糊缓冲缓存：按 `(封面路径, 修改时间戳)` 缓存并按 LRU 淘汰（最多 64 条 / 16 MiB）。
const BACKDROP_CACHE_LIMIT: usize = 64;
const BACKDROP_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
static BACKDROP_CACHE: OnceLock<
    Mutex<BoundedLru<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
> = OnceLock::new();

fn backdrop_cache(
) -> &'static Mutex<BoundedLru<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>> {
    BACKDROP_CACHE
        .get_or_init(|| Mutex::new(BoundedLru::new(BACKDROP_CACHE_LIMIT, BACKDROP_CACHE_MAX_BYTES)))
}

/// 游戏启动时收紧桌面封面缓存字节预算，保留近期条目而不重复占满游戏态内存。
pub(crate) fn trim_for_gameplay() {
    cover_cache()
        .lock()
        .unwrap()
        .trim_to(GAMEPLAY_COVER_LIMIT, GAMEPLAY_COVER_BYTES);
    backdrop_cache()
        .lock()
        .unwrap()
        .trim_to(16, BACKDROP_CACHE_MAX_BYTES / 4);
}

pub(crate) fn clear_cover_cache() {
    cover_cache().lock().unwrap().remove_if(|_| true);
    backdrop_cache().lock().unwrap().remove_if(|_| true);
}

pub(crate) fn invalidate_cover_cache(path: &Path) {
    let key = path.to_string_lossy().into_owned();
    cover_cache().lock().unwrap().remove_if(|k| k == &key);
    backdrop_cache()
        .lock()
        .unwrap()
        .remove_if(|(p, _)| p == &key);
}

fn cover_mtime_secs(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// 只为首页轮播生成低分辨率背景，缩小后再柔化，避免在事件循环处理像素。
#[doc(hidden)]
pub fn backdrop(
    cover: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    let image =
        image::RgbaImage::from_raw(cover.width(), cover.height(), cover.as_bytes().to_vec())
            .unwrap();
    // 裁掉海报四周的印刷白边，背景统一为宽屏比例。
    let width = (image.width() * 92 / 100).max(1);
    let height = (image.height() * 92 / 100).max(1);
    let inner = image::imageops::crop_imm(
        &image,
        (image.width() - width) / 2,
        (image.height() - height) / 2,
        width,
        height,
    );
    let scaled = image::imageops::thumbnail(&inner.to_image(), 320, 192);
    let blurred = image::imageops::blur(&scaled, 1.7);
    slint::SharedPixelBuffer::clone_from_slice(blurred.as_raw(), 320, 192)
}

/// 带 LRU 缓存的 backdrop：key 为 `(cover path, mtime)`（None 时直接生成）。
pub(crate) fn backdrop_cached(
    path: Option<&Path>,
    cover: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    if let Some(path) = path {
        let key = (path.to_string_lossy().into_owned(), cover_mtime_secs(path));
        if let Some(hit) = backdrop_cache().lock().unwrap().get(&key) {
            return hit;
        }
        let result = backdrop(cover);
        let bytes = result.as_bytes().len();
        backdrop_cache()
            .lock()
            .unwrap()
            .insert_with_bytes(key, result.clone(), bytes);
        return result;
    }
    backdrop(cover)
}

/// 仅查询内存缓存中的已解码封面（不触发磁盘 IO；命中即提升为最新使用）。
pub(crate) fn peek_cached_cover_buffer(
    path: Option<&Path>,
) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let key = path?.to_string_lossy().into_owned();
    cover_cache().lock().unwrap().get(&key)
}

/// 解码封面并在后台线程缩放到至多 320×480，带字节预算 LRU 缓存（同路径只解码一次）。
#[doc(hidden)]
pub fn decode_cover_buffer(
    path: Option<&Path>,
) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let path = path?;
    let key = path.to_string_lossy().into_owned();
    if let Some(buffer) = cover_cache().lock().unwrap().get(&key) {
        return Some(buffer);
    }
    let img = image::open(path).ok()?;
    let img = if img.width() > 320 || img.height() > 480 {
        img.resize(320, 480, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let mut buffer =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(rgba.width(), rgba.height());
    buffer.make_mut_bytes().copy_from_slice(rgba.as_raw());
    let bytes = buffer.as_bytes().len();
    cover_cache()
        .lock()
        .unwrap()
        .insert_with_bytes(key, buffer.clone(), bytes);
    Some(buffer)
}

/// 刷新封面缓存并在后台线程解码缩略图与背景模糊图。
pub(crate) fn reload_cover_and_backdrop(
    path: Option<&Path>,
) -> (
    Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
) {
    if let Some(p) = path {
        invalidate_cover_cache(p);
    }
    let pixels = decode_cover_buffer(path);
    let bg = pixels.as_ref().map(|b| backdrop_cached(path, b));
    (pixels, bg)
}

#[cfg(test)]
mod tests {
    use super::BoundedLru;

    #[test]
    fn bounded_lru_evicts_least_recently_used_after_promotion() {
        let mut cache = BoundedLru::new(2, 1024);
        cache.insert_with_bytes("a".to_owned(), 1u8, 1);
        cache.insert_with_bytes("b".to_owned(), 2u8, 1);
        assert_eq!(cache.get(&"a".to_owned()), Some(1));
        cache.insert_with_bytes("c".to_owned(), 3u8, 1);
        assert_eq!(cache.get(&"b".to_owned()), None);
        assert_eq!(cache.get(&"a".to_owned()), Some(1));
        assert_eq!(cache.get(&"c".to_owned()), Some(3));
    }

    #[test]
    fn bounded_lru_remove_if_drops_matching_entries() {
        let mut cache = BoundedLru::new(4, 1024);
        cache.insert_with_bytes(("p1".to_owned(), 10), 1u8, 1);
        cache.insert_with_bytes(("p1".to_owned(), 20), 2u8, 1);
        cache.insert_with_bytes(("p2".to_owned(), 10), 3u8, 1);
        cache.remove_if(|(p, _)| p == "p1");
        assert_eq!(cache.get(&("p1".to_owned(), 10)), None);
        assert_eq!(cache.get(&("p1".to_owned(), 20)), None);
        assert_eq!(cache.get(&("p2".to_owned(), 10)), Some(3));
    }

    #[test]
    fn bounded_lru_enforces_byte_budget_and_trim_to() {
        let mut cache = BoundedLru::new(16, 100);
        cache.insert_with_bytes("k1".to_owned(), 1u8, 45);
        cache.insert_with_bytes("k2".to_owned(), 2u8, 45);
        cache.insert_with_bytes("k3".to_owned(), 3u8, 45);
        assert_eq!(cache.get(&"k1".to_owned()), None);
        assert_eq!(cache.get(&"k2".to_owned()), Some(2));
        assert_eq!(cache.get(&"k3".to_owned()), Some(3));
        cache.trim_to(16, 50);
        assert_eq!(cache.get(&"k2".to_owned()), None);
        assert_eq!(cache.get(&"k3".to_owned()), Some(3));
    }
}
