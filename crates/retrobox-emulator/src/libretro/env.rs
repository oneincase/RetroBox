//! Libretro `retro_environment` C 回调分发器。

use super::callbacks::{
    apply_geometry_update, apply_system_av_info_update, get_sensor_input, hw_render_is_metal,
    record_core_message, save_directory_ptr, set_rumble_state, set_sensor_state,
    system_directory_ptr,
};
use super::context::session;
use super::ffi::{
    retrobox_log_shim, CoreControllerType, CoreInputDescriptor, CoreOptionDefinition,
    CoreOptionsV1Intl, CoreOptionsV2, CoreOptionsV2Intl, GameGeometry, LogCallback,
    RetroControllerInfo, RetroDiskControlCallback, RetroFrameTimeCallback, RetroInputDescriptor,
    RetroKeyboardCallback, RetroMessage, RetroMessageExt, RetroRumbleInterface,
    RetroSensorInterface, SystemAvInfo, Variable, ENV_GET_CAN_DUPE,
    ENV_GET_CORE_ASSETS_DIRECTORY, ENV_GET_CORE_OPTIONS_VERSION,
    ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT, ENV_GET_HW_RENDER_INTERFACE,
    ENV_GET_LANGUAGE, ENV_GET_LOG_INTERFACE, ENV_GET_MESSAGE_INTERFACE_VERSION,
    ENV_GET_PREFERRED_HW_RENDER, ENV_GET_RUMBLE_INTERFACE, ENV_GET_SAVE_DIRECTORY,
    ENV_GET_SENSOR_INTERFACE, ENV_GET_SYSTEM_DIRECTORY, ENV_GET_VARIABLE,
    ENV_GET_VARIABLE_UPDATE, ENV_SET_CONTROLLER_INFO, ENV_SET_CORE_OPTIONS,
    ENV_SET_CORE_OPTIONS_INTL, ENV_SET_CORE_OPTIONS_V2, ENV_SET_CORE_OPTIONS_V2_INTL,
    ENV_SET_DISK_CONTROL_EXT_INTERFACE, ENV_SET_DISK_CONTROL_INTERFACE, ENV_SET_GEOMETRY,
    ENV_SET_HW_RENDER, ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE, ENV_SET_HW_SHARED_CONTEXT,
    ENV_SET_INPUT_DESCRIPTORS, ENV_SET_MESSAGE, ENV_SET_MESSAGE_EXT, ENV_SET_PIXEL_FORMAT,
    ENV_SET_ROTATION, ENV_SET_SYSTEM_AV_INFO, ENV_SET_VARIABLES, ENV_SHUTDOWN,
    MAX_CONTROLLER_PORTS, PIXEL_RGB565, PIXEL_XRGB8888, RETRO_HW_CONTEXT_METAL,
    RETRO_HW_CONTEXT_OPENGL, RETRO_HW_CONTEXT_OPENGLES2, RETRO_HW_CONTEXT_OPENGLES3,
    RETRO_HW_CONTEXT_OPENGLES_VERSION, RETRO_HW_CONTEXT_OPENGL_CORE, RETRO_LOG_INFO,
};
use super::options::{
    options, retro_language_id, store_v0_variables, store_v1_intl_defaults,
    store_v1_option_defaults, store_v2_intl_defaults, store_v2_option_defaults,
};
use super::render_fit::{
    preferred_hw_context, PreferredHwContext, HW_RENDER_ALLOWED, REJECT_GL_HW_RENDER,
};
use super::vfs::{retro_vfs_interface_info, RetroVfsInterface, ENV_GET_VFS_INTERFACE, VFS_INTERFACE};
use std::ffi::{c_char, c_void, CStr};

static METAL_HW_RENDER_INTERFACE: retrobox_video::metal_frontend::RetroHwRenderInterfaceMetal =
    retrobox_video::metal_frontend::RetroHwRenderInterfaceMetal {
        interface_type: retrobox_video::metal_frontend::RETRO_HW_RENDER_INTERFACE_METAL,
        interface_version: retrobox_video::metal_frontend::RETRO_HW_RENDER_INTERFACE_METAL_VERSION,
        handle: std::ptr::null_mut(),
        set_iosurface: Some(retrobox_video::metal_frontend::set_iosurface_callback),
    };

