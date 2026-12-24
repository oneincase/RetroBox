//! 封面缩略图与首页背景高斯模糊的后台解码与进程内缓存。

use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{Mutex, OnceLock},
};

/// 列表/最近游玩行数据（后台线程解码产物，`SharedPixelBuffer` 可跨线程传递）。
pub(crate) struct GameRowData {
    pub(crate) game_id: String,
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

/// 封面解码缓存上限：按路径复用已解码缓冲（与 UI 模型共享同一份像素），超出后 FIFO 淘汰。
const COVER_CACHE_LIMIT: usize = 320;
struct BoundedCoverCache {
    map: HashMap<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    order: VecDeque<String>,
}
static COVER_BUFFER_CACHE: OnceLock<Mutex<BoundedCoverCache>> = OnceLock::new();

fn cover_cache() -> &'static Mutex<BoundedCoverCache> {
    COVER_BUFFER_CACHE.get_or_init(|| {
        Mutex::new(BoundedCoverCache {
            map: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

pub(crate) fn invalidate_cover_cache(path: &Path) {
    let key = path.to_string_lossy().into_owned();
    let mut cache = cover_cache().lock().unwrap();
    if cache.map.remove(&key).is_some() {
        cache.order.retain(|k| k != &key);
    }
    backdrop_cache().lock().unwrap().clear();
}

/// backdrop 模糊缓冲缓存：按 (封面路径, 修改时间戳) 缓存并限制上限（最多 64 条）。
const BACKDROP_CACHE_LIMIT: usize = 64;
static BACKDROP_CACHE: OnceLock<
    Mutex<HashMap<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
> = OnceLock::new();

fn backdrop_cache(
) -> &'static Mutex<HashMap<(String, u64), slint::SharedPixelBuffer<slint::Rgba8Pixel>>> {
    BACKDROP_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cover_mtime_secs(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// 只为首页轮播生成低分辨率背景，缩小后再柔化，避免在事件循环处理像素。
pub(crate) fn backdrop(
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

/// 带缓存的 backdrop：key 为 `(cover path, mtime)`（None 时直接生成）。
pub(crate) fn backdrop_cached(
    path: Option<&Path>,
    cover: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    if let Some(path) = path {
        let key = (path.to_string_lossy().into_owned(), cover_mtime_secs(path));
        if let Some(hit) = backdrop_cache().lock().unwrap().get(&key) {
            return hit.clone();
        }
        let result = backdrop(cover);
        let mut cache = backdrop_cache().lock().unwrap();
        if cache.len() >= BACKDROP_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, result.clone());
        return result;
    }
    backdrop(cover)
}

/// 解码封面并在后台线程缩放到 320 宽，带全局缓存（同路径只解码一次）。
pub(crate) fn decode_cover_buffer(
    path: Option<&Path>,
) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let path = path?;
    let key = path.to_string_lossy().into_owned();
    if let Some(buffer) = cover_cache().lock().unwrap().map.get(&key) {
        return Some(buffer.clone());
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
    let mut cache = cover_cache().lock().unwrap();
    if !cache.map.contains_key(&key) {
        while cache.order.len() >= COVER_CACHE_LIMIT {
            if let Some(oldest) = cache.order.pop_front() {
                cache.map.remove(&oldest);
            }
        }
        cache.order.push_back(key.clone());
    }
    cache.map.insert(key, buffer.clone());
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
