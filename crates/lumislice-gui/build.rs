//! Embeds the application icon and version metadata into the Windows
//! executable. On every other target this build script does nothing.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/branding/lumislice.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    let version = env!("CARGO_PKG_VERSION");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/branding/lumislice.ico")
        .set("ProductName", "MEAIS Lumislice")
        .set("FileDescription", "MEAIS Lumislice resin slicer")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set("CompanyName", "Lumislice contributors")
        .set(
            "LegalCopyright",
            "Lumislice contributors, MIT OR Apache-2.0",
        )
        .set("OriginalFilename", "lumislice.exe");
    if let Err(error) = resource.compile() {
        panic!("failed to embed Windows resources: {error}");
    }
}

#[cfg(not(windows))]
fn embed_windows_resources() {
    // Cross-compiling for Windows from a non-Windows host: the resource
    // compiler is not available, so the executable is built without an icon.
    println!("cargo:warning=Windows resources not embedded (non-Windows build host)");
}
