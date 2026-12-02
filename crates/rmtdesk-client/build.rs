fn main() {
    #[cfg(target_os = "windows")]
    {
        let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("rmtdesk-client.manifest");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rustc-link-arg-bin=rmtdesk-client=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=rmtdesk-client=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
