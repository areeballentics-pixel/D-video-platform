fn main() {
    // Rebuild when the production server URL env var changes so `option_env!`
    // bakes the right default into release builds.
    println!("cargo:rerun-if-env-changed=SVP_SERVER_URL");
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        let url = std::env::var("SVP_SERVER_URL").expect("Set SVP_SERVER_URL for release builds");
        assert!(url.starts_with("https://") && url.len() > 8, "Use the production HTTPS API");
    }
    tauri_build::build()
}
