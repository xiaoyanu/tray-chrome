fn main() {
    println!("cargo:rerun-if-changed=frontend/dist");
    println!("cargo:rerun-if-changed=../Resources/Ampeross-Ampola-Chrome.ico");
    tauri_build::build();
}
