use std::{env, fs, path::Path};

fn main() {
    // Without this, changing any file of the package, notes included, relinks the program,
    // which takes minutes with link-time optimization.
    println!("cargo:rerun-if-changed=build.rs");
    // The loader reads the tens of thousands of relative relocations of this
    // position-independent binary at every start. Packed, they take kB instead of MB.
    println!("cargo:rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");

    // Fedora ships the unversioned linker name separately from the X11 runtime.
    // GPUI only needs the runtime library. Keep the fallback local to this build.
    if env::var("HOST") == env::var("TARGET")
        && Path::new("/usr/lib64/libxkbcommon-x11.so.0").exists()
        && !Path::new("/usr/lib64/libxkbcommon-x11.so").exists()
    {
        let out = env::var("OUT_DIR").unwrap();
        fs::write(
            format!("{out}/libxkbcommon-x11.so"),
            "INPUT ( libxkbcommon-x11.so.0 )\n",
        )
        .unwrap();
        println!("cargo:rustc-link-search=native={out}");
    }
}
