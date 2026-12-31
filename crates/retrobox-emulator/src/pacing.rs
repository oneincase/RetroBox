//! 跨平台高精度帧节奏休眠器（Windows 使用 `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` 消除 15.6 ms 系统时钟抖动）。

use std::time::{Duration, Instant};

/// 休眠后进入短自旋的收尾窗口，避免定时器唤醒轻微漂移破坏帧边界。
#[cfg(windows)]
pub(crate) const DEFAULT_SPIN: Duration = Duration::from_micros(600);
#[cfg(not(windows))]
pub(crate) const DEFAULT_SPIN: Duration = Duration::from_micros(300);

pub(crate) struct FramePacer {
    #[cfg(windows)]
    timer: Option<windows_sys::Win32::Foundation::HANDLE>,
}

impl FramePacer {
    pub(crate) fn new() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{
                CreateWaitableTimerExW, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
            };
            let h = unsafe {
                CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            let timer = (!h.is_null() && h != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE)
                .then_some(h);
            Self { timer }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    fn sleep_duration(&self, dur: Duration) {
        if dur.is_zero() {
            return;
        }
        #[cfg(windows)]
        if let Some(h) = self.timer {
            use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
            use windows_sys::Win32::System::Threading::{
                SetWaitableTimer, WaitForSingleObject, INFINITE,
            };
            // Waitable timer 负值表示相对时间，单位为 100 ns。
            let ticks_100ns = (dur.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64;
            let due = -ticks_100ns;
            let armed =
                unsafe { SetWaitableTimer(h, &due, 0, None, std::ptr::null(), 0) } != 0;
            if armed && unsafe { WaitForSingleObject(h, INFINITE) } == WAIT_OBJECT_0 {
                return;
            }
        }
        std::thread::sleep(dur);
    }

    /// 精确等待到 `wake`；若调用时已过期则返回 `false`，由调用方重锚定截止时间。
    pub(crate) fn sleep_until(&self, wake: Instant, spin: Duration) -> bool {
        let now = Instant::now();
        if wake <= now {
            return false;
        }
        let wait = wake - now;
        if wait > spin {
            self.sleep_duration(wait - spin);
        }
        while Instant::now() < wake {
            std::hint::spin_loop();
        }
        true
    }
}

#[cfg(windows)]
impl Drop for FramePacer {
    fn drop(&mut self) {
        if let Some(h) = self.timer.take() {
            unsafe {
                let _ = windows_sys::Win32::Foundation::CloseHandle(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_until_handles_past_and_future_deadlines() {
        let pacer = FramePacer::new();
        assert!(!pacer.sleep_until(Instant::now() - Duration::from_millis(1), DEFAULT_SPIN));

        let wake = Instant::now() + Duration::from_millis(2);
        assert!(pacer.sleep_until(wake, DEFAULT_SPIN));
        assert!(Instant::now() >= wake);
    }
}
