fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=Cargo.lock");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");

    let build_time = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| {
            std::time::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default()
                .as_secs()
        });
    println!("cargo:rustc-env=DEVKIT_BUILD_TIMESTAMP={build_time}");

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
