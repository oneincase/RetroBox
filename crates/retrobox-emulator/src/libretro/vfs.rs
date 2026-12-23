//! Libretro VFS v3 接口实现（RETRO_ENVIRONMENT_GET_VFS_INTERFACE = 65581），
//! 将核心文件/目录操作映射到 `std::fs`（ruffle / PPSSPP 等核心依赖）。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::PathBuf;

pub(super) const ENV_GET_VFS_INTERFACE: u32 = 65581;
const VFS_ACCESS_READ: u32 = 1;
const VFS_ACCESS_WRITE: u32 = 2;
const VFS_ACCESS_READ_WRITE: u32 = 3;
const VFS_ACCESS_UPDATE_EXISTING: u32 = 4;
const VFS_STAT_IS_VALID: u32 = 1;
const VFS_STAT_IS_DIRECTORY: u32 = 2;

struct VfsFile {
    file: std::fs::File,
    path: CString,
}

struct VfsDir {
    entries: Vec<(String, bool)>,
    cursor: usize,
    last_name: CString,
}

unsafe fn vfs_file<'a>(h: *mut retro_vfs_file_handle) -> Option<&'a mut VfsFile> {
    (h as *mut VfsFile).as_mut()
}

unsafe fn vfs_dir<'a>(h: *mut retro_vfs_dir_handle) -> Option<&'a mut VfsDir> {
    (h as *mut VfsDir).as_mut()
}

unsafe fn cpath(p: *const c_char) -> Option<PathBuf> {
    if p.is_null() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsStr::new(
        CStr::from_ptr(p).to_str().ok()?,
    )))
}

unsafe extern "C" fn vfs_get_path(h: *mut retro_vfs_file_handle) -> *const c_char {
    match vfs_file(h) {
        Some(f) => f.path.as_ptr(),
        None => std::ptr::null(),
    }
}

unsafe extern "C" fn vfs_open(
    path: *const c_char,
    mode: u32,
    _hints: u32,
) -> *mut retro_vfs_file_handle {
    let Some(p) = cpath(path) else {
        return std::ptr::null_mut();
    };
    let mut opts = std::fs::OpenOptions::new();
    match mode & (VFS_ACCESS_READ | VFS_ACCESS_WRITE) {
        VFS_ACCESS_READ => {
            opts.read(true);
        }
        VFS_ACCESS_WRITE => {
            opts.write(true);
            if mode & VFS_ACCESS_UPDATE_EXISTING == 0 {
                opts.truncate(true).create(true);
            }
        }
        VFS_ACCESS_READ_WRITE => {
            opts.read(true).write(true);
            if mode & VFS_ACCESS_UPDATE_EXISTING == 0 {
                opts.create(true);
            }
        }
        _ => return std::ptr::null_mut(),
    }
    match opts.open(&p) {
        Ok(file) => Box::into_raw(Box::new(VfsFile {
            file,
            path: CString::new(p.to_string_lossy().as_bytes()).unwrap_or_default(),
        })) as *mut retro_vfs_file_handle,
        Err(_) => std::ptr::null_mut(),
    }
}

unsafe extern "C" fn vfs_close(h: *mut retro_vfs_file_handle) -> c_int {
    if h.is_null() {
        return -1;
    }
    drop(Box::from_raw(h as *mut VfsFile));
    0
}

unsafe extern "C" fn vfs_size(h: *mut retro_vfs_file_handle) -> i64 {
    vfs_file(h)
        .and_then(|f| f.file.metadata().ok())
        .map(|m| m.len() as i64)
        .unwrap_or(-1)
}

unsafe extern "C" fn vfs_tell(h: *mut retro_vfs_file_handle) -> i64 {
    use std::io::Seek;
    vfs_file(h)
        .and_then(|f| f.file.stream_position().ok())
        .map(|p| p as i64)
        .unwrap_or(-1)
}

unsafe extern "C" fn vfs_seek(h: *mut retro_vfs_file_handle, offset: i64, whence: c_int) -> i64 {
    use std::io::{Seek, SeekFrom};
    let Some(f) = vfs_file(h) else { return -1 };
    let pos = match whence {
        0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return -1,
    };
    match f.file.seek(pos) {
        // 成功必须返回 0 —— 这是 RetroArch VFS 实现的实际约定（libretro.h 注释
        // 写"返回新位置"与事实不符）。PPSSPP 的 filestream 包装用
        // `filestream_seek(...) != 0 ? -1 : 0` 判失败；返回新位置会让它以为
        // seek 失败 → File::GetFileSize 得 0 → "File is too small to read the
        // header."，PSP ISO 无法启动（2026-12-23 实测）。位置查询走 vfs_tell。
        Ok(_) => 0,
        Err(_) => -1,
    }
}

