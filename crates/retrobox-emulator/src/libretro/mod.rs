//! Libretro ABI 适配层：动态库加载、环境/音视频回调、核心选项、VFS v3 与硬件渲染桥接。

mod callbacks;
mod core;
mod env;
mod ffi;
mod options;
mod options_zh;
mod vfs;

pub use callbacks::{
    clear_hw_render, core_lost, disc_status, hw_render_callback, hw_render_is_gl,
    hw_render_negotiation, hw_render_requested, retrobox_note_core_log, send_keyboard_event,
    set_disc_index, set_system_directory,
};
pub use core::LibretroCore;
pub(crate) use core::extract_zip_disc;
pub use ffi::{AudioChunk, AvInfo, HwFrame, PixelFormat, VideoFrame};
pub use options::{
    core_language_is_english, core_option_entries, core_options_snapshot,
    internal_resolution_capability, internal_resolution_option, reset_core_options,
    set_core_language_english, set_core_option, set_internal_resolution,
    three_ds_vulkan_requested, CoreOptionEntry, InternalResolutionCapability, PSP_AF, PSP_MSAA,
    PSP_UPSCALE,
};

#[cfg(test)]
mod frontend_tests {
    use super::callbacks::{callbacks, HW_RENDER};
    use super::env::environment;
    use super::ffi::{
        LogCallback, LogPrintfFn, Variable, ENV_GET_CAN_DUPE, ENV_GET_HW_RENDER_INTERFACE,
        ENV_GET_LOG_INTERFACE, ENV_GET_PREFERRED_HW_RENDER, ENV_GET_VARIABLE,
        ENV_GET_VARIABLE_UPDATE, ENV_SET_HW_RENDER, ENV_SET_PIXEL_FORMAT, PIXEL_RGB565,
        PIXEL_XRGB8888, RETRO_HW_CONTEXT_OPENGL, RETRO_HW_CONTEXT_OPENGLES2,
        RETRO_HW_CONTEXT_OPENGLES3, RETRO_HW_CONTEXT_OPENGL_CORE,
    };
    use super::options::{
        apply_psp_options, seed_core_options, three_ds_vulkan_from_env, HW_RENDER_ALLOWED,
    };
    use super::*;
    use retrobox_domain::platform as platforms;
    use std::collections::HashMap;
    use std::ffi::{c_void, CStr};

    /// 这些测试共享 CORE_OPTIONS / HW_RENDER / CALLBACKS 等进程级全局状态，
    /// 并行跑会互相踩（seed_core_options 会清空整张 options 表）。串行化。
    static GLOBALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 3DS 后端默认：macOS 走 Vulkan；显式 opengl/off 退回。
    #[test]
    fn three_ds_backend_defaults_to_vulkan_on_macos_and_can_opt_out() {
        assert_eq!(three_ds_vulkan_from_env(None), cfg!(target_os = "macos"));
        assert!(three_ds_vulkan_from_env(Some("vulkan")));
        assert!(!three_ds_vulkan_from_env(Some("opengl")));
        assert!(!three_ds_vulkan_from_env(Some("off")));
        assert_eq!(
            three_ds_vulkan_from_env(Some("  ")),
            cfg!(target_os = "macos")
        );
    }

    /// libretro.h 的 enum retro_hw_context_type ABI 数字（v0.5.43 前
    /// OPENGL_CORE 与 OPENGLES3 写反过）。
    #[test]
    fn hw_context_enum_matches_libretro_abi() {
        assert_eq!(RETRO_HW_CONTEXT_OPENGL, 1);
        assert_eq!(RETRO_HW_CONTEXT_OPENGLES2, 2);
        assert_eq!(RETRO_HW_CONTEXT_OPENGL_CORE, 3);
        assert_eq!(RETRO_HW_CONTEXT_OPENGLES3, 4);
        assert_eq!(retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN, 6);
    }

    fn globals_guard() -> std::sync::MutexGuard<'static, ()> {
        GLOBALS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn log_interface_writes_only_one_function_pointer() {
        let _guard = globals_guard();
        // 模拟 C 端栈上的 retro_log_callback 及其紧邻的非零数据。
        #[repr(C)]
        struct CoreBuffer {
            log: Option<LogPrintfFn>,
            guard: usize,
        }
        let mut buffer = CoreBuffer {
            log: None,
            guard: usize::MAX,
        };
        assert!(unsafe {
            environment(
                ENV_GET_LOG_INTERFACE,
                std::ptr::addr_of_mut!(buffer).cast(),
            )
        });
        assert!(buffer.log.is_some());
        assert_eq!(buffer.guard, usize::MAX);
        assert_eq!(
            std::mem::size_of::<LogCallback>(),
            std::mem::size_of::<LogPrintfFn>()
        );
    }

