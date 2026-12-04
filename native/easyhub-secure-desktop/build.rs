// The UAC prompt, Explorer properties and process lists take the program name from the
// VERSIONINFO `FileDescription`; a Rust binary ships none. winresource compiles it with
// the MSVC toolchain's `rc.exe` (UTF-8 via code_page 65001); FileVersion/ProductVersion
// come from Cargo.toml's `package.version`.
#[cfg(windows)]
fn main() {
    let mut resource = winresource::WindowsResource::new();
    resource
        .set("FileDescription", "EasyHub 원격 접근")
        .set("ProductName", "EasyHub")
        .set("CompanyName", "EasyHub")
        .set("OriginalFilename", "easyhub-secure-desktop.exe")
        .set("LegalCopyright", "Copyright (C) EasyHub");
    if let Err(error) = resource.compile() {
        panic!("easyhub-secure-desktop version resource: {error}");
    }
}

#[cfg(not(windows))]
fn main() {}
