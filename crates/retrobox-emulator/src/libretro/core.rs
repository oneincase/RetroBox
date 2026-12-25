//! `LibretroCore` 动态库加载器、ROM 装载、硬件渲染上下文启停与帧执行。

use super::callbacks::{
    apply_pointer_state, audio_sample, audio_sample_batch, callbacks, clear_hw_render,
    clear_session_env_state, hw_render_callback, hw_render_is_gl, hw_render_is_metal,
    hw_render_negotiation, hw_render_requested, hw_shared_context_requested, input_poll,
    input_state, live_av_info, peek_core_error_message, reset_rumble, seed_initial_av_info,
    video_refresh,
};
use super::env::environment;
use super::ffi::{
    retrobox_run_guarded, ApiVersionFn, AudioChunk, AvInfo, ControllerInput, DeinitFn, GameInfo,
    GetAvInfoFn, GetMemoryDataFn, GetMemorySizeFn, GetSystemInfoFn, HwFrame, InitFn, LoadGameFn,
    PixelFormat, PointerInput, RunFn, SerializeFn, SerializeSizeFn, SetAudioBatchFn, SetAudioFn,
    SetControllerPortDeviceFn, SetEnvironmentFn, SetInputPollFn, SetInputStateFn, SetVideoFn,
    SystemAvInfo, SystemInfo, UnloadGameFn, UnserializeFn, VideoFrame, API_VERSION,
    DEVICE_JOYPAD, MAX_CONTROLLER_PORTS, RETRO_HW_CONTEXT_OPENGLES3,
    RETRO_HW_CONTEXT_OPENGL_CORE, RETRO_MEMORY_SAVE_RAM,
};
use super::options::{
    apply_psp_options, internal_resolution_capability, options, seed_core_options,
    set_internal_resolution,
};
use libloading::{Library, Symbol};
use retrobox_domain::platform::{self as platforms, PlatformProfile};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};

/// 把含 .cue 的整盘 zip 解包到临时缓存目录，返回解出的 .cue 路径。
/// 缓存目录：<temp>/retrobox-zip-disc/<文件名>-<大小>/（已存在则复用）。
pub(crate) fn extract_zip_disc(path: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("disc");
    let cache = std::env::temp_dir()
        .join("retrobox-zip-disc")
        .join(format!("{}-{}", stem, meta.len()));
    let mut cue_path: Option<PathBuf> = None;
    if cache.exists() {
        if let Ok(entries) = std::fs::read_dir(&cache) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue")) {
                    cue_path = Some(p);
                    break;
                }
            }
        }
    }
    if let Some(found) = cue_path {
        return Ok(found);
    }
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        // 只取盘映像条目（cue/bin/img/mdf/chd/sub）；忽略嵌套目录（扁平化）。
        let name = entry
            .name()
            .rsplit('/')
            .next()
            .unwrap_or("entry")
            .to_owned();
        let lower = name.to_ascii_lowercase();
        let keep = [".cue", ".bin", ".img", ".mdf", ".chd", ".sub"]
            .iter()
            .any(|ext| lower.ends_with(ext));
        if !keep {
            continue;
        }
        let out_path = cache.join(&name);
        let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        if lower.ends_with(".cue") {
            cue_path = Some(out_path);
        }
    }
    cue_path.ok_or_else(|| "zip 内没有 .cue 光盘描述文件".to_owned())
}

fn wiiu_zip_cache_key(path: &Path, len: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    const SAMPLE: usize = 8192;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ len;
    if let Ok(mut f) = std::fs::File::open(path) {
        let mut buf = [0u8; SAMPLE];
        if let Ok(n) = f.read(&mut buf) {
            for &b in &buf[..n] {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        if len > SAMPLE as u64 && f.seek(SeekFrom::Start(len - SAMPLE as u64)).is_ok() {
            if let Ok(n) = f.read(&mut buf) {
                for &b in &buf[..n] {
                    h ^= u64::from(b);
                    h = h.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
    }
    format!("wiiu-{h:016x}-{len}")
}

fn dir_size_and_mtime(dir: &Path, ready_marker: Option<&str>) -> (u64, std::time::SystemTime) {
    let mut total = 0u64;
    let mut newest = std::time::UNIX_EPOCH;
    if let Some(marker) = ready_marker {
        if let Ok(m) = std::fs::metadata(dir.join(marker)) {
            if let Ok(t) = m.modified() {
                newest = newest.max(t);
            }
        }
    }
    if let Ok(m) = std::fs::metadata(dir) {
        if let Ok(t) = m.modified() {
            newest = newest.max(t);
        }
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let p = entry.path();
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                if let Ok(m) = entry.metadata() {
                    total = total.saturating_add(m.len());
                    if let Ok(t) = m.modified() {
                        newest = newest.max(t);
                    }
                }
            }
        }
    }
    (total, newest)
}

fn available_disk_bytes(path: &Path) -> Option<u64> {
    let probe = if path.exists() {
        path
    } else {
        path.parent().filter(|p| p.exists())?
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c_path = CString::new(probe.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c_path.as_ptr(), &mut st) } == 0 {
            let bavail = u64::from(st.f_bavail);
            let frsize = st.f_frsize as u64;
            return bavail.checked_mul(frsize);
        }
        None
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut wide: Vec<u16> = probe.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut free_avail = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free_avail)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = probe;
        None
    }
}

fn prepare_wiiu_cache_space(
    base_dir: &Path,
    keep_cache: &Path,
    needed_bytes: u64,
) -> Result<(), String> {
    const WIIU_CACHE_BUDGET_BYTES: u64 = 14 * 1024 * 1024 * 1024;
    const TEMP_HEADROOM_BYTES: u64 = 2 * 1024 * 1024 * 1024;
    const DISC_CACHE_SOFT_CAP: u64 = 2 * 1024 * 1024 * 1024;

    if let Ok(entries) = std::fs::read_dir(base_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(".staging-"))
            {
                let _ = std::fs::remove_dir_all(p);
            }
        }
    }

    let disc_dir = std::env::temp_dir().join("retrobox-zip-disc");
    let mut disc_entries: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut disc_total = 0u64;
    if let Ok(entries) = std::fs::read_dir(&disc_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let (sz, mtime) = dir_size_and_mtime(&p, None);
                disc_total = disc_total.saturating_add(sz);
                disc_entries.push((p, sz, mtime));
            }
        }
    }
    disc_entries.sort_by_key(|(_, _, t)| *t);

    let mut wiiu_entries: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut wiiu_total = 0u64;
    if let Ok(entries) = std::fs::read_dir(base_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() && p != keep_cache {
                let (sz, mtime) = dir_size_and_mtime(&p, Some(".retrobox-wiiu-ready"));
                wiiu_total = wiiu_total.saturating_add(sz);
                wiiu_entries.push((p, sz, mtime));
            }
        }
    }
    wiiu_entries.sort_by_key(|(_, _, t)| *t);

    let need_with_headroom = needed_bytes.saturating_add(TEMP_HEADROOM_BYTES);
    for (p, sz, _) in disc_entries {
        let low_disk = available_disk_bytes(base_dir).is_some_and(|a| a < need_with_headroom);
        if !low_disk && disc_total <= DISC_CACHE_SOFT_CAP {
            break;
        }
        if std::fs::remove_dir_all(&p).is_ok() {
            disc_total = disc_total.saturating_sub(sz);
        }
    }

    for (p, sz, _) in wiiu_entries {
        let low_disk = available_disk_bytes(base_dir).is_some_and(|a| a < need_with_headroom);
        if !low_disk && wiiu_total.saturating_add(needed_bytes) <= WIIU_CACHE_BUDGET_BYTES {
            break;
        }
        if std::fs::remove_dir_all(&p).is_ok() {
            wiiu_total = wiiu_total.saturating_sub(sz);
        }
    }

    if let Some(avail) = available_disk_bytes(base_dir) {
        if avail < needed_bytes {
            let gib = (1024.0 * 1024.0 * 1024.0) as f64;
            return Err(format!(
                "临时目录可用空间不足（需要 {:.1} GB，当前仅余 {:.1} GB），请清理系统盘空间或手动解压游戏目录后重试",
                needed_bytes as f64 / gib,
                avail as f64 / gib
            ));
        }
    }
    Ok(())
}

