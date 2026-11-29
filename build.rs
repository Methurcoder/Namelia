fn main() {
    // Windows: app icon + manifest (Common Controls v6, per-monitor DPI, UTF-8 code page).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/namelia.rc");
        embed_resource::compile("assets/namelia.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("compile Windows resources");
    }
}
