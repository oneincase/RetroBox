//! 音频稳定接口（ARC-003）：模拟器输出样本的音频端口。
//! cpal 桌面实现当前封装在运行时的 `AudioOutput`（含重采样与设备流），
//! 随平台适配层拆分迁入本模块并实现本端口。

#[derive(Debug)]
pub enum AudioError {
    /// 音频设备打开或恢复失败。
    Device(String),
    /// 输出流已关闭。
    StreamClosed,
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Device(msg) => write!(f, "audio device error: {msg}"),
            Self::StreamClosed => write!(f, "audio stream closed"),
        }
    }
}

impl std::error::Error for AudioError {}

/// 音频输出端口：运行时把 PCM 样本推给平台音频后端。
pub trait AudioSink {
    fn push_samples(&mut self, samples: &[i16]) -> Result<(), AudioError>;
}
