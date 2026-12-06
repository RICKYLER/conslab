//! ConsLab's effects as an OpenFX binary, for other OFX hosts (DaVinci
//! Resolve, Natron, Nuke…): the same plug-ins ConsLab has built in.
//! `cargo build --release -p conslab-ofx` makes `conslab_ofx.dll`
//! (`libconslab_ofx.so` on Linux); copied as
//! `ConsLab.ofx.bundle/Contents/Win64/ConsLab.ofx` (`Linux-x86-64`…) into
//! an OFX plug-in folder, hosts find it.

use std::ffi::c_int;

use bv_ofx_sys::OfxPlugin;

/// The specification's `OfxGetNumberOfPlugins`.
///
/// # Safety
/// Called by hosts, as the specification says.
#[allow(unsafe_code, non_snake_case)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn OfxGetNumberOfPlugins() -> c_int {
    // SAFETY: as the host calls this one.
    unsafe { bv_effects::number_of_plugins() + bv_conslab::number_of_plugins() }
}

/// The specification's `OfxGetPlugin`.
///
/// # Safety
/// Called by hosts, as the specification says.
#[allow(unsafe_code, non_snake_case)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn OfxGetPlugin(nth: c_int) -> *mut OfxPlugin {
    // ConsLab's own, then ConsLab Pack's.
    // SAFETY: as the host calls this one.
    unsafe {
        let own = bv_effects::number_of_plugins();
        if nth < own {
            bv_effects::get_plugin(nth)
        } else {
            bv_conslab::get_plugin(nth - own)
        }
    }
}
