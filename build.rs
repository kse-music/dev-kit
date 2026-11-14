fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/devkit.rc");
    println!("cargo:rerun-if-changed=assets/devkit.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            // GPUI's unoptimized table/editor render frames exceed Windows' 1 MiB default.
            // Reserve address space; committed stack memory still grows on demand.
            println!("cargo:rustc-link-arg-bin=devkit=/STACK:8388608");
            println!("cargo:rustc-link-arg-examples=/STACK:8388608");
        }
        embed_resource::compile_for("assets/devkit.rc", ["devkit"], embed_resource::NONE)
            .manifest_required()
            .expect("Failed to compile the DevKit Windows icon resource");
    }
}
