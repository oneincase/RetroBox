//! ARM64 NativeActivity host and platform-independent tests of local storage.
#![deny(warnings)]

#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "android", test))]
mod library;

#[cfg(any(target_os = "android", test))]
mod input;

#[cfg(any(target_os = "android", test))]
mod saves;

#[cfg(any(target_os = "android", test))]
mod transfer;
