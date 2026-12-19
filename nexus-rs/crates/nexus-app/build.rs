//! On Windows, put the icon inside `nexus.exe` (Explorer, the taskbar and Alt-Tab read it
//! from there). Everything is under `cfg(windows)`: on Linux and macOS this does nothing and
//! the build needs no extra crate.

#[cfg(windows)]
fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    // Only when the program is being built for Windows (this script runs on the build host).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../../packaging/icons/icon.ico");
    resource.set("ProductName", "Nexus Guard");
    resource.set("FileDescription", "Nexus Guard");
    if let Err(error) = resource.compile() {
        // A build without the icon is still a working program: say so and carry on.
        println!("cargo:warning=could not add the Windows icon: {error}");
    }
}

#[cfg(not(windows))]
fn main() {}