fn safe_relative_zip_path(rel: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\\') || seg.contains('\0') || seg.ends_with(':') {
            return None;
        }
        out.push(seg);
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn format_wiiu_extract_io_error(err: &std::io::Error) -> String {
    let out_of_space = err.kind() == std::io::ErrorKind::StorageFull
        || err.raw_os_error() == Some(28) // POSIX ENOSPC
        || err.raw_os_error() == Some(112); // Windows ERROR_DISK_FULL
    if out_of_space {
        "解压 Wii U 压缩包失败（磁盘空间不足），请先手动解压到游戏目录或清理临时空间后重试"
            .to_owned()
    } else {
        format!("解压 Wii U 压缩包失败：{err}")
    }
}

/// 将内含 Wii U 游戏（WUP/NUS `title.tmd`+`.app`/`.h3`、Loadiine `code/*.rpx`+`content/`+`meta/`
/// 或 `.wua`/`.wud`/`.wux`）的 `.zip`（支持 ZIP64 大包）流式解包至可复用缓存目录，返回启动目标路径。
///
/// 采用内容头尾指纹键（避免仅重命名压缩包触发重复解包）、LRU 预算淘汰与解包前可用空间检查。
pub(crate) fn extract_zip_wiiu(path: &Path) -> Result<PathBuf, String> {
    use std::collections::{HashMap, HashSet};
    use std::time::UNIX_EPOCH;

    const READY_MARKER: &str = ".retrobox-wiiu-ready";
    let meta = std::fs::metadata(path).map_err(|e| format_wiiu_extract_io_error(&e))?;
    let base_dir = std::env::temp_dir().join("retrobox-zip-wiiu");
    let cache_key = wiiu_zip_cache_key(path, meta.len());
    let cache = base_dir.join(&cache_key);

    let read_ready_target = |dir: &Path| -> Option<PathBuf> {
        let marker_path = dir.join(READY_MARKER);
        let rel = std::fs::read_to_string(&marker_path).ok()?;
        let safe = safe_relative_zip_path(rel.trim())?;
        let candidate = dir.join(safe);
        if candidate.is_file() {
            // 刷新完成标记写入时间以维持 LRU 顺序
            let _ = std::fs::write(&marker_path, rel.as_bytes());
            Some(candidate)
        } else {
            None
        }
    };

    if let Some(target) = read_ready_target(&cache) {
        return Ok(target);
    }

    let file = std::fs::File::open(path).map_err(|e| format_wiiu_extract_io_error(&e))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("无法打开 Wii U 压缩包：{e}"))?;

    struct ZipItem {
        idx: usize,
        size: u64,
        norm: String,
        lower: String,
    }

    let mut items: Vec<ZipItem> = Vec::new();
    let mut single_image: Option<(usize, String, u64)> = None;
    let mut nus_tmd_dirs: HashMap<String, usize> = HashMap::new();
    let mut nus_payload_dirs: HashSet<String> = HashSet::new();
    let mut loadiine_rpx_roots: HashMap<String, Vec<(String, usize)>> = HashMap::new();
    let mut loadiine_aux_roots: HashSet<String> = HashSet::new();

    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|e| format!("读取 Wii U 压缩包索引失败：{e}"))?;
        if entry.is_dir() {
            continue;
        }
        let size = entry.size();
        let norm = entry
            .name()
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_owned();
        if norm.is_empty()
            || norm.starts_with('/')
            || norm.split('/').any(|s| s == ".." || s == "__MACOSX")
        {
            continue;
        }
        let lower = norm.to_ascii_lowercase();
        let (parent, file_part) = match lower.rsplit_once('/') {
            Some((p, f)) => (p, f),
            None => ("", lower.as_str()),
        };

        if single_image.is_none()
            && [".wua", ".wud", ".wux"]
                .iter()
                .any(|ext| file_part.ends_with(ext))
        {
            let orig_name = norm.rsplit('/').next().unwrap_or(&norm).to_owned();
            single_image = Some((idx, orig_name, size));
        }
        if file_part == "title.tmd" {
            nus_tmd_dirs.entry(parent.to_owned()).or_insert(idx);
        } else if file_part == "title.tik" || file_part.ends_with(".app") {
            nus_payload_dirs.insert(parent.to_owned());
        }
        if file_part.ends_with(".rpx") {
            if let Some((root, dir_name)) = parent.rsplit_once('/') {
                if dir_name == "code" {
                    loadiine_rpx_roots
                        .entry(root.to_owned())
                        .or_default()
                        .push((norm.clone(), idx));
                }
            } else if parent == "code" {
                loadiine_rpx_roots
                    .entry(String::new())
                    .or_default()
                    .push((norm.clone(), idx));
            }
        } else if file_part == "meta.xml" {
            if let Some((root, dir_name)) = parent.rsplit_once('/') {
                if dir_name == "meta" {
                    loadiine_aux_roots.insert(root.to_owned());
                }
            } else if parent == "meta" {
                loadiine_aux_roots.insert(String::new());
            }
        }
        if let Some((root, _)) = lower.split_once("/content/") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if lower.starts_with("content/") {
            loadiine_aux_roots.insert(String::new());
        }

        items.push(ZipItem {
            idx,
            size,
            norm,
            lower,
        });
    }

    // 选择解压清单（优先级：单文件 .wua/.wud/.wux -> Loadiine 目录 -> WUP/NUS 目录）
    let mut plan: Vec<(usize, PathBuf)> = Vec::new();
    let mut needed_bytes: u64 = 0;
    let launch_rel: String;

    if let Some((img_idx, img_name, size)) = single_image {
        let rel = safe_relative_zip_path(&img_name)
            .ok_or_else(|| "Wii U 压缩包内镜像文件名非法".to_owned())?;
        launch_rel = rel.to_string_lossy().replace('\\', "/");
        needed_bytes = needed_bytes.saturating_add(size);
        plan.push((img_idx, rel));
    } else if let Some((root, mut rpxs)) = loadiine_rpx_roots
        .into_iter()
        .filter(|(r, _)| loadiine_aux_roots.contains(r))
        .min_by(|a, b| a.0.cmp(&b.0))
    {
        rpxs.sort_by(|a, b| a.0.cmp(&b.0));
        let prefix = if root.is_empty() {
            String::new()
        } else {
            format!("{root}/")
        };
        let first_rpx = &rpxs[0].0;
        let target_rel_str = first_rpx
            .get(prefix.len()..)
            .unwrap_or(first_rpx)
            .to_owned();
        let target_rel = safe_relative_zip_path(&target_rel_str)
            .ok_or_else(|| "Wii U Loadiine 压缩包路径非法".to_owned())?;
        launch_rel = target_rel.to_string_lossy().replace('\\', "/");

        for item in &items {
            if !item.lower.starts_with(&prefix) {
                continue;
            }
            let rel_lower = &item.lower[prefix.len()..];
            if !(rel_lower.starts_with("code/")
                || rel_lower.starts_with("content/")
                || rel_lower.starts_with("meta/"))
            {
                continue;
            }
            let Some(rel_orig) = item.norm.get(prefix.len()..) else {
                continue;
            };
            if let Some(safe) = safe_relative_zip_path(rel_orig) {
                needed_bytes = needed_bytes.saturating_add(item.size);
                plan.push((item.idx, safe));
            }
        }
    } else if let Some(nus_dir) = nus_tmd_dirs
        .keys()
        .filter(|d| nus_payload_dirs.contains(*d))
        .min()
        .cloned()
    {
        launch_rel = "title.tmd".to_owned();
        for item in &items {
            let (parent, file_lower) = match item.lower.rsplit_once('/') {
                Some((p, f)) => (p, f),
                None => ("", item.lower.as_str()),
            };
            if parent != nus_dir {
                continue;
            }
            let is_nus_file = file_lower == "title.tmd"
                || file_lower == "title.tik"
                || file_lower == "title.cert"
                || file_lower.ends_with(".app")
                || file_lower.ends_with(".h3");
            if !is_nus_file {
                continue;
            }
            // Cemu FSTVolume 按小写 `title.tmd` / `title.tik` / `<hex>.app` 查文件，统一小写避免大小写敏感文件系统失效
            if let Some(safe) = safe_relative_zip_path(file_lower) {
                needed_bytes = needed_bytes.saturating_add(item.size);
                plan.push((item.idx, safe));
            }
        }
    } else {
        return Err(
            "zip 内未发现可启动的 Wii U 游戏（支持 WUP/NUS title.tmd+app、Loadiine code/*.rpx 或 .wua/.wud/.wux）"
                .to_owned(),
        );
    }

    if plan.is_empty() {
        return Err("Wii U 压缩包缺少有效游戏文件".to_owned());
    }

    std::fs::create_dir_all(&base_dir).map_err(|e| format_wiiu_extract_io_error(&e))?;
    prepare_wiiu_cache_space(&base_dir, &cache, needed_bytes)?;
    let staging = base_dir.join(format!(
        ".staging-{cache_key}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&staging).map_err(|e| format_wiiu_extract_io_error(&e))?;

    let extract_res: Result<(), String> = (|| {
        for (idx, rel) in &plan {
            let mut entry = archive
                .by_index(*idx)
                .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
            let out_path = staging.join(rel);
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format_wiiu_extract_io_error(&e))?;
            }
            let mut out =
                std::fs::File::create(&out_path).map_err(|e| format_wiiu_extract_io_error(&e))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format_wiiu_extract_io_error(&e))?;
        }
        std::fs::write(staging.join(READY_MARKER), &launch_rel)
            .map_err(|e| format_wiiu_extract_io_error(&e))?;
        Ok(())
    })();

    if let Err(err) = extract_res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }

    if cache.exists() {
        if let Some(existing) = read_ready_target(&cache) {
            let _ = std::fs::remove_dir_all(&staging);
            return Ok(existing);
        }
        let _ = std::fs::remove_dir_all(&cache);
    }
    if let Err(err) = std::fs::rename(&staging, &cache) {
        if let Some(existing) = read_ready_target(&cache) {
            let _ = std::fs::remove_dir_all(&staging);
            return Ok(existing);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format_wiiu_extract_io_error(&err));
    }

    read_ready_target(&cache)
        .ok_or_else(|| "Wii U 压缩包解压完成但未找到可启动入口文件".to_owned())
}

