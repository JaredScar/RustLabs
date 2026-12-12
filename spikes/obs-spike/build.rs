fn main() {
    #[cfg(target_os = "linux")]
    for arg in [
        "-Wl,-rpath,$ORIGIN",
        "-Wl,-rpath,$ORIGIN/..",
        "-Wl,-rpath,$ORIGIN/obs-plugins/64bit",
    ] {
        println!("cargo:rustc-link-arg={arg}");
    }
}
