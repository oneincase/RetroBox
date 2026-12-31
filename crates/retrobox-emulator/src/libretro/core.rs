//! `LibretroCore` 动态库加载器、ROM 装载、硬件渲染上下文启停与帧执行。

use super::callbacks::{
    apply_pointer_state, apply_sensor_states, audio_sample, audio_sample_batch, callbacks,
    clear_hw_render, clear_session_env_state, hw_render_callback, hw_render_is_gl,
    hw_render_is_metal, hw_render_negotiation, hw_render_requested, hw_shared_context_requested,
    input_poll, input_state, live_av_info, peek_core_error_message, reset_rumble,
    seed_initial_av_info, video_refresh,
};
use super::env::environment;
use super::ffi::{
    retrobox_run_guarded, ApiVersionFn, AudioChunk, AvInfo, ControllerInput, DeinitFn, GameInfo,
    GetAvInfoFn, GetMemoryDataFn, GetMemorySizeFn, GetSystemInfoFn, HwFrame, InitFn, LoadGameFn,
    PixelFormat, PointerInput, RunFn, SensorState, SerializeFn, SerializeSizeFn, SetAudioBatchFn,
    SetAudioFn, SetControllerPortDeviceFn, SetEnvironmentFn, SetInputPollFn, SetInputStateFn,
    SetVideoFn, SystemAvInfo, SystemInfo, UnloadGameFn, UnserializeFn, VideoFrame, API_VERSION,
    DEVICE_JOYPAD, MAX_CONTROLLER_PORTS, RETRO_HW_CONTEXT_OPENGLES3,
    RETRO_HW_CONTEXT_OPENGLES_VERSION, RETRO_HW_CONTEXT_OPENGL_CORE, RETRO_MEMORY_SAVE_RAM,
};
use super::options::{
    anisotropy_capability, apply_psp_options, internal_resolution_capability, options,
    seed_core_options, set_anisotropic_filtering, set_internal_resolution,
};
use libloading::{Library, Symbol};
use retrobox_domain::platform::{self as platforms, PlatformProfile};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

thread_local! {
    static STARTUP_PROGRESS_CB: RefCell<Option<Box<dyn FnMut(u8, i32, &str)>>> =
        RefCell::new(None);
}

/// 为当前线程挂载/卸载冷启动阶段进度回调（供 worker IPC 透传实时解包百分比）。
pub fn set_startup_progress_hook(cb: Option<Box<dyn FnMut(u8, i32, &str)>>) {
    STARTUP_PROGRESS_CB.with(|cell| {
        *cell.borrow_mut() = cb;
    });
}

fn emit_startup_progress(step: u8, pct: i32, detail: &str) {
    STARTUP_PROGRESS_CB.with(|cell| {
        if let Some(cb) = cell.borrow_mut().as_mut() {
            cb(step, pct, detail);
        }
    });
}

/// Vita3K treats the path saved in a copied BIOS folder as a live migration
/// source, and can remove it after copying. RetroBox exposes the same folder
/// for system and core assets, so no cross-directory move is expected.
fn check_vita_storage(system: &Path) -> Result<(), String> {
    let root = system.join("vita3k");
    let journal = root.join("libretro_move.txt");
    if journal.try_exists().map_err(|e| e.to_string())? {
        return Err(format!("Vita3K 存在未完成的目录迁移，请先备份并核对 {}", journal.display()));
    }
    let note = root.join("storage_location.txt");
    let saved = match std::fs::read_to_string(&note) {
        Ok(saved) => saved,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("读取 Vita3K 存储位置失败：{e}")),
    };
    let source = saved.lines().next().unwrap_or_default();
    if !source.is_empty() && Path::new(source) != root {
        return Err(format!(
            "Vita3K 存储位置指向其他目录，已阻止自动迁移。请先备份并核对 {}",
            note.display()
        ));
    }
    Ok(())
}

#[test]
fn vita_storage_rejects_copied_paths_and_pending_moves_without_touching_source() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("vita3k");
    let original = temp.path().join("original");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&original).unwrap();
    let marker = original.join("marker");
    std::fs::write(&marker, b"preserved").unwrap();
    let note = root.join("storage_location.txt");
    check_vita_storage(temp.path()).unwrap();
    std::fs::write(&note, original.to_str().unwrap()).unwrap();
    assert!(check_vita_storage(temp.path()).is_err());
    assert_eq!(std::fs::read(&marker).unwrap(), b"preserved");
    assert_eq!(std::fs::read_to_string(&note).unwrap(), original.to_str().unwrap());
    std::fs::write(&note, root.to_str().unwrap()).unwrap();
    check_vita_storage(temp.path()).unwrap();
    std::fs::write(root.join("libretro_move.txt"), b"from\tother").unwrap();
    assert!(check_vita_storage(temp.path()).is_err());
}

/// Vita 的 eboot.bin 和街机芯片都是归档内的游戏数据，不能合成光盘 CUE。
pub(crate) fn zip_needs_extraction(platform: &str, path: &Path) -> bool {
    !matches!(platform, "psv" | "arcade")
        && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

fn zip_disc_cache_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("RETROBOX_CACHE_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join("zip-disc");
    }
    if cfg!(target_os = "android") {
        if let Some(sys) = super::callbacks::system_directory_path() {
            return sys.join("cache").join("zip-disc");
        }
    }
    std::env::temp_dir().join("retrobox-zip-disc")
}

/// 把含 .m3u/.cue/.chd 或单 .bin 光盘镜像的 zip 解包到临时缓存目录，返回可加载的入口路径。
/// 若 zip 内仅含 `.bin`/`.img`/`.iso` 而缺少 `.cue`，自动根据首扇区头生成 `disc.cue`。
/// 缓存目录：<cache>/retrobox-zip-disc/<文件名>-<大小>/（已存在且含就绪标记则复用）。
pub(crate) fn extract_zip_disc(path: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("disc");
    let cache = zip_disc_cache_root().join(format!("{}-{}", stem, meta.len()));
    let marker = cache.join(".retrobox-ready");
    if marker.is_file() {
        if let Some(target) = find_cached_disc_entry(&cache) {
            return Ok(target);
        }
    }
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut m3u_path: Option<PathBuf> = None;
    let mut cue_path: Option<PathBuf> = None;
    let mut chd_path: Option<PathBuf> = None;
    let mut bin_paths: Vec<PathBuf> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        // 只取盘映像条目（m3u/cue/bin/img/mdf/chd/sub/iso）；忽略嵌套目录（扁平化）。
        let name = entry
            .name()
            .replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or("entry")
            .to_owned();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let keep = [".m3u", ".cue", ".bin", ".img", ".mdf", ".chd", ".sub", ".iso"]
            .iter()
            .any(|ext| lower.ends_with(ext));
        if !keep {
            continue;
        }
        let out_path = cache.join(&name);
        let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        if lower.ends_with(".m3u") && m3u_path.is_none() {
            m3u_path = Some(out_path);
        } else if lower.ends_with(".cue") && cue_path.is_none() {
            cue_path = Some(out_path);
        } else if lower.ends_with(".chd") && chd_path.is_none() {
            chd_path = Some(out_path);
        } else if lower.ends_with(".bin") || lower.ends_with(".img") || lower.ends_with(".iso") {
            bin_paths.push(out_path);
        }
    }
    let resolved = if let Some(m3u) = m3u_path {
        m3u
    } else if let Some(cue) = cue_path {
        cue
    } else if let Some(chd) = chd_path {
        chd
    } else if !bin_paths.is_empty() {
        bin_paths.sort();
        let primary = &bin_paths[0];
        let cue = synthesize_cue_for_bin(&cache, primary)?;
        cue
    } else {
        let _ = std::fs::remove_dir_all(&cache);
        return Err("zip 内没有 .cue / .bin 光盘镜像文件".to_owned());
    };
    let _ = std::fs::write(&marker, b"ok");
    Ok(resolved)
}

fn find_cached_disc_entry(cache: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(cache).ok()?;
    let mut cue = None;
    let mut chd = None;
    for entry in entries.flatten() {
        let p = entry.path();
        if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("m3u") {
                return Some(p);
            }
            if ext.eq_ignore_ascii_case("cue") && cue.is_none() {
                cue = Some(p);
            } else if ext.eq_ignore_ascii_case("chd") && chd.is_none() {
                chd = Some(p);
            }
        }
    }
    cue.or(chd)
}

fn synthesize_cue_for_bin(cache: &Path, bin_path: &Path) -> Result<PathBuf, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(bin_path).map_err(|e| e.to_string())?;
    let mut head = [0u8; 32];
    let n = f.read(&mut head).map_err(|e| e.to_string())?;
    let sync = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    let track_mode = if n >= 16 && head[..12] == sync {
        if head[15] == 2 {
            "MODE2/2352"
        } else {
            "MODE1/2352"
        }
    } else {
        "MODE1/2048"
    };
    let file_name = bin_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "invalid bin filename".to_owned())?;
    let cue_name = format!(
        "{}.cue",
        bin_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("disc")
    );
    let cue_path = cache.join(cue_name);
    let cue_text = format!(
        "FILE \"{file_name}\" BINARY\n  TRACK 01 {track_mode}\n    INDEX 01 00:00:00\n"
    );
    std::fs::write(&cue_path, cue_text).map_err(|e| e.to_string())?;
    Ok(cue_path)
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
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn extract_zip_wiiu(path: &Path) -> Result<PathBuf, String> {
    extract_zip_wiiu_with_addons(path).map(|(target, _)| target)
}

