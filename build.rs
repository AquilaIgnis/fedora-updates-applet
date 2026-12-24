use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};

fn main() {
    // Without these, changing any file of the package, notes included, relinks the programs,
    // which takes minutes with link-time optimization.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src");

    // The applet and the panel are separate programs, which this tells apart if one was
    // built without the other.
    let mut sources = DefaultHasher::new();
    hash(Path::new("src"), &mut sources);
    println!("cargo:rustc-env=BUILD_ID={:016x}", sources.finish());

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

/// Adds the name and contents of every file below `path`, in a fixed order.
fn hash(path: &Path, hasher: &mut DefaultHasher) {
    if path.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        entries.iter().for_each(|entry| hash(entry, hasher));
    } else {
        path.hash(hasher);
        fs::read(path).unwrap().hash(hasher);
    }
}
