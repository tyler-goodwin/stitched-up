//! Gives the Windows executable its icon.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Without a resource compiler the editor still works; its file just has no icon.
    if let Err(e) = winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .compile()
    {
        println!("cargo:warning=no icon in the executable: {e}");
    }
}