unsafe extern "C" fn vfs_read(h: *mut retro_vfs_file_handle, buf: *mut c_void, len: u64) -> i64 {
    use std::io::Read;
    let Some(f) = vfs_file(h) else { return -1 };
    if buf.is_null() {
        return -1;
    }
    let slice = std::slice::from_raw_parts_mut(buf as *mut u8, len as usize);
    match f.file.read(slice) {
        Ok(n) => n as i64,
        Err(_) => -1,
    }
}

unsafe extern "C" fn vfs_write(
    h: *mut retro_vfs_file_handle,
    buf: *const c_void,
    len: u64,
) -> i64 {
    use std::io::Write;
    let Some(f) = vfs_file(h) else { return -1 };
    if buf.is_null() {
        return -1;
    }
    let slice = std::slice::from_raw_parts(buf as *const u8, len as usize);
    match f.file.write(slice) {
        Ok(n) => n as i64,
        Err(_) => -1,
    }
}

unsafe extern "C" fn vfs_flush(h: *mut retro_vfs_file_handle) -> c_int {
    use std::io::Write;
    match vfs_file(h).and_then(|f| f.file.flush().ok()) {
        Some(_) => 0,
        None => -1,
    }
}

unsafe extern "C" fn vfs_remove(path: *const c_char) -> c_int {
    match cpath(path).map(std::fs::remove_file) {
        Some(Ok(_)) => 0,
        _ => -1,
    }
}

unsafe extern "C" fn vfs_rename(a: *const c_char, b: *const c_char) -> c_int {
    match (cpath(a), cpath(b)) {
        (Some(a), Some(b)) => match std::fs::rename(a, b) {
            Ok(_) => 0,
            Err(_) => -1,
        },
        _ => -1,
    }
}

unsafe extern "C" fn vfs_truncate(h: *mut retro_vfs_file_handle, len: i64) -> i64 {
    let Some(f) = vfs_file(h) else { return -1 };
    match f.file.set_len(len as u64) {
        Ok(_) => 0,
        Err(_) => -1,
    }
}

unsafe extern "C" fn vfs_stat(path: *const c_char, size: *mut i32) -> c_int {
    let Some(p) = cpath(path) else { return 0 };
    let Ok(meta) = std::fs::metadata(&p) else {
        return 0;
    };
    if !size.is_null() {
        *size = meta.len() as i32;
    }
    let mut flags = VFS_STAT_IS_VALID as c_int;
    if meta.is_dir() {
        flags |= VFS_STAT_IS_DIRECTORY as c_int;
    }
    flags
}

unsafe extern "C" fn vfs_mkdir(dir: *const c_char) -> c_int {
    let Some(p) = cpath(dir) else { return -1 };
    if p.is_dir() {
        return -2;
    }
    match std::fs::create_dir(&p) {
        Ok(_) => 0,
        Err(_) => -1,
    }
}

unsafe extern "C" fn vfs_opendir(
    dir: *const c_char,
    _include_hidden: bool,
) -> *mut retro_vfs_dir_handle {
    let Some(p) = cpath(dir) else {
        return std::ptr::null_mut();
    };
    let Ok(rd) = std::fs::read_dir(&p) else {
        return std::ptr::null_mut();
    };
    let mut entries: Vec<(String, bool)> = rd
        .filter_map(|e| e.ok())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.file_type().map(|t| t.is_dir()).unwrap_or(false),
            )
        })
        .collect();
    entries.sort();
    Box::into_raw(Box::new(VfsDir {
        entries,
        cursor: 0,
        last_name: CString::default(),
    })) as *mut retro_vfs_dir_handle
}

unsafe extern "C" fn vfs_readdir(h: *mut retro_vfs_dir_handle) -> bool {
    let Some(d) = vfs_dir(h) else { return false };
    if d.cursor >= d.entries.len() {
        return false;
    }
    d.last_name = CString::new(d.entries[d.cursor].0.as_bytes()).unwrap_or_default();
    d.cursor += 1;
    true
}

unsafe extern "C" fn vfs_dirent_get_name(h: *mut retro_vfs_dir_handle) -> *const c_char {
    match vfs_dir(h) {
        Some(d) => d.last_name.as_ptr(),
        None => std::ptr::null(),
    }
}