/// 平台无关的 Libretro 动态核心。加载时按平台档案校验扩展名与 ROM，
/// 加载 ROM 后读取 retro_get_system_av_info 供运行循环对齐采样率和帧率。
/// 独立核心子进程帧输出形态（支持零拷贝直写 SHM、IOSurface 与 dupe 复用）。
pub(crate) enum WorkerFrame {
    Empty,
    DirectShm {
        width: u32,
        height: u32,
        rotation: u32,
    },
    Duped {
        width: u32,
        height: u32,
        rotation: u32,
    },
    IoSurface {
        id: u32,
        width: u32,
        height: u32,
        rotation: u32,
    },
    Rgba {
        pixels: Vec<u8>,
        width: u32,
        height: u32,
        rotation: u32,
    },
}

pub struct LibretroCore {
    _library: Library,
    deinit: DeinitFn,
    unload_game: UnloadGameFn,
    run: RunFn,
    reset: RunFn,
    pub identity: String,
    serialize_size: SerializeSizeFn,
    serialize: SerializeFn,
    unserialize: UnserializeFn,
    load_game: LoadGameFn,
    get_av_info: Option<GetAvInfoFn>,
    rom: Vec<u8>,
    rom_path: CString,
    game_loaded: bool,
    video_settings: (u32, u32),
    profile_id: String,
    initial_options: HashMap<String, CString>,
    validator: platforms::RomValidator,
    need_fullpath: bool,
    av_info: Option<AvInfo>,
    set_controller_port: Option<SetControllerPortDeviceFn>,
    get_memory_data: Option<GetMemoryDataFn>,
    get_memory_size: Option<GetMemorySizeFn>,
    init: InitFn,
    java_started: bool,
}

// 阶段 4：`LibretroCore` 会被移入后台模拟线程（`sim_thread.rs`）。
// 它的内部全是 DLL 句柄 / 函数指针 / 普通数据；libretro 回调本身是进程级
// 全局状态，所以「同一时刻只有一个线程碰它」由所有权保证（移入线程后
// 只能回到 UI 线程时 join 结束），不需要 Sync 的并发访问。
unsafe impl Send for LibretroCore {}

unsafe fn open_and_probe(
    path: &Path,
    profile: &PlatformProfile,
) -> Result<(Library, SystemInfo, String), String> {
    let library = Library::new(path).map_err(|e| e.to_string())?;
    let api: Symbol<ApiVersionFn> = library
        .get(b"retro_api_version\0")
        .map_err(|e| e.to_string())?;
    if api() != API_VERSION {
        return Err("unsupported Libretro API version".into());
    }
    let get_info: Symbol<GetSystemInfoFn> = library
        .get(b"retro_get_system_info\0")
        .map_err(|e| e.to_string())?;
    let mut info = SystemInfo {
        library_name: std::ptr::null(),
        library_version: std::ptr::null(),
        valid_extensions: std::ptr::null(),
        need_fullpath: false,
        block_extract: false,
        api_version: 0,
    };
    get_info(&mut info);
    let extensions = if info.valid_extensions.is_null() {
        String::new()
    } else {
        CStr::from_ptr(info.valid_extensions)
            .to_string_lossy()
            .to_string()
    };
    let overlaps = extensions
        .split('|')
        .any(|extension| profile.extensions.contains(&extension));
    if !overlaps {
        return Err(format!(
            "core does not advertise {} support: {extensions}",
            profile.id
        ));
    }
    let identity = if info.library_name.is_null() || info.library_version.is_null() {
        format!("libretro-{}", profile.id)
    } else {
        format!(
            "{}@{}",
            CStr::from_ptr(info.library_name).to_string_lossy(),
            CStr::from_ptr(info.library_version).to_string_lossy()
        )
    };
    Ok((library, info, identity))
}

impl LibretroCore {
    /// 仅探测动态库能否由 OS 加载器打开、导出 Libretro ABI v1 且声明支持该平台扩展名，
    /// 不调用 `retro_init()`，适用于无头 CI 对全 28 平台（26 核心）做依赖与签名验收。
    pub fn probe_abi(path: impl AsRef<Path>, profile: &PlatformProfile) -> Result<String, String> {
        let (_library, _info, identity) = unsafe { open_and_probe(path.as_ref(), profile)? };
        Ok(identity)
    }

