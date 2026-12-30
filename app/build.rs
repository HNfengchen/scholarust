fn main() {
    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    {
        // Let MSVC embed Common Controls v6 into every target (including `--lib`
        // unit test executables) instead of only the bin target via tauri_build.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
        )
        .expect("failed to run tauri-build");
        return;
    }
    #[cfg(not(all(target_os = "windows", target_env = "msvc")))]
    tauri_build::build()
}