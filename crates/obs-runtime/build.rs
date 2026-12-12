use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTLABS_OBS_ROOT");
    println!("cargo:rerun-if-env-changed=RUSTLABS_BUNDLE");

    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        #[cfg(target_os = "windows")]
        Ok("windows") => windows_main(),
        #[cfg(target_os = "linux")]
        Ok("linux") => linux_main(),
        _ => {}
    }
}

#[cfg(target_os = "windows")]
fn windows_main() {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let runtime = env::var("RUSTLABS_OBS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest_dir.join("../../obs-dist/32.1.0"));
    println!("cargo:rerun-if-changed={}", runtime.display());

    let runtime = runtime.canonicalize().unwrap_or(runtime);
    if !runtime.join("obs.dll").is_file() {
        panic!(
            "OBS runtime not found at {}. Run scripts/fetch-obs.sh or scripts/fetch-obs.ps1 first.",
            runtime.display()
        );
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let profile_dir = out_dir
        .ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "build"))
        .and_then(|build_dir| build_dir.parent())
        .map(Path::to_path_buf)
        .expect("could not locate the Cargo profile directory from OUT_DIR");

    // An installer build copies the runtime in as real files. A junction would
    // make that copy write back into obs-dist, so release bundling skips them.
    let bundle = env::var("RUSTLABS_BUNDLE").ok().as_deref() == Some("1")
        || env::var("TAURI_CONFIG")
            .ok()
            .is_some_and(|config| config.contains("obs-dist/32.1.0"));
    stage_runtime(&runtime, &profile_dir, bundle).expect("failed to stage the OBS runtime");
    let deps = profile_dir.join("deps");
    fs::create_dir_all(&deps).expect("failed to create deps directory");
    stage_binaries(&runtime, &deps).expect("failed to stage OBS binaries next to test executables");
}

#[cfg(target_os = "windows")]
fn stage_runtime(
    runtime: &std::path::Path,
    profile_dir: &std::path::Path,
    bundle: bool,
) -> std::io::Result<()> {
    use std::fs;

    if bundle {
        // Drop junctions and hard links left by a dev build. Copying the
        // runtime onto those links fails with a sharing violation, and a
        // junction would write the copy back into obs-dist.
        clear_staged_runtime(runtime, profile_dir)?;
        return Ok(());
    }
    stage_binaries(runtime, profile_dir)?;
    for name in runtime_dirs() {
        let source = runtime.join(name);
        if source.is_dir() {
            junction(&profile_dir.join(name), &source)?;
        }
    }
    let _ = fs::metadata(profile_dir);
    Ok(())
}

#[cfg(target_os = "windows")]
fn clear_staged_runtime(
    runtime: &std::path::Path,
    profile_dir: &std::path::Path,
) -> std::io::Result<()> {
    use std::fs;

    for name in runtime_dirs() {
        let path = profile_dir.join(name);
        if path.exists() {
            remove_link_or_dir(&path)?;
        }
    }
    for entry in fs::read_dir(runtime)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if !is_runtime_binary(&name) {
            continue;
        }
        let staged = profile_dir.join(&name);
        if staged.is_file() {
            fs::remove_file(staged)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn remove_link_or_dir(path: &std::path::Path) -> std::io::Result<()> {
    use std::fs;

    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        // A junction or symlink. remove_dir detaches it and leaves the target.
        return fs::remove_dir(path).or_else(|_| fs::remove_file(path));
    }
    if metadata.is_dir() {
        return fs::remove_dir_all(path);
    }
    fs::remove_file(path)
}

#[cfg(target_os = "windows")]
fn runtime_dirs() -> [&'static str; 7] {
    [
        "data",
        "obs-plugins",
        "platforms",
        "styles",
        "iconengines",
        "imageformats",
        "locales",
    ]
}

#[cfg(target_os = "windows")]
fn is_runtime_binary(name: &std::ffi::OsStr) -> bool {
    std::path::Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "dll" | "exe" | "pak" | "bin" | "dat"
            )
        })
}

