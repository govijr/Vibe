fn main() {
    println!("cargo:rerun-if-changed=packaging/windows.rc");
    println!("cargo:rerun-if-changed=packaging/gx.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // GPUI loads icon resource #1 for the window and taskbar. The shell
        // also uses this icon for gx.exe and its Start menu shortcuts.
        embed_resource::compile("packaging/windows.rc", embed_resource::NONE)
            .manifest_required()
            .expect("couldn't embed the Windows application icon");
    }
}