    #[test]
    fn ds_boot_and_touch_options() {
        let _guard = globals_guard();
        seed_core_options(platforms::profile_for("nds").unwrap());
        for (key, expected) in [
            (c"melonds_boot_directly", c"enabled"),
            (c"melonds_touch_mode", c"Touch"),
        ] {
            let mut var = Variable {
                key: key.as_ptr(),
                value: std::ptr::null(),
            };
            assert!(unsafe {
                environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
            });
            assert!(!var.value.is_null());
            assert_eq!(unsafe { CStr::from_ptr(var.value) }, expected);
        }
    }

    #[test]
    fn psp_backend_defaults_and_software_override() {
        let _guard = globals_guard();
        let get = |key: &CStr| -> String {
            let mut var = Variable {
                key: key.as_ptr(),
                value: std::ptr::null(),
            };
            assert!(unsafe {
                environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
            });
            assert!(!var.value.is_null());
            unsafe { CStr::from_ptr(var.value) }
                .to_string_lossy()
                .into_owned()
        };
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert_eq!(
            get(c"ppsspp_backend"),
            if cfg!(target_os = "macos") {
                "vulkan"
            } else {
                "none"
            }
        );
        std::env::set_var("RETROBOX_PSP_BACKEND", "software");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert_eq!(get(c"ppsspp_backend"), "none");
        assert_eq!(get(c"ppsspp_software_rendering"), "enabled");
        assert_eq!(get(c"ppsspp_auto_frameskip"), "enabled");
        // RETROBOX_PSP_BACKEND 的显式覆盖（§12）。
        std::env::set_var("RETROBOX_PSP_BACKEND", "vulkan");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert_eq!(get(c"ppsspp_backend"), "vulkan");
        assert_eq!(get(c"ppsspp_software_rendering"), "disabled");
        assert_eq!(get(c"ppsspp_auto_frameskip"), "disabled");
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        clear_hw_render();
    }

    #[test]
    fn psp_quality_matches_registered_ppsspp_values() {
        let _guard = globals_guard();
        std::env::remove_var("RETROBOX_PSP_INTERNAL_RESOLUTION");
        let mut map = HashMap::new();
        for internal in 1..=8 {
            let o = retrobox_video::graphics::Options {
                internal,
                anisotropy: 3,
                upscale: 1,
                msaa: 2,
                ..Default::default()
            };
            apply_psp_options(&mut map, o);
            let expected = format!("{}x{}", internal * 480, internal * 272);
            assert_eq!(
                map["ppsspp_internal_resolution"].to_bytes(),
                expected.as_bytes()
            );
        }
        assert_eq!(map["ppsspp_mulitsample_level"].as_c_str(), c"x4");
        assert_eq!(map["ppsspp_texture_scaling_level"].as_c_str(), c"2x");
        assert_eq!(
            map["ppsspp_texture_anisotropic_filtering"].as_c_str(),
            c"8x"
        );
    }

    #[test]
    fn psp_internal_resolution_is_seeded_and_updates_core_variable() {
        let _guard = globals_guard();
        std::env::set_var("RETROBOX_PSP_INTERNAL_RESOLUTION", "3x");
        seed_core_options(platforms::profile_for("psp").unwrap());
        let mut var = Variable {
            key: c"ppsspp_internal_resolution".as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe {
            environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
        });
        assert_eq!(unsafe { CStr::from_ptr(var.value) }, c"1440x816");
        assert!(set_internal_resolution("psp", 6).unwrap());
        assert!(poll_variable_update());
        let mut var = Variable {
            key: c"ppsspp_internal_resolution".as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe {
            environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
        });
        assert_eq!(unsafe { CStr::from_ptr(var.value) }, c"2880x1632");
        assert!(!set_internal_resolution("nes", 4).unwrap());
        std::env::remove_var("RETROBOX_PSP_INTERNAL_RESOLUTION");
    }

