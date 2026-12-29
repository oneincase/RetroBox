//! 移动端画面与着色器管线：复用 `retrobox_video::graphics`（`display-v2.json`、
//! 14 种复古着色器、比例/整数缩放、最近邻/双线性及 3D 核心内部分辨率与 PSP 参数）。
use crate::platforms;
use retrobox_video::graphics::{self, cpu_render, effects, test_card, Job, Options, Picture, Profiles};
use std::{io, path::Path, sync::Arc};

const DISPLAY_FILE: &str = "display-v2.json";
const MAX_SHADER_PIXELS: u64 = 512_000;

pub fn game_scope(platform: &str, hash: &str) -> String {
    format!("game/{platform}//{hash}")
}

pub fn scope_platform<'a>(scope: &'a str, fallback: &'a str) -> &'a str {
    if scope == "*" {
        fallback
    } else if let Some(pid) = scope
        .strip_prefix("game/")
        .and_then(|rest| rest.split('/').next())
        .filter(|p| !p.is_empty())
    {
        pid
    } else if platforms::find(scope).is_some() {
        scope
    } else {
        fallback
    }
}

pub fn available_scopes(platform: &str, detail_scope: Option<&str>) -> Vec<String> {
    let mut scopes = vec!["*".to_owned()];
    if let Some(gs) = detail_scope {
        let plat = scope_platform(gs, platform);
        if !plat.is_empty() && plat != "*" && !scopes.iter().any(|s| s == plat) {
            scopes.push(plat.to_owned());
        }
        if !scopes.iter().any(|s| s == gs) {
            scopes.push(gs.to_owned());
        }
    } else if !platform.is_empty() && platform != "*" {
        scopes.push(platform.to_owned());
    }
    scopes
}

pub fn load_profiles(root: &Path) -> Profiles {
    let path = root.join(DISPLAY_FILE);
    let Ok(bytes) = std::fs::read(path) else {
        return Profiles::default();
    };
    serde_json::from_slice::<Profiles>(&bytes).unwrap_or_default()
}

pub fn save_profiles(root: &Path, profiles: &Profiles) -> io::Result<()> {
    profiles.write(&root.join(DISPLAY_FILE))
}