#[cfg(target_os = "windows")]
fn stage_binaries(runtime: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    use std::fs;

    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(runtime)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name();
        // CEF looks for pak/bin/dat files beside libcef.dll, which is staged next to the executable.
        if !is_runtime_binary(&name) {
            continue;
        }
        let target = destination.join(&name);
        if target.exists() {
            continue;
        }
        if fs::hard_link(entry.path(), &target).is_err() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn junction(link: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    use std::fs;
    use std::process::Command;

    if link.exists() {
        return Ok(());
    }
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent)?;
    }
    let link = strip_verbatim(&std::path::absolute(link)?);
    let target = strip_verbatim(&target.canonicalize()?);
    let command = format!("mklink /J \"{}\" \"{}\"", link.display(), target.display());
    let output = Command::new("cmd").arg("/C").arg(command).output()?;
    if output.status.success() {
        return Ok(());
    }
    // Junctions need both directories on the same local volume. Copy when the
    // Cargo target directory lives somewhere a junction cannot point out of.
    copy_dir_all(&target, &link)
}

#[cfg(target_os = "windows")]
fn strip_verbatim(path: &std::path::Path) -> PathBuf {
    let text = path.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}

#[cfg(target_os = "windows")]
fn copy_dir_all(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    use std::fs;

    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else if fs::hard_link(entry.path(), &target).is_err() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn linux_main() {
    use std::path::Path;

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let runtime = env::var("RUSTLABS_OBS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest_dir.join("../../obs-dist/32.1.0"));
    println!("cargo:rerun-if-changed={}", runtime.display());

    let root = linux_runtime_root(&runtime).unwrap_or_else(|| {
        panic!(
            "OBS runtime not found at {}. Run scripts/fetch-obs.sh first.",
            runtime.display()
        )
    });
    let lib_dir = root.join("lib").join(linux_lib_triple());
    if !lib_dir.join("libobs.so.0").is_file() {
        panic!(
            "libobs.so.0 was not found in {}. Run scripts/fetch-obs.sh first.",
            lib_dir.display()
        );
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let profile_dir = out_dir
        .ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "build"))
        .and_then(|build_dir| build_dir.parent())
        .map(Path::to_path_buf)
        .expect("could not locate the Cargo profile directory from OUT_DIR");

    let deps = profile_dir.join("deps");
    for destination in [&profile_dir, &deps] {
        stage_linux_runtime(&root, destination).expect("failed to stage the OBS runtime");
    }

    // Test binaries live in `deps`; they need the runtime next to them and one level up.
    println!("cargo:rustc-link-arg-tests=-Wl,-rpath,$ORIGIN");
    println!("cargo:rustc-link-arg-tests=-Wl,-rpath,$ORIGIN/..");
    println!("cargo:rustc-link-arg-tests=-Wl,-rpath,$ORIGIN/obs-plugins/64bit");
}

#[cfg(target_os = "linux")]
fn linux_runtime_root(runtime: &std::path::Path) -> Option<PathBuf> {
    let candidates = [runtime.to_path_buf(), runtime.join("usr/local")];
    candidates
        .into_iter()
        .find(|root| root.join("share/obs/libobs").is_dir())
}

#[cfg(target_os = "linux")]
fn linux_lib_triple() -> &'static str {
    match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "aarch64-linux-gnu",
        Ok("arm") => "arm-linux-gnueabihf",
        _ => "x86_64-linux-gnu",
    }
}

#[cfg(target_os = "linux")]
fn stage_linux_runtime(
    root: &std::path::Path,
    destination: &std::path::Path,
) -> std::io::Result<()> {
    use std::fs;
    use std::os::unix::fs::symlink;

    let lib_dir = root.join("lib").join(linux_lib_triple());
    let data_dir = root.join("share").join("obs");
    fs::create_dir_all(destination)?;

    for (name, source) in [
        ("data/libobs", data_dir.join("libobs")),
        ("obs-plugins/64bit", lib_dir.join("obs-plugins")),
        ("data/obs-plugins", data_dir.join("obs-plugins")),
    ] {
        let link = destination.join(name);
        if link.symlink_metadata().is_ok() {
            let _ = fs::remove_file(&link);
        }
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent)?;
        }
        symlink(&source, &link)?;
    }

    for entry in fs::read_dir(&lib_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if !(name_text.ends_with(".so") || name_text.contains(".so.")) {
            continue;
        }
        let link = destination.join(&name);
        if link.symlink_metadata().is_ok() {
            let _ = fs::remove_file(&link);
        }
        symlink(entry.path(), &link)?;
    }

    for helper in ["obs-ffmpeg-mux", "obs-nvenc-test"] {
        let source = root.join("bin").join(helper);
        if !source.is_file() {
            continue;
        }
        let link = destination.join(helper);
        if link.symlink_metadata().is_ok() {
            let _ = fs::remove_file(&link);
        }
        symlink(&source, &link)?;
    }
    Ok(())
}