const WIIU_READY_MARKER: &str = ".retrobox-wiiu-ready";
const WIIU_ADDONS_MARKER: &str = ".retrobox-wiiu-addons";

#[derive(Clone, Debug)]
struct ZipWiiuTitleDir {
    is_loadiine: bool,
    dir_lower: String,
    prefix_orig: String,
    launch_rel_in_dir: String,
    title_id: Option<String>,
    kind: retrobox_domain::save::WiiuTitleKind,
    version: u16,
    has_tik: bool,
}

fn scan_wiiu_zip_structure<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    zip_path: &Path,
) -> Result<(Vec<ZipItemEntry>, Option<(usize, String, u64)>, Vec<ZipWiiuTitleDir>), String> {
    use retrobox_domain::save::{
        classify_wiiu_title_id, extract_title_id_hint, parse_tmd_info, parse_wiiu_app_xml,
        parse_wiiu_meta_xml, WiiuTitleKind,
    };
    use std::collections::{HashMap, HashSet};
    use std::io::Read;

    let mut items: Vec<ZipItemEntry> = Vec::new();
    let mut single_image: Option<(usize, String, u64)> = None;
    let mut nus_tmd_dirs: HashMap<String, (usize, Vec<u8>)> = HashMap::new();
    let mut nus_payload_dirs: HashSet<String> = HashSet::new();
    let mut nus_tik_dirs: HashSet<String> = HashSet::new();
    let mut loadiine_rpx_roots: HashMap<String, Vec<(String, usize)>> = HashMap::new();
    let mut loadiine_code_roots: HashMap<String, String> = HashMap::new();
    let mut loadiine_aux_roots: HashSet<String> = HashSet::new();
    let mut app_xml_by_root: HashMap<String, String> = HashMap::new();
    let mut meta_xml_by_root: HashMap<String, String> = HashMap::new();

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
        let parent_orig = match norm.rsplit_once('/') {
            Some((p, _)) => p,
            None => "",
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
            let mut buf = Vec::new();
            let _ = entry.take(4096).read_to_end(&mut buf);
            nus_tmd_dirs
                .entry(parent.to_owned())
                .or_insert((idx, buf));
        } else if file_part == "title.tik" {
            nus_payload_dirs.insert(parent.to_owned());
            nus_tik_dirs.insert(parent.to_owned());
        } else if file_part.ends_with(".app") {
            nus_payload_dirs.insert(parent.to_owned());
        } else if file_part.ends_with(".rpx") || file_part == "app.xml" {
            let root_opt = if let Some((root, dir_name)) = parent.rsplit_once('/') {
                (dir_name == "code").then_some(root.to_owned())
            } else {
                (parent == "code").then(String::new)
            };
            if let Some(root_l) = root_opt {
                let prefix_orig = match parent_orig.rsplit_once('/') {
                    Some((r, _)) => format!("{r}/"),
                    None => String::new(),
                };
                loadiine_code_roots
                    .entry(root_l.clone())
                    .or_insert(prefix_orig);
                if file_part.ends_with(".rpx") {
                    loadiine_rpx_roots
                        .entry(root_l)
                        .or_default()
                        .push((norm.clone(), idx));
                } else {
                    let mut xml = String::new();
                    if entry.take(64 * 1024).read_to_string(&mut xml).is_ok() {
                        app_xml_by_root.insert(root_l, xml);
                    }
                }
            }
        } else if file_part == "meta.xml" {
            let root_opt = if let Some((root, dir_name)) = parent.rsplit_once('/') {
                (dir_name == "meta").then_some(root.to_owned())
            } else {
                (parent == "meta").then(String::new)
            };
            if let Some(root_l) = root_opt {
                loadiine_aux_roots.insert(root_l.clone());
                let mut xml = String::new();
                if entry.take(2 * 1024 * 1024).read_to_string(&mut xml).is_ok() {
                    meta_xml_by_root.insert(root_l, xml);
                }
            }
        }
        if let Some((root, _)) = lower.split_once("/content/") {
            loadiine_aux_roots.insert(root.to_owned());
        } else if lower.starts_with("content/") {
            loadiine_aux_roots.insert(String::new());
        }

        items.push(ZipItemEntry {
            idx,
            size,
            norm,
            lower,
        });
    }

    let zip_stem_hint = zip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| extract_title_id_hint("wiiu", s));

    let mut dirs = Vec::new();
    for (root_l, prefix_orig) in loadiine_code_roots {
        if !loadiine_aux_roots.contains(&root_l) {
            continue;
        }
        let app_info = app_xml_by_root
            .get(&root_l)
            .map(|xml| parse_wiiu_app_xml(xml))
            .unwrap_or((None, None));
        let meta_info = meta_xml_by_root
            .get(&root_l)
            .map(|xml| parse_wiiu_meta_xml(xml))
            .unwrap_or((None, None));
        let dir_hint = root_l
            .rsplit('/')
            .next()
            .and_then(|s| extract_title_id_hint("wiiu", s))
            .or_else(|| {
                if root_l.is_empty() {
                    zip_stem_hint.clone()
                } else {
                    None
                }
            });
        let tid = app_info.0.or(meta_info.0).or(dir_hint);
        let ver = app_info.1.or(meta_info.1).unwrap_or(0);
        let kind = tid
            .as_deref()
            .map(classify_wiiu_title_id)
            .unwrap_or(WiiuTitleKind::Unknown);

        let rpx_rel = loadiine_rpx_roots.get_mut(&root_l).and_then(|rpxs| {
            rpxs.sort_by(|a, b| a.0.cmp(&b.0));
            let first = &rpxs[0].0;
            Some(first.get(prefix_orig.len()..).unwrap_or(first).to_owned())
        });
        // 游戏本体需要 code/*.rpx；DLC 允许仅含 code/app.xml + content/ + meta/
        let launch_rel_in_dir = match rpx_rel {
            Some(r) => r,
            None if matches!(kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc) => String::new(),
            None => continue,
        };
        dirs.push(ZipWiiuTitleDir {
            is_loadiine: true,
            dir_lower: root_l,
            prefix_orig,
            launch_rel_in_dir,
            title_id: tid,
            kind,
            version: ver,
            has_tik: true,
        });
    }

    for (dir_l, (_idx, tmd_buf)) in nus_tmd_dirs {
        if !nus_payload_dirs.contains(&dir_l) {
            continue;
        }
        let dir_hint = dir_l
            .rsplit('/')
            .next()
            .and_then(|s| extract_title_id_hint("wiiu", s))
            .or_else(|| {
                if dir_l.is_empty() {
                    zip_stem_hint.clone()
                } else {
                    None
                }
            });
        let (tid, ver) = match parse_tmd_info(&tmd_buf) {
            Some((t, v)) => (Some(t), v),
            None => (dir_hint, 0),
        };
        let kind = tid
            .as_deref()
            .map(classify_wiiu_title_id)
            .unwrap_or(WiiuTitleKind::Unknown);
        dirs.push(ZipWiiuTitleDir {
            is_loadiine: false,
            dir_lower: dir_l.clone(),
            prefix_orig: if dir_l.is_empty() {
                String::new()
            } else {
                format!("{dir_l}/")
            },
            launch_rel_in_dir: "title.tmd".to_owned(),
            title_id: tid,
            kind,
            version: ver,
            has_tik: nus_tik_dirs.contains(&dir_l),
        });
    }

    Ok((items, single_image, dirs))
}

struct ZipItemEntry {
    idx: usize,
    size: u64,
    norm: String,
    lower: String,
}

fn append_zip_title_plan(
    title: &ZipWiiuTitleDir,
    items: &[ZipItemEntry],
    dest_subdir: Option<&Path>,
    plan: &mut Vec<(usize, PathBuf)>,
    needed_bytes: &mut u64,
) {
    if title.is_loadiine {
        let prefix_lower = if title.dir_lower.is_empty() {
            String::new()
        } else {
            format!("{}/", title.dir_lower)
        };
        for item in items {
            if !item.lower.starts_with(&prefix_lower) {
                continue;
            }
            let rel_lower = &item.lower[prefix_lower.len()..];
            if !(rel_lower.starts_with("code/")
                || rel_lower.starts_with("content/")
                || rel_lower.starts_with("meta/"))
            {
                continue;
            }
            let Some(rel_orig) = item.norm.get(title.prefix_orig.len()..) else {
                continue;
            };
            if let Some(safe) = safe_relative_zip_path(rel_orig) {
                let target = match dest_subdir {
                    Some(sub) => sub.join(safe),
                    None => safe,
                };
                *needed_bytes = needed_bytes.saturating_add(item.size);
                plan.push((item.idx, target));
            }
        }
    } else {
        for item in items {
            let (parent, file_lower) = match item.lower.rsplit_once('/') {
                Some((p, f)) => (p, f),
                None => ("", item.lower.as_str()),
            };
            if parent != title.dir_lower {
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
                let target = match dest_subdir {
                    Some(sub) => sub.join(safe),
                    None => safe,
                };
                *needed_bytes = needed_bytes.saturating_add(item.size);
                plan.push((item.idx, target));
            }
        }
    }
}

