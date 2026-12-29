//! 进程树清理、异步回收与存档目录屏障。

use super::*;

#[cfg(unix)]
unsafe extern "C" {
    fn _exit(status: std::ffi::c_int) -> !;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn proc_listpids(
        r#type: u32,
        typeinfo: u32,
        buffer: *mut std::ffi::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
    fn proc_listchildpids(
        ppid: libc::pid_t,
        buffer: *mut std::ffi::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
}

#[cfg(target_os = "macos")]
pub(super) fn collect_macos_pids(
    returns_bytes: bool,
    list_fn: impl Fn(&mut [libc::pid_t]) -> libc::c_int,
) -> Vec<libc::pid_t> {
    let mut cap = 256usize;
    for _ in 0..4 {
        let mut buf = vec![0 as libc::pid_t; cap];
        let raw = list_fn(&mut buf);
        if raw <= 0 {
            return Vec::new();
        }
        // Apple XNU 实测：proc_listpids 返回字节数，而 proc_listchildpids 直接返回 PID 个数。
        let count = if returns_bytes {
            (raw as usize) / std::mem::size_of::<libc::pid_t>()
        } else {
            raw as usize
        };
        if count < cap {
            buf.truncate(count);
            return buf;
        }
        cap *= 2;
    }
    Vec::new()
}

#[cfg(target_os = "macos")]
pub(super) fn collect_unix_worker_descendants(
    my_pid: libc::pid_t,
    my_pgid: libc::pid_t,
) -> Vec<libc::pid_t> {
    use std::collections::{BTreeSet, VecDeque};
    const PROC_PGRP_ONLY: u32 = 2;

    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(my_pid);
    while let Some(ppid) = queue.pop_front() {
        let children = collect_macos_pids(false, |buf| unsafe {
            proc_listchildpids(
                ppid,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
            )
        });
        for child in children {
            if child > 1 && child != my_pid && seen.insert(child) {
                queue.push_back(child);
            }
        }
    }
    if my_pgid == my_pid && my_pid > 1 {
        let group_pids = collect_macos_pids(true, |buf| unsafe {
            proc_listpids(
                PROC_PGRP_ONLY,
                my_pgid as u32,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
            )
        });
        for pid in group_pids {
            if pid > 1 && pid != my_pid {
                seen.insert(pid);
            }
        }
    }
    seen.into_iter().collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn parse_proc_stat_ppid_pgrp(stat: &str) -> Option<(libc::pid_t, libc::pid_t)> {
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 1..)?.trim_start();
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse::<libc::pid_t>().ok()?;
    let pgrp = fields.next()?.parse::<libc::pid_t>().ok()?;
    Some((ppid, pgrp))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn collect_unix_worker_descendants(
    my_pid: libc::pid_t,
    my_pgid: libc::pid_t,
) -> Vec<libc::pid_t> {
    use std::collections::{BTreeSet, HashMap, VecDeque};

    let mut children_by_ppid: HashMap<libc::pid_t, Vec<libc::pid_t>> = HashMap::new();
    let mut pgrp_matches = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(pid) = name.parse::<libc::pid_t>() else {
            continue;
        };
        if pid <= 1 || pid == my_pid {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((ppid, pgrp)) = parse_proc_stat_ppid_pgrp(&stat) else {
            continue;
        };
        children_by_ppid.entry(ppid).or_default().push(pid);
        if my_pgid == my_pid && my_pid > 1 && pgrp == my_pgid {
            pgrp_matches.push(pid);
        }
    }
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(my_pid);
    for pid in pgrp_matches {
        if seen.insert(pid) {
            queue.push_back(pid);
        }
    }
    while let Some(ppid) = queue.pop_front() {
        if let Some(children) = children_by_ppid.get(&ppid) {
            for &child in children {
                if child > 1 && child != my_pid && seen.insert(child) {
                    queue.push_back(child);
                }
            }
        }
    }
    seen.into_iter().collect()
}

#[cfg(unix)]
pub(super) fn kill_worker_descendants() {
    let my_pid = unsafe { libc::getpid() };
    if my_pid <= 1 {
        return;
    }
    let my_pgid = unsafe { libc::getpgrp() };
    for _ in 0..2 {
        let pids = collect_unix_worker_descendants(my_pid, my_pgid);
        if pids.is_empty() {
            break;
        }
        for pid in pids {
            if pid > 1 && pid != my_pid {
                unsafe {
                    let _ = libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        unsafe {
            while libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) > 0 {}
        }
    }
}

/// 以绕过 C/C++ `atexit` / `__cxa_finalize` / `DllMain` 析构函数的方式立即结束 worker 进程，
/// 避免动态加载核心（如 Flycast / Citra / melonDS）在进程退出阶段死锁或崩溃；
/// 退出前先清杀核心派生的所有子/孙进程（如 FreeJ2ME 的 `java` 子进程）。
pub fn exit_worker(status: i32) -> ! {
    #[cfg(unix)]
    unsafe {
        kill_worker_descendants();
        _exit(status);
    }
    #[cfg(windows)]
    {
        win_backend::terminate_self(status);
    }
    #[cfg(not(any(unix, windows)))]
    std::process::exit(status);
}

#[cfg(unix)]
pub(super) fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        // 先杀独立会话进程组（含 FreeJ2ME 等再派生的 java 子进程）。
        let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        let _ = libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
}

static ACTIVE_SAVE_REAPERS: OnceLock<Mutex<HashMap<PathBuf, Arc<(Mutex<usize>, Condvar)>>>> =
    OnceLock::new();

pub(super) fn normalize_save_dir_key(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

pub(super) struct SaveReaperTicket {
    key: PathBuf,
    gate: Arc<(Mutex<usize>, Condvar)>,
}

impl Drop for SaveReaperTicket {
    fn drop(&mut self) {
        let map = ACTIVE_SAVE_REAPERS.get_or_init(|| Mutex::new(HashMap::new()));
        // Registration and last-ticket removal both lock the map before the counter.
        let mut guard = map.lock().unwrap();
        let (lock, cvar) = &*self.gate;
        let mut count = lock.lock().unwrap();
        *count = count.saturating_sub(1);
        if *count == 0
            && guard
                .get(&self.key)
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.gate))
        {
            guard.remove(&self.key);
        }
        cvar.notify_all();
    }
}

#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
pub(super) fn acquire_save_reaper_ticket(dir: &Path) -> SaveReaperTicket {
    let key = normalize_save_dir_key(dir);
    let map = ACTIVE_SAVE_REAPERS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap();
    let gate = guard
        .entry(key.clone())
        .or_insert_with(|| Arc::new((Mutex::new(0), Condvar::new())))
        .clone();
    *gate.0.lock().unwrap() += 1;
    SaveReaperTicket { key, gate }
}

pub(crate) fn wait_for_active_save_reapers(dir: &Path, timeout: Duration) -> bool {
    let key = normalize_save_dir_key(dir);
    let Some(map) = ACTIVE_SAVE_REAPERS.get() else {
        return true;
    };
    let gate = {
        let guard = map.lock().unwrap();
        guard.get(&key).cloned()
    };
    let Some(gate) = gate else {
        return true;
    };
    let (lock, cvar) = &*gate;
    let mut count = lock.lock().unwrap();
    let deadline = Instant::now() + timeout;
    while *count > 0 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        // A platform timeout may be rounded to timer ticks. Recheck both the
        // predicate and the monotonic deadline even after a reported timeout.
        count = cvar.wait_timeout(count, remaining).unwrap().0;
    }
    true
}

#[cfg(any(unix, windows))]
pub(super) fn reap_child_and_tree(child: Option<SpawnedChild>, actor: Option<JoinHandle<()>>) {
    reap_child_and_tree_with_policy(child, actor, None, DEFAULT_QUIT_GRACE_WINDOW, None);
}

#[cfg(any(unix, windows))]
pub(super) fn reap_child_and_tree_with_shutdown(
    child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
) {
    reap_child_and_tree_with_policy(
        child,
        actor,
        shutdown_handle,
        DEFAULT_QUIT_GRACE_WINDOW,
        None,
    );
}

#[cfg(any(unix, windows))]
pub(super) fn reap_child_and_tree_with_policy(
    mut child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
    quit_grace: Duration,
    _save_ticket: Option<SaveReaperTicket>,
) {
    if let Some(fd) = shutdown_handle {
        // 先给 actor 线程短暂窗口把 `[QUIT]` 写入 worker，再于超时后强制断开阻塞读。
        let quit_deadline = Instant::now() + Duration::from_millis(60);
        while actor.as_ref().is_some_and(|handle| !handle.is_finished())
            && Instant::now() < quit_deadline
        {
            thread::sleep(Duration::from_millis(4));
        }
        if actor.as_ref().is_some_and(|handle| !handle.is_finished()) {
            cancel_shutdown_handle(&fd);
        }
    }
    if let Some(mut spawned) = child.take() {
        let c = &mut spawned.child;
        let pid = c.id();
        let until = Instant::now() + quit_grace;
        let mut exited = false;
        while Instant::now() < until {
            match c.try_wait() {
                Ok(Some(_)) => {
                    exited = true;
                    break;
                }
                Ok(None) => thread::sleep(Duration::from_millis(4)),
                Err(_) => break,
            }
        }
        // 即使 worker 在优雅窗口内自行退出（包括崩溃/正常 _exit），
        // 也必须无条件清杀其进程组/Job 内的派生子进程（如 FreeJ2ME 的 java 子进程）。
        #[cfg(unix)]
        {
            if exited {
                unsafe {
                    let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                }
            } else {
                kill_process_tree(pid);
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        #[cfg(windows)]
        {
            let _ = pid;
            if let Some(job) = spawned.job.as_ref() {
                job.terminate();
            }
            if !exited {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    if let Some(join) = actor {
        let _ = join.join();
    }
}

#[cfg(any(unix, windows))]
pub(super) fn spawn_reaper(child: Option<SpawnedChild>, actor: Option<JoinHandle<()>>) -> Option<JoinHandle<()>> {
    spawn_reaper_with_shutdown(child, actor, None)
}

#[cfg(any(unix, windows))]
pub(super) fn spawn_reaper_with_shutdown(
    child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
) -> Option<JoinHandle<()>> {
    spawn_reaper_with_policy(
        child,
        actor,
        shutdown_handle,
        DEFAULT_QUIT_GRACE_WINDOW,
        None,
    )
}

#[cfg(any(unix, windows))]
pub(super) fn spawn_reaper_with_policy(
    child: Option<SpawnedChild>,
    actor: Option<JoinHandle<()>>,
    shutdown_handle: Option<ShutdownHandle>,
    quit_grace: Duration,
    save_ticket: Option<SaveReaperTicket>,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("retrobox-worker-reaper".to_owned())
        .spawn(move || {
            reap_child_and_tree_with_policy(child, actor, shutdown_handle, quit_grace, save_ticket)
        })
        .ok()
}
