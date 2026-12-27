//! RetroBox 局域网联机核心库（LAN-B：协议编解码、鉴权邀请、兼容指纹、纯状态机与 QUIC 传输）。
//!
//! 明确保持独立性：不依赖 Slint（`retrobox-ui`）或 libretro 核心动态库（`retrobox-emulator`）。

pub mod compat;
pub mod diagnostics;
pub mod invite;
pub mod live;
pub mod protocol;
pub mod session;
pub mod timeline;
pub mod transport;

pub const PROTOCOL_MAJOR: u16 = 1;