fn read_wiiu_cache_ready(
    dir: &Path,
    require_addons_marker: bool,
) -> Option<(PathBuf, Vec<PathBuf>)> {
    let marker_path = dir.join(WIIU_READY_MARKER);
    let rel = std::fs::read_to_string(&marker_path).ok()?;
    let safe = safe_relative_zip_path(rel.trim())?;
    let candidate = dir.join(safe);
    if !candidate.exists() {
        return None;
    }
    let addons_marker = dir.join(WIIU_ADDONS_MARKER);
    if require_addons_marker && !addons_marker.is_file() {
        return None;
    }
    let mut addons = Vec::new();
    if let Ok(addons_text) = std::fs::read_to_string(&addons_marker) {
        for line in addons_text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let safe_addon = safe_relative_zip_path(trimmed)?;
            let addon_path = dir.join(safe_addon);
            if !addon_path.exists() {
                return None;
            }
            addons.push(addon_path);
        }
    }
    // 刷新完成标记写入时间以维持 LRU 顺序
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&marker_path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
    Some((candidate, addons))
}

fn commit_wiiu_zip_plan<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    base_dir: &Path,
    cache_key: &str,
    cache: &Path,
    plan: &[(usize, PathBuf)],
    needed_bytes: u64,
    launch_rel: &str,
    addon_rels: &[String],
    require_addons_marker: bool,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    use std::time::UNIX_EPOCH;

    if plan.is_empty() {
        return Err("Wii U 压缩包缺少有效游戏文件".to_owned());
    }

    std::fs::create_dir_all(base_dir).map_err(|e| format_wiiu_extract_io_error(&e))?;
    // 清理 staging、LRU 淘汰和发布必须跨进程互斥，否则会删除另一个 worker 正在写入的目录。
    let lock = std::fs::OpenOptions::new()
        .read(true).write(true).create(true).truncate(false)
        .open(base_dir.join(".extract.lock"))
        .map_err(|e| format_wiiu_extract_io_error(&e))?;
    lock.lock().map_err(|e| format_wiiu_extract_io_error(&e))?;
    if let Some(existing) = read_wiiu_cache_ready(cache, require_addons_marker) {
        return Ok(existing);
    }
    prepare_wiiu_cache_space(base_dir, cache, needed_bytes)?;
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
        use std::io::{Read, Write};
        let en = super::options::core_language_is_english();
        let total_bytes = needed_bytes.max(1);
        let mut copied_bytes: u64 = 0;
        let mut last_pct: i32 = 18;
        let mut last_tick = std::time::Instant::now();
        let mut buf = vec![0u8; 64 * 1024];
        emit_startup_progress(
            1,
            18,
            if en { "Preparing archive extraction..." } else { "准备解包游戏镜像…" },
        );
        for (idx, rel) in plan {
            let mut entry = archive
                .by_index(*idx)
                .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
            let out_path = staging.join(rel);
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format_wiiu_extract_io_error(&e))?;
            }
            let mut out =
                std::fs::File::create(&out_path).map_err(|e| format_wiiu_extract_io_error(&e))?;
            loop {
                let n = entry
                    .read(&mut buf)
                    .map_err(|e| format_wiiu_extract_io_error(&e))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])
                    .map_err(|e| format_wiiu_extract_io_error(&e))?;
                copied_bytes = copied_bytes.saturating_add(n as u64);
                let pct = 18 + ((copied_bytes.min(total_bytes) * 62) / total_bytes) as i32;
                if pct > last_pct || last_tick.elapsed() >= std::time::Duration::from_millis(250) {
                    last_pct = pct;
                    last_tick = std::time::Instant::now();
                    let gib = 1024.0 * 1024.0 * 1024.0;
                    let mib = 1024.0 * 1024.0;
                    let detail = if total_bytes >= 1024 * 1024 * 1024 {
                        format!(
                            "{:.2} / {:.2} GB",
                            copied_bytes as f64 / gib,
                            total_bytes as f64 / gib
                        )
                    } else {
                        format!(
                            "{:.0} / {:.0} MB",
                            copied_bytes as f64 / mib,
                            total_bytes as f64 / mib
                        )
                    };
                    emit_startup_progress(1, pct.min(80), &detail);
                }
            }
        }
        std::fs::write(staging.join(WIIU_ADDONS_MARKER), addon_rels.join("\n"))
            .map_err(|e| format_wiiu_extract_io_error(&e))?;
        std::fs::write(staging.join(WIIU_READY_MARKER), launch_rel)
            .map_err(|e| format_wiiu_extract_io_error(&e))?;
        Ok(())
    })();

    if let Err(err) = extract_res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }

    if cache.exists() {
        if let Some(existing) = read_wiiu_cache_ready(cache, require_addons_marker) {
            let _ = std::fs::remove_dir_all(&staging);
            return Ok(existing);
        }
        let _ = std::fs::remove_dir_all(cache);
    }
    if let Err(err) = std::fs::rename(&staging, cache) {
        if let Some(existing) = read_wiiu_cache_ready(cache, require_addons_marker) {
            let _ = std::fs::remove_dir_all(&staging);
            return Ok(existing);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format_wiiu_extract_io_error(&err));
    }

    read_wiiu_cache_ready(cache, require_addons_marker)
        .ok_or_else(|| "Wii U 压缩包解压完成但未找到可启动入口文件".to_owned())
}

pub(crate) fn extract_zip_wiiu_with_addons(path: &Path) -> Result<(PathBuf, Vec<PathBuf>), String> {
    use retrobox_domain::save::{wiiu_base_title_id, WiiuTitleKind};
    use std::collections::HashMap;

    let meta = std::fs::metadata(path).map_err(|e| format_wiiu_extract_io_error(&e))?;
    let base_dir = std::env::temp_dir().join("retrobox-zip-wiiu");
    let cache_key = wiiu_zip_cache_key(path, meta.len());
    let cache = base_dir.join(&cache_key);

    if let Some(ready) = read_wiiu_cache_ready(&cache, true) {
        return Ok(ready);
    }

    let file = std::fs::File::open(path).map_err(|e| format_wiiu_extract_io_error(&e))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("无法打开 Wii U 压缩包：{e}"))?;

    let (items, single_image, dirs) = scan_wiiu_zip_structure(&mut archive, path)?;

    // 选择解压清单（优先级：单文件 .wua/.wud/.wux -> 非更新档/DLC的 Base/Demo/Homebrew -> 报错）
    let mut plan: Vec<(usize, PathBuf)> = Vec::new();
    let mut needed_bytes: u64 = 0;
    let launch_rel: String;
    let mut addon_rels: Vec<String> = Vec::new();

    if let Some((img_idx, img_name, size)) = single_image {
        let rel = safe_relative_zip_path(&img_name)
            .ok_or_else(|| "Wii U 压缩包内镜像文件名非法".to_owned())?;
        launch_rel = rel.to_string_lossy().replace('\\', "/");
        needed_bytes = needed_bytes.saturating_add(size);
        plan.push((img_idx, rel));
    } else {
        let base_candidate = dirs
            .iter()
            .filter(|d| {
                !matches!(
                    d.kind,
                    WiiuTitleKind::Update | WiiuTitleKind::Dlc | WiiuTitleKind::System
                )
            })
            .min_by_key(|d| {
                let kind_rank = match d.kind {
                    WiiuTitleKind::Base => 0u8,
                    WiiuTitleKind::Demo => 1,
                    WiiuTitleKind::Homebrew => 2,
                    _ => 3,
                };
                let fmt_rank = if d.is_loadiine {
                    0u8
                } else if d.has_tik {
                    1
                } else {
                    2
                };
                (kind_rank, fmt_rank, std::cmp::Reverse(d.version), d.dir_lower.clone())
            });

        let Some(base_dir_info) = base_candidate else {
            if dirs
                .iter()
                .any(|d| matches!(d.kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc))
            {
                return Err(
                    "zip 内仅包含 Wii U 更新档或 DLC，缺少可启动的游戏本体（请直接启动对应的游戏本体）"
                        .to_owned(),
                );
            }
            return Err(
                "zip 内未发现可启动的 Wii U 游戏（支持 WUP/NUS title.tmd+app、Loadiine code/*.rpx 或 .wua/.wud/.wux）"
                    .to_owned(),
            );
        };

        let target_rel = safe_relative_zip_path(&base_dir_info.launch_rel_in_dir)
            .ok_or_else(|| "Wii U 压缩包入口路径非法".to_owned())?;
        launch_rel = target_rel.to_string_lossy().replace('\\', "/");
        append_zip_title_plan(base_dir_info, &items, None, &mut plan, &mut needed_bytes);

        if let Some(base_tid) = base_dir_info
            .title_id
            .as_deref()
            .and_then(wiiu_base_title_id)
        {
            let mut best_addons: HashMap<String, &ZipWiiuTitleDir> = HashMap::new();
            for d in &dirs {
                if !matches!(d.kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc) {
                    continue;
                }
                let Some(tid) = d.title_id.as_deref() else {
                    continue;
                };
                if wiiu_base_title_id(tid).as_deref() != Some(base_tid.as_str()) {
                    continue;
                }
                let replace = best_addons.get(tid).is_none_or(|prev| {
                    (
                        d.version,
                        u8::from(d.has_tik),
                        u8::from(d.is_loadiine),
                    ) > (
                        prev.version,
                        u8::from(prev.has_tik),
                        u8::from(prev.is_loadiine),
                    )
                });
                if replace {
                    best_addons.insert(tid.to_owned(), d);
                }
            }
            let mut sorted_addons: Vec<(String, &ZipWiiuTitleDir)> =
                best_addons.into_iter().collect();
            sorted_addons.sort_by(|a, b| a.0.cmp(&b.0));
            for (addon_tid, addon_dir) in sorted_addons {
                let sub = PathBuf::from("addons").join(&addon_tid);
                append_zip_title_plan(
                    addon_dir,
                    &items,
                    Some(&sub),
                    &mut plan,
                    &mut needed_bytes,
                );
                let addon_launch = if addon_dir.launch_rel_in_dir.is_empty() {
                    sub
                } else {
                    sub.join(&addon_dir.launch_rel_in_dir)
                };
                addon_rels.push(addon_launch.to_string_lossy().replace('\\', "/"));
            }
        }
    }

    commit_wiiu_zip_plan(
        &mut archive,
        &base_dir,
        &cache_key,
        &cache,
        &plan,
        needed_bytes,
        &launch_rel,
        &addon_rels,
        true,
    )
}

