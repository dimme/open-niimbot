//! Adds what Windows and macOS want to know about the programs.

fn main() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "OpenNiimbot");
        resource.set("FileDescription", "OpenNiimbot");
        resource.compile().expect("the Windows resources can be compiled");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|system| system == "macos") {
        // Without a reason for using Bluetooth, macOS ends the program.
        println!("cargo::rerun-if-changed=packaging/Info.plist");
        let text = std::fs::read_to_string("packaging/Info.plist").expect("it is in the project");
        let folder = std::env::var("OUT_DIR").expect("Cargo sets it");
        let file = std::path::Path::new(&folder).join("Info.plist");
        std::fs::write(&file, text.replace("VERSION", env!("CARGO_PKG_VERSION")))
            .expect("Cargo made the folder");
        let section = format!("-Wl,-sectcreate,__TEXT,__info_plist,{}", file.display());
        println!("cargo::rustc-link-arg-bin=open-niimbot={section}");
    }
}
