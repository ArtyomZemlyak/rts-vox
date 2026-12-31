fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Windows MSVC defaults to a 1 MiB main-thread stack (vs 8 MiB on Linux/macOS),
        // which Bevy ECS systems + Laboratory scene transitions can exhaust in release LTO.
        println!("cargo:rustc-link-arg-bin=blast=/STACK:8388608");
        println!("cargo:rustc-link-arg-bin=blast-candidate=/STACK:8388608");
    }
}
