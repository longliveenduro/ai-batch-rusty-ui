#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    apply_wayland_webkit_workaround();

    aibui_desktop_lib::run();
}

#[cfg(target_os = "linux")]
fn apply_wayland_webkit_workaround() {
    // Auf Ubuntu 26.04 (Wayland) mit NVIDIA-GPUs führt der DMA-BUF-Renderer von
    // WebKitGTK 4.1 teils zu weißen Fenstern oder Wayland Protocol Error 71.
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false);

    if is_wayland && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: Läuft ganz zu Beginn von `main()`, bevor Tauri oder Tokio
        // weitere Threads starten; es gibt keinen parallelen Zugriff auf env.
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
}