pub(super) unsafe extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    match command {
        // Cemu / RetroBox private cache progress, sent from the GPU thread.
        0x52425750 if !data.is_null() => {
            let [stage, done, total] = unsafe { data.cast::<[u32; 3]>().read_unaligned() };
            crate::runtime::core_process::report_warmup(stage, done, total);
            super::callbacks::report_warmup(stage, done, total);
            true
        }
        ENV_GET_VARIABLE if !data.is_null() => {
            let var = &mut *data.cast::<Variable>();
            var.value = std::ptr::null();
            if var.key.is_null() {
                return false;
            }
            let key = CStr::from_ptr(var.key).to_bytes();
            let map = options().lock().unwrap();
            let Some(value) = map
                .get(String::from_utf8_lossy(key).as_ref())
                .map(|value| session().pin_cstr(value.as_c_str()))
            else {
                return false;
            };
            var.value = value;
            true
        }
        // 允许核心选择帧复制。必须回写 true——Gambatte 等核心视 dupe 支持
        // 为硬性要求（返回 false 会拒绝运行）。
        ENV_GET_CAN_DUPE if !data.is_null() => {
            data.cast::<bool>().write(true);
            true
        }
        // 选项变更通过 dirty 标志通知核心，避免在 UI 线程直接调用核心。
        // libretro.h §GET_VARIABLE_UPDATE: return support, write the change bit
        // through bool*. Never consume pending changes on an invalid query.
        ENV_GET_VARIABLE_UPDATE if !data.is_null() => {
            let changed = session()
                .core_options_dirty
                .swap(false, std::sync::atomic::Ordering::AcqRel);
            data.cast::<bool>().write(changed);
            true
        }
        ENV_SET_PIXEL_FORMAT => {
            if data.is_null() {
                return false;
            }
            let requested = data.cast::<u32>().read();
            if requested != PIXEL_XRGB8888 && requested != PIXEL_RGB565 {
                return false;
            }
            *session().pixel_format.lock().unwrap() = requested;
            true
        }
        // 提供核心日志函数：mame2003 等核心存在不带判空的 log_cb 调用，
        // 不提供日志接口会在 retro_load_game 中跳转空指针（实测 SIGSEGV）
        ENV_GET_LOG_INTERFACE if !data.is_null() => {
            // libretro.h 只为函数指针分配空间，日志级别是调用参数。
            data.cast::<LogCallback>().write(LogCallback {
                log: Some(retrobox_log_shim),
            });
            true
        }
        ENV_GET_LANGUAGE if !data.is_null() => {
            data.cast::<u32>().write(retro_language_id());
            true
        }
        // 核心注册选项表（含默认值与多语言表）：存下默认值并合并上游中文本地化。
        ENV_SET_CORE_OPTIONS_V2_INTL if !data.is_null() => {
            let intl = &*data.cast::<CoreOptionsV2Intl>();
            if intl.us.is_null() {
                return false;
            }
            let us = &*intl.us;
            if us.definitions.is_null() {
                return false;
            }
            unsafe { store_v2_intl_defaults(us.definitions, intl.local) }
        }
        ENV_SET_CORE_OPTIONS_V2 if !data.is_null() => {
            let options_v2 = &*data.cast::<CoreOptionsV2>();
            if options_v2.definitions.is_null() {
                return false;
            }
            unsafe { store_v2_option_defaults(options_v2.definitions) }
        }
        ENV_SET_CORE_OPTIONS_INTL if !data.is_null() => {
            let intl = &*data.cast::<CoreOptionsV1Intl>();
            if intl.us.is_null() {
                return false;
            }
            unsafe { store_v1_intl_defaults(intl.us, intl.local) }
        }
        ENV_SET_CORE_OPTIONS if !data.is_null() => unsafe {
            store_v1_option_defaults(data.cast::<CoreOptionDefinition>())
        },
        ENV_SET_VARIABLES if !data.is_null() => unsafe {
            store_v0_variables(data.cast::<Variable>())
        },
        // 记录核心请求的显示旋转（街机竖屏游戏必需）；显示层负责转正画面
        ENV_SET_ROTATION if !data.is_null() => {
            *session().rotation.lock().unwrap() = data.cast::<u32>().read() & 3;
            true
        }
        ENV_GET_CORE_OPTIONS_VERSION if !data.is_null() => {
            data.cast::<u32>().write(2);
            true
        }
        // 帧时间回调：核心在 load_game 期间设（ruffle 会 ?-返回失败）。
        // 必须保存并在每帧 run 前调用（见 run_frame），否则依赖 delta 的核心（ruffle）不会 tick。
        21 if !data.is_null() => {
            let cb = data.cast::<RetroFrameTimeCallback>().read();
            *session().frame_time_callback.lock().unwrap() = Some(cb);
            true
        }
        // RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS（11）
        ENV_SET_INPUT_DESCRIPTORS => {
            if !data.is_null() {
                let mut cur = data.cast::<RetroInputDescriptor>();
                let mut out = Vec::new();
                for _ in 0..256 {
                    let item = &*cur;
                    if item.description.is_null() {
                        break;
                    }
                    // 防御部分核心（如 rust-libretro / Ruffle）传入缺少 NULL 哨兵的描述符数组：
                    // 若端口/设备/按键字段已超出合法 Libretro 范围，立即终止遍历，避免越界读野指针触发 SIGBUS。
                    if item.port >= 16
                        || (item.device & 0xFF) > 6
                        || item.index >= 64
                        || item.id >= 1024
                    {
                        break;
                    }
                    let desc = CStr::from_ptr(item.description).to_string_lossy().into_owned();
                    if item.port < MAX_CONTROLLER_PORTS as u32 && !desc.is_empty() {
                        out.push(CoreInputDescriptor {
                            port: item.port,
                            device: item.device,
                            index: item.index,
                            id: item.id,
                            description: desc,
                        });
                    }
                    cur = cur.add(1);
                }
                *session().input_descriptors.lock().unwrap() = out;
            }
            true
        }
        // RETRO_ENVIRONMENT_SET_KEYBOARD_CALLBACK（12）
        12 if !data.is_null() => {
            let cb = data.cast::<RetroKeyboardCallback>().read();
            *session().keyboard_callback.lock().unwrap() = cb.callback;
            true
        }
        // RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE（13）/ EXT（58）
        ENV_SET_DISK_CONTROL_INTERFACE | ENV_SET_DISK_CONTROL_EXT_INTERFACE if !data.is_null() => {
            let dc = data.cast::<RetroDiskControlCallback>().read();
            *session().disk_control.lock().unwrap() = Some(dc);
            true
        }
        // RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME（18）
        18 => true,
        // RETRO_ENVIRONMENT_SET_CONTROLLER_INFO（35）
        ENV_SET_CONTROLLER_INFO => {
            if !data.is_null() {
                let mut info = data.cast::<RetroControllerInfo>();
                let mut per_port: [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] =
                    Default::default();
                for slot in &mut per_port {
                    let entry = &*info;
                    if entry.types.is_null() || entry.num_types == 0 {
                        break;
                    }
                    let count = entry.num_types.min(32) as usize;
                    let slice = std::slice::from_raw_parts(entry.types, count);
                    for d in slice {
                        if !d.desc.is_null() {
                            let label = CStr::from_ptr(d.desc).to_string_lossy().into_owned();
                            if !label.is_empty() {
                                slot.push(CoreControllerType {
                                    desc: label,
                                    id: d.id,
                                });
                            }
                        }
                    }
                    info = info.add(1);
                }
                *session().controller_info.lock().unwrap() = per_port;
            }
            true
        }
        // RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE（23）
        ENV_GET_RUMBLE_INTERFACE if !data.is_null() => {
            data.cast::<RetroRumbleInterface>()
                .write(RetroRumbleInterface {
                    set_rumble_state: Some(set_rumble_state),
                });
            true
        }
        // RETRO_ENVIRONMENT_GET_INPUT_BITMASKS（65587）：我们支持 JOYPAD_MASK 查询
        65587 => true,
        // Ruffle libretro 在 set_environment 时强制要求 VFS v3（缺了直接 panic）
        ENV_GET_VFS_INTERFACE if !data.is_null() => {
            let info = &mut *data.cast::<retro_vfs_interface_info>();
            if info.required_interface_version > 3 {
                return false;
            }
            info.iface = &VFS_INTERFACE as *const RetroVfsInterface;
            info.required_interface_version = 3;
            true
        }
        ENV_SET_MESSAGE if !data.is_null() => {
            let msg = &*data.cast::<RetroMessage>();
            if !msg.msg.is_null() {
                let text = CStr::from_ptr(msg.msg).to_string_lossy().into_owned();
                record_core_message(RETRO_LOG_INFO, text);
            }
            true
        }
        ENV_GET_MESSAGE_INTERFACE_VERSION if !data.is_null() => {
            data.cast::<u32>().write(1);
            true
        }
        ENV_SET_MESSAGE_EXT if !data.is_null() => {
            let ext = &*data.cast::<RetroMessageExt>();
            if !ext.msg.is_null() {
                let text = CStr::from_ptr(ext.msg).to_string_lossy().into_owned();
                record_core_message(ext.level, text);
            }
            true
        }
        ENV_SHUTDOWN => {
            session()
                .shutdown_requested
                .store(true, std::sync::atomic::Ordering::Release);
            true
        }
        ENV_SET_GEOMETRY if !data.is_null() => {
            let geom = data.cast::<GameGeometry>().read();
            apply_geometry_update(geom);
            true
        }
        ENV_SET_SYSTEM_AV_INFO if !data.is_null() => {
            let info = data.cast::<SystemAvInfo>().read();
            apply_system_av_info_update(info);
            true
        }
        ENV_GET_SENSOR_INTERFACE if !data.is_null() => {
            data.cast::<RetroSensorInterface>()
                .write(RetroSensorInterface {
                    set_sensor_state: Some(set_sensor_state),
                    get_sensor_input: Some(get_sensor_input),
                });
            true
        }
        ENV_SET_HW_SHARED_CONTEXT => {
            session()
                .hw_shared_context
                .store(true, std::sync::atomic::Ordering::Release);
            true
        }
        ENV_GET_SYSTEM_DIRECTORY | ENV_GET_CORE_ASSETS_DIRECTORY => {
            if data.is_null() {
                return false;
            }
            data.cast::<*const c_char>().write(system_directory_ptr());
            true
        }
        ENV_GET_SAVE_DIRECTORY => {
            if data.is_null() {
                return false;
            }
            data.cast::<*const c_char>().write(save_directory_ptr());
            true
        }
        // ---- 阶段 2：libretro Vulkan ABI --------------------------------
        ENV_SET_HW_RENDER if !data.is_null() => {
            if !HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed) {
                // 拒绝请求：PPSSPP 等核心按规范回退软件渲染
                *session().hw_render.lock().unwrap() = None;
                return false;
            }
            let requested = data
                .cast::<retrobox_video::vulkan_context::RetroHwRenderCallback>()
                .read();
            let gl_requested = matches!(
                requested.context_type,
                RETRO_HW_CONTEXT_OPENGL
                    | RETRO_HW_CONTEXT_OPENGLES2
                    | RETRO_HW_CONTEXT_OPENGLES3
                    | RETRO_HW_CONTEXT_OPENGLES_VERSION
                    | RETRO_HW_CONTEXT_OPENGL_CORE
            );
            if gl_requested && REJECT_GL_HW_RENDER.load(std::sync::atomic::Ordering::Relaxed) {
                // 当目标 OS 最高 GL 版本低于核心最低要求（如 macOS GL 4.1 跑 Citra GLSL 430
                // 或 PCSX2 GL 4.2+）时严格拒绝 GL 回退，避免 C++ 着色器断言崩溃。
                eprintln!(
                    "[render-fit] 拒绝 OpenGL 回退请求（context_type={}）：当前系统配置严格要求 Vulkan",
                    requested.context_type
                );
                *session().hw_render.lock().unwrap() = None;
                return false;
            }
            if cfg!(target_os = "android")
                && matches!(
                    requested.context_type,
                    RETRO_HW_CONTEXT_OPENGL | RETRO_HW_CONTEXT_OPENGL_CORE
                )
            {
                // Android 仅提供 OpenGL ES，拒绝桌面 OpenGL / OpenGL Core，迫使 PCSX2 等核心降级探测 OPENGLES_VERSION。
                eprintln!(
                    "[render-fit] Android 拒绝桌面 OpenGL 上下文请求（context_type={}）",
                    requested.context_type
                );
                *session().hw_render.lock().unwrap() = None;
                return false;
            }
            if cfg!(target_os = "android")
                && requested.context_type == RETRO_HW_CONTEXT_OPENGLES_VERSION
                && !retrobox_video::gl_frontend::gles_version_supported(
                    requested.version_major,
                    requested.version_minor,
                )
            {
                eprintln!(
                    "[render-fit] Android OpenGL ES {}.{} 低于核心最低版本要求，拒绝硬件上下文",
                    requested.version_major, requested.version_minor
                );
                *session().hw_render.lock().unwrap() = None;
                return false;
            }
            if gl_requested {
                // OpenGL 系核心（mupen64plus-next / Citra / PCSX enhanced）：
                // 按 libretro 规范就地回填核心传入的 retro_hw_render_callback。
                let mut callback = requested;
                retrobox_video::gl_frontend::fill_gl_callback(&mut callback);
                data.cast::<retrobox_video::vulkan_context::RetroHwRenderCallback>()
                    .write(callback);
                *session().hw_render.lock().unwrap() = Some(callback);
                true
            } else if requested.context_type == RETRO_HW_CONTEXT_METAL {
                if !retrobox_video::metal_frontend::metal_hw_available() {
                    *session().hw_render.lock().unwrap() = None;
                    return false;
                }
                *session().hw_render.lock().unwrap() = Some(requested);
                true
            } else if requested.context_type
                != retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN
            {
                *session().hw_render.lock().unwrap() = None;
                return false;
            } else {
                *session().hw_render.lock().unwrap() = Some(requested);
                true
            }
        }
        ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE if !data.is_null() => {
            let negotiation = data
                .cast::<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan>()
                .read();
            *session().hw_negotiation.lock().unwrap() = Some(negotiation);
            true
        }
        ENV_GET_PREFERRED_HW_RENDER if !data.is_null() => {
            if !HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed) {
                data.cast::<u32>().write(0);
                return false;
            }
            match preferred_hw_context() {
                PreferredHwContext::Vulkan => {
                    data.cast::<u32>()
                        .write(retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN);
                    true
                }
                PreferredHwContext::Metal => {
                    data.cast::<u32>().write(RETRO_HW_CONTEXT_METAL);
                    true
                }
                PreferredHwContext::OpenGlCore => {
                    data.cast::<u32>().write(RETRO_HW_CONTEXT_OPENGL_CORE);
                    true
                }
                PreferredHwContext::OpenGlCompat => {
                    data.cast::<u32>().write(preferred_gl_compat_context(
                        super::render_fit::HostOs::current(),
                    ));
                    true
                }
                PreferredHwContext::None => {
                    data.cast::<u32>().write(0);
                    false
                }
            }
        }
        // libretro.h：data 是 struct retro_hw_render_context_negotiation_interface
        // { interface_type, interface_version }——前端只回填 offset 4 的 interface_version。
        ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT if !data.is_null() => {
            data.cast::<u32>()
                .add(1)
                .write(retrobox_video::vulkan_context::RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION);
            true
        }
        ENV_GET_HW_RENDER_INTERFACE if !data.is_null() => {
            if hw_render_is_metal() {
                if !*session().metal_interface_ready.lock().unwrap() {
                    return false;
                }
                let ptr = (&raw const METAL_HW_RENDER_INTERFACE).cast::<c_void>();
                data.cast::<*const c_void>().write(ptr);
                return true;
            }
            let ready = *session().vulkan_interface_ready.lock().unwrap();
            if !ready {
                return false;
            }
            let Some(interface) = retrobox_video::vulkan_frontend::interface_pointer() else {
                return false;
            };
            data.cast::<*const c_void>().write(interface);
            true
        }
        _ => false,
    }
}

fn preferred_gl_compat_context(host_os: super::render_fit::HostOs) -> u32 {
    if matches!(
        host_os,
        super::render_fit::HostOs::Android | super::render_fit::HostOs::HarmonyOs
    ) {
        RETRO_HW_CONTEXT_OPENGLES3
    } else {
        RETRO_HW_CONTEXT_OPENGL
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libretro::render_fit::HostOs;

    #[test]
    fn preferred_gl_compat_context_uses_gles3_on_mobile_hosts() {
        assert_eq!(preferred_gl_compat_context(HostOs::Android), RETRO_HW_CONTEXT_OPENGLES3);
        assert_eq!(preferred_gl_compat_context(HostOs::HarmonyOs), RETRO_HW_CONTEXT_OPENGLES3);
        assert_eq!(preferred_gl_compat_context(HostOs::Linux), RETRO_HW_CONTEXT_OPENGL);
        assert_eq!(preferred_gl_compat_context(HostOs::Windows), RETRO_HW_CONTEXT_OPENGL);
    }
}
