fn main() {
    // Rebuild when the production server URL changes so `option_env!` picks it up.
    println!("cargo:rerun-if-env-changed=SVP_SERVER_URL");
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        let url = std::env::var("SVP_SERVER_URL")
            .expect("Set SVP_SERVER_URL to the production HTTPS origin before building SecurePlayer");
        let host = url.strip_prefix("https://").unwrap_or_default();
        assert!(
            !host.is_empty() && !host.contains(['/', '?', '#', '@']) && !host.contains(char::is_whitespace),
            "SVP_SERVER_URL must be an HTTPS origin without a path or trailing slash"
        );
    }
    tauri_build::build()
}
