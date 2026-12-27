//! Embeds MEAIS version metadata into the Windows command-line executable.
//! On every other target this build script does nothing.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    let version = env!("CARGO_PKG_VERSION");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set("ProductName", "MEAIS Lumislice")
        .set("FileDescription", "MEAIS Lumislice command-line tool")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set("CompanyName", "MEAIS")
        .set("LegalCopyright", "Aleksandr Mitroshenkov, Apache 2.0-NC")
        .set("OriginalFilename", "lumislice-cli.exe");
    if let Err(error) = resource.compile() {
        panic!("failed to embed Windows resources: {error}");
    }
}
