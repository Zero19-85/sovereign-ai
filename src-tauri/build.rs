fn main() {
    // Embed the requireAdministrator manifest through tauri-build's own Windows resource step.
    // tauri-build already compiles a resource file (icon, version info, manifest); a second
    // resource compiler such as winres would collide with it at link time (duplicate VERSION
    // and manifest resources), so the manifest is supplied here instead.
    println!("cargo:rerun-if-changed=sovereign.exe.manifest");

    let windows =
        tauri_build::WindowsAttributes::new().app_manifest(include_str!("sovereign.exe.manifest"));
    let attributes = tauri_build::Attributes::new().windows_attributes(windows);

    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
