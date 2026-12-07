//! Choosing GTK's renderer on machines without a real graphics card.
//!
//! GTK prefers Vulkan. On a virtual machine or a server with only a virtual display adapter there is no Vulkan
//! driver, so Mesa's software Vulkan (lavapipe) is used, and it can crash when the window grows. GTK's OpenGL renderer
//! is stable there, so Ferry picks it when every graphics device is a virtual one. A `GSK_RENDERER` set by the user
//! is always kept. Linux only: elsewhere GTK chooses.

/// Display adapters of virtual machines and server boards, which have no Vulkan driver of their own.
const VIRTUAL_DRIVERS: [&str; 15] = [
    "vmwgfx",
    "virtio_gpu",
    "virtio-gpu",
    "qxl",
    "cirrus",
    "cirrus-qemu",
    "bochs",
    "bochs-drm",
    "vboxvideo",
    "hyperv_drm",
    "simpledrm",
    "vkms",
    "vgem",
    "ast",
    "mgag200",
];

/// Uses GTK's OpenGL renderer when no real graphics card is present. Call before GTK starts and before any other
/// thread exists.
pub fn choose() {
    // Only Linux shows its graphics devices this way; elsewhere GTK's own choice stands.
    if !cfg!(target_os = "linux") || std::env::var_os("GSK_RENDERER").is_some() {
        return;
    }
    if only_virtual(&render_drivers()) {
        // SAFETY: called at start-up, before any other thread exists.
        unsafe {
            std::env::set_var("GSK_RENDERER", gl_name(gtk::minor_version()));
        }
    }
}

/// GTK's name for its OpenGL renderer: "ngl" up to 4.16 ("gl" was the old one there), "gl" since 4.18 (where "ngl"
/// only lives on as a deprecated alias).
fn gl_name(gtk_minor: u32) -> &'static str {
    if gtk_minor >= 18 { "gl" } else { "ngl" }
}

/// The kernel drivers of the render nodes (`/sys/class/drm/renderD*`).
fn render_drivers() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|e| std::fs::read_link(e.path().join("device/driver")).ok())
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

/// No render node at all, or only virtual adapters.
fn only_virtual(drivers: &[String]) -> bool {
    drivers.iter().all(|d| VIRTUAL_DRIVERS.contains(&d.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_cards_keep_vulkan() {
        assert!(!only_virtual(&["amdgpu".into()]));
        assert!(!only_virtual(&["i915".into(), "vmwgfx".into()]));
        assert!(only_virtual(&["vmwgfx".into()]));
        assert!(only_virtual(&["virtio_gpu".into()]));
        assert!(only_virtual(&[]));
    }

    #[test]
    fn names_the_gl_renderer_for_each_gtk() {
        assert_eq!(gl_name(14), "ngl");
        assert_eq!(gl_name(16), "ngl");
        assert_eq!(gl_name(18), "gl");
        assert_eq!(gl_name(22), "gl");
    }
}
