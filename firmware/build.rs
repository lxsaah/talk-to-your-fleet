fn main() {
    aimdb_build_info::BuildInfo::from_cargo_env()
        .ext("board", "nucleo-h563zi")
        .ext(
            "power_reading",
            if std::env::var_os("CARGO_FEATURE_V2").is_some() {
                "v2"
            } else {
                "v1"
            },
        )
        .write()
        .expect("build info");
    // Same layout as AimDB's STM32H5 examples: the build-info section sits
    // between the vector table and the code, where a probe can find it.
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=--defsym=AIMDB_BUILD_INFO_ADDR=0x08000400");
    println!("cargo:rustc-link-arg-bins=--defsym=_stext=0x08002000");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Taimdb_build_info.x");
    println!("cargo:rustc-link-arg-bins=-Tdefmt.x");
}
