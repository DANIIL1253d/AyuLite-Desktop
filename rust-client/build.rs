fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/icon.ico")
            .set("ProductName", "AyuLite Rust")
            .set("FileDescription", "AyuLite Rust Desktop")
            .set("OriginalFilename", "AyuLiteRust.exe")
            .set("LegalCopyright", "AyuLite contributors")
            .set_version_info(winresource::VersionInfo::FILEVERSION, 0x0000_0001_0004_0000)
            .set_version_info(
                winresource::VersionInfo::PRODUCTVERSION,
                0x0000_0001_0004_0000,
            );
        resource
            .compile()
            .expect("Windows resource compilation failed");
    }
    println!("cargo:rerun-if-changed=assets/icon.ico");
}