fn extract_zip_wiiu_addon(path: &Path, want_title_id: &str) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| format_wiiu_extract_io_error(&e))?;
    let base_dir = std::env::temp_dir().join("retrobox-zip-wiiu");
    let cache_key = format!("{}-addon-{want_title_id}", wiiu_zip_cache_key(path, meta.len()));
    let cache = base_dir.join(&cache_key);

    if let Some((target, _)) = read_wiiu_cache_ready(&cache, false) {
        return Ok(target);
    }

    let file = std::fs::File::open(path).map_err(|e| format_wiiu_extract_io_error(&e))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("无法打开 Wii U 压缩包：{e}"))?;
    let (items, _, dirs) = scan_wiiu_zip_structure(&mut archive, path)?;

    let chosen = dirs
        .iter()
        .filter(|d| d.title_id.as_deref() == Some(want_title_id))
        .max_by_key(|d| (d.version, u8::from(d.has_tik), u8::from(d.is_loadiine)))
        .ok_or_else(|| format!("zip 内未找到匹配的 Wii U 附加内容 {want_title_id}"))?;

    let mut plan = Vec::new();
    let mut needed_bytes = 0u64;
    append_zip_title_plan(chosen, &items, None, &mut plan, &mut needed_bytes);
    let launch_rel = if chosen.is_loadiine {
        ".".to_owned()
    } else {
        "title.tmd".to_owned()
    };

    let (target, _) = commit_wiiu_zip_plan(
        &mut archive,
        &base_dir,
        &cache_key,
        &cache,
        &plan,
        needed_bytes,
        &launch_rel,
        &[],
        false,
    )?;
    Ok(target)
}

#[derive(Clone, Debug)]
enum WiiuAddonSource {
    Direct(PathBuf),
    Zip { zip_path: PathBuf, title_id: String },
}

#[derive(Clone, Debug)]
struct WiiuAddonCandidate {
    addon_title_id: String,
    kind: retrobox_domain::save::WiiuTitleKind,
    version: u16,
    complete: bool,
    unpacked_rank: u8,
    priority: (u8, u8, usize, String),
    source: WiiuAddonSource,
}

fn wiiu_nus_is_complete(tmd_path: &Path) -> bool {
    let Some(dir) = tmd_path.parent() else {
        return false;
    };
    let has_tik = retrobox_domain::find_ci_child(dir, "title.tik").is_some_and(|p| p.is_file());
    if !has_tik {
        return false;
    }
    let Ok(bytes) = std::fs::read(tmd_path) else {
        return false;
    };
    if bytes.len() < 4 {
        return false;
    }
    let sig_type = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let header_off = match sig_type {
        0x0001_0003 => 0x240usize,
        0x0001_0004 => 0x140usize,
        0x0001_0005 => 0x080usize,
        _ => return false,
    };
    let Some(cnt_slice) = bytes.get(header_off + 0x9E..header_off + 0xA0) else {
        return true;
    };
    let cnt = u16::from_be_bytes([cnt_slice[0], cnt_slice[1]]) as usize;
    let table_off = header_off + 0xC4 + 64 * 36;
    if cnt == 0 || bytes.len() < table_off + cnt * 48 {
        // 最小测试 TMD 可能不含内容表；至少要求存在 .app 文件
        return std::fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".app")
            });
    }
    for i in 0..cnt {
        let rec = &bytes[table_off + i * 48..table_off + (i + 1) * 48];
        let cid = u32::from_be_bytes([rec[0], rec[1], rec[2], rec[3]]);
        let expected_size = u64::from_be_bytes([
            rec[8], rec[9], rec[10], rec[11], rec[12], rec[13], rec[14], rec[15],
        ]);
        let app_name = format!("{cid:08x}.app");
        let Some(app_path) = retrobox_domain::find_ci_child(dir, &app_name) else {
            return false;
        };
        let Ok(meta) = std::fs::metadata(&app_path) else {
            return false;
        };
        if !meta.is_file() || meta.len() != expected_size {
            return false;
        }
    }
    true
}

fn resolve_wiiu_effective_base_title_id(path: &Path) -> Option<String> {
    use retrobox_domain::save::{extract_title_id_hint, wiiu_base_title_id};

    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        if let (Some(tid), _) = platforms::resolve_wiiu_nus_info(path) {
            if let Some(base) = wiiu_base_title_id(&tid) {
                return Some(base);
            }
        }
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext == "rpx"
        && path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
    {
        if let Some(root) = path.parent().and_then(|p| p.parent()) {
            if let (Some(tid), _) = platforms::resolve_wiiu_loadiine_info(root) {
                if let Some(base) = wiiu_base_title_id(&tid) {
                    return Some(base);
                }
            }
        }
    } else if ext == "wua" {
        let titles = platforms::list_wua_titles(path);
        if let Some((tid, _)) = titles
            .iter()
            .find(|(tid, _)| tid.starts_with("00050000"))
            .or_else(|| titles.first())
        {
            if let Some(base) = wiiu_base_title_id(tid) {
                return Some(base);
            }
        }
    }
    for name in std::iter::once(path.file_name())
        .chain((0..3).scan(path.parent(), |cur, _| {
            let next = (*cur)?;
            *cur = next.parent();
            Some(next.file_name())
        }))
        .flatten()
        .filter_map(|s| s.to_str())
    {
        if let Some(tid) = extract_title_id_hint("wiiu", name).and_then(|t| wiiu_base_title_id(&t))
        {
            return Some(tid);
        }
    }
    None
}

