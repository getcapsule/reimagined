use std::{env, error::Error, fs, path::PathBuf, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=assets/capsule.rc");
    println!("cargo:rerun-if-changed=assets/capsule.ico");
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=WindowsSdkDir");
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    if env::var("CARGO_CFG_TARGET_ENV")? != "msvc" {
        return Err("The Windows icon build requires the MSVC toolchain and Windows SDK.".into());
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("Missing crate directory")?);
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("Missing build output directory")?)
        .join("capsule.res");
    let status = Command::new(resource_compiler()?)
        .arg("/nologo")
        .arg("/fo")
        .arg(&output)
        .arg("capsule.rc")
        .current_dir(root.join("assets"))
        .status()?;
    if !status.success() {
        return Err("Windows icon compilation failed.".into());
    }
    println!("cargo:rustc-link-arg-bin=capsule={}", output.display());
    Ok(())
}

fn resource_compiler() -> Result<PathBuf, Box<dyn Error>> {
    if let Some(path) = env::var_os("RC") {
        return Ok(path.into());
    }
    if let Some(path) = env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|path| path.join("rc.exe"))
            .find(|path| path.is_file())
    }) {
        return Ok(path);
    }
    let sdk = env::var_os("WindowsSdkDir")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("ProgramFiles(x86)").map(|path| PathBuf::from(path).join("Windows Kits/10"))
        })
        .ok_or("Windows SDK not found. Build from a Visual Studio developer terminal.")?;
    let host = env::var("HOST")?;
    let arch = if host.starts_with("aarch64") {
        "arm64"
    } else if host.starts_with("i686") {
        "x86"
    } else {
        "x64"
    };
    let mut versions: Vec<_> = fs::read_dir(sdk.join("bin"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join(arch).join("rc.exe").is_file())
        .collect();
    versions.sort();
    versions
        .pop()
        .map(|path| path.join(arch).join("rc.exe"))
        .ok_or_else(|| {
            "Windows SDK resource compiler not found. Set RC to rc.exe or use a developer terminal."
                .into()
        })
}
