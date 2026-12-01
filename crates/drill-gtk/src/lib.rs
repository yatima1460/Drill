#![cfg(target_os = "linux")]
#![deny(unsafe_code)]

#[cfg(test)]
#[allow(unsafe_code)]
mod desktop_theme;
#[allow(unsafe_code)]
pub mod linux_app_catalog;

/// Read the AI settings without starting GTK or connecting to a display.
#[allow(unsafe_code)]
pub fn mcp_enabled() -> bool {
    unsafe extern "C" {
        fn drill_gtk_mcp_enabled() -> std::ffi::c_int;
    }

    // SAFETY: The native function reads a GLib key file and takes no arguments.
    unsafe { drill_gtk_mcp_enabled() != 0 }
}