unsafe extern "C" fn vfs_dirent_is_dir(h: *mut retro_vfs_dir_handle) -> bool {
    match vfs_dir(h) {
        Some(d) if d.cursor > 0 && d.cursor <= d.entries.len() => d.entries[d.cursor - 1].1,
        _ => false,
    }
}

unsafe extern "C" fn vfs_closedir(h: *mut retro_vfs_dir_handle) -> c_int {
    if h.is_null() {
        return -1;
    }
    drop(Box::from_raw(h as *mut VfsDir));
    0
}

#[repr(C)]
pub(super) struct RetroVfsInterface {
    get_path: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> *const c_char>,
    open: Option<unsafe extern "C" fn(*const c_char, u32, u32) -> *mut retro_vfs_file_handle>,
    close: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> c_int>,
    size: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> i64>,
    tell: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> i64>,
    seek: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, i64, c_int) -> i64>,
    read: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, *mut c_void, u64) -> i64>,
    write: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, *const c_void, u64) -> i64>,
    flush: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> c_int>,
    remove: Option<unsafe extern "C" fn(*const c_char) -> c_int>,
    rename: Option<unsafe extern "C" fn(*const c_char, *const c_char) -> c_int>,
    truncate: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, i64) -> i64>,
    stat: Option<unsafe extern "C" fn(*const c_char, *mut i32) -> c_int>,
    mkdir: Option<unsafe extern "C" fn(*const c_char) -> c_int>,
    opendir: Option<unsafe extern "C" fn(*const c_char, bool) -> *mut retro_vfs_dir_handle>,
    readdir: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> bool>,
    dirent_get_name: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> *const c_char>,
    dirent_is_dir: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> bool>,
    closedir: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> c_int>,
}

pub(super) static VFS_INTERFACE: RetroVfsInterface = RetroVfsInterface {
    get_path: Some(vfs_get_path),
    open: Some(vfs_open),
    close: Some(vfs_close),
    size: Some(vfs_size),
    tell: Some(vfs_tell),
    seek: Some(vfs_seek),
    read: Some(vfs_read),
    write: Some(vfs_write),
    flush: Some(vfs_flush),
    remove: Some(vfs_remove),
    rename: Some(vfs_rename),
    truncate: Some(vfs_truncate),
    stat: Some(vfs_stat),
    mkdir: Some(vfs_mkdir),
    opendir: Some(vfs_opendir),
    readdir: Some(vfs_readdir),
    dirent_get_name: Some(vfs_dirent_get_name),
    dirent_is_dir: Some(vfs_dirent_is_dir),
    closedir: Some(vfs_closedir),
};

#[repr(C)]
pub(super) struct retro_vfs_interface_info {
    pub(super) required_interface_version: u32,
    pub(super) iface: *const RetroVfsInterface,
}

#[repr(C)]
pub(super) struct retro_vfs_file_handle {
    _unused: [u8; 0],
}

#[repr(C)]
pub(super) struct retro_vfs_dir_handle {
    _unused: [u8; 0],
}

#[cfg(test)]
mod tests {
    use super::*;

    /// VFS seek 成功必须返回 0（RetroArch 的实现约定；libretro.h 注释的"返回
    /// 新位置"与事实不符）。返回新位置会让 PPSSPP 的 filestream 包装以为 seek
    /// 失败 → GetFileSize=0 → "File is too small to read the header."。
    #[test]
    fn vfs_seek_returns_zero_on_success_and_tell_tracks_position() {
        let path =
            std::env::temp_dir().join(format!("retrobox-vfs-seek-{}.bin", std::process::id()));
        std::fs::write(&path, [0u8; 64]).unwrap();
        let c = CString::new(path.to_string_lossy().as_bytes()).unwrap();
        unsafe {
            let h = vfs_open(c.as_ptr(), VFS_ACCESS_READ, 0);
            assert!(!h.is_null());
            assert_eq!(vfs_seek(h, 0, 2), 0);
            assert_eq!(vfs_tell(h), 64);
            assert_eq!(vfs_seek(h, 8, 0), 0);
            assert_eq!(vfs_tell(h), 8);
            assert_eq!(vfs_seek(h, 4, 1), 0);
            assert_eq!(vfs_tell(h), 12);
            assert_eq!(vfs_seek(h, -1, 0), -1);
            vfs_close(h);
        }
        let _ = std::fs::remove_file(path);
    }
}