    #[test]
    fn internal_resolution_capabilities_use_real_core_values() {
        let _guard = globals_guard();
        assert_eq!(
            internal_resolution_option("ps1"),
            Some("pcsx_rearmed_scale_hires")
        );
        assert_eq!(internal_resolution_option("pce"), Some("pce_scaling"));
        assert_eq!(
            internal_resolution_option("arcade"),
            Some("mame2003-plus_vector_resolution")
        );
        assert_eq!(internal_resolution_option("nds"), None);
        seed_core_options(platforms::profile_for("ps1").unwrap());
        assert!(set_internal_resolution("ps1", 2).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("pcsx_rearmed_scale_hires"),
            Some(&"enabled".to_owned())
        );
        assert_eq!(
            internal_resolution_capability("pce").unwrap().values,
            &["auto", "lores", "hires"]
        );
        assert_eq!(
            internal_resolution_capability("arcade").unwrap().values[2],
            "1024x768"
        );
        assert!(poll_variable_update());
    }

    #[test]
    fn new_platform_internal_resolution_capabilities() {
        let _guard = globals_guard();
        assert_eq!(
            internal_resolution_option("n64"),
            Some("mupen64plus-43screensize")
        );
        let cap = internal_resolution_capability("n64").unwrap();
        assert_eq!(cap.values.len(), 8);
        assert_eq!(cap.values[0], "320x240");
        assert_eq!(cap.values[7], "2560x1920");
        seed_core_options(platforms::profile_for("n64").unwrap());
        assert!(set_internal_resolution("n64", 4).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("mupen64plus-43screensize"),
            Some(&"1280x960".to_owned())
        );
        assert_eq!(
            internal_resolution_option("dreamcast"),
            Some("reicast_internal_resolution")
        );
        let cap = internal_resolution_capability("dreamcast").unwrap();
        assert_eq!(cap.values, &["1x", "2x", "4x", "8x"]);
        seed_core_options(platforms::profile_for("dreamcast").unwrap());
        assert!(set_internal_resolution("dreamcast", 3).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("reicast_internal_resolution"),
            Some(&"4x".to_owned())
        );
        assert_eq!(
            internal_resolution_option("gc"),
            Some("dolphin_efb_scale")
        );
        let cap = internal_resolution_capability("gc").unwrap();
        assert_eq!(cap.values, &["1", "2", "3", "4", "5", "6", "7", "8"]);
        seed_core_options(platforms::profile_for("gc").unwrap());
        assert!(set_internal_resolution("gc", 3).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(snapshot.get("dolphin_efb_scale"), Some(&"3".to_owned()));
        for platform in [
            "sms",
            "gg",
            "atari2600",
            "wonderswan",
            "ngp",
            "pcfx",
            "segacd",
            "32x",
            "saturn",
        ] {
            assert_eq!(internal_resolution_option(platform), None, "{platform}");
        }
        assert!(poll_variable_update());
    }

    fn poll_variable_update() -> bool {
        let mut changed = false;
        assert!(unsafe {
            environment(
                ENV_GET_VARIABLE_UPDATE,
                std::ptr::addr_of_mut!(changed).cast(),
            )
        });
        changed
    }

    #[test]
    fn env_reports_dupe_and_writes_update_flag_once() {
        let _guard = globals_guard();
        let mut dupe = false;
        assert!(unsafe { environment(ENV_GET_CAN_DUPE, std::ptr::addr_of_mut!(dupe).cast()) });
        assert!(dupe);

        set_core_option("retrobox_test_option", "enabled").unwrap();
        assert!(!unsafe { environment(ENV_GET_VARIABLE_UPDATE, std::ptr::null_mut()) });
        assert!(poll_variable_update());
        let mut changed = true;
        assert!(unsafe {
            environment(
                ENV_GET_VARIABLE_UPDATE,
                std::ptr::addr_of_mut!(changed).cast(),
            )
        });
        assert!(!changed);
    }

    #[test]
    fn accepts_xrgb8888_and_rgb565_but_nothing_else() {
        let _guard = globals_guard();
        for (format, expected) in [
            (PIXEL_XRGB8888, PixelFormat::Xrgb8888),
            (PIXEL_RGB565, PixelFormat::Rgb565),
        ] {
            let mut value = format;
            assert!(unsafe {
                environment(ENV_SET_PIXEL_FORMAT, std::ptr::addr_of_mut!(value).cast())
            });
            let current = *super::callbacks::PIXEL_FORMAT.lock().unwrap();
            assert_eq!(
                current,
                if expected == PixelFormat::Xrgb8888 {
                    PIXEL_XRGB8888
                } else {
                    PIXEL_RGB565
                }
            );
        }
        let mut unsupported = 0u32;
        assert!(!unsafe {
            environment(
                ENV_SET_PIXEL_FORMAT,
                std::ptr::addr_of_mut!(unsupported).cast(),
            )
        });
    }

    #[test]
    fn set_hw_render_accepts_vulkan_and_rejects_other_contexts() {
        let _guard = globals_guard();
        seed_core_options(platforms::profile_for("nes").unwrap());
        HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        use retrobox_video::vulkan_context::{RetroHwRenderCallback, RETRO_HW_CONTEXT_VULKAN};
        let mut cb = RetroHwRenderCallback::default();
        cb.context_type = RETRO_HW_CONTEXT_VULKAN;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) });
        assert!(hw_render_requested());
        let mut gl = RetroHwRenderCallback::default();
        gl.context_type = 1;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(gl).cast()) });
        assert!(hw_render_requested());
        let mut unknown = RetroHwRenderCallback::default();
        unknown.context_type = 99;
        assert!(!unsafe {
            environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(unknown).cast())
        });
        assert!(!hw_render_requested());
        clear_hw_render();
        retrobox_video::gl_frontend::take_frontend_and_teardown();
    }

    #[test]
    fn hw_render_interface_is_gated_until_context_reset() {
        let _guard = globals_guard();
        clear_hw_render();
        let mut interface: *const c_void = 0x1 as *const c_void;
        assert!(!unsafe {
            environment(
                ENV_GET_HW_RENDER_INTERFACE,
                std::ptr::addr_of_mut!(interface).cast(),
            )
        });
        assert!(interface.is_null() || interface == 0x1 as *const c_void);
    }

    #[test]
    fn preferred_hw_render_writes_vulkan_type() {
        let _guard = globals_guard();
        HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut preferred = 0u32;
        let _ = unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        };
        assert_eq!(
            preferred,
            retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN
        );
    }

    #[test]
    fn psp_software_override_denies_hw_render_and_explicit_vulkan_allows() {
        let _guard = globals_guard();
        std::env::set_var("RETROBOX_PSP_BACKEND", "software");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert!(!HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
        let mut preferred = 0u32;
        let answered = unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        };
        assert!(!answered, "PSP 软件模式不应声明 preferred hw render");
        assert_eq!(preferred, 0);
        let mut cb = retrobox_video::vulkan_context::RetroHwRenderCallback::default();
        cb.context_type = retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN;
        assert!(!unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) });

        std::env::set_var("RETROBOX_PSP_BACKEND", "vulkan");
        seed_core_options(platforms::profile_for("psp").unwrap());
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        assert!(HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
        let answered = unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        };
        assert_eq!(
            preferred,
            retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN
        );
        assert!(answered || !retrobox_video::vulkan_frontend::vulkan_available());

        seed_core_options(platforms::profile_for("nes").unwrap());
        assert!(HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn hw_frame_buffer_valid_is_recognised_and_dupe_does_not_panic() {
        let _guard = globals_guard();
        HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        use retrobox_video::vulkan_context::{RetroHwRenderCallback, RETRO_HW_CONTEXT_VULKAN};
        let mut cb = RetroHwRenderCallback::default();
        cb.context_type = RETRO_HW_CONTEXT_VULKAN;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) });
        let valid = retrobox_video::vulkan_context::RETRO_HW_FRAME_BUFFER_VALID;
        unsafe { super::callbacks::video_refresh(valid, 480, 272, 0) };
        let frame = callbacks()
            .lock()
            .unwrap()
            .hw_frame
            .take()
            .expect("hw frame recorded");
        assert_eq!((frame.width, frame.height), (480, 272));
        assert!(!frame.duped);
        unsafe { super::callbacks::video_refresh(std::ptr::null(), 0, 0, 0) };
        let frame = callbacks()
            .lock()
            .unwrap()
            .hw_frame
            .take()
            .expect("dupe frame recorded");
        assert!(frame.duped);
        let _ = HW_RENDER.lock().unwrap().take();
    }

    #[test]
    fn set_variables_v0_registers_defaults_and_preserves_3ds_seeds() {
        let _guard = globals_guard();
        let profile = platforms::profile_for("3ds").unwrap();
        seed_core_options(profile);

        let k_cache = std::ffi::CString::new("citra_use_hw_shader_cache").unwrap();
        let v_cache =
            std::ffi::CString::new("Save hardware shader cache to disk; enabled|disabled").unwrap();
        let k_layout = std::ffi::CString::new("citra_layout_option").unwrap();
        let v_layout = std::ffi::CString::new(
            "Screen layout positioning; Default Top-Bottom Screen|Side by Side",
        )
        .unwrap();
        let vars = [
            super::ffi::Variable {
                key: k_cache.as_ptr(),
                value: v_cache.as_ptr(),
            },
            super::ffi::Variable {
                key: k_layout.as_ptr(),
                value: v_layout.as_ptr(),
            },
            super::ffi::Variable {
                key: std::ptr::null(),
                value: std::ptr::null(),
            },
        ];
        assert!(unsafe {
            environment(super::ffi::ENV_SET_VARIABLES, vars.as_ptr().cast_mut().cast())
        });

        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("citra_use_hw_shaders"),
            Some(&"disabled".to_owned())
        );
        assert_eq!(
            snapshot.get("citra_use_hw_shader_cache"),
            Some(&"disabled".to_owned())
        );
        assert_eq!(
            snapshot.get("citra_layout_option"),
            Some(&"Default Top-Bottom Screen".to_owned())
        );

        let mut query = super::ffi::Variable {
            key: k_cache.as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe {
            environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(query).cast())
        });
        assert_eq!(
            unsafe { std::ffi::CStr::from_ptr(query.value) }
                .to_str()
                .unwrap(),
            "disabled"
        );

        let entries = core_option_entries();
        let cache_entry = entries
            .iter()
            .find(|e| e.key == "citra_use_hw_shader_cache")
            .expect("v0 variable recorded in option defs");
        assert_eq!(cache_entry.current_value, "disabled");
        assert_eq!(cache_entry.values.len(), 2);
        seed_core_options(platforms::profile_for("nes").unwrap());
    }

    fn zeroed_v2_def() -> super::ffi::CoreOptionV2Definition {
        super::ffi::CoreOptionV2Definition {
            key: std::ptr::null(),
            desc: std::ptr::null(),
            desc_categorized: std::ptr::null(),
            info: std::ptr::null(),
            info_categorized: std::ptr::null(),
            category_key: std::ptr::null(),
            values: unsafe { std::mem::zeroed() },
            default_value: std::ptr::null(),
        }
    }

    fn zeroed_v1_def() -> super::ffi::CoreOptionDefinition {
        super::ffi::CoreOptionDefinition {
            key: std::ptr::null(),
            desc: std::ptr::null(),
            info: std::ptr::null(),
            values: unsafe { std::mem::zeroed() },
            default_value: std::ptr::null(),
        }
    }

    #[test]
    fn get_language_and_v2_intl_merge_preserve_raw_values_and_localize_ui() {
        let _guard = globals_guard();
        set_core_language_english(false);
        let mut lang = 999u32;
        assert!(unsafe {
            environment(
                super::ffi::ENV_GET_LANGUAGE,
                std::ptr::addr_of_mut!(lang).cast(),
            )
        });
        assert_eq!(lang, super::ffi::RETRO_LANGUAGE_CHINESE_SIMPLIFIED);

        set_core_language_english(true);
        assert!(unsafe {
            environment(
                super::ffi::ENV_GET_LANGUAGE,
                std::ptr::addr_of_mut!(lang).cast(),
            )
        });
        assert_eq!(lang, super::ffi::RETRO_LANGUAGE_ENGLISH);
        set_core_language_english(false);

        seed_core_options(platforms::profile_for("gc").unwrap());

        let k_efb = std::ffi::CString::new("dolphin_efb_scale").unwrap();
        let d_efb_cat =
            std::ffi::CString::new("Graphics > Settings > Internal Resolution").unwrap();
        let i_efb_cat = std::ffi::CString::new("Internal render resolution scale.").unwrap();
        let v1 = std::ffi::CString::new("1").unwrap();
        let l1 = std::ffi::CString::new("1x Native (640x528)").unwrap();
        let v4 = std::ffi::CString::new("4").unwrap();
        let l4 = std::ffi::CString::new("4x Native (2560x2112) for 1440p").unwrap();

        let k_custom = std::ffi::CString::new("upstream_sample_opt").unwrap();
        let d_custom_en = std::ffi::CString::new("Custom Option").unwrap();
        let i_custom_en = std::ffi::CString::new("English description").unwrap();
        let d_custom_zh = std::ffi::CString::new("上游简体选项").unwrap();
        let i_custom_zh = std::ffi::CString::new("来自核心本地表的简体说明").unwrap();
        let val_on = std::ffi::CString::new("enabled").unwrap();
        let lbl_on_zh = std::ffi::CString::new("开启(上游)").unwrap();

        let mut def_a = zeroed_v2_def();
        def_a.key = k_efb.as_ptr();
        def_a.desc_categorized = d_efb_cat.as_ptr();
        def_a.info_categorized = i_efb_cat.as_ptr();
        def_a.values[0] = super::ffi::CoreOptionValue {
            value: v1.as_ptr(),
            label: l1.as_ptr(),
        };
        def_a.values[1] = super::ffi::CoreOptionValue {
            value: v4.as_ptr(),
            label: l4.as_ptr(),
        };
        def_a.default_value = v1.as_ptr();

        let mut def_b = zeroed_v2_def();
        def_b.key = k_custom.as_ptr();
        def_b.desc = d_custom_en.as_ptr();
        def_b.info = i_custom_en.as_ptr();
        def_b.values[0] = super::ffi::CoreOptionValue {
            value: val_on.as_ptr(),
            label: val_on.as_ptr(),
        };
        def_b.default_value = val_on.as_ptr();

        let us_defs = [def_a, def_b, zeroed_v2_def()];
        let us = super::ffi::CoreOptionsV2 {
            categories: std::ptr::null(),
            definitions: us_defs.as_ptr(),
        };

        let mut def_b_zh = zeroed_v2_def();
        def_b_zh.key = k_custom.as_ptr();
        def_b_zh.desc = d_custom_zh.as_ptr();
        def_b_zh.info = i_custom_zh.as_ptr();
        def_b_zh.values[0] = super::ffi::CoreOptionValue {
            value: val_on.as_ptr(),
            label: lbl_on_zh.as_ptr(),
        };
        def_b_zh.default_value = val_on.as_ptr();
        let local_defs = [def_b_zh, zeroed_v2_def()];
        let local = super::ffi::CoreOptionsV2 {
            categories: std::ptr::null(),
            definitions: local_defs.as_ptr(),
        };
        let intl = super::ffi::CoreOptionsV2Intl {
            us: std::ptr::addr_of!(us),
            local: std::ptr::addr_of!(local),
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_SET_CORE_OPTIONS_V2_INTL,
                std::ptr::addr_of!(intl).cast_mut().cast(),
            )
        });

        // V1 INTL 检查
        let k_v1 = std::ffi::CString::new("stella2014_palette").unwrap();
        let d_v1_en = std::ffi::CString::new("Color Palette").unwrap();
        let mut def_v1 = zeroed_v1_def();
        def_v1.key = k_v1.as_ptr();
        def_v1.desc = d_v1_en.as_ptr();
        def_v1.values[0] = super::ffi::CoreOptionValue {
            value: val_on.as_ptr(),
            label: val_on.as_ptr(),
        };
        def_v1.default_value = val_on.as_ptr();
        let v1_us = [def_v1, zeroed_v1_def()];
        let v1_intl = super::ffi::CoreOptionsV1Intl {
            us: v1_us.as_ptr(),
            local: std::ptr::null(),
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_SET_CORE_OPTIONS_INTL,
                std::ptr::addr_of!(v1_intl).cast_mut().cast(),
            )
        });

        let entries = core_option_entries();
        let efb = entries.iter().find(|e| e.key == "dolphin_efb_scale").unwrap();
        assert_eq!(
            efb.display_desc(true),
            "Graphics > Settings > Internal Resolution"
        );
        assert_eq!(efb.display_desc(false), "图形 > 设置 > 3D 内部分辨率");
        assert_eq!(
            efb.display_value_label("4", false),
            "4× 原生 (2560×2112 · 适合 1440p)"
        );
        assert_eq!(efb.values[1].0, "4");

        let up = entries.iter().find(|e| e.key == "upstream_sample_opt").unwrap();
        assert_eq!(up.display_desc(false), "上游简体选项");
        assert_eq!(up.display_info(false), "来自核心本地表的简体说明");
        assert_eq!(up.display_value_label("enabled", false), "开启(上游)");
        assert_eq!(up.display_desc(true), "Custom Option");
        assert_eq!(up.values[0].0, "enabled");

        let v1_entry = entries.iter().find(|e| e.key == "stella2014_palette").unwrap();
        assert_eq!(v1_entry.display_desc(false), "电视信号色彩方案");
        assert_eq!(v1_entry.display_value_label("enabled", false), "开启");

        seed_core_options(platforms::profile_for("nes").unwrap());
    }
}
