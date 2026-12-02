fn main() {
    #[cfg(target_os = "windows")]
    {
        let template = "rmtdesk-client.manifest";
        println!("cargo:rerun-if-changed={template}");
        println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
        let version = format!("{}.0", std::env::var("CARGO_PKG_VERSION").unwrap());
        let manifest =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join(template);
        let contents = std::fs::read_to_string(template).unwrap();
        std::fs::write(&manifest, contents.replace("@VERSION@", &version)).unwrap();
        println!("cargo:rustc-link-arg-bin=rmtdesk-client=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=rmtdesk-client=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