    /// 加载核心并校验它声明支持该平台的扩展名。
    pub unsafe fn load(path: impl AsRef<Path>, profile: &PlatformProfile) -> Result<Self, String> {
        let (library, info, identity) = open_and_probe(path.as_ref(), profile)?;
        let reset: RunFn = *library.get(b"retro_reset\0").map_err(|e| e.to_string())?;
        let set_environment: SetEnvironmentFn = *library
            .get(b"retro_set_environment\0")
            .map_err(|e| e.to_string())?;
        let set_video: SetVideoFn = *library
            .get(b"retro_set_video_refresh\0")
            .map_err(|e| e.to_string())?;
        let set_audio: SetAudioFn = *library
            .get(b"retro_set_audio_sample\0")
            .map_err(|e| e.to_string())?;
        let set_audio_batch: SetAudioBatchFn = *library
            .get(b"retro_set_audio_sample_batch\0")
            .map_err(|e| e.to_string())?;
        let set_poll: SetInputPollFn = *library
            .get(b"retro_set_input_poll\0")
            .map_err(|e| e.to_string())?;
        let set_state: SetInputStateFn = *library
            .get(b"retro_set_input_state\0")
            .map_err(|e| e.to_string())?;
        let init: InitFn = *library.get(b"retro_init\0").map_err(|e| e.to_string())?;
        let deinit: DeinitFn = *library.get(b"retro_deinit\0").map_err(|e| e.to_string())?;
        let unload_game: UnloadGameFn = *library
            .get(b"retro_unload_game\0")
            .map_err(|e| e.to_string())?;
        let run: RunFn = *library.get(b"retro_run\0").map_err(|e| e.to_string())?;
        let serialize_size: SerializeSizeFn = *library
            .get(b"retro_serialize_size\0")
            .map_err(|e| e.to_string())?;
        let serialize: SerializeFn = *library
            .get(b"retro_serialize\0")
            .map_err(|e| e.to_string())?;
        let unserialize: UnserializeFn = *library
            .get(b"retro_unserialize\0")
            .map_err(|e| e.to_string())?;
        let load_game: LoadGameFn = *library
            .get(b"retro_load_game\0")
            .map_err(|e| e.to_string())?;
        let get_av_info: Option<GetAvInfoFn> = library
            .get(b"retro_get_system_av_info\0")
            .ok()
            .map(|symbol| *symbol);
        // 可选符号：部分移植核心（PCSX2 libretro 等）依赖前端显式声明
        // 控制器类型，缺失符号时按核心默认处理
        let set_controller_port: Option<SetControllerPortDeviceFn> = library
            .get(b"retro_set_controller_port_device\0")
            .ok()
            .map(|symbol| *symbol);
        let get_memory_data: Option<GetMemoryDataFn> = library
            .get(b"retro_get_memory_data\0")
            .ok()
            .map(|symbol| *symbol);
        let get_memory_size: Option<GetMemorySizeFn> = library
            .get(b"retro_get_memory_size\0")
            .ok()
            .map(|symbol| *symbol);
        // 先种入平台预置选项，再注册环境回调——核心会在 retro_set_environment
        // 期间注册选项默认值（不覆盖已有预置键），随后 init 生效
        clear_session_env_state();
        *super::context::session().current_profile.lock().unwrap() = profile.id.to_owned();
        seed_core_options(profile);
        set_environment(environment);
        set_video(video_refresh);
        set_audio(audio_sample);
        set_audio_batch(audio_sample_batch);
        set_poll(input_poll);
        set_state(input_state);
        init();
        let fallback_extension = profile.extensions.first().copied().unwrap_or("rom");
        Ok(Self {
            _library: library,
            deinit,
            unload_game,
            run,
            reset,
            identity,
            serialize_size,
            serialize,
            unserialize,
            load_game,
            get_av_info,
            set_controller_port,
            get_memory_data,
            get_memory_size,
            init,
            java_started: false,
            rom: Vec::new(),
            rom_path: CString::new(format!("legal-rom.{fallback_extension}")).unwrap(),
            game_loaded: false,
            profile_id: profile.id.to_owned(),
            initial_options: options().lock().unwrap().clone(),
            video_settings: (
                *super::context::session().pixel_format.lock().unwrap(),
                *super::context::session().rotation.lock().unwrap(),
            ),
            validator: profile.validator,
            need_fullpath: info.need_fullpath,
            av_info: None,
        })
    }

    /// 读取平台档案校验 ROM 后交给核心。校验失败的文件不会被送入核心。
    /// 超过 LAZY_ROM_LIMIT 的大镜像不整读，交给 need_fullpath 核心按路径访问。
    pub unsafe fn load_rom(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        let display = if self.profile_id == "wiiu" {
            retrobox_video::graphics::platform_default("wiiu")
        } else {
            Default::default()
        };
        self.load_rom_with_display(path, display)
    }

