fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/dock2.ico")
            .set("ProductName", "Dock2")
            .set("FileDescription", "Dock2")
            .set("OriginalFilename", "Dock2.exe")
            .compile()
            .expect("embedding the icon and version info should not fail");
    }
}
