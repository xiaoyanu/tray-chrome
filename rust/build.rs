use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=traychrome.rc");
    println!("cargo:rerun-if-changed=../Resources/Ampeross-Ampola-Chrome.ico");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    let host = env::var("HOST").expect("Cargo build host");
    let arch = host.split('-').next().expect("host architecture");
    let compiler = find_msvc_tools::find_windows_sdk(arch)
        .and_then(|sdk| {
            sdk.path()
                .map(|dir| dir.join("rc.exe"))
                .find(|path| path.is_file())
        })
        .unwrap_or_else(|| PathBuf::from("rc.exe"));
    let resource = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"))
        .join("traychrome.res");
    let status = Command::new(compiler)
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg("traychrome.rc")
        .status()
        .expect("run rc.exe from the Windows SDK");
    assert!(
        status.success(),
        "compiling the application icon failed: {status}"
    );
    println!(
        "cargo:rustc-link-arg-bin=traychrome-rust={}",
        resource.display()
    );
}
