fn main() {
    // Windows: app icon + manifest (Common Controls v6, per-monitor DPI, UTF-8 code page).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        for f in ["assets/namelia.rc", "assets/namelia.ico", "assets/namelia.manifest"] {
            println!("cargo:rerun-if-changed={f}");
        }
        embed_resource::compile("assets/namelia.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("compile Windows resources");
    }
}
