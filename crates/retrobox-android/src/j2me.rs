//! Android `:j2me` isolated service process bridge exposed as C symbols for `libfreej2me_libretro.so`.

use jni::{
    objects::{GlobalRef, JIntArray, JObjectArray, JValue},
    sys::jint,
    JavaVM,
};
use std::{
    ffi::{c_char, c_int, CStr},
    sync::OnceLock,
};

struct HostBridge {
    vm: JavaVM,
    activity: GlobalRef,
}

static HOST_BRIDGE: OnceLock<HostBridge> = OnceLock::new();

pub fn register_host(vm: JavaVM, activity: GlobalRef) {
    let _ = HOST_BRIDGE.set(HostBridge { vm, activity });
}

#[unsafe(no_mangle)]
pub extern "C" fn retrobox_android_j2me_spawn(
    argc: c_int,
    argv: *const *const c_char,
    out_read_fd: *mut c_int,
    out_write_fd: *mut c_int,
) -> c_int {
    let Some(bridge) = HOST_BRIDGE.get() else {
        return -1;
    };
    let Ok(mut env) = bridge.vm.attach_current_thread() else {
        return -1;
    };
    let count = argc.max(0) as usize;
    let Ok(string_class) = env.find_class("java/lang/String") else {
        return -1;
    };
    let Ok(empty) = env.new_string("") else {
        return -1;
    };
    let Ok(j_argv): Result<JObjectArray, _> = env.new_object_array(count as i32, &string_class, &empty)
    else {
        return -1;
    };
    if !argv.is_null() {
        for i in 0..count {
            let ptr = unsafe { *argv.add(i) };
            if !ptr.is_null() {
                let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
                if let Ok(js) = env.new_string(s.as_ref()) {
                    let _ = env.set_object_array_element(&j_argv, i as i32, &js);
                }
            }
        }
    }
    let res = env.call_method(
        &bridge.activity,
        "spawnJ2meProcess",
        "([Ljava/lang/String;)[I",
        &[JValue::Object(&j_argv)],
    );
    let _ = env.exception_clear();
    let Ok(val) = res else {
        return -1;
    };
    let Ok(obj) = val.l() else {
        return -1;
    };
    if obj.is_null() {
        return -1;
    }
    let arr = JIntArray::from(obj);
    let mut tuple = [0 as jint; 3];
    if env.get_int_array_region(&arr, 0, &mut tuple).is_err() {
        return -1;
    }
    if !out_read_fd.is_null() {
        unsafe { *out_read_fd = tuple[1] as c_int };
    }
    if !out_write_fd.is_null() {
        unsafe { *out_write_fd = tuple[2] as c_int };
    }
    tuple[0] as c_int
}

#[unsafe(no_mangle)]
pub extern "C" fn retrobox_android_j2me_kill(session_id: c_int) {
    let Some(bridge) = HOST_BRIDGE.get() else {
        return;
    };
    let Ok(mut env) = bridge.vm.attach_current_thread() else {
        return;
    };
    let _ = env.call_method(
        &bridge.activity,
        "killJ2meProcess",
        "(I)V",
        &[JValue::Int(session_id)],
    );
    let _ = env.exception_clear();
}
