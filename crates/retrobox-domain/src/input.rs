//! 输入稳定接口（ARC-003）：运行时消费的输入快照与轮询端口。
//! 手柄/键盘/触摸的具体采集由平台层实现；本模块只承载纯数据与端口。

/// 触摸点（NDS 下屏坐标系，与运行时的 (i16, i16) 约定一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchPoint {
    pub x: i16,
    pub y: i16,
}

/// 一次轮询的输入快照：按键位掩码 + 可选触摸点。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputSnapshot {
    /// 手柄+键盘合并的按键位掩码（与运行时 u16 位约定一致）。
    pub buttons: u16,
    pub touch: Option<TouchPoint>,
}

/// 输入轮询端口：平台输入后端实现本接口供模拟器运行时消费。
pub trait InputBackend {
    fn poll(&mut self) -> InputSnapshot;
}
