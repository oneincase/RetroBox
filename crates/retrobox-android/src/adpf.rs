//! Android ADPF (`APerformanceHint`) 性能提示会话动态绑定（API 33+ NDK `libandroid.so`）。
//!
//! - 启动期动态解析 `APerformanceHint_*`；低版本或设备不支持时静默退化为零开销空操作。
//! - 同时注册 `retrobox-sim` 与 `retro-session` 两个热线程 TID，按帧报告实际耗时驱动调频器按预算调频。

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn target_work_ns_for_fps_speed(fps: f64, speed: u32) -> i64 {
    let eff_fps = (fps.max(15.0) * f64::from(speed.clamp(1, 4))).clamp(15.0, 240.0);
    // 预留约 15% 余量通知调度器在截止时间前完成关键帧工作。
    let ns = (1_000_000_000.0 / eff_fps) * 0.85;
    (ns.round() as i64).clamp(2_000_000, 66_000_000)
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn clamp_actual_work_ns(ns: u128) -> i64 {
    i64::try_from(ns.clamp(500_000, 200_000_000)).unwrap_or(200_000_000)
}

#[cfg(target_os = "android")]
mod imp {
    use std::ffi::{c_char, c_void};

    type GetManagerFn = unsafe extern "C" fn() -> *mut c_void;
    type CreateSessionFn = unsafe extern "C" fn(*mut c_void, *const i32, usize, i64) -> *mut c_void;
    type ReportActualWorkFn = unsafe extern "C" fn(*mut c_void, i64) -> i32;
    type UpdateTargetWorkFn = unsafe extern "C" fn(*mut c_void, i64) -> i32;
    type CloseSessionFn = unsafe extern "C" fn(*mut c_void);

    struct AdpfVtable {
        _lib: *mut c_void,
        get_manager: GetManagerFn,
        create_session: CreateSessionFn,
        report_actual: ReportActualWorkFn,
        update_target: UpdateTargetWorkFn,
        close_session: CloseSessionFn,
    }

    unsafe impl Send for AdpfVtable {}
    unsafe impl Sync for AdpfVtable {}

    unsafe fn sym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Option<T> {
        let ptr = libc::dlsym(lib, name.as_ptr().cast::<c_char>());
        (!ptr.is_null()).then(|| std::mem::transmute_copy(&ptr))
    }

    fn vtable() -> Option<&'static AdpfVtable> {
        static TABLE: std::sync::OnceLock<Option<AdpfVtable>> = std::sync::OnceLock::new();
        TABLE
            .get_or_init(|| unsafe {
                let lib = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if lib.is_null() {
                    return None;
                }
                let get_manager = sym(lib, b"APerformanceHint_getManager\0")?;
                let create_session = sym(lib, b"APerformanceHint_createSession\0")?;
                let report_actual = sym(lib, b"APerformanceHint_reportActualWorkDuration\0")?;
                let update_target = sym(lib, b"APerformanceHint_updateTargetWorkDuration\0")?;
                let close_session = sym(lib, b"APerformanceHint_closeSession\0")?;
                Some(AdpfVtable {
                    _lib: lib,
                    get_manager,
                    create_session,
                    report_actual,
                    update_target,
                    close_session,
                })
            })
            .as_ref()
    }

    pub struct AdpfSession {
        session: *mut c_void,
        last_target_ns: i64,
    }

    unsafe impl Send for AdpfSession {}

    impl AdpfSession {
        pub fn try_new(tids: &[i32], target_work_ns: i64) -> Option<Self> {
            let valid: Vec<i32> = tids.iter().copied().filter(|&id| id > 0).collect();
            if valid.is_empty() {
                return None;
            }
            let vt = vtable()?;
            let mgr = unsafe { (vt.get_manager)() };
            if mgr.is_null() {
                return None;
            }
            let target = target_work_ns.max(1_000_000);
            let session = unsafe {
                (vt.create_session)(mgr, valid.as_ptr(), valid.len(), target)
            };
            if session.is_null() {
                return None;
            }
            Some(Self {
                session,
                last_target_ns: target,
            })
        }

        pub fn report_work_ns(&self, actual_ns: i64) {
            if let Some(vt) = vtable() {
                let _ = unsafe { (vt.report_actual)(self.session, actual_ns.max(500_000)) };
            }
        }

        pub fn update_target_ns(&mut self, target_ns: i64) {
            let next = target_ns.max(1_000_000);
            if (next - self.last_target_ns).abs() < 250_000 {
                return;
            }
            if let Some(vt) = vtable() {
                if unsafe { (vt.update_target)(self.session, next) } == 0 {
                    self.last_target_ns = next;
                }
            }
        }
    }

    impl Drop for AdpfSession {
        fn drop(&mut self) {
            if let Some(vt) = vtable() {
                unsafe { (vt.close_session)(self.session) };
            }
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) use imp::AdpfSession;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adpf_budget_math_scales_with_fps_and_fast_forward() {
        let normal_60 = target_work_ns_for_fps_speed(60.0, 1);
        assert!((13_500_000..=15_000_000).contains(&normal_60));
        let ff_2x = target_work_ns_for_fps_speed(60.0, 2);
        assert!((6_500_000..=8_000_000).contains(&ff_2x));
        assert_eq!(clamp_actual_work_ns(100), 500_000);
        assert_eq!(clamp_actual_work_ns(999_000_000), 200_000_000);
    }
}
