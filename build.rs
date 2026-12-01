//! Embeds the application manifest: per-monitor-v2 DPI awareness and the
//! Common Controls v6 dependency (themed settings dialog). `embed-manifest`
//! writes the resource object itself, so neither rc.exe nor windres is needed
//! (works with both the MSVC and the GNU toolchains).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::manifest::DpiAwareness;
        use embed_manifest::{embed_manifest, new_manifest};
        embed_manifest(
            new_manifest("ClaudeUsageTray").dpi_awareness(DpiAwareness::PerMonitorV2),
        )
        .expect("unable to embed the application manifest");
    }
}