fn push_wiiu_addon_candidate(
    candidate_path: &Path,
    want_base_tid: &str,
    out: &mut Vec<WiiuAddonCandidate>,
) {
    use retrobox_domain::save::{classify_wiiu_title_id, wiiu_base_title_id, WiiuTitleKind};

    if candidate_path.is_dir() {
        if let Some(tmd) = platforms::is_wiiu_nus_dir(candidate_path) {
            push_wiiu_addon_candidate(&tmd, want_base_tid, out);
            return;
        }
        if let Some(addon_dir) = platforms::is_wiiu_loadiine_addon_dir(candidate_path) {
            let (tid_opt, ver) = platforms::resolve_wiiu_loadiine_info(&addon_dir);
            if let Some(tid) = tid_opt {
                let kind = classify_wiiu_title_id(&tid);
                if matches!(kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc)
                    && wiiu_base_title_id(&tid).as_deref() == Some(want_base_tid)
                {
                    out.push(WiiuAddonCandidate {
                        addon_title_id: tid,
                        kind,
                        version: ver,
                        complete: true,
                        unpacked_rank: 2,
                        priority: platforms::wiiu_entry_priority(&addon_dir),
                        source: WiiuAddonSource::Direct(addon_dir),
                    });
                }
            }
        }
        return;
    }

    if candidate_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        let (tid_opt, ver) = platforms::resolve_wiiu_nus_info(candidate_path);
        if let Some(tid) = tid_opt {
            let kind = classify_wiiu_title_id(&tid);
            if matches!(kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc)
                && wiiu_base_title_id(&tid).as_deref() == Some(want_base_tid)
            {
                out.push(WiiuAddonCandidate {
                    addon_title_id: tid,
                    kind,
                    version: ver,
                    complete: wiiu_nus_is_complete(candidate_path),
                    unpacked_rank: 1,
                    priority: platforms::wiiu_entry_priority(candidate_path),
                    source: WiiuAddonSource::Direct(candidate_path.to_path_buf()),
                });
            }
        }
        return;
    }

    let ext = candidate_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == "rpx"
        && candidate_path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
    {
        if let Some(root) = candidate_path.parent().and_then(|p| p.parent()) {
            push_wiiu_addon_candidate(root, want_base_tid, out);
        }
    } else if ext == "wua" {
        for (tid, ver) in platforms::list_wua_titles(candidate_path) {
            let kind = classify_wiiu_title_id(&tid);
            if matches!(kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc)
                && wiiu_base_title_id(&tid).as_deref() == Some(want_base_tid)
            {
                out.push(WiiuAddonCandidate {
                    addon_title_id: tid,
                    kind,
                    version: ver,
                    complete: true,
                    unpacked_rank: 3,
                    priority: platforms::wiiu_entry_priority(candidate_path),
                    source: WiiuAddonSource::Direct(candidate_path.to_path_buf()),
                });
            }
        }
    } else if ext == "zip" && platforms::sniff_zip_platform(candidate_path) == Some("wiiu") {
        if let Ok(file) = std::fs::File::open(candidate_path) {
            if let Ok(mut archive) = zip::ZipArchive::new(file) {
                if let Ok((_, _, dirs)) = scan_wiiu_zip_structure(&mut archive, candidate_path) {
                    for d in dirs {
                        if !matches!(d.kind, WiiuTitleKind::Update | WiiuTitleKind::Dlc) {
                            continue;
                        }
                        let Some(tid) = d.title_id else { continue };
                        if wiiu_base_title_id(&tid).as_deref() != Some(want_base_tid) {
                            continue;
                        }
                        out.push(WiiuAddonCandidate {
                            addon_title_id: tid.clone(),
                            kind: d.kind,
                            version: d.version,
                            complete: d.has_tik,
                            unpacked_rank: 0,
                            priority: platforms::wiiu_entry_priority(candidate_path),
                            source: WiiuAddonSource::Zip {
                                zip_path: candidate_path.to_path_buf(),
                                title_id: tid,
                            },
                        });
                    }
                }
            }
        }
    }
}

fn scan_wiiu_sibling_addons(
    dir: &Path,
    depth: usize,
    want_base_tid: &str,
    zip_budget: &mut usize,
    out: &mut Vec<WiiuAddonCandidate>,
) {
    if !dir.is_dir() {
        return;
    }
    if platforms::is_wiiu_nus_dir(dir).is_some()
        || platforms::is_wiiu_loadiine_dir(dir).is_some()
        || platforms::is_wiiu_loadiine_addon_dir(dir).is_some()
    {
        push_wiiu_addon_candidate(dir, want_base_tid, out);
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| {
                matches!(
                    n.to_string_lossy().to_ascii_lowercase().as_str(),
                    "bios"
                        | "vita3k"
                        | "ux0"
                        | "mlc01"
                        | "graphicpacks"
                        | "customgraphicpacks"
                        | "shadercache"
                        | "sysdata"
                )
            }) {
                continue;
            }
            scan_wiiu_sibling_addons(&p, depth - 1, want_base_tid, zip_budget, out);
        } else if p.is_file() {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if ext == "wua" {
                push_wiiu_addon_candidate(&p, want_base_tid, out);
            } else if ext == "zip" && *zip_budget > 0 {
                *zip_budget -= 1;
                push_wiiu_addon_candidate(&p, want_base_tid, out);
            }
        }
    }
}

/// 为即将启动的 Wii U 游戏发现并去重同一基础 Title ID 的更新档与 DLC（每种 Title ID 仅择优保留一条）。
pub(crate) fn resolve_wiiu_addon_paths(
    original_rom: &Path,
    effective_rom: &Path,
    embedded_addons: &[PathBuf],
    extra_hints: &[PathBuf],
) -> Vec<PathBuf> {
    use retrobox_domain::save::WiiuTitleKind;

    let Some(base_tid) = resolve_wiiu_effective_base_title_id(effective_rom)
        .or_else(|| resolve_wiiu_effective_base_title_id(original_rom))
    else {
        return Vec::new();
    };

    let mut candidates: Vec<WiiuAddonCandidate> = Vec::new();
    for p in embedded_addons {
        push_wiiu_addon_candidate(p, &base_tid, &mut candidates);
    }
    for p in extra_hints {
        push_wiiu_addon_candidate(p, &base_tid, &mut candidates);
    }
    if let Some(raw_hints) = std::env::var_os("RETROBOX_WIIU_ADDON_HINTS") {
        let s = raw_hints.to_string_lossy();
        for line in s.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                push_wiiu_addon_candidate(Path::new(trimmed), &base_tid, &mut candidates);
            }
        }
    }

    // 扫描原始游戏相邻目录（如 `游戏合集目录/{本体, Update v208, DLC}`），兼容独立文件直开。
    let mut search_roots: Vec<PathBuf> = Vec::new();
    let title_root = if original_rom
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("rpx"))
        && original_rom
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("code"))
    {
        original_rom.parent().and_then(|p| p.parent())
    } else if original_rom
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("title.tmd"))
    {
        original_rom.parent()
    } else {
        None
    };
    if let Some(wrapper) = title_root.and_then(|r| r.parent()) {
        search_roots.push(wrapper.to_path_buf());
    } else if let Some(parent) = original_rom.parent() {
        search_roots.push(parent.to_path_buf());
    }
    let mut zip_budget = 48usize;
    for root in search_roots {
        scan_wiiu_sibling_addons(&root, 2, &base_tid, &mut zip_budget, &mut candidates);
    }

    let mut best_by_tid: HashMap<String, WiiuAddonCandidate> = HashMap::new();
    for cand in candidates {
        let replace = best_by_tid.get(&cand.addon_title_id).is_none_or(|prev| {
            let key_new = (
                cand.complete,
                cand.version,
                cand.unpacked_rank,
                std::cmp::Reverse(&cand.priority),
            );
            let key_prev = (
                prev.complete,
                prev.version,
                prev.unpacked_rank,
                std::cmp::Reverse(&prev.priority),
            );
            key_new > key_prev
        });
        if replace {
            best_by_tid.insert(cand.addon_title_id.clone(), cand);
        }
    }

    let mut winners: Vec<WiiuAddonCandidate> = best_by_tid.into_values().collect();
    winners.sort_by_key(|c| {
        (
            if c.kind == WiiuTitleKind::Update { 0u8 } else { 1u8 },
            c.addon_title_id.clone(),
        )
    });

    let mut resolved = Vec::new();
    for w in winners {
        match w.source {
            WiiuAddonSource::Direct(p) => resolved.push(p),
            WiiuAddonSource::Zip { zip_path, title_id } => {
                if let Ok(extracted) = extract_zip_wiiu_addon(&zip_path, &title_id) {
                    resolved.push(extracted);
                }
            }
        }
    }
    resolved
}

fn apply_wiiu_addon_env(addon_paths: &[PathBuf]) {
    if addon_paths.is_empty() {
        std::env::remove_var("RETROBOX_WIIU_ADDON_PATHS");
    } else {
        let joined = addon_paths
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n");
        std::env::set_var("RETROBOX_WIIU_ADDON_PATHS", joined);
    }
}

/// 本地硬件回读的像素同时供重复帧缓存和呈现队列使用。
pub(crate) enum LocalFrame {
    Owned(VideoFrame),
    SharedRgba {
        pixels: Arc<Vec<u8>>,
        width: u32,
        height: u32,
        rotation: u32,
        duped: bool,
    },
    NativeAhb {
        ptr: usize,
        lease: Arc<retrobox_video::enhance::NativeSurfaceLease>,
        width: u32,
        height: u32,
        rotation: u32,
        duped: bool,
    },
}

impl LocalFrame {
    pub(crate) fn is_duped(&self) -> bool {
        matches!(
            self,
            Self::SharedRgba { duped: true, .. } | Self::NativeAhb { duped: true, .. }
        )
    }

    pub(crate) fn into_owned(self) -> VideoFrame {
        match self {
            Self::Owned(frame) => frame,
            Self::SharedRgba { pixels, width, height, rotation, .. } => VideoFrame {
                width,
                height,
                pitch: width as usize * 4,
                format: PixelFormat::Rgba8,
                rotation,
                pixels: Arc::unwrap_or_clone(pixels),
                io_surface_id: 0,
            },
            Self::NativeAhb { width, height, rotation, .. } => VideoFrame {
                width,
                height,
                pitch: 0,
                format: PixelFormat::Rgba8,
                rotation,
                pixels: Vec::new(),
                io_surface_id: 0,
            },
        }
    }
}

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

