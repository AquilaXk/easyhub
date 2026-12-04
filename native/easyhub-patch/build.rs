// ProductName matches electron-builder.yml productName.
#[cfg(windows)]
fn main() {
    if std::env::var_os("CARGO_FEATURE_RESOURCE").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set("ProductName", "EasyHub")
        .set("CompanyName", "EasyHub")
        .set("FileDescription", "EasyHub")
        .set("OriginalFilename", "easyhub-patch.exe")
        .set("LegalCopyright", "Copyright (C) EasyHub")
        .set_icon("../../apps/desktop/build/easyhub.ico");
    if let Err(error) = resource.compile() {
        println!("cargo:warning=easyhub-patch version resource skipped: {error}");
    }
}

#[cfg(not(windows))]
fn main() {}
