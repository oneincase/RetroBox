//! 呈现层稳定接口（ARC-003）：面向显示管线的 RGBA 帧与画面提交端口。
//! 本模块不依赖 Slint 具体类型；Slint 帧转换由应用层完成。

/// 面向呈现的帧：RGBA8 像素缓冲（与 libretro 原始帧格式解耦）。
#[derive(Clone, Debug)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub enum VideoError {
    /// 尺寸与缓冲长度不一致。
    SizeMismatch { width: u32, height: u32, len: usize },
    /// 表面已关闭或不可用。
    Closed,
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SizeMismatch { width, height, len } => {
                write!(f, "frame buffer {len}B does not match {width}x{height} RGBA")
            }
            Self::Closed => write!(f, "video surface closed"),
        }
    }
}

impl std::error::Error for VideoError {}

/// 画面提交端口：显示管线（滤镜/缩放/呈现）实现本接口消费运行时帧。
pub trait VideoSurface {
    fn submit_frame(&mut self, frame: VideoFrame) -> Result<(), VideoError>;
}