/// 移动端无桌面 超分辨率/插帧 选项，PSP 共 15 行（含各向异性/xBRZ/MSAA），其余平台共 12 行。
pub fn format_values(
    profiles: &Profiles,
    scope: &str,
    platform: &str,
    english: bool,
) -> (Vec<String>, String) {
    let p = scope_platform(scope, platform);
    let o = profiles.effective(scope, p).normalize(p == "nds");
    let scope_txt = if scope == "*" {
        if english { "Global" } else { "全局默认" }.to_owned()
    } else if scope.starts_with("game/") {
        if english { "This game" } else { "当前游戏" }.to_owned()
    } else {
        platforms::find(p).map_or_else(|| p.to_ascii_uppercase(), |m| m.badge.to_owned())
    };
    let ratios = if english {
        ["Original", "Core", "4:3", "Stretch", "Wide Fill"]
    } else {
        ["原始比例", "核心推荐", "4:3", "拉伸铺满", "横屏铺满"]
    };
    let zoom_txt = match o.zoom {
        0 => if english { "Fit" } else { "适应窗口" }.to_owned(),
        1 => if english { "Integer" } else { "自动整数" }.to_owned(),
        n => format!("{}×", n - 1),
    };
    let samp_txt = match (o.linear, english) {
        (true, true) => "Bilinear",
        (true, false) => "双线性",
        (false, true) => "Nearest",
        (false, false) => "最近邻",
    }
    .to_owned();
    let shader_txt = effects::label(o.effect, english).to_owned();
    let strength_txt = format!("{}%", o.strength);
    let crop_txt = if p == "nds" {
        if english { "Locked" } else { "双屏锁定" }.to_owned()
    } else {
        format!("{} px", o.crop)
    };
    let internal_txt = if let Some(cap) = retrobox_emulator::libretro::internal_resolution_capability(p) {
        let label = cap.label_for(o.internal);
        let kind = match (p, english) {
            ("psp", true) => "target",
            ("psp", false) => "目标",
            (_, true) => "core",
            (_, false) => "核心",
        };
        format!("{label} · {kind}")
    } else if english {
        "Unsupported".to_owned()
    } else {
        "核心未提供".to_owned()
    };
    let reset_txt = match (profiles.entries.contains_key(scope), english) {
        (true, true) => "Reset",
        (true, false) => "重置此层",
        (false, true) => "Default",
        (false, false) => "已继承默认",
    }
    .to_owned();

    let mut values = vec![
        scope_txt,
        o.preset_label(english).to_owned(),
        ratios[o.aspect as usize].to_owned(),
        zoom_txt,
        samp_txt,
        strength_txt,
        crop_txt,
        internal_txt,
    ];
    if p == "psp" || matches!(p, "ps2" | "psv") {
        use retrobox_emulator::libretro::{PSP_AF, PSP_MSAA, PSP_UPSCALE};
        let off = if english { "Off" } else { "关闭" };
        let opt_label = |choices: &[&str], index: u32| -> String {
            if index == 0 {
                off.to_owned()
            } else {
                choices[(index as usize).min(choices.len() - 1)].to_owned()
            }
        };
        values.push(opt_label(&PSP_AF, o.anisotropy));
        if p == "psp" {
            values.push(opt_label(&PSP_UPSCALE, o.upscale));
            values.push(opt_label(&PSP_MSAA, o.msaa));
        }
    }
    values.extend(o.color.labels());
    values.push(reset_txt);

    let plat_label = platforms::find(p).map_or("RetroBox", |m| m.badge);
    let info = if o.effect > 0 && o.strength > 0 {
        format!("{plat_label} · {} · {}%", shader_txt, o.strength)
    } else {
        format!("{plat_label} · {} · {}", values[2], values[4])
    };
    (values, info)
}

/// 处理 `GfxOverlay::adjust-graphics(row, delta)`；返回本行更新后的配置及（若需热更新的）内部/AF 参数。
pub fn adjust_row(
    draft: &mut Profiles,
    scope: &mut String,
    platform: &str,
    detail_scope: Option<&str>,
    row: i32,
    delta: i32,
) -> Options {
    let p = scope_platform(scope, platform).to_owned();
    let reset_row = if p == "psp" {
        14
    } else if matches!(p.as_str(), "ps2" | "psv") {
        12
    } else {
        11
    };
    if row == 0 {
        let scopes = available_scopes(platform, detail_scope);
        let cur = scopes.iter().position(|s| s == scope).unwrap_or(0);
        let next = (cur as i32 + delta).rem_euclid(scopes.len() as i32) as usize;
        *scope = scopes[next].clone();
    } else if row == reset_row {
        draft.entries.remove(scope.as_str());
    } else {
        let mapped = match row {
            1..=4 => Some(row),
            5..=7 => Some(row + 1),
            8..=10 if p == "psp" => Some(row + 5),
            8 if matches!(p.as_str(), "ps2" | "psv") => Some(13),
            i if (reset_row - 3..reset_row).contains(&i) => Some(22 + i - reset_row),
            _ => None,
        };
        if let Some(opt_row) = mapped {
            if !(p == "nds" && matches!(opt_row, 2 | 7))
                && !(opt_row == 8
                    && retrobox_emulator::libretro::internal_resolution_option(&p).is_none())
            {
                let internal_count = retrobox_emulator::libretro::internal_resolution_capability(&p)
                    .map(|cap| cap.values.len() as u32)
                    .unwrap_or(1);
                let mut o = draft.effective(scope, &p).normalize(p == "nds");
                o.adjust(opt_row, delta, internal_count);
                draft.entries.insert(scope.clone(), o);
            }
        }
    }
    let next_p = scope_platform(scope, platform);
    draft.effective(scope, next_p).normalize(next_p == "nds")
}

