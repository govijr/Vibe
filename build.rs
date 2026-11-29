use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=src/sparkle_bridge.m");
    println!("cargo:rerun-if-env-changed=SPARKLE_FRAMEWORK_PATH");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || env::var_os("CARGO_FEATURE_MACOS_UPDATES").is_none()
    {
        return;
    }

    let framework_dir = PathBuf::from(
        env::var_os("SPARKLE_FRAMEWORK_PATH")
            .expect("macos-updates requires SPARKLE_FRAMEWORK_PATH, the directory containing Sparkle.framework"),
    );
    if !framework_dir.join("Sparkle.framework").is_dir() {
        panic!("SPARKLE_FRAMEWORK_PATH does not contain Sparkle.framework: {}", framework_dir.display());
    }

    cc::Build::new()
        .file("src/sparkle_bridge.m")
        .flag("-fobjc-arc")
        .flag(&format!("-F{}", framework_dir.display()))
        .compile("gx_sparkle_bridge");

    println!("cargo:rustc-link-search=framework={}", framework_dir.display());
    println!("cargo:rustc-link-lib=framework=Sparkle");
    println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
}
