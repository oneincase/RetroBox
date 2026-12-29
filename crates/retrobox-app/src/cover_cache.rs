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

/// 轻量通用定界 LRU 缓存（无额外外部依赖；O(1) 哈希查找 + 尾部提升）。
#[derive(Debug)]
pub(crate) struct BoundedLru<K, V> {
    cap: usize,
    map: HashMap<K, V>,
    order: VecDeque<K>,
}

impl<K: Eq + Hash + Clone, V: Clone> BoundedLru<K, V> {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        let val = self.map.get(key)?.clone();
        self.touch_back(key);
        Some(val)
    }

    pub(crate) fn insert(&mut self, key: K, val: V) {
        if self.map.contains_key(&key) {
            self.map.insert(key.clone(), val);
            self.touch_back(&key);
            return;
        }
        while self.order.len() >= self.cap {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, val);
    }

    pub(crate) fn remove_if(&mut self, mut pred: impl FnMut(&K) -> bool) {
        self.order.retain(|k| {
            let rm = pred(k);
            if rm {
                self.map.remove(k);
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

/// 封面解码缓存上限：按路径复用已解码缓冲（与 UI 模型共享同一份像素），超出后 LRU 淘汰。
const COVER_CACHE_LIMIT: usize = 320;
static COVER_BUFFER_CACHE: OnceLock<
    Mutex<BoundedLru<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
> = OnceLock::new();

fn cover_cache(
) -> &'static Mutex<BoundedLru<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>> {
    COVER_BUFFER_CACHE.get_or_init(|| Mutex::new(BoundedLru::new(COVER_CACHE_LIMIT)))
}

/// backdrop 模糊缓冲缓存：按 `(封面路径, 修改时间戳)` 缓存并按 LRU 淘汰（最多 64 条）。
const BACKDROP_CACHE_LIMIT: usize = 64;
static BACKDROP_CACHE: OnceLock<
    Mutex<BoundedLru<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
> = OnceLock::new();

fn backdrop_cache(
) -> &'static Mutex<BoundedLru<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>> {
    BACKDROP_CACHE.get_or_init(|| Mutex::new(BoundedLru::new(BACKDROP_CACHE_LIMIT)))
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
        backdrop_cache().lock().unwrap().insert(key, result.clone());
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

/// 解码封面并在后台线程缩放到 320 宽，带全局 LRU 缓存（同路径只解码一次）。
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
    let img = if img.width() > 320 {
        img.resize(320, u32::MAX, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let mut buffer =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(rgba.width(), rgba.height());
    buffer.make_mut_bytes().copy_from_slice(rgba.as_raw());
    cover_cache().lock().unwrap().insert(key, buffer.clone());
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
        let mut cache = BoundedLru::new(2);
        cache.insert("a".to_owned(), 1u8);
        cache.insert("b".to_owned(), 2u8);
        assert_eq!(cache.get(&"a".to_owned()), Some(1));
        cache.insert("c".to_owned(), 3u8);
        assert_eq!(cache.get(&"b".to_owned()), None);
        assert_eq!(cache.get(&"a".to_owned()), Some(1));
        assert_eq!(cache.get(&"c".to_owned()), Some(3));
    }

    #[test]
    fn bounded_lru_remove_if_drops_matching_entries() {
        let mut cache = BoundedLru::new(4);
        cache.insert(("p1".to_owned(), 10), 1u8);
        cache.insert(("p1".to_owned(), 20), 2u8);
        cache.insert(("p2".to_owned(), 10), 3u8);
        cache.remove_if(|(p, _)| p == "p1");
        assert_eq!(cache.get(&("p1".to_owned(), 10)), None);
        assert_eq!(cache.get(&("p1".to_owned(), 20)), None);
        assert_eq!(cache.get(&("p2".to_owned(), 10)), Some(3));
    }
}