/// 将 `Options` 中的 PSP / N64 / PS1 / PCE 核心内部画质设置热写入当前全局选项表（游戏重开或支持热刷新时生效）。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn apply_runtime_core_options(platform: &str, opts: Options) {
    let o = opts.normalize(platform == "nds");
    if let Some(cap) = retrobox_emulator::libretro::internal_resolution_capability(platform) {
        if platform == "psp" {
            let _ = retrobox_emulator::libretro::set_core_option(
                cap.key,
                cap.value_for(o.internal),
            );
        } else {
            let _ = retrobox_emulator::libretro::set_internal_resolution(platform, o.internal);
        }
    }
    if matches!(platform, "psp" | "ps2" | "psv") {
        let _ = retrobox_emulator::libretro::set_anisotropic_filtering(platform, o.anisotropy);
    }
    if platform == "psp" {
        use retrobox_emulator::libretro::{PSP_MSAA, PSP_UPSCALE};
        let _ = retrobox_emulator::libretro::set_core_option(
            "ppsspp_texture_scaling_level",
            PSP_UPSCALE[o.upscale as usize],
        );
        let _ = retrobox_emulator::libretro::set_core_option(
            "ppsspp_mulitsample_level",
            PSP_MSAA[o.msaa as usize],
        );
    }
}

#[derive(Default)]
pub struct FrameProcessor {
    generation: u64,
    last_effect: u32,
}

