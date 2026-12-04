//! Windows: embed the exe's icon (resource 1, which gpui loads for its
//! windows) and its application manifest (per-monitor DPI awareness).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    windows_resources();
}

#[cfg(windows)]
fn windows_resources() {
    use std::path::PathBuf;

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let packaging = manifest_dir.join("../../packaging/windows");
    let icon = packaging.join("voltrus-tools.ico");
    let manifest = packaging.join("voltrus-tools.exe.manifest");
    for path in [&icon, &manifest] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    // The .rc names the icon by absolute path, so rc.exe finds it from any
    // working directory.
    let quoted = |path: &PathBuf| path.display().to_string().replace('\\', "\\\\");
    let rc =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets it")).join("voltrus-tools.rc");
    let source = format!("1 ICON \"{}\"\n", quoted(&icon));
    std::fs::write(&rc, source).expect("write voltrus-tools.rc");
    embed_resource::compile_for(&rc, ["voltrus-tools"], embed_resource::NONE)
        .manifest_required()
        .expect("compile the Windows resources");
    // The linker embeds a default manifest; merge ours into it rather than
    // add a second one as a resource.
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}
