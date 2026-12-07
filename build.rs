//! Compile the vendored Zig EVM and link it into the Rust crate.

use std::{env, path::PathBuf, process::Command};

fn main() {
    for path in ["build.zig", "vendor"] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=ZIG");

    // docs.rs generates API documentation without linking native binaries.
    println!("cargo:rerun-if-env-changed=DOCS_RS");
    if env::var_os("DOCS_RS").is_some() {
        return;
    }

    if env::var_os("CARGO_FEATURE_FULL_GUILLOTINE").is_some() {
        link_full();
    }

    let zig = mini_zig();
    let version = Command::new(&zig)
        .arg("version")
        .output()
        .expect("Zig 0.15.2 is required. Install it or set ZIG to the compiler path");
    let installed = String::from_utf8_lossy(&version.stdout);
    assert!(
        version.status.success() && installed.trim() == "0.15.2",
        "expected Zig 0.15.2, found {:?}. Set ZIG to the supported compiler",
        installed.trim()
    );

    let target = env::var("TARGET").unwrap();
    let zig_target = match target.as_str() {
        "aarch64-apple-darwin" => "aarch64-macos",
        "x86_64-apple-darwin" => "x86_64-macos",
        "aarch64-unknown-linux-gnu" => "aarch64-linux-gnu",
        "x86_64-unknown-linux-gnu" => "x86_64-linux-gnu",
        _ => panic!(
            "unsupported target {target}. Use a GNU/Linux or macOS target on x86_64 or AArch64"
        ),
    };

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let status = Command::new(&zig)
        .args(["build", "-Doptimize=ReleaseSafe"])
        .arg(format!("-Dtarget={zig_target}"))
        .arg("--cache-dir")
        .arg(out.join("zig-cache"))
        .arg("--prefix")
        .arg(out.join("zig-out"))
        .status()
        .expect("failed to run zig build");
    assert!(status.success(), "failed to build the Zig EVM: {status}");
    let lib = out.join("zig-out/lib");
    assert!(
        lib.join("libguillotine_mini.a").is_file(),
        "Zig did not install the EVM archive"
    );
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=static=guillotine_mini");
}

fn link_full() {
    for name in ["GUILLOTINE_LIB_DIR", "GUILLOTINE_SRC_DIR", "GUILLOTINE_ZIG"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let lib = if let Some(lib) = env::var_os("GUILLOTINE_LIB_DIR") {
        PathBuf::from(lib)
    } else if let Some(src) = env::var_os("GUILLOTINE_SRC_DIR") {
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("full");
        let status = Command::new(env::var_os("GUILLOTINE_ZIG").unwrap_or_else(|| "zig".into()))
            .current_dir(&src)
            .args([
                "build",
                "shared",
                "-Doptimize=ReleaseFast",
                "-Dstrip=true",
                "--prefix",
            ])
            .arg(&out)
            .status()
            .expect("failed to build full Guillotine");
        assert!(status.success(), "full Guillotine build failed: {status}");
        for input in [
            "src",
            "build.zig",
            "build.zig.zon",
            "sdks/c/include/guillotine.h",
            "lib/voltaire/src",
            "lib/ark/src",
            "lib/foundry-compilers/src",
        ] {
            println!(
                "cargo:rerun-if-changed={}",
                PathBuf::from(&src).join(input).display()
            );
        }
        out.join("lib")
    } else {
        panic!("full-guillotine requires GUILLOTINE_LIB_DIR or GUILLOTINE_SRC_DIR");
    };
    let lib = lib.canonicalize().expect("invalid GUILLOTINE_LIB_DIR");
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=dylib=guillotine_ffi");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib.display());
}

/// Full Guillotine uses a different Zig version. Honor an explicit mini
/// compiler, then PATH, then mise's standard side-by-side installation.
fn mini_zig() -> std::ffi::OsString {
    if let Some(zig) = env::var_os("ZIG") {
        return zig;
    }
    let supported = Command::new("zig")
        .arg("version")
        .output()
        .is_ok_and(|v| v.status.success() && String::from_utf8_lossy(&v.stdout).trim() == "0.15.2");
    if supported {
        return "zig".into();
    }
    println!("cargo:rerun-if-env-changed=MISE_DATA_DIR");
    let data = env::var_os("MISE_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/mise")));
    if let Some(data) = data {
        let compiler = data.join("installs/zig/0.15.2/zig");
        if compiler.is_file() {
            return compiler.into_os_string();
        }
    }
    "zig".into()
}
