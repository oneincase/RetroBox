//! The monitor profile is output-only. Never bake its values into a save,
//! screenshot, history frame or a texture owned by a core.
use crate::AppWindow;
use retrobox_video::graphics::color::Color;
use std::{
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

pub(super) const EDGE: usize = 33;
pub(super) type Cube = Arc<Vec<u8>>;

#[cfg(target_os = "macos")]
extern "C" {
    fn rb_window_display(view: *mut std::ffi::c_void) -> u32;
    fn rb_display_cube(id: u32, input: *const u8, output: *mut u8, count: usize) -> bool;
}

#[cfg(any(target_os = "macos", windows))]
fn monitor(ui: &AppWindow) -> usize {
    use slint::{
        winit_030::{
            winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
            WinitWindowAccessor,
        },
        ComponentHandle,
    };
    ui.window()
        .with_winit_window(|win| match win.window_handle().ok().map(|h| h.as_raw()) {
            #[cfg(target_os = "macos")]
            Some(RawWindowHandle::AppKit(h)) => unsafe {
                rb_window_display(h.ns_view.as_ptr()) as usize
            },
            #[cfg(windows)]
            Some(RawWindowHandle::Win32(h)) => unsafe {
                use windows_sys::Win32::Graphics::Gdi::*;
                MonitorFromWindow(h.hwnd.get() as _, MONITOR_DEFAULTTONEAREST) as usize
            },
            _ => 0,
        })
        .unwrap_or(0)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn monitor(_: &AppWindow) -> usize {
    0
}

#[cfg(windows)]
fn windows_cube(id: usize, input: &[u8], output: &mut [u8]) -> bool {
    use std::{mem::size_of, ptr::null};
    use windows_sys::Win32::{Graphics::Gdi::*, UI::ColorSystem::*};
    unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(id as _, &mut info.monitorInfo) == 0 {
            return false;
        }
        let dc = CreateDCW(null(), info.szDevice.as_ptr(), null(), null());
        if dc.is_null() {
            return false;
        }
        let mut path = [0u16; 32768];
        let mut size = path.len() as u32;
        let found = GetICMProfileW(dc, &mut size, path.as_mut_ptr());
        DeleteDC(dc);
        if found == 0 || size == 0 || size as usize > path.len() {
            return false;
        }
        let profile = PROFILE {
            dwType: PROFILE_FILENAME,
            pProfileData: path.as_mut_ptr().cast(),
            cbDataSize: size * 2,
        };
        // FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING.
        let dest = OpenColorProfileW(&profile, PROFILE_READ, 3, 3);
        if dest == 0 {
            return false;
        }
        let src = LOGCOLORSPACEW {
            lcsSignature: 0x50534f43,
            lcsVersion: 0x400,
            lcsSize: size_of::<LOGCOLORSPACEW>() as u32,
            lcsCSType: LCS_sRGB,
            lcsIntent: 2,
            ..Default::default()
        };
        let transform = CreateColorTransformW(&src, dest, 0, BEST_MODE);
        CloseColorProfile(dest);
        if transform == 0 {
            return false;
        }
        let colors: Vec<COLOR> = input
            .chunks_exact(4)
            .map(|p| COLOR {
                rgb: RGBCOLOR {
                    red: p[0] as u16 * 257,
                    green: p[1] as u16 * 257,
                    blue: p[2] as u16 * 257,
                },
            })
            .collect();
        let mut result = vec![COLOR::default(); colors.len()];
        let ok = TranslateColors(
            transform,
            colors.as_ptr(),
            colors.len() as u32,
            COLOR_RGB,
            result.as_mut_ptr(),
            COLOR_RGB,
        );
        DeleteColorTransform(transform);
        if ok == 0 {
            return false;
        }
        for (v, p) in result.iter().zip(output.chunks_exact_mut(4)) {
            let c = v.rgb;
            p.copy_from_slice(&[
                (c.red >> 8) as u8,
                (c.green >> 8) as u8,
                (c.blue >> 8) as u8,
                255,
            ]);
        }
        true
    }
}

fn build_cube(id: usize) -> Option<Cube> {
    if id == 0 {
        return None;
    }
    let mut input = Vec::with_capacity(EDGE.pow(3) * 4);
    for i in 0..EDGE.pow(3) {
        for j in [i, i / EDGE, i / (EDGE * EDGE)] {
            input.push(((j % EDGE * 255 + (EDGE - 1) / 2) / (EDGE - 1)) as u8);
        }
        input.push(255);
    }
    let mut output = vec![0u8; input.len()];
    #[cfg(target_os = "macos")]
    let ok = unsafe {
        rb_display_cube(
            id as u32,
            input.as_ptr(),
            output.as_mut_ptr(),
            input.len() / 4,
        )
    };
    #[cfg(windows)]
    let ok = windows_cube(id, &input, &mut output);
    #[cfg(not(any(target_os = "macos", windows)))]
    let ok = {
        let _ = &mut output;
        false
    };
    (ok && output != input).then(|| Arc::new(output))
}

#[derive(Default)]
pub(super) struct Management {
    pub controls: Color,
    pub cube: Option<Cube>,
    id: usize,
    last_probe: Option<Instant>,
    last_request: Option<Instant>,
    worker: Option<(
        mpsc::SyncSender<usize>,
        mpsc::Receiver<(usize, Option<Cube>)>,
    )>,
}

impl Management {
    pub fn poll(&mut self, ui: &AppWindow) -> bool {
        let mut changed = false;
        if let Some((_, rx)) = &self.worker {
            if let Ok((id, cube)) = rx.try_recv() {
                if id == self.id && cube != self.cube {
                    self.cube = cube;
                    changed = true;
                }
            }
        }
        if self
            .last_probe
            .is_some_and(|v| v.elapsed() < Duration::from_millis(500))
        {
            return changed;
        }
        self.last_probe = Some(Instant::now());
        let id = monitor(ui);
        if id != self.id {
            self.id = id;
            self.last_request = None;
            changed |= self.cube.take().is_some();
        }
        if id == 0
            || self
                .last_request
                .is_some_and(|v| v.elapsed() < Duration::from_secs(5))
        {
            return changed;
        }
        let (tx, _) = self.worker.get_or_insert_with(|| {
            let (tx, requests) = mpsc::sync_channel(1);
            let (results, rx) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                while let Ok(id) = requests.recv() {
                    if results.send((id, build_cube(id))).is_err() {
                        break;
                    }
                }
            });
            (tx, rx)
        });
        if tx.try_send(id).is_ok() {
            self.last_request = Some(Instant::now());
        }
        changed
    }
}

