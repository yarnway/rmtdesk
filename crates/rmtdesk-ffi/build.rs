use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let hal_root = manifest_dir.join("../../hal");
    let include_dir = hal_root.join("include");

    println!(
        "cargo:rerun-if-changed={}",
        include_dir.join("rmtdesk_hal.h").display()
    );

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let mut build = cc::Build::new();
    build.include(&include_dir);

    match target_os.as_str() {
        "windows" => {
            let src_dir = hal_root.join("windows");
            let sources = [
                "rmtdesk_win_display.c",
                "rmtdesk_win_platform.c",
                "rmtdesk_win_tray.c",
                "rmtdesk_win_http.c",
                "rmtdesk_win_input.c",
                "rmtdesk_win_capture.c",
                "rmtdesk_win_codec.c",
                "rmtdesk_win_audio.c",
            ];
            for s in &sources {
                let p = src_dir.join(s);
                println!("cargo:rerun-if-changed={}", p.display());
                build.file(p);
            }
            build
                .flag_if_supported("/std:c11")
                .flag_if_supported("/W3")
                .flag_if_supported("/utf-8")
                .define("UNICODE", None)
                .define("_UNICODE", None)
                .compile("rmtdesk_hal");

            for lib in [
                "advapi32", "user32", "gdi32", "comdlg32", "winhttp", "ole32", "oleaut32", "uuid",
                "shell32", "crypt32", "d3d11", "dxgi", "dxguid", "mfplat", "mf", "mfuuid",
            ] {
                println!("cargo:rustc-link-lib={}", lib);
            }
        }
        "macos" => {
            let src_dir = hal_root.join("macos");
            let sources = [
                "rmtdesk_mac_display.m",
                "rmtdesk_mac_platform.m",
                "rmtdesk_mac_input.m",
                "rmtdesk_mac_capture.m",
                "rmtdesk_mac_codec.m",
                "rmtdesk_mac_audio.m",
            ];
            for s in &sources {
                let p = src_dir.join(s);
                println!("cargo:rerun-if-changed={}", p.display());
                build.file(p);
            }
            build.flag("-fobjc-arc").compile("rmtdesk_hal");

            for fw in [
                "AppKit",
                "Carbon",
                "CFNetwork",
                "CoreFoundation",
                "CoreGraphics",
                "CoreMedia",
                "CoreVideo",
                "Foundation",
                "Security",
                "VideoToolbox",
            ] {
                println!("cargo:rustc-link-lib=framework={}", fw);
            }
        }
        other => panic!("Unsupported target OS for rmtdesk-ffi HAL: {other}"),
    }
}
