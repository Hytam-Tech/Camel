// Gives camel.exe its icon (Explorer, taskbar, Alt+Tab). Only Windows builds embed it.
fn main() {
    println!("cargo:rerun-if-changed=assets/brand/camel.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        // camel.exe runs elevated: its imported DLLs come from System32, never from the folder it sits in
        if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
            println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        }
        winresource::WindowsResource::new().set_icon("assets/brand/camel.ico").compile().expect("embedding the icon failed");
    }
}