/// 平台无关的 Libretro 动态核心。加载时按平台档案校验扩展名与 ROM，
/// 加载 ROM 后读取 retro_get_system_av_info 供运行循环对齐采样率和帧率。
pub struct LibretroCore {
    _library: Option<Library>,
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
    deinited: bool,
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

/// 已与核心宿主解绑的动态库句柄；用于延后到曾执行过核心代码的线程完成退出及 TLS 清理后再 `dlclose`。
pub struct DetachedCoreLibrary {
    #[allow(dead_code)] // 仅持有所属 libloading::Library，直到所有工作线程退出后再随 Drop 释放。
    _library: Option<Library>,
}

unsafe impl Send for DetachedCoreLibrary {}

// 阶段 4：`LibretroCore` 会被移入后台模拟线程（`sim_thread.rs`）。
// 它的内部全是 DLL 句柄 / 函数指针 / 普通数据；libretro 回调本身是进程级
// 全局状态，所以「同一时刻只有一个线程碰它」由所有权保证（移入线程后
// 只能回到 UI 线程时 join 结束），不需要 Sync 的并发访问。
unsafe impl Send for LibretroCore {}

unsafe fn open_and_probe_with_slot(
    path: &Path,
    profile: &PlatformProfile,
    out_lib: &mut Option<Library>,
) -> Result<(SystemInfo, String), String> {
    let library = Library::new(path).map_err(|e| e.to_string())?;
    let library = out_lib.insert(library);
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
    Ok((info, identity))
}

unsafe fn open_and_probe(
    path: &Path,
    profile: &PlatformProfile,
) -> Result<(Library, SystemInfo, String), String> {
    let mut lib = None;
    let (info, identity) = open_and_probe_with_slot(path, profile, &mut lib)?;
    Ok((lib.unwrap(), info, identity))
}

impl LibretroCore {
    // FBNeo b59dfea reads the host clock during Neo Geo cartridge initialization,
    // before the first serialize call normally switches kNetGame on.
    pub fn init_fbneo_netplay_clock(&mut self) -> Result<(), String> {
        if self.identity != retrobox_domain::netplay::LAN_FBNEO_BUILD {
            return Err("未验证的 FBNeo 构建".into());
        }
        // SAFETY: this build exports int kNetGame. Only called before load_game
        // on the isolated worker's sole core thread, while the library is alive.
        unsafe {
            let lib = self._library.as_ref().ok_or("核心动态库已分离")?;
            let flag = lib
                .get::<*mut std::ffi::c_int>(b"kNetGame\0")
                .map_err(|_| "FBNeo 缺少联机时钟支持")?;
            if flag.is_null() {
                return Err("FBNeo 联机时钟不可用".into());
            }
            **flag = 1;
        }
        Ok(())
    }

    pub fn install_pgm_netplay_clock(&self) -> Result<(), String> {
        if self.identity != retrobox_domain::netplay::LAN_MAME_BUILD {
            return Err("未验证的 MAME 构建".into());
        }
        let lib = self._library.as_ref().ok_or("核心动态库已分离")?;
        super::pgm_clock::install(lib)
    }

    pub fn md_irq_address(&self) -> Option<u64> {
        // Only compare the address. Never call the core's internal callback.
        let lib = self._library.as_ref()?;
        unsafe { lib.get::<*const ()>(b"z80_irq_callback\0") }
            .ok()
            .map(|symbol| *symbol as usize as u64)
    }

