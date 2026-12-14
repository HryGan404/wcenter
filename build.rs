fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest::embed_manifest(embed_manifest::new_manifest("HryGan404.wcenter"))
            .expect("embed the Windows Per-Monitor V2 application manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
