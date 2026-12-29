//! RetroBox 局域网联机核心库（LAN-B：协议编解码、鉴权邀请、兼容指纹、纯状态机与 QUIC 传输）。
//!
//! 明确保持独立性：不依赖 Slint（`retrobox-ui`）或 libretro 核心动态库（`retrobox-emulator`）。

pub mod compat;
pub mod diagnostics;
pub mod invite;
pub mod live;
pub mod lobby;
pub mod protocol;
pub mod qr;
pub mod qr_decode;
pub mod session;
pub mod timeline;
pub mod transport;

pub const PROTOCOL_MAJOR: u16 = 1;

/// Keep the reactor and the lockstep coordinator at the same QoS as the LAN
/// simulation thread. Scheduling remains best-effort, including on other OSes.
fn prioritize_lan_thread() {
    #[cfg(target_os = "macos")]
    // SAFETY: valid QoS class and relative priority, calling thread only.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

/// A wake is a hint. The queues own the messages and the regular timeout
/// still handles timers, control requests and notifications that coalesce.
#[derive(Clone, Debug, Default)]
struct CoordinatorWake(std::sync::Arc<std::sync::OnceLock<std::thread::Thread>>);

impl CoordinatorWake {
    fn bind(&self) {
        self.0.get_or_init(std::thread::current);
    }

    fn notify(&self) {
        if let Some(thread) = self.0.get() {
            thread.unpark();
        }
    }
}

#[test]
fn coordinator_wake_retains_early_notification_and_coalesces() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    let wake = CoordinatorWake::default();
    wake.notify();
    let waiter = wake.clone();
    let (ready, bound) = std::sync::mpsc::channel();
    // Avoid `mpsc::Receiver::recv()` here: on macOS it parks the thread and can
    // consume the `thread::unpark` token issued by `wake.notify()`.
    let start = Arc::new(AtomicBool::new(false));
    let go = Arc::clone(&start);
    let handle = std::thread::spawn(move || {
        waiter.bind();
        ready.send(()).unwrap();
        while !go.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        let before = std::time::Instant::now();
        std::thread::park_timeout(std::time::Duration::from_secs(3));
        assert!(before.elapsed() < std::time::Duration::from_secs(2));
    });
    bound.recv().unwrap();
    wake.notify();
    wake.notify();
    start.store(true, Ordering::Release);
    handle.join().unwrap();
}
