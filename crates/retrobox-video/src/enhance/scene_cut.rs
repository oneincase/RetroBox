//! 场景硬切与闪屏检测：防止插帧跨越不连续场景时产生涂抹鬼影。

/// 16×16 亮度网格均值对比，检测硬切换或读档跳变。
#[derive(Debug, Default)]
pub struct SceneCutDetector {
    prev_grid: Option<[u8; 256]>,
    prev_dims: (u32, u32),
    prev_epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneCutResult {
    pub is_cut: bool,
    pub mean_sad: f32,
}

impl SceneCutDetector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.prev_grid = None;
        self.prev_dims = (0, 0);
    }

    pub fn check(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        reset_epoch: u64,
    ) -> SceneCutResult {
        let grid = sample_luma_grid_16x16(rgba, width, height);
        self.check_luma_grid(grid, width, height, reset_epoch)
    }

    pub fn check_luma_grid(
        &mut self,
        grid: [u8; 256],
        width: u32,
        height: u32,
        reset_epoch: u64,
    ) -> SceneCutResult {
        let forced_reset = self.prev_grid.is_none()
            || self.prev_epoch != reset_epoch
            || self.prev_dims != (width, height);
        if forced_reset {
            self.prev_grid = Some(grid);
            self.prev_dims = (width, height);
            self.prev_epoch = reset_epoch;
            return SceneCutResult {
                is_cut: true,
                mean_sad: 255.0,
            };
        }

        let prev = self.prev_grid.as_ref().unwrap();
        let mut total_diff = 0u32;
        let mut high_diff_cells = 0u32;
        for (a, b) in prev.iter().zip(grid.iter()) {
            let d = a.abs_diff(*b);
            total_diff += u32::from(d);
            if d > 54 {
                high_diff_cells += 1;
            }
        }
        self.prev_grid = Some(grid);
        let mean_sad = total_diff as f32 / 256.0;
        let changed_ratio = high_diff_cells as f32 / 256.0;
        let is_cut = mean_sad > 56.0 || changed_ratio > 0.72;
        SceneCutResult { is_cut, mean_sad }
    }
}

pub(crate) fn sample_luma_grid_16x16(rgba: &[u8], width: u32, height: u32) -> [u8; 256] {
    let mut grid = [0u8; 256];
    if width == 0 || height == 0 || rgba.len() < (width as usize * height as usize * 4) {
        return grid;
    }
    for gy in 0..16u32 {
        let y = ((gy * 2 + 1) * height) / 32;
        for gx in 0..16u32 {
            let x = ((gx * 2 + 1) * width) / 32;
            let idx = (y as usize * width as usize + x as usize) * 4;
            let luma = (u32::from(rgba[idx]) * 77
                + u32::from(rgba[idx + 1]) * 150
                + u32::from(rgba[idx + 2]) * 29)
                >> 8;
            grid[(gy * 16 + gx) as usize] = luma.min(255) as u8;
        }
    }
    grid
}
