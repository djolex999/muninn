fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Tauri needs the Common Controls v6 manifest (comctl32 TaskDialogIndirect). tauri-build puts
        // it in the app's .exe resource only, so `cargo test` binaries die at start with
        // STATUS_ENTRYPOINT_NOT_FOUND. Embed the same manifest through the linker in every binary
        // instead, and switch tauri-build's copy off so the app does not get it twice.
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"))
            .join("windows-app-manifest.xml");
        println!("cargo:rerun-if-changed=windows-app-manifest.xml");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        let windows = tauri_build::WindowsAttributes::new_without_app_manifest();
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("failed to run tauri-build");
    } else {
        tauri_build::build();
    }
}
