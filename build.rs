fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest::embed_manifest(embed_manifest::new_manifest("HryGan404.wcenter"))
            .expect("embed the Windows Per-Monitor V2 application manifest");

        let icons = std::path::Path::new("packaging/windows/icons.res");
        println!("cargo:rerun-if-changed={}", icons.display());
        let resource = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            let object =
                std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("icons.o");
            let compiler = if cfg!(windows) {
                "windres"
            } else {
                "x86_64-w64-mingw32-windres"
            };
            let status = std::process::Command::new(compiler)
                .arg(icons)
                .args(["-O", "coff", "-o"])
                .arg(&object)
                .status()
                .expect("run MinGW windres");
            assert!(status.success(), "convert Windows icons to COFF");
            object
        } else {
            icons.canonicalize().expect("locate Windows icon resources")
        };
        println!("cargo:rustc-link-arg={}", resource.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}
