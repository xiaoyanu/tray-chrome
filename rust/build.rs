fn main() {
    println!("cargo:rerun-if-changed=frontend/dist");
    println!("cargo:rerun-if-changed=../Resources/Ampeross-Ampola-Chrome.ico");
    println!("cargo:rerun-if-changed=windows.manifest");
    println!("cargo:rerun-if-env-changed=TRAYCHROME_PACKAGE_LITE");
    let mut windows =
        tauri_build::WindowsAttributes::new().app_manifest(include_str!("windows.manifest"));
    if std::env::var_os("TRAYCHROME_PACKAGE_LITE").is_some() {
        windows = windows.static_vc_runtime(false);
    }
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("failed to build Tauri resources");
}
