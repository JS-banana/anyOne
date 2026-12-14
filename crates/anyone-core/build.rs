use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=ANYONE_APP_VERSION");
    let version =
        env::var("ANYONE_APP_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
    assert!(
        version.split('.').count() == 3 && version.split('.').all(|n| n.parse::<u32>().is_ok()),
        "expected a numeric X.Y.Z app version"
    );
    println!("cargo:rustc-env=ANYONE_VERSION={version}");
    for key in [
        "GHOSTTY_VT_PREFIX",
        "ANYONE_DEPS_DIR",
        "HOME",
        "ANYONE_HEADER",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let prefix = match env::var_os("GHOSTTY_VT_PREFIX").filter(|s| !s.is_empty()) {
        Some(prefix) => PathBuf::from(prefix),
        None => env::var_os("ANYONE_DEPS_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env::var_os("HOME").expect("HOME is not set"))
                    .join("Library/Caches/anyone-deps")
            })
            .join("ghostty-vt-1.0.2"),
    };
    // Match check.sh, which interprets a relative dependency directory at the workspace root.
    let prefix = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(prefix);
    let lib = prefix.join("lib");
    let archive = lib.join("libghostty-vt.a");
    let header = prefix.join("include/ghostty/vt.h");
    assert!(
        archive.is_file() && header.is_file(),
        "libghostty-vt is missing; run scripts/fetch-ghostty-vt.sh and check GHOSTTY_VT_PREFIX"
    );
    assert!(
        fs::read_dir(&lib)
            .expect("cannot read VT library directory")
            .all(|entry| {
                entry.is_ok_and(|e| {
                    e.path().is_file() && e.path().extension().is_some_and(|s| s == "a")
                })
            }),
        "the VT library directory must contain only static archives"
    );
    for path in [&lib, &archive, &header] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    println!(
        "cargo:rustc-link-search=native={}",
        lib.canonicalize().expect("VT library directory").display()
    );
    println!("cargo:rustc-link-lib=static=ghostty-vt");

    println!("cargo:rerun-if-changed=include/anyone_core.h");
    println!("cargo:rerun-if-changed=cbindgen.toml");
    let mut builder = cbindgen::Builder::new();
    for path in [
        "src/ffi.rs",
        "src/ffi/detect.rs",
        "src/ffi/input.rs",
        "src/ffi/profile.rs",
        "src/ffi/render.rs",
        "src/ffi/runtime.rs",
        "src/ffi/session.rs",
        "src/vt/render.rs",
    ] {
        println!("cargo:rerun-if-changed={path}");
        builder = builder.with_src(path);
    }
    let bindings = builder
        .with_config(cbindgen::Config::from_file("cbindgen.toml").expect("cbindgen config"))
        .generate()
        .expect("generate anyone_core.h");
    let mut generated = Vec::new();
    bindings.write(&mut generated);
    let committed = "include/anyone_core.h";
    match env::var("ANYONE_HEADER").as_deref() {
        Ok("update") => fs::write(committed, generated).expect("update anyone_core.h"),
        Ok("check") => assert!(
            fs::read(committed).is_ok_and(|contents| contents == generated),
            "anyone_core.h is stale; run ANYONE_HEADER=update cargo build -p anyone-core"
        ),
        _ => fs::write(
            PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("anyone_core.h"),
            generated,
        )
        .expect("write generated anyone_core.h"),
    }
}