    /// 仅探测动态库能否由 OS 加载器打开、导出 Libretro ABI v1 且声明支持该平台扩展名，
    /// 不调用 `retro_init()`，适用于无头 CI 对全 28 平台（26 核心）做依赖与签名验收。
    pub fn probe_abi(path: impl AsRef<Path>, profile: &PlatformProfile) -> Result<String, String> {
        let path = path.as_ref();
        // 部分核心（如 Ruffle）在 retro_get_system_info 初始化日志/STD 时会向当前线程登记
        // pthread_key TLS 析构器；在独立探测线程完成退出及 TLS 清理后再 dlclose，避免悬垂回调。
        let (lib_after_thread, result) = std::thread::scope(|s| {
            let handle = std::thread::Builder::new()
                .name("retro-probe".to_owned())
                .spawn_scoped(s, || {
                    let mut lib = None;
                    let res = unsafe {
                        open_and_probe_with_slot(path, profile, &mut lib).map(|(_info, id)| id)
                    };
                    (lib, res)
                });
            match handle {
                Ok(h) => h.join().unwrap_or_else(|_| (None, Err("probe 线程异常中止".into()))),
                Err(e) => (None, Err(e.to_string())),
            }
        });
        drop(lib_after_thread);
        result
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
            _library: Some(library),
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
            deinited: false,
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

    pub unsafe fn load_rom_with_display(
        &mut self,
        path: impl AsRef<Path>,
        display: retrobox_video::graphics::Options,
    ) -> Result<(), String> {
        let original_path = path.as_ref();
        let mut embedded_wiiu_addons: Vec<PathBuf> = Vec::new();
        let extracted = if zip_needs_extraction(&self.profile_id, original_path) {
            if self.profile_id == "wiiu" {
                emit_startup_progress(1, 18, "");
                let (target, addons) = extract_zip_wiiu_with_addons(original_path)?;
                embedded_wiiu_addons = addons;
                Some(target)
            } else if matches!(
                self.profile_id.as_str(),
                "saturn" | "ps1" | "segacd" | "dreamcast" | "pcfx"
            ) {
                emit_startup_progress(1, 28, "");
                Some(extract_zip_disc(original_path)?)
            } else {
                emit_startup_progress(1, 28, "");
                extract_zip_disc(original_path).ok()
            }
        } else {
            None
        };
        emit_startup_progress(2, 82, "");
        let effective_path = extracted.as_deref().unwrap_or(original_path);
        if self.profile_id == "wiiu" {
            let addon_paths = resolve_wiiu_addon_paths(
                original_path,
                effective_path,
                &embedded_wiiu_addons,
                &[],
            );
            apply_wiiu_addon_env(&addon_paths);
        } else {
            std::env::remove_var("RETROBOX_WIIU_ADDON_PATHS");
        }
        let size = std::fs::metadata(effective_path)
            .map(|meta| meta.len())
            .unwrap_or(0);
        // Vita3K 按路径自行读取归档，宿主只需校验文件头。
        let bytes = if size > platforms::LAZY_ROM_LIMIT
            || (self.profile_id == "psv" && self.need_fullpath)
        {
            Vec::new()
        } else {
            std::fs::read(effective_path).map_err(|e| e.to_string())?
        };
        self.load_with_display_inner(effective_path, bytes, display, false)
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
        self.load_with_display_inner(path, bytes, display, true)
    }

    unsafe fn load_with_display_inner(
        &mut self,
        path: impl AsRef<Path>,
        bytes: Vec<u8>,
        display: retrobox_video::graphics::Options,
        resolve_wiiu_addons: bool,
    ) -> Result<(), String> {
        if self.profile_id == "psv" {
            let system = super::callbacks::system_directory_path().unwrap_or_else(|| PathBuf::from("."));
            check_vita_storage(&system)?;
        }
        if self.game_loaded {
            self.unload_rom();
        }
        if resolve_wiiu_addons {
            if self.profile_id == "wiiu" {
                let addon_paths = resolve_wiiu_addon_paths(path.as_ref(), path.as_ref(), &[], &[]);
                apply_wiiu_addon_env(&addon_paths);
            } else {
                std::env::remove_var("RETROBOX_WIIU_ADDON_PATHS");
            }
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
        } else if internal_resolution_capability(&self.profile_id).is_some()
            || anisotropy_capability(&self.profile_id).is_some()
        {
            // Vita3K / Cemu / PCSX2 等核心在 retro_load_game / av_info 阶段读取画质设置；装卡前预写入。
            let _ = set_internal_resolution(&self.profile_id, display.internal);
            let _ = set_anisotropic_filtering(&self.profile_id, display.anisotropy);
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
            if (!is_zip || matches!(self.profile_id.as_str(), "psv" | "arcade")) && !valid {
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
                fps: super::callbacks::normalize_profile_fps(&self.profile_id, info.fps),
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
            st.last_sw_rgba = None;
            st.last_hw_rgba = None;
            st.last_hw_meta = None;
            st.last_hw_iosurface = None;
            st.last_hw_ahb = None;
            st.frame_dims = self
                .av_info
                .map(|a| (a.base_width, a.base_height))
                .unwrap_or((0, 0));
        }
        if let Some(set_controller_port) = self.set_controller_port {
            let env_devices = std::env::var("RETROBOX_PORT_DEVICES").ok();
            let parsed: Vec<Option<u32>> = env_devices
                .as_deref()
                .map(|raw| {
                    raw.split(',')
                        .map(|tok| tok.trim().parse::<u32>().ok())
                        .collect()
                })
                .unwrap_or_default();
            for port in 0..MAX_CONTROLLER_PORTS as u32 {
                // 优先应用用户针对本核心保存的控制器设备子类；Wii U 端口 1..3 默认映射 Pro 手柄。
                let default_dev = if self.profile_id == "wiiu" && port > 0 {
                    (1 << 8) | DEVICE_JOYPAD
                } else {
                    DEVICE_JOYPAD
                };
                let device = parsed
                    .get(port as usize)
                    .copied()
                    .flatten()
                    .unwrap_or(default_dev);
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
        self.unload_rom_impl(false);
    }

    unsafe fn unload_rom_impl(&mut self, deinit_before_teardown: bool) {
        reset_rumble();
        if let Ok(mut st) = callbacks().lock() {
            st.clear_audio();
        }
        let gl = hw_render_is_gl();
        let _gl_restore = if gl {
            Some(retrobox_video::gl_frontend::begin_teardown_restore_guard())
        } else {
            None
        };
        if self.game_loaded {
            // Libretro 规范：context_destroy 必须在 retro_unload_game 之前调用
            // （PPSSPP 等核心在 unload_game 内部释放核心态后不再容许二次销毁），
            // 而底层 GL/Vulkan 设备保留到 unload_game / deinit 完成后再销毁。
            self.destroy_hw_context();
            (self.unload_game)();
            self.game_loaded = false;
            self.av_info = None;
        }
        if deinit_before_teardown && !self.deinited {
            if gl && retrobox_video::gl_frontend::frontend_ready() {
                retrobox_video::gl_frontend::make_current();
            }
            (self.deinit)();
            self.deinited = true;
        }
        self.teardown_hw_frontend();
        clear_session_env_state();
        std::env::remove_var("RETROBOX_WIIU_ADDON_PATHS");
    }

    /// 卸载游戏并释放硬件渲染前端，但保留底层 `Library` 句柄交给调用方，
    /// 确保所有运行过核心代码的线程退出并跑完 TLS/pthread_key 析构后再 `dlclose`。
    pub unsafe fn unload_and_detach_library(&mut self) -> DetachedCoreLibrary {
        self.unload_rom_impl(true);
        DetachedCoreLibrary {
            _library: self._library.take(),
        }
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
                RETRO_HW_CONTEXT_OPENGL_CORE
                    | RETRO_HW_CONTEXT_OPENGLES3
                    | RETRO_HW_CONTEXT_OPENGLES_VERSION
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
        // 释放建置线程对 GL/EGL 上下文的当前绑定，确保随后派生的 SimThread（retrobox-sim）
        // 在首次运行帧时能够顺利抢占 EGLContext 而不触发 EGL_BAD_ACCESS。
        if hw_render_is_gl() {
            retrobox_video::gl_frontend::cgl_set(0);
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
        st.last_hw_ahb = None;
        st.sw_pending = None;
        st.last_sw_meta = None;
        st.last_sw_rgba = None;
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

    pub fn set_sensors(&self, sensors: &[SensorState; MAX_CONTROLLER_PORTS]) {
        apply_sensor_states(sensors);
    }

    pub fn set_controller_port_device(&self, port: u32, device_id: u32) -> bool {
        if port >= MAX_CONTROLLER_PORTS as u32 {
            return false;
        }
        if let Some(f) = self.set_controller_port {
            unsafe { f(port, device_id) };
            return true;
        }
        false
    }

    pub fn set_inputs(&self, ports: &[ControllerInput; MAX_CONTROLLER_PORTS]) {
        callbacks().lock().unwrap().set_ports(&self.profile_id, ports);
    }

    pub fn set_input(&self, buttons: u16) {
        let mut st = callbacks().lock().unwrap();
        let mut ports = st.ports;
        ports[0] = ControllerInput { buttons, ..Default::default() };
        st.set_ports(&self.profile_id, &ports);
    }

    pub unsafe fn run_frame(&self) -> (Option<VideoFrame>, AudioChunk) {
        let (frame, audio) = self.run_local_frame();
        (frame.map(LocalFrame::into_owned), audio)
    }

    pub(crate) unsafe fn run_local_frame(&self) -> (Option<LocalFrame>, AudioChunk) {
        let mut state = callbacks().lock().unwrap();
        state.frame = None;
        state.sw_pending = None;
        state.sw_duped = false;
        state.hw_frame = None;
        let _cb_scope = super::callbacks::enter_frame_callback_scope(&state);
        // Do NOT clear `state.audio_samples` here: cores with background execution threads
        // (such as PPSSPP with `useEmuThread` on GLES) emit `audio_sample_batch` between frames.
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
        super::callbacks::finish_frame_callback_scope(_cb_scope, &mut state.audio_samples);
        state.mouse_delta = (0, 0);
        let hw_frame = state.hw_frame.take();
        let sw_pending = state.sw_pending.take();
        let audio = AudioChunk {
            samples: state.take_audio(&self.profile_id),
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
        if sw_pending.is_some() {
            return (state.software_frame().map(|vf| {
                let (rgba, rw, rh) = crate::runtime::frame_into_rgba(vf);
                dedup_sw_rgba(&mut state.last_sw_rgba, rgba, rw, rh)
            }), audio);
        }
        if let Some(frame) = state.frame.take() {
            let (rgba, rw, rh) = crate::runtime::frame_into_rgba(frame);
            let local = dedup_sw_rgba(&mut state.last_sw_rgba, rgba, rw, rh);
            drop(state);
            return (Some(local), audio);
        }
        if sw_duped && hw_frame.is_none() && !hw_render_requested() {
            if let Some((pixels, width, height)) = &state.last_sw_rgba {
                return (
                    Some(LocalFrame::SharedRgba {
                        pixels: Arc::clone(pixels),
                        width: *width,
                        height: *height,
                        rotation: 0,
                        duped: true,
                    }),
                    audio,
                );
            }
            if let Some(dup) = state.software_frame() {
                return (Some(LocalFrame::Owned(dup)), audio);
            }
        }
        if let Some(hw) = hw_frame {
            let rotation = *super::context::session().rotation.lock().unwrap();
            let surface = |id, width, height| LocalFrame::Owned(VideoFrame {
                width,
                height,
                pitch: 0,
                format: PixelFormat::Rgba8,
                rotation,
                pixels: Vec::new(),
                io_surface_id: id,
            });
            if hw.duped {
                if hw_render_is_metal() {
                    if let Some((id, w, h)) = state.last_hw_iosurface {
                        return (Some(surface(id, w, h)), audio);
                    }
                }
                if !hw_render_is_gl() {
                    if let Some((ptr, ref lease, w, h)) = state.last_hw_ahb {
                        return (
                            Some(LocalFrame::NativeAhb {
                                ptr,
                                lease: Arc::clone(lease),
                                width: w,
                                height: h,
                                rotation,
                                duped: true,
                            }),
                            audio,
                        );
                    }
                }
                if let Some((pixels, width, height)) = &state.last_hw_rgba {
                    return (Some(LocalFrame::SharedRgba {
                        pixels: Arc::clone(pixels),
                        width: *width,
                        height: *height,
                        rotation,
                        duped: true,
                    }), audio);
                }
            } else {
                let readback = if hw_render_is_metal() {
                    let Some(mf) = retrobox_video::metal_frontend::take_submitted_frame() else {
                        return (None, audio);
                    };
                    let force_shm = std::env::var_os("RETROBOX_WIIU_METAL_SHM")
                        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                    if !force_shm {
                        state.last_hw_iosurface = Some((mf.io_surface_id, mf.width, mf.height));
                        state.last_hw_rgba = None;
                        state.last_hw_meta = Some((mf.width, mf.height, rotation));
                        return (Some(surface(mf.io_surface_id, mf.width, mf.height)), audio);
                    }
                    retrobox_video::metal_frontend::readback_iosurface_id_rgba(
                        mf.io_surface_id, mf.width, mf.height,
                    ).map(|rgba| (rgba, mf.width, mf.height))
                } else if hw_render_is_gl() {
                    let need = (hw.width as usize)
                        .saturating_mul(hw.height as usize)
                        .saturating_mul(4);
                    if need > 0 {
                        let mut reusable = take_pooled_hw_buf(&mut state.hw_buf_pool, need);
                        if retrobox_video::gl_frontend::read_opaque_pixels_into(
                            0,
                            hw.width,
                            hw.height,
                            &mut reusable,
                        ) {
                            Some((reusable, hw.width, hw.height))
                        } else {
                            if state.hw_buf_pool.len() < 6 {
                                state.hw_buf_pool.push(Arc::new(reusable));
                            }
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    #[cfg(target_os = "android")]
                    if (rotation & 3) == 0
                        && !std::env::var_os("RETROBOX_DISABLE_AHB")
                            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                    {
                        if let Some((ptr, lease, w, h)) =
                            retrobox_video::vulkan_frontend::readback_current_ahb(
                                hw.width, hw.height,
                            )
                        {
                            state.last_hw_iosurface = None;
                            state.last_hw_rgba = None;
                            state.last_hw_ahb = Some((ptr, Arc::clone(&lease), w, h));
                            state.last_hw_meta = Some((w, h, rotation));
                            return (
                                Some(LocalFrame::NativeAhb {
                                    ptr,
                                    lease,
                                    width: w,
                                    height: h,
                                    rotation,
                                    duped: false,
                                }),
                                audio,
                            );
                        }
                    }
                    state.last_hw_ahb = None;
                    let need = (hw.width as usize)
                        .saturating_mul(hw.height as usize)
                        .saturating_mul(4);
                    let mut reusable = take_pooled_hw_buf(&mut state.hw_buf_pool, need);
                    let can_repeat = need > 0
                        && matches!(self.profile_id.as_str(), "psv" | "wiiu" | "flash")
                        && state.last_hw_meta == Some((hw.width, hw.height, rotation))
                        && state.last_hw_rgba.as_ref().is_some_and(|(p, pw, ph)| {
                            *pw == hw.width && *ph == hw.height && p.len() == need
                        });
                    if can_repeat {
                        match retrobox_video::vulkan_frontend::readback_current_or_repeat(
                            hw.width,
                            hw.height,
                            &mut reusable,
                        ) {
                            Some(retrobox_video::vulkan_frontend::ReadbackDelivery::Repeat) => {
                                if state.hw_buf_pool.len() < 6 {
                                    state.hw_buf_pool.push(Arc::new(reusable));
                                }
                                let (prev, _, _) = state.last_hw_rgba.as_ref().unwrap();
                                return (
                                    Some(LocalFrame::SharedRgba {
                                        pixels: Arc::clone(prev),
                                        width: hw.width,
                                        height: hw.height,
                                        rotation,
                                        duped: true,
                                    }),
                                    audio,
                                );
                            }
                            Some(retrobox_video::vulkan_frontend::ReadbackDelivery::Written) => {
                                let pixels = Arc::new(reusable);
                                if state.hw_buf_pool.len() < 6 {
                                    state.hw_buf_pool.push(Arc::clone(&pixels));
                                }
                                state.last_hw_iosurface = None;
                                state.last_hw_rgba =
                                    Some((Arc::clone(&pixels), hw.width, hw.height));
                                state.last_hw_meta = Some((hw.width, hw.height, rotation));
                                return (
                                    Some(LocalFrame::SharedRgba {
                                        pixels,
                                        width: hw.width,
                                        height: hw.height,
                                        rotation,
                                        duped: false,
                                    }),
                                    audio,
                                );
                            }
                            None => None,
                        }
                    } else if need > 0 {
                        if let Some((w, h)) =
                            retrobox_video::vulkan_frontend::readback_current_into(
                                hw.width,
                                hw.height,
                                &mut reusable,
                            )
                        {
                            Some((reusable, w, h))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some((rgba, width, height)) = readback {
                    let prev_rot = state.last_hw_meta.map(|(_, _, r)| r);
                    if prev_rot == Some(rotation) {
                        let matched = state.last_hw_rgba.as_ref().and_then(|(prev, pw, ph)| {
                            (*pw == width
                                && *ph == height
                                && retrobox_video::vulkan_frontend::frames_identical(&rgba, prev))
                            .then(|| Arc::clone(prev))
                        });
                        if let Some(prev) = matched {
                            if state.hw_buf_pool.len() < 6 {
                                state.hw_buf_pool.push(Arc::new(rgba));
                            }
                            return (
                                Some(LocalFrame::SharedRgba {
                                    pixels: prev,
                                    width,
                                    height,
                                    rotation,
                                    duped: true,
                                }),
                                audio,
                            );
                        }
                    }
                    let pixels = Arc::new(rgba);
                    if state.hw_buf_pool.len() < 6 {
                        state.hw_buf_pool.push(Arc::clone(&pixels));
                    }
                    state.last_hw_iosurface = None;
                    state.last_hw_rgba = Some((Arc::clone(&pixels), width, height));
                    state.last_hw_meta = Some((width, height, rotation));
                    return (Some(LocalFrame::SharedRgba {
                        pixels,
                        width,
                        height,
                        rotation,
                        duped: false,
                    }), audio);
                }
            }
            drop(state);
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
        mut audio_buffer: Vec<i16>,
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
        // 上一帧的样本已写入 IPC 回复；仅在空闲时交换进复用缓冲，保留异步核心线程期间已推入的音频。
        audio_buffer.clear();
        if state.audio_samples.is_empty() {
            state.audio_samples = audio_buffer;
        } else {
            audio_buffer.extend_from_slice(&state.audio_samples);
            state.audio_samples = audio_buffer;
        }
        let _cb_scope = super::callbacks::enter_frame_callback_scope(&state);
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
        super::callbacks::finish_frame_callback_scope(_cb_scope, &mut state.audio_samples);
        state.mouse_delta = (0, 0);
        let hw_frame = state.hw_frame.take();
        let sw_pending = state.sw_pending.take();
        let audio = AudioChunk {
            samples: state.take_audio(&self.profile_id),
        };
        let sw_duped = state.sw_duped;
        state.sw_duped = false;

        if let Some((width, height, pitch, format, rotation)) = sw_pending {
            // 软件帧会替换宿主缓存，切回 Vulkan 时必须重新交付完整画面。
            state.last_hw_meta = None;
            state.last_hw_iosurface = None;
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
            if let Some((w, h, _, _, rot)) = state.last_sw_meta {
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
                        let need = (mf.width as usize)
                            .saturating_mul(mf.height as usize)
                            .saturating_mul(4);
                        if rot & 3 == 0 {
                            if let Some(dst) = shm_slot_fn(need) {
                                if retrobox_video::metal_frontend::readback_iosurface_id_rgba_into(
                                    mf.io_surface_id, mf.width, mf.height, dst,
                                ) {
                                    state.last_hw_iosurface = None;
                                    state.last_hw_meta = Some((mf.width, mf.height, 0));
                                    return (WorkerFrame::DirectShm {
                                        width: mf.width,
                                        height: mf.height,
                                        rotation: 0,
                                    }, audio);
                                }
                            }
                        }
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
                        if retrobox_video::gl_frontend::read_opaque_pixels_into(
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
                        retrobox_video::gl_frontend::read_opaque_pixels(0, hw.width, hw.height)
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
                        use retrobox_video::vulkan_frontend::{self, ReadbackDelivery};
                        // Vita3K 的 Vulkan 呈现线程会在没有新游戏画面时重新提交同一图像。
                        let delivery = if matches!(self.profile_id.as_str(), "psv" | "wiiu" | "flash")
                            && state.last_hw_meta == Some((hw.width, hw.height, 0))
                        {
                            vulkan_frontend::readback_current_or_repeat(hw.width, hw.height, dst)
                        } else {
                            vulkan_frontend::readback_current_into(hw.width, hw.height, dst)
                                .map(|_| ReadbackDelivery::Written)
                        };
                        if let Some(delivery) = delivery {
                            let (width, height) = (hw.width, hw.height);
                            state.last_hw_meta = Some((width, height, 0));
                            let frame = match delivery {
                                ReadbackDelivery::Written => WorkerFrame::DirectShm {
                                    width, height, rotation: 0,
                                },
                                ReadbackDelivery::Repeat => WorkerFrame::Duped {
                                    width, height, rotation: 0,
                                },
                            };
                            return (frame, audio);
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
            callbacks().lock().unwrap().clear_audio();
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
            self.unload_rom_impl(true);
        }
    }
}

fn take_pooled_hw_buf(pool: &mut Vec<Arc<Vec<u8>>>, need: usize) -> Vec<u8> {
    let mut pooled_idx = None;
    for (idx, arc) in pool.iter().enumerate() {
        if Arc::strong_count(arc) == 1 {
            pooled_idx = Some(idx);
            break;
        }
    }
    let mut buf = pooled_idx
        .map(|idx| pool.swap_remove(idx))
        .and_then(|arc| Arc::try_unwrap(arc).ok())
        .unwrap_or_default();
    if buf.len() != need {
        buf.resize(need, 0);
    }
    buf
}

fn dedup_sw_rgba(
    cache: &mut Option<(Arc<Vec<u8>>, u32, u32)>,
    rgba: Vec<u8>,
    width: u32,
    height: u32,
) -> LocalFrame {
    if let Some((prev, pw, ph)) = cache {
        if *pw == width
            && *ph == height
            && retrobox_video::vulkan_frontend::frames_identical(&rgba, prev)
        {
            return LocalFrame::SharedRgba {
                pixels: Arc::clone(prev),
                width,
                height,
                rotation: 0,
                duped: true,
            };
        }
    }
    let pixels = Arc::new(rgba);
    *cache = Some((Arc::clone(&pixels), width, height));
    LocalFrame::SharedRgba {
        pixels,
        width,
        height,
        rotation: 0,
        duped: false,
    }
}

#[cfg(test)]
mod local_frame_dedup_tests {
    use super::*;

    #[test]
    fn identical_frames_reuse_arc_and_set_duped_flag() {
        let mut cache = None;
        let first = dedup_sw_rgba(&mut cache, vec![7u8; 64], 4, 4);
        assert!(!first.is_duped());

        let second = dedup_sw_rgba(&mut cache, vec![7u8; 64], 4, 4);
        assert!(second.is_duped());
        if let (
            LocalFrame::SharedRgba { pixels: p1, .. },
            LocalFrame::SharedRgba { pixels: p2, .. },
        ) = (&first, &second)
        {
            assert!(Arc::ptr_eq(p1, p2));
        } else {
            panic!("expected SharedRgba frames");
        }

        let mut changed_buf = vec![7u8; 64];
        changed_buf[63] = 9;
        let third = dedup_sw_rgba(&mut cache, changed_buf, 4, 4);
        assert!(!third.is_duped());
    }
}
