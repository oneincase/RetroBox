//! libretro Vulkan 队列互斥票号门控与核心 C ABI 回调状态。

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

/// libretro 的 lock/unlock 分属两个 C 回调，不能把 MutexGuard 放到全局
/// 或跨线程传递。用同一把锁保护票号，先到者先提交，等待期间释放互斥量。
#[derive(Default)]
pub(super) struct QueueGate {
    state: Mutex<QueueState>,
    ready: Condvar,
}

#[derive(Default)]
struct QueueState {
    next: u64,
    serving: u64,
    stats: QueueStats,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct QueueStats {
    pub core_locks: u64,
    pub readback_locks: u64,
    pub core_waits: u64,
    pub readback_waits: u64,
}

impl QueueGate {
    pub(super) fn acquire(&self, core: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = state.next;
        state.next = state.next.wrapping_add(1);
        if ticket != state.serving {
            if core {
                state.stats.core_waits += 1;
            } else {
                state.stats.readback_waits += 1;
            }
            state = self
                .ready
                .wait_while(state, |s| s.serving != ticket)
                .unwrap_or_else(|e| e.into_inner());
        }
        if core {
            state.stats.core_locks += 1;
        } else {
            state.stats.readback_locks += 1;
        }
    }

    pub(super) fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.serving == state.next {
            return;
        }
        state.serving = state.serving.wrapping_add(1);
        if state.serving != state.next {
            // 唤醒单个等待者可能跳过持下一票的线程。
            self.ready.notify_all();
        }
    }

    pub(super) fn readback(&self) -> QueueGuard<'_> {
        self.acquire(false);
        QueueGuard(self)
    }

    pub(super) fn stats(&self) -> Option<QueueStats> {
        self.state.lock().ok().map(|s| s.stats)
    }

    #[cfg(test)]
    pub(super) fn snapshot_counts(&self) -> (u64, u64, QueueStats) {
        let state = self.state.lock().unwrap();
        (state.next, state.serving, state.stats)
    }
}

pub(super) struct QueueGuard<'a>(&'a QueueGate);

impl Drop for QueueGuard<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

// 核心可在任意线程提交。回调只访问独立分配的共享状态，绝不借用
// VulkanFrontend 或获取 FRONTEND，否则回读等队列、核心等前端会死锁。
pub(super) struct Callbacks {
    pub(super) queue: QueueGate,
    pub(super) sync_index: AtomicU32,
    pub(super) sync_mask: u32,
    pub(super) image: Mutex<Option<PendingImage>>,
}

pub(super) struct PendingImage {
    pub(super) image: ash::vk::Image,
    pub(super) format: ash::vk::Format,
    pub(super) layout: ash::vk::ImageLayout,
}

impl Callbacks {
    pub(super) fn new(sync_mask: u32) -> Self {
        Self {
            queue: QueueGate::default(),
            sync_index: AtomicU32::new(0),
            sync_mask,
            image: Mutex::new(None),
        }
    }
}

// SAFETY: handle 来源于 build_frontend，核心须在卸载前结束所有回调。
unsafe fn callbacks<'a>(handle: *mut std::ffi::c_void) -> Option<&'a Callbacks> {
    handle.cast::<Callbacks>().as_ref()
}

pub(super) unsafe extern "C" fn get_sync_index_cb(handle: *mut std::ffi::c_void) -> u32 {
    callbacks(handle).map_or(0, |c| c.sync_index.load(Ordering::Acquire))
}

pub(super) unsafe extern "C" fn get_sync_index_mask_cb(handle: *mut std::ffi::c_void) -> u32 {
    callbacks(handle).map_or(0, |c| c.sync_mask)
}

pub(super) unsafe extern "C" fn set_image_cb(
    handle: *mut std::ffi::c_void,
    image: *const crate::vulkan_context::RetroVulkanImage,
    _num_semaphores: u32,
    _semaphores: *const ash::vk::Semaphore,
    _src_queue_family: u32,
) {
    if let Some(c) = callbacks(handle) {
        let mut slot = c.image.lock().unwrap_or_else(|e| e.into_inner());
        *slot = image.as_ref().map(|image| PendingImage {
            image: image.create_info.image,
            format: image.create_info.format,
            layout: image.image_layout,
        });
    }
}

pub(super) unsafe extern "C" fn set_command_buffers_cb(
    _handle: *mut std::ffi::c_void,
    _num_cmd: u32,
    _cmd: *const ash::vk::CommandBuffer,
) {
}

pub(super) unsafe extern "C" fn wait_sync_index_cb(_handle: *mut std::ffi::c_void) {}

pub(super) unsafe extern "C" fn lock_queue_cb(handle: *mut std::ffi::c_void) {
    if let Some(c) = callbacks(handle) {
        c.queue.acquire(true);
    }
}

pub(super) unsafe extern "C" fn unlock_queue_cb(handle: *mut std::ffi::c_void) {
    if let Some(c) = callbacks(handle) {
        c.queue.release();
    }
}

pub(super) unsafe extern "C" fn set_signal_semaphore_cb(
    _handle: *mut std::ffi::c_void,
    _semaphore: ash::vk::Semaphore,
) {
}
