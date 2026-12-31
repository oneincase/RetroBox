//! ARM64 NativeActivity host and platform-independent tests of local storage.
#![deny(warnings)]

#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "android", test))]
mod adpf;
#[cfg(target_os = "android")]
mod j2me;
#[cfg(any(target_os = "android", test))]
mod library;
#[cfg(any(target_os = "android", test))]
mod home_index;
#[cfg(any(target_os = "android", test))]
mod mods;
#[cfg(any(target_os = "android", test))]
mod platforms;

#[cfg(any(target_os = "android", test))]
mod input;

#[cfg(any(target_os = "android", test))]
mod pad_prefs;

#[cfg(any(target_os = "android", test))]
mod pad_spec;

#[cfg(any(target_os = "android", test))]
mod pad_engine;

#[cfg(any(target_os = "android", test))]
mod graphics;

#[cfg(any(target_os = "android", test))]
mod gles_presenter;

#[cfg(any(target_os = "android", test))]
mod saves;

#[cfg(any(target_os = "android", test))]
mod telemetry;

#[cfg(any(target_os = "android", test))]
mod transfer;

#[cfg(any(target_os = "android", test))]
mod netplay_lobby;

#[cfg(any(target_os = "android", test))]
mod netplay_worker;