    pub(crate) unsafe fn load_rom_with_display(
        &mut self,
        path: impl AsRef<Path>,
        display: retrobox_video::graphics::Options,
    ) -> Result<(), String> {
        let path = path.as_ref();
        let extracted = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            if self.profile_id == "wiiu" {
                Some(extract_zip_wiiu(path)?)
            } else {
                extract_zip_disc(path).ok()
            }
        } else {
            None
        };
        let path = extracted.as_deref().unwrap_or(path);
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let bytes = if size > platforms::LAZY_ROM_LIMIT {
            Vec::new()
        } else {
            std::fs::read(path).map_err(|e| e.to_string())?
        };
        self.load_with_display(path, bytes, display)
    }

    pub unsafe fn load_prepared(
        &mut self,
        path: impl AsRef<Path>,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let display = if self.profile_id == "wiiu" {
            retrobox_video::graphics::platform_default("wiiu")
        } else {
            Default::default()
        };
        self.load_with_display(path, bytes, display)
    }

    pub unsafe fn load_prepared_with_display(
        &mut self,
        path: impl AsRef<Path>,
        bytes: Vec<u8>,
        display: retrobox_video::graphics::Options,
    ) -> Result<(), String> {
        self.load_with_display(path, bytes, display)
    }

    pub(crate) unsafe fn load_with_display(
        &mut self,
        path: impl AsRef<Path>,
        bytes: Vec<u8>,
        display: retrobox_video::graphics::Options,
    ) -> Result<(), String> {
        if self.game_loaded {
            self.unload_rom();
        }
        super::context::session()
            .core_lost
            .store(false, std::sync::atomic::Ordering::Relaxed);
        clear_session_env_state();
        // FreeJ2ME 换游戏时 deinit → init 重建 java 进程与管道。
        if self.profile_id == "java" && self.java_started {
            (self.deinit)();
            (self.init)();
            self.java_started = false;
        }
        if self.profile_id == "java" {
            self.java_started = true;
        }
        let mut current = super::context::session().current_profile.lock().unwrap();
        if *current != self.profile_id {
            *current = self.profile_id.clone();
            seed_core_options(platforms::profile_for(&self.profile_id).unwrap());
            let mut map = options().lock().unwrap();
            for (key, value) in &self.initial_options {
                map.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        drop(current);
        if self.profile_id == "psp" {
            let mut map = options().lock().unwrap();
            apply_psp_options(&mut map, display);
            super::context::session()
                .core_options_dirty
                .store(false, std::sync::atomic::Ordering::Release);
        } else if internal_resolution_capability(&self.profile_id).is_some() {
            // Vita3K 与 Cemu 等核心在 retro_load_game / av_info 阶段读取内部分辨率；装卡前预写入。
            let _ = set_internal_resolution(&self.profile_id, display.internal);
            super::context::session()
                .core_options_dirty
                .store(false, std::sync::atomic::Ordering::Release);
        }
        self.activate_video();
        if self.need_fullpath {
            let lazy_head = bytes.is_empty();
            let head = if lazy_head {
                use std::io::Read;
                let file = std::fs::File::open(path.as_ref()).map_err(|e| e.to_string())?;
                let mut head = Vec::new();
                file.take(platforms::ROM_HEAD_BYTES)
                    .read_to_end(&mut head)
                    .map_err(|e| e.to_string())?;
                head
            } else {
                bytes
            };
            let is_zip = path
                .as_ref()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
            let valid = if lazy_head {
                platforms::profile_for(&self.profile_id).is_some_and(|profile| {
                    platforms::valid_lazy_rom_path(profile, path.as_ref(), &head)
                })
            } else {
                (self.validator)(&head)
            };
            if !is_zip && !valid {
                return Err("invalid ROM header".into());
            }
            self.rom = Vec::new();
        } else {
            if bytes.is_empty() {
                return Err("该核心需要整读 ROM，文件可能超过懒读上限或为空".into());
            }
            self.rom = bytes;
            if !(self.validator)(&self.rom) {
                return Err("invalid ROM header".into());
            }
        }
        self.rom_path = CString::new(path.as_ref().to_string_lossy().as_bytes())
            .map_err(|_| "ROM path contains NUL".to_owned())?;
        let game = GameInfo {
            path: self.rom_path.as_ptr(),
            data: if self.need_fullpath {
                std::ptr::null()
            } else {
                self.rom.as_ptr().cast()
            },
            size: if self.need_fullpath {
                0
            } else {
                self.rom.len()
            },
            meta: std::ptr::null(),
        };
        if !(self.load_game)(&game) {
            let err = if let Some(msg) = peek_core_error_message() {
                msg
            } else if let Some(reason) = super::render_fit::last_backend_diagnostic() {
                reason
            } else if self.profile_id == "3ds"
                && super::render_fit::HostOs::current().is_apple()
                && super::render_fit::REJECT_GL_HW_RENDER
                    .load(std::sync::atomic::Ordering::Relaxed)
            {
                "3DS Vulkan 初始化失败：核心未接受 Vulkan 后端（需要补丁版 citra_libretro，支持 citra_graphics_api 选项）".into()
            } else {
                "Libretro core rejected the ROM".into()
            };
            clear_session_env_state();
            return Err(err);
        }
        self.game_loaded = true;
        if let Err(error) = unsafe { self.start_hw_render() } {
            unsafe { (self.unload_game)() };
            self.game_loaded = false;
            clear_session_env_state();
            return Err(error);
        }
        self.video_settings = (
            *super::context::session().pixel_format.lock().unwrap(),
            *super::context::session().rotation.lock().unwrap(),
        );
        if let Some(get_av_info) = self.get_av_info {
            let mut info = SystemAvInfo {
                base_width: 0,
                base_height: 0,
                max_width: 0,
                max_height: 0,
                aspect_ratio: 0.0,
                fps: 0.0,
                sample_rate: 0.0,
            };
            get_av_info(&mut info);
            let av = AvInfo {
                base_width: info.base_width,
                base_height: info.base_height,
                aspect_ratio: info.aspect_ratio,
                fps: info.fps,
                sample_rate: info.sample_rate,
            };
            self.av_info = Some(av);
            seed_initial_av_info(av);
        }
        {
            reset_rumble();
            let mut st = callbacks().lock().unwrap();
            st.pointer = None;
            st.mouse_pos = (0, 0);
            st.mouse_delta = (0, 0);
            st.sw_duped = false;
            st.sw_pending = None;
            st.last_sw_meta = None;
            st.last_sw_frame = None;
            st.last_hw_rgba = None;
            st.last_hw_meta = None;
            st.last_hw_iosurface = None;
            st.frame_dims = self
                .av_info
                .map(|a| (a.base_width, a.base_height))
                .unwrap_or((0, 0));
        }
        if let Some(set_controller_port) = self.set_controller_port {
            for port in 0..MAX_CONTROLLER_PORTS as u32 {
                // Wii U 端口 0 为 GamePad (DEVICE_JOYPAD)；端口 1..3 映射为 Wii U Pro 手柄子类。
                let device = if self.profile_id == "wiiu" && port > 0 {
                    (1 << 8) | DEVICE_JOYPAD
                } else {
                    DEVICE_JOYPAD
                };
                set_controller_port(port, device);
            }
        }
        Ok(())
    }

    /// 加载 ROM 后的核心时序与几何信息（含运行期 `SET_GEOMETRY`/`SET_SYSTEM_AV_INFO` 更新）；核心未提供时返回 None。
    pub fn av_info(&self) -> Option<AvInfo> {
        live_av_info().or(self.av_info)
    }

    // Libretro 的回调不携带核心实例，切回驻留核心时还原其显示参数。
    pub fn activate_video(&self) {
        *super::context::session().pixel_format.lock().unwrap() = self.video_settings.0;
        *super::context::session().rotation.lock().unwrap() = self.video_settings.1;
    }

    pub unsafe fn unload_rom(&mut self) {
        reset_rumble();
        if let Ok(mut st) = callbacks().lock() {
            st.audio_samples.clear();
        }
        if self.game_loaded {
            let gl = hw_render_is_gl();
            let _gl_restore = if gl {
                Some(retrobox_video::gl_frontend::begin_teardown_restore_guard())
            } else {
                None
            };
            // Libretro 规范：context_destroy 必须在 retro_unload_game 之前调用
            // （PPSSPP 等核心在 unload_game 内部释放核心态后不再容许二次销毁），
            // 而底层 GL/Vulkan 设备保留到 unload_game 完成后再销毁。
            self.destroy_hw_context();
            (self.unload_game)();
            self.teardown_hw_frontend();
            self.game_loaded = false;
            self.av_info = None;
        }
        clear_session_env_state();
    }

    /// 核心在 retro_load_game 中请求了硬件渲染 context 时，创建前端并调 context_reset。
    pub unsafe fn start_hw_render(&mut self) -> Result<(), String> {
        if !hw_render_requested() {
            return Ok(());
        }
        if hw_render_is_gl() {
            let Some(callback) = hw_render_callback() else {
                return Ok(());
            };
            let (w, h) = self
                .av_info
                .as_ref()
                .map(|info| (info.base_width.max(1), info.base_height.max(1)))
                .unwrap_or((320, 240));
            let core_profile = matches!(
                callback.context_type,
                RETRO_HW_CONTEXT_OPENGL_CORE | RETRO_HW_CONTEXT_OPENGLES3
            );
            let frontend = retrobox_video::gl_frontend::create(
                core_profile,
                callback.depth,
                callback.stencil,
                callback.version_major,
                callback.version_minor,
            )?;
            retrobox_video::gl_frontend::install(frontend);
            if hw_shared_context_requested() {
                if let Err(err) = retrobox_video::gl_frontend::enable_shared_context() {
                    eprintln!("[gl] 创建共享 GL 上下文失败: {err}");
                }
            }
            retrobox_video::gl_frontend::make_current();
            retrobox_video::gl_frontend::request_fbo_size(w, h, callback.depth, callback.stencil);
            eprintln!("[gl] OpenGL hw render context ready (FBO {w}x{h})");
        } else if hw_render_is_metal() {
            retrobox_video::metal_frontend::clear_submitted_frame();
            *super::context::session().metal_interface_ready.lock().unwrap() = true;
            eprintln!("[metal] Headless Metal IOSurface hw render context ready");
        } else {
            let negotiation = hw_render_negotiation();
            *super::context::session().vulkan_interface_ready.lock().unwrap() = true;
            let want_surface = super::context::session()
                .current_profile
                .lock()
                .map(|p| p.as_str() == "gc")
                .unwrap_or(false);
            match retrobox_video::vulkan_frontend::new_with_negotiation(
                0b1111,
                negotiation,
                want_surface,
            ) {
                Ok(()) => {
                    if let Some(name) = retrobox_video::vulkan_frontend::installed_device_name() {
                        eprintln!("[vulkan] GPU Vulkan context ready on {name}");
                    }
                }
                Err(error) => {
                    eprintln!("[vulkan] context 创建失败: {error}");
                    clear_hw_render();
                    return Err(format!("Vulkan context 创建失败: {error}"));
                }
            }
        }
        if let Some(callback) = hw_render_callback() {
            if let Some(context_reset) = callback.context_reset {
                context_reset();
            }
        }
        Ok(())
    }

    unsafe fn destroy_hw_context(&mut self) {
        if hw_render_is_gl() {
            if retrobox_video::gl_frontend::frontend_ready() {
                let _gl = retrobox_video::gl_frontend::make_current_guard();
                if let Some(destroy) = hw_render_callback().and_then(|cb| cb.context_destroy) {
                    destroy();
                }
            }
        } else if hw_render_is_metal() {
            if *super::context::session().metal_interface_ready.lock().unwrap() {
                if let Some(destroy) = hw_render_callback().and_then(|cb| cb.context_destroy) {
                    destroy();
                }
            }
        } else if *super::context::session().vulkan_interface_ready.lock().unwrap() {
            if let Some(destroy) = hw_render_callback().and_then(|cb| cb.context_destroy) {
                destroy();
            }
        }
    }

    unsafe fn teardown_hw_frontend(&mut self) {
        if hw_render_is_gl() {
            retrobox_video::gl_frontend::take_frontend_and_teardown();
        } else if hw_render_is_metal() {
            *super::context::session().metal_interface_ready.lock().unwrap() = false;
            retrobox_video::metal_frontend::clear_submitted_frame();
        } else {
            *super::context::session().vulkan_interface_ready.lock().unwrap() = false;
            retrobox_video::vulkan_frontend::take_frontend();
        }
        clear_hw_render();
        let mut st = callbacks().lock().unwrap();
        st.last_hw_rgba = None;
        st.last_hw_meta = None;
        st.last_hw_iosurface = None;
        st.last_sw_frame = None;
        st.sw_pending = None;
        st.last_sw_meta = None;
        st.sw_duped = false;
    }

    /// 卸载 / 失败回退时释放前端持有的硬件渲染对象。
    pub unsafe fn stop_hw_render(&mut self) {
        self.destroy_hw_context();
        self.teardown_hw_frontend();
    }

    pub fn set_pointer(&self, point: Option<PointerInput>) {
        apply_pointer_state(point);
    }

    pub fn set_inputs(&self, ports: &[ControllerInput; MAX_CONTROLLER_PORTS]) {
        callbacks().lock().unwrap().ports = *ports;
    }

    pub fn set_input(&self, buttons: u16) {
        let mut st = callbacks().lock().unwrap();
        st.ports[0] = ControllerInput {
            buttons,
            ..Default::default()
        };
    }

    pub unsafe fn run_frame(&self) -> (Option<VideoFrame>, AudioChunk) {
        let mut state = callbacks().lock().unwrap();
        state.frame = None;
        state.sw_pending = None;
        state.sw_duped = false;
        state.hw_frame = None;
        state.audio_samples.clear();
        drop(state);
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        if !hw_render_is_gl() && !hw_render_is_metal() && hw_render_requested() {
            retrobox_video::vulkan_frontend::advance_sync_index();
        }
        let frame_time = *super::context::session().frame_time_callback.lock().unwrap();
        if let Some(cb) = frame_time {
            if let Some(f) = cb.callback {
                f(cb.reference);
            }
        }
        if super::context::session()
            .core_lost
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return (None, AudioChunk { samples: Vec::new() });
        }
        if retrobox_run_guarded(self.run) == 0 {
            super::context::session()
                .core_lost
                .store(true, std::sync::atomic::Ordering::Relaxed);
            eprintln!(
                "[core] retro_run threw a C++ exception (Vulkan device lost?) — core marked lost"
            );
            callbacks().lock().unwrap().mouse_delta = (0, 0);
            return (None, AudioChunk { samples: Vec::new() });
        }
        let mut state = callbacks().lock().unwrap();
        state.mouse_delta = (0, 0);
        let hw_frame = state.hw_frame.take();
        let sw_pending = state.sw_pending.take();
        let audio = AudioChunk {
            samples: std::mem::take(&mut state.audio_samples),
        };
        if hw_frame.is_none() && sw_pending.is_none() && state.frame.is_none() && hw_render_requested() {
            drop(state);
            if audio.samples.is_empty() {
                // 异步硬件核心（如 PPSSPP 后台读盘启动期）尚未出图也无音频，短暂让出避免空转烧 CPU
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            return (None, audio);
        }
        let sw_duped = state.sw_duped;
        state.sw_duped = false;
        if let Some((width, height, pitch, format, rotation)) = sw_pending {
            let pixels = state.sw_scratch.clone();
            let frame = VideoFrame {
                width,
                height,
                pitch,
                format,
                rotation,
                pixels,
                io_surface_id: 0,
            };
            state.last_sw_frame = Some(frame.clone());
            drop(state);
            return (Some(frame), audio);
        }
        if let Some(frame) = state.frame.take() {
            drop(state);
            return (Some(frame), audio);
        }
        if sw_duped && hw_frame.is_none() && !hw_render_requested() {
            if let Some(dup) = state.last_sw_frame.clone() {
                return (Some(dup), audio);
            }
        }
        if let Some(hw) = hw_frame {
            if hw.duped {
                if hw_render_is_metal() {
                    if let Some((sid, w, h)) = state.last_hw_iosurface {
                        return (
                            Some(VideoFrame {
                                width: w,
                                height: h,
                                pitch: 0,
                                format: PixelFormat::Rgba8,
                                rotation: *super::context::session().rotation.lock().unwrap(),
                                pixels: Vec::new(),
                                io_surface_id: sid,
                            }),
                            audio,
                        );
                    }
                }
                if let Some((rgba, w, h)) = state.last_hw_rgba.as_ref() {
                    return (
                        Some(VideoFrame {
                            width: *w,
                            height: *h,
                            pitch: *w as usize * 4,
                            format: PixelFormat::Rgba8,
                            rotation: *super::context::session().rotation.lock().unwrap(),
                            pixels: (**rgba).clone(),
                            io_surface_id: 0,
                        }),
                        audio,
                    );
                }
            } else if hw_render_is_metal() {
                let Some(mf) = retrobox_video::metal_frontend::take_submitted_frame() else {
                    return (None, audio);
                };
                let force_shm = std::env::var_os("RETROBOX_WIIU_METAL_SHM")
                    .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                if force_shm {
                    let Some(rgba) = retrobox_video::metal_frontend::readback_iosurface_id_rgba(
                        mf.io_surface_id,
                        mf.width,
                        mf.height,
                    ) else {
                        return (None, audio);
                    };
                    let shared = std::sync::Arc::new(rgba);
                    state.last_hw_iosurface = None;
                    state.last_hw_rgba = Some((std::sync::Arc::clone(&shared), mf.width, mf.height));
                    state.last_hw_meta = Some((
                        mf.width,
                        mf.height,
                        *super::context::session().rotation.lock().unwrap(),
                    ));
                    return (
                        Some(VideoFrame {
                            width: mf.width,
                            height: mf.height,
                            pitch: mf.width as usize * 4,
                            format: PixelFormat::Rgba8,
                            rotation: *super::context::session().rotation.lock().unwrap(),
                            pixels: (*shared).clone(),
                            io_surface_id: 0,
                        }),
                        audio,
                    );
                }
                state.last_hw_iosurface = Some((mf.io_surface_id, mf.width, mf.height));
                state.last_hw_rgba = None;
                state.last_hw_meta = Some((
                    mf.width,
                    mf.height,
                    *super::context::session().rotation.lock().unwrap(),
                ));
                return (
                    Some(VideoFrame {
                        width: mf.width,
                        height: mf.height,
                        pitch: 0,
                        format: PixelFormat::Rgba8,
                        rotation: *super::context::session().rotation.lock().unwrap(),
                        pixels: Vec::new(),
                        io_surface_id: mf.io_surface_id,
                    }),
                    audio,
                );
            } else if hw_render_is_gl() {
                let Some(rgba) = retrobox_video::gl_frontend::read_pixels(0, hw.width, hw.height)
                else {
                    return (None, audio);
                };
                let shared = std::sync::Arc::new(rgba);
                let rot = *super::context::session().rotation.lock().unwrap();
                state.last_hw_rgba = Some((std::sync::Arc::clone(&shared), hw.width, hw.height));
                state.last_hw_meta = Some((hw.width, hw.height, rot));
                return (
                    Some(VideoFrame {
                        width: hw.width,
                        height: hw.height,
                        pitch: hw.width as usize * 4,
                        format: PixelFormat::Rgba8,
                        rotation: rot,
                        pixels: (*shared).clone(),
                        io_surface_id: 0,
                    }),
                    audio,
                );
            } else if let Some(rb) =
                retrobox_video::vulkan_frontend::readback_current(hw.width, hw.height)
            {
                let shared = std::sync::Arc::new(rb.rgba);
                let rot = *super::context::session().rotation.lock().unwrap();
                state.last_hw_rgba = Some((std::sync::Arc::clone(&shared), rb.width, rb.height));
                state.last_hw_meta = Some((rb.width, rb.height, rot));
                return (
                    Some(VideoFrame {
                        width: rb.width,
                        height: rb.height,
                        pitch: rb.width as usize * 4,
                        format: PixelFormat::Rgba8,
                        rotation: rot,
                        pixels: (*shared).clone(),
                        io_surface_id: 0,
                    }),
                    audio,
                );
            }
            if hw_render_requested() && audio.samples.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        (None, audio)
    }

    /// 独立核心子进程热路径：零中间分配，把 Vulkan/GL/SW 帧直接单遍写入 SHM 槽位，
    /// 并在 dupe 帧上直接回报 `WorkerFrame::Duped`（0 拷贝、0 SHM 写入、0 堆分配）。
    pub(crate) unsafe fn run_frame_into_shm<'s, F>(
        &self,
        shm_slot_fn: F,
    ) -> (WorkerFrame, AudioChunk)
    where
        F: FnOnce(usize) -> Option<&'s mut [u8]>,
    {
        let mut state = callbacks().lock().unwrap();
        state.frame = None;
        state.sw_pending = None;
        state.sw_duped = false;
        state.hw_frame = None;
        state.audio_samples.clear();
        drop(state);

        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        if !hw_render_is_gl() && !hw_render_is_metal() && hw_render_requested() {
            retrobox_video::vulkan_frontend::advance_sync_index();
        }
        let frame_time = *super::context::session().frame_time_callback.lock().unwrap();
        if let Some(cb) = frame_time {
            if let Some(f) = cb.callback {
                f(cb.reference);
            }
        }
        if super::context::session()
            .core_lost
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return (WorkerFrame::Empty, AudioChunk { samples: Vec::new() });
        }
        if retrobox_run_guarded(self.run) == 0 {
            super::context::session()
                .core_lost
                .store(true, std::sync::atomic::Ordering::Relaxed);
            eprintln!(
                "[core] retro_run threw a C++ exception (Vulkan device lost?) — core marked lost"
            );
            callbacks().lock().unwrap().mouse_delta = (0, 0);
            return (WorkerFrame::Empty, AudioChunk { samples: Vec::new() });
        }

        let mut state = callbacks().lock().unwrap();
        state.mouse_delta = (0, 0);
        let hw_frame = state.hw_frame.take();
        let sw_pending = state.sw_pending.take();
        let audio = AudioChunk {
            samples: std::mem::take(&mut state.audio_samples),
        };
        let sw_duped = state.sw_duped;
        state.sw_duped = false;

        if let Some((width, height, pitch, format, rotation)) = sw_pending {
            let need = (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4);
            if (rotation & 3) == 0 && need > 0 {
                if let Some(dst) = shm_slot_fn(need) {
                    if crate::runtime::convert_sw_to_rgba_into(
                        &state.sw_scratch,
                        width,
                        height,
                        pitch,
                        format,
                        dst,
                    ) {
                        return (
                            WorkerFrame::DirectShm {
                                width,
                                height,
                                rotation: 0,
                            },
                            audio,
                        );
                    }
                }
            }
            let vf = VideoFrame {
                width,
                height,
                pitch,
                format,
                rotation,
                pixels: state.sw_scratch.clone(),
                io_surface_id: 0,
            };
            let (rgba, rw, rh) = crate::runtime::frame_into_rgba(vf);
            return (
                WorkerFrame::Rgba {
                    pixels: rgba,
                    width: rw,
                    height: rh,
                    rotation,
                },
                audio,
            );
        }

        if sw_duped && hw_frame.is_none() && !hw_render_requested() {
            if let Some((w, h, rot)) = state.last_sw_meta {
                let (dw, dh) = if rot % 2 == 1 { (h, w) } else { (w, h) };
                return (
                    WorkerFrame::Duped {
                        width: dw,
                        height: dh,
                        rotation: rot,
                    },
                    audio,
                );
            }
        }

        if let Some(hw) = hw_frame {
            let rot = *super::context::session().rotation.lock().unwrap();
            if hw.duped {
                if hw_render_is_metal() {
                    if let Some((sid, w, h)) = state.last_hw_iosurface {
                        return (
                            WorkerFrame::IoSurface {
                                id: sid,
                                width: w,
                                height: h,
                                rotation: rot,
                            },
                            audio,
                        );
                    }
                }
                if let Some((w, h, last_rot)) = state.last_hw_meta {
                    let (dw, dh) = if last_rot % 2 == 1 { (h, w) } else { (w, h) };
                    return (
                        WorkerFrame::Duped {
                            width: dw,
                            height: dh,
                            rotation: last_rot,
                        },
                        audio,
                    );
                }
            } else if hw_render_is_metal() {
                if let Some(mf) = retrobox_video::metal_frontend::take_submitted_frame() {
                    let force_shm = std::env::var_os("RETROBOX_WIIU_METAL_SHM")
                        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                    if force_shm {
                        if let Some(rgba) =
                            retrobox_video::metal_frontend::readback_iosurface_id_rgba(
                                mf.io_surface_id,
                                mf.width,
                                mf.height,
                            )
                        {
                            state.last_hw_iosurface = None;
                            state.last_hw_meta = Some((mf.width, mf.height, rot));
                            let vf = VideoFrame {
                                width: mf.width,
                                height: mf.height,
                                pitch: mf.width as usize * 4,
                                format: PixelFormat::Rgba8,
                                rotation: rot,
                                pixels: rgba,
                                io_surface_id: 0,
                            };
                            let (pixels, rw, rh) = crate::runtime::frame_into_rgba(vf);
                            return (
                                WorkerFrame::Rgba {
                                    pixels,
                                    width: rw,
                                    height: rh,
                                    rotation: rot,
                                },
                                audio,
                            );
                        }
                    } else {
                        state.last_hw_iosurface = Some((mf.io_surface_id, mf.width, mf.height));
                        state.last_hw_meta = Some((mf.width, mf.height, rot));
                        return (
                            WorkerFrame::IoSurface {
                                id: mf.io_surface_id,
                                width: mf.width,
                                height: mf.height,
                                rotation: rot,
                            },
                            audio,
                        );
                    }
                }
            } else if hw_render_is_gl() {
                let need = (hw.width as usize)
                    .saturating_mul(hw.height as usize)
                    .saturating_mul(4);
                let mut tried_direct = false;
                if (rot & 3) == 0 && need > 0 {
                    if let Some(dst) = shm_slot_fn(need) {
                        tried_direct = true;
                        if retrobox_video::gl_frontend::read_pixels_into(
                            0, hw.width, hw.height, dst,
                        ) {
                            state.last_hw_meta = Some((hw.width, hw.height, 0));
                            return (
                                WorkerFrame::DirectShm {
                                    width: hw.width,
                                    height: hw.height,
                                    rotation: 0,
                                },
                                audio,
                            );
                        }
                    }
                }
                if !tried_direct {
                    if let Some(rgba) =
                        retrobox_video::gl_frontend::read_pixels(0, hw.width, hw.height)
                    {
                        state.last_hw_meta = Some((hw.width, hw.height, rot));
                        let vf = VideoFrame {
                            width: hw.width,
                            height: hw.height,
                            pitch: hw.width as usize * 4,
                            format: PixelFormat::Rgba8,
                            rotation: rot,
                            pixels: rgba,
                            io_surface_id: 0,
                        };
                        let (pixels, rw, rh) = crate::runtime::frame_into_rgba(vf);
                        return (
                            WorkerFrame::Rgba {
                                pixels,
                                width: rw,
                                height: rh,
                                rotation: rot,
                            },
                            audio,
                        );
                    }
                }
            } else {
                // Vulkan 硬件渲染：优先单遍零分配直写 SHM 槽位（跳过 rb.rgba 分配 + last_hw_rgba 克隆 + write_slot 拷贝）
                let need = (hw.width as usize)
                    .saturating_mul(hw.height as usize)
                    .saturating_mul(4);
                let mut tried_direct = false;
                if (rot & 3) == 0 && need > 0 {
                    if let Some(dst) = shm_slot_fn(need) {
                        tried_direct = true;
                        if let Some((rw, rh)) =
                            retrobox_video::vulkan_frontend::readback_current_into(
                                hw.width, hw.height, dst,
                            )
                        {
                            state.last_hw_meta = Some((rw, rh, 0));
                            return (
                                WorkerFrame::DirectShm {
                                    width: rw,
                                    height: rh,
                                    rotation: 0,
                                },
                                audio,
                            );
                        }
                    }
                }
                if !tried_direct {
                    if let Some(rb) =
                        retrobox_video::vulkan_frontend::readback_current(hw.width, hw.height)
                    {
                        state.last_hw_meta = Some((rb.width, rb.height, rot));
                        let vf = VideoFrame {
                            width: rb.width,
                            height: rb.height,
                            pitch: rb.width as usize * 4,
                            format: PixelFormat::Rgba8,
                            rotation: rot,
                            pixels: rb.rgba,
                            io_surface_id: 0,
                        };
                        let (pixels, rw, rh) = crate::runtime::frame_into_rgba(vf);
                        return (
                            WorkerFrame::Rgba {
                                pixels,
                                width: rw,
                                height: rh,
                                rotation: rot,
                            },
                            audio,
                        );
                    }
                }
            }
        }

        if hw_render_requested() && audio.samples.is_empty() {
            drop(state);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        (WorkerFrame::Empty, audio)
    }

    /// 阶段 2：上一帧 run_frame 是否收到了 HW 帧（RETRO_HW_FRAME_BUFFER_VALID）。
    pub fn take_hw_frame(&self) -> Option<HwFrame> {
        callbacks().lock().unwrap().hw_frame.take()
    }

    pub unsafe fn restart(&self) {
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        (self.reset)();
    }

    /// 核心是否支持即时存档（`retro_serialize_size() > 0`）。
    pub unsafe fn supports_save_state(&self) -> bool {
        (self.serialize_size)() > 0
    }

    pub unsafe fn serialize_state(&self) -> Result<Vec<u8>, String> {
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        let size = (self.serialize_size)();
        if size == 0 {
            return Err("Core does not support save states".into());
        }
        let mut data = vec![0u8; size];
        if !(self.serialize)(data.as_mut_ptr().cast(), data.len()) {
            return Err("Libretro serialization failed".into());
        }
        Ok(data)
    }

    pub unsafe fn unserialize_state(&self, data: &[u8]) -> Result<(), String> {
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        if !(self.unserialize)(data.as_ptr().cast(), data.len()) {
            Err("Libretro unserialization failed".into())
        } else {
            Ok(())
        }
    }

    /// 核心是否声明了电池 SRAM（`RETRO_MEMORY_SAVE_RAM` 指针非空且大小 > 0）。
    pub unsafe fn has_sram(&self) -> bool {
        let (Some(get_data), Some(get_size)) = (self.get_memory_data, self.get_memory_size) else {
            return false;
        };
        let size = get_size(RETRO_MEMORY_SAVE_RAM);
        size > 0 && !get_data(RETRO_MEMORY_SAVE_RAM).is_null()
    }

    /// 读取核心 SRAM（电池存档，RETRO_MEMORY_SAVE_RAM）。未支持或为空返回 None。
    pub unsafe fn sram_snapshot(&self) -> Option<Vec<u8>> {
        let (Some(get_data), Some(get_size)) = (self.get_memory_data, self.get_memory_size) else {
            return None;
        };
        let size = get_size(RETRO_MEMORY_SAVE_RAM);
        let ptr = get_data(RETRO_MEMORY_SAVE_RAM);
        if size == 0 || ptr.is_null() {
            return None;
        }
        Some(std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec())
    }

    /// 恢复核心 SRAM 字节缓冲（返回是否实际写入）。
    pub unsafe fn restore_sram(&self, data: &[u8]) -> bool {
        let (Some(get_data), Some(get_size)) = (self.get_memory_data, self.get_memory_size) else {
            return false;
        };
        let size = get_size(RETRO_MEMORY_SAVE_RAM);
        let ptr = get_data(RETRO_MEMORY_SAVE_RAM);
        if size == 0 || ptr.is_null() || data.is_empty() {
            return false;
        }
        let copy_len = size.min(data.len());
        std::slice::from_raw_parts_mut(ptr.cast::<u8>(), copy_len)
            .copy_from_slice(&data[..copy_len]);
        true
    }
}

impl Drop for LibretroCore {
    fn drop(&mut self) {
        unsafe {
            self.unload_rom();
            (self.deinit)();
        }
    }
}