impl FrameProcessor {
    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.generation = 0;
        self.last_effect = 0;
    }

    /// 处理单帧游戏像素：应用裁剪与复古着色器，并输出视口目标尺寸及采样标志。
    /// `effect == 0 && crop == 0` 或 `original == true` 时零拷贝直接透传。
    pub fn process(
        &mut self,
        rgba: &Arc<Vec<u8>>,
        src_w: u32,
        src_h: u32,
        area: [u32; 2],
        aspect: f32,
        opts: Options,
        speed: u32,
        original: bool,
    ) -> (Arc<Vec<u8>>, u32, u32, u32, u32, bool) {
        let (mut buf, w, h, dw, dh, nearest) = self.render(rgba, src_w, src_h, area, aspect, opts, speed, original);
        if !original && opts.color != Default::default() {
            opts.color.apply(Arc::make_mut(&mut buf).as_mut_slice());
        }
        (buf, w, h, dw, dh, nearest)
    }

    fn render(
        &mut self, rgba: &Arc<Vec<u8>>, src_w: u32, src_h: u32, area: [u32; 2],
        aspect: f32, opts: Options, speed: u32, original: bool,
    ) -> (Arc<Vec<u8>>, u32, u32, u32, u32, bool) {
        if src_w == 0 || src_h == 0 || rgba.is_empty() {
            return (Arc::clone(rgba), src_w, src_h, area[0].max(1), area[1].max(1), true);
        }
        let crop = if original { 0 } else { opts.crop };
        let (cropped, vw, vh) = graphics::crop_rgba_bytes(rgba, src_w, src_h, crop);
        let [disp_w, disp_h] = graphics::viewport(
            [src_w, src_h],
            area,
            Options { crop, ..opts },
            aspect,
        );
        let nearest = original || !opts.linear;
        let temporal_disabled = effects::temporal(opts.effect) && speed > 1;
        if original || opts.effect == 0 || opts.strength == 0 || temporal_disabled {
            return (cropped, vw, vh, disp_w, disp_h, nearest);
        }

        // 选择兼具清晰度与帧率的着色器网格尺寸（限制 <= 512k 像素以保障手机 60fps）。
        let max_scale = if vw <= 320 && vh <= 280 { 3 } else if vw <= 512 { 2 } else { 1 };
        let mut rw = (vw * max_scale).min(disp_w.max(vw));
        let mut rh = (vh * max_scale).min(disp_h.max(vh));
        let pixels = u64::from(rw) * u64::from(rh);
        if pixels > MAX_SHADER_PIXELS {
            let ratio = (MAX_SHADER_PIXELS as f64 / pixels as f64).sqrt();
            rw = ((rw as f64 * ratio).round() as u32).max(vw.min(disp_w)).max(1);
            rh = ((rh as f64 * ratio).round() as u32).max(vh.min(disp_h)).max(1);
        }

        if !effects::active(opts.effect, opts.strength, [vw, vh], [rw, rh]) {
            return (cropped, vw, vh, disp_w, disp_h, nearest);
        }

        if self.last_effect != opts.effect {
            self.generation = 0;
            self.last_effect = opts.effect;
        }
        self.generation = self.generation.wrapping_add(1);

        let job = Job {
            data: Arc::clone(&cropped),
            params: [
                vw,
                vh,
                rw,
                rh,
                opts.effect,
                opts.strength,
                u32::from(opts.linear),
                0,
            ],
            generation: self.generation,
        };
        match cpu_render(&job) {
            Some(pixels) if pixels.len() == rw as usize * rh as usize * 4 => {
                (Arc::new(pixels), rw, rh, disp_w, disp_h, nearest)
            }
            _ => (cropped, vw, vh, disp_w, disp_h, nearest),
        }
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn render_preview(
    source: Option<&Picture>,
    canvas_w: u32,
    canvas_h: u32,
    opts: Options,
    original: bool,
) -> (Arc<Vec<u8>>, u32, u32, u32, u32, bool) {
    let fallback;
    let (data, sw, sh) = match source {
        Some((buf, w, h)) if *w > 0 && *h > 0 && buf.len() == *w as usize * *h as usize * 4 => {
            (buf, *w, *h)
        }
        _ => {
            fallback = test_card();
            (&fallback.0, fallback.1, fallback.2)
        }
    };
    let mut proc = FrameProcessor::default();
    proc.process(
        data,
        sw,
        sh,
        [canvas_w.max(120), canvas_h.max(120)],
        0.0,
        opts,
        1,
        original,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_display_profiles_round_trip_and_adjust_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut profiles = load_profiles(root);
        let mut scope = game_scope("ps1", "deadbeef");
        let detail = scope.clone();

        // Scope cycles: game -> ps1 -> * -> game
        let _ = adjust_row(&mut profiles, &mut scope, "ps1", Some(&detail), 0, 1);
        assert_eq!(scope, "*");
        let _ = adjust_row(&mut profiles, &mut scope, "ps1", Some(&detail), 0, 1);
        assert_eq!(scope, "ps1");
        let _ = adjust_row(&mut profiles, &mut scope, "ps1", Some(&detail), 0, 1);
        assert_eq!(scope, detail);

        // Adjust shader to CRT (effect=2) & strength
        let mut opts = adjust_row(&mut profiles, &mut scope, "ps1", Some(&detail), 1, 2);
        assert!(opts.effect > 0);
        opts = adjust_row(&mut profiles, &mut scope, "ps1", Some(&detail), 5, 1);
        assert!(profiles.entries.contains_key(&detail));
        let (values, info) = format_values(&profiles, &detail, "ps1", false);
        assert_eq!(values.len(), 12);
        assert!(info.contains("PS1"));

        save_profiles(root, &profiles).unwrap();
        let reloaded = load_profiles(root);
        assert_eq!(reloaded.effective(&detail, "ps1"), opts);

        // Reset restores inheritance
        adjust_row(&mut profiles, &mut scope, "ps1", Some(&detail), 11, 0);
        assert!(!profiles.entries.contains_key(&detail));

        // PSP shows 15 rows (including Anisotropy, xBRZ, MSAA)
        let (psp_vals, _) = format_values(&profiles, "psp", "psp", false);
        assert_eq!(psp_vals.len(), 15);
        let psp_af = adjust_row(&mut profiles, &mut "psp".to_owned(), "psp", None, 8, -1);
        assert_eq!(psp_af.anisotropy, 3);
    }

    #[test]
    fn mobile_color_rows_preserve_original_and_reset_by_scope() {
        let mut profiles = Profiles::default();
        for (platform, first) in [("psp", 11), ("ps1", 8)] {
            let mut scope = platform.to_owned();
            let opts = adjust_row(&mut profiles, &mut scope, platform, None, first, -20);
            let src = Arc::new(vec![200, 80, 60, 255]);
            let mut proc = FrameProcessor::default();
            let gray = proc.process(&src, 1, 1, [1, 1], 1., opts, 1, false).0;
            assert_eq!(gray[0], gray[1]);
            assert_eq!(gray[1], gray[2]);
            let orig = proc.process(&src, 1, 1, [1, 1], 1., opts, 1, true).0;
            assert_eq!(orig.as_slice(), &[200, 80, 60, 255]);
            let reset = adjust_row(&mut profiles, &mut scope, platform, None, first + 3, 0);
            assert_eq!(reset.color, Default::default());
        }
    }

    #[test]
    fn preview_falls_back_to_test_card_for_incomplete_rgba() {
        let broken = (Arc::new(vec![0; 3]), 1, 1);
        let preview = render_preview(Some(&broken), 0, 0, Options::default(), false);
        let fallback = render_preview(None, 120, 120, Options::default(), false);
        assert_eq!(preview, fallback);
        assert!(!preview.0.is_empty());
    }

    #[test]
    fn frame_processor_bypasses_when_unfiltered_and_renders_shaders() {
        let card = test_card();
        let mut proc = FrameProcessor::default();
        let plain = Options::default();
        let (out_plain, pw, ph, dw, dh, nearest) =
            proc.process(&card.0, card.1, card.2, [640, 480], 0.0, plain, 1, false);
        assert!(Arc::ptr_eq(&out_plain, &card.0));
        assert_eq!((pw, ph), (card.1, card.2));
        assert!(dw <= 640 && dh <= 480);
        assert!(!nearest);

        let crt = Options {
            effect: 2,
            strength: 65,
            linear: false,
            ..Options::default()
        };
        let (out_crt, cw, ch, _, _, crt_nearest) =
            proc.process(&card.0, card.1, card.2, [640, 480], 0.0, crt, 1, false);
        assert!(cw >= card.1 && ch >= card.2);
        assert_eq!(out_crt.len(), cw as usize * ch as usize * 4);
        assert_ne!(&out_crt[..64], &card.0[..64]);
        assert!(crt_nearest);

        // Fast-forward suppresses temporal VHS filter
        let vhs = Options {
            effect: 13,
            strength: 60,
            ..Options::default()
        };
        let (out_ff, _, _, _, _, _) =
            proc.process(&card.0, card.1, card.2, [640, 480], 0.0, vhs, 2, false);
        assert!(Arc::ptr_eq(&out_ff, &card.0));

        let (prev_px, pw2, ph2, pdw, pdh, pnear) =
            render_preview(None, 400, 300, crt, false);
        assert_eq!(prev_px.len(), pw2 as usize * ph2 as usize * 4);
        assert!(pdw <= 400 && pdh <= 300 && pnear);
        let (orig_px, ow, oh, _, _, onear) =
            render_preview(None, 400, 300, crt, true);
        assert_eq!((ow, oh), (192, 144));
        assert!(onear);
        assert_ne!(orig_px.len(), 0);
    }

    #[test]
    fn ps2_and_psv_expose_anisotropy_row_without_psp_extras() {
        let mut profiles = Profiles::default();
        for plat in ["ps2", "psv"] {
            let mut scope = plat.to_owned();
            let (vals, _) = format_values(&profiles, &scope, plat, true);
            assert_eq!(vals.len(), 13);
            let opts = adjust_row(&mut profiles, &mut scope, plat, None, 8, 2);
            assert_eq!(opts.anisotropy, 2);
            let (vals2, _) = format_values(&profiles, &scope, plat, true);
            assert_eq!(vals2[8], "4x");
            // Reset row is index 12 on ps2/psv
            let reset_opts = adjust_row(&mut profiles, &mut scope, plat, None, 12, 1);
            assert_eq!(reset_opts.anisotropy, 0);
        }
    }
}