// Trilinear interpolation for the software renderer. Keep the same red-fastest
// ordering and edge coordinates as the GPU sampler.
fn apply_cube(pixels: &mut [u8], cube: &[u8]) {
    let coord = |v: u8| {
        let n = v as usize * (EDGE - 1);
        let i = (n / 255).min(EDGE - 2);
        (i, (n - 255 * i) as u32)
    };
    let mix = |a: u32, b: u32, w: u32| (a * (255 - w) + b * w + 127) / 255;
    for p in pixels.chunks_exact_mut(4) {
        let (x, r) = coord(p[0]);
        let (y, g) = coord(p[1]);
        let (z, b) = coord(p[2]);
        for (channel, v) in p[..3].iter_mut().enumerate() {
            let at = |i| cube[4 * i + channel] as u32;
            let row = |i| mix(at(i), at(i + 1), r);
            let plane = |i| mix(row(i), row(i + EDGE), g);
            let i = x + EDGE * (y + EDGE * z);
            *v = mix(plane(i), plane(i + EDGE * EDGE), b) as u8;
        }
    }
}

struct Task {
    src: super::CapturedFrame,
    controls: Color,
    cube: Option<Cube>,
    epoch: u64,
    dims: [u32; 2],
}
type ResultFrame = (u64, [u32; 2], Vec<u8>);

#[derive(Default)]
pub(super) struct Software {
    epoch: u64,
    worker: Option<(mpsc::SyncSender<Task>, mpsc::Receiver<ResultFrame>)>,
}

impl Software {
    pub fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn submit(
        &mut self,
        src: super::CapturedFrame,
        dims: [u32; 2],
        controls: Color,
        cube: Option<Cube>,
    ) -> bool {
        let (tx, _) = self.worker.get_or_insert_with(|| {
            let (tx, jobs) = mpsc::sync_channel::<Task>(1);
            let (results, rx) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                while let Ok(job) = jobs.recv() {
                    let Some((buf, _, _)) = super::resolve_captured_rgba(job.src) else {
                        continue;
                    };
                    let mut bytes = Arc::unwrap_or_clone(buf);
                    job.controls.apply(&mut bytes);
                    if let Some(cube) = job.cube {
                        apply_cube(&mut bytes, &cube);
                    }
                    if results.send((job.epoch, job.dims, bytes)).is_err() {
                        break;
                    }
                }
            });
            (tx, rx)
        });
        tx.try_send(Task {
            src,
            controls,
            cube,
            epoch: self.epoch,
            dims,
        })
        .is_ok()
    }
    pub fn take(&mut self) -> Option<([u32; 2], Vec<u8>)> {
        let (_, rx) = self.worker.as_ref()?;
        let (epoch, dims, bytes) = rx.try_recv().ok()?;
        (self.epoch == epoch).then_some((dims, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn software_cube_uses_rgb_axes_and_exact_endpoints() {
        let mut cube = Vec::new();
        for i in 0..EDGE.pow(3) {
            let channel = |v: usize| ((v % EDGE) * 255 / (EDGE - 1)) as u8;
            cube.extend([
                channel(i / (EDGE * EDGE)),
                channel(i / EDGE),
                channel(i),
                255,
            ]);
        }
        let mut p = [0, 255, 255, 88, 255, 0, 0, 99, 200, 80, 60, 100];
        apply_cube(&mut p, &cube);
        assert_eq!(&p[..8], &[255, 255, 0, 88, 0, 0, 255, 99]);
        for (a, b) in p[8..].iter().zip([60, 80, 200, 100]) {
            assert!(a.abs_diff(b) <= 1)
        }
    }
}
