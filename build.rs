use std::path::PathBuf;

fn link_libghostty_vt() {
    println!("cargo:rerun-if-env-changed=GHOSTTY_VT_LIB_DIR");

    if let Ok(dir) = std::env::var("GHOSTTY_VT_LIB_DIR") {
        let path = PathBuf::from(&dir);
        if path.join("libghostty-vt.a").is_file() {
            println!("cargo:rustc-link-search=native={dir}");
            println!("cargo:rustc-link-lib=static=ghostty-vt");
            return;
        }
        panic!("GHOSTTY_VT_LIB_DIR={dir} does not contain libghostty-vt.a");
    }

    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let vendored = PathBuf::from(manifest_dir).join("target/vendor/libghostty-vt/lib");
        if vendored.join("libghostty-vt.a").is_file() {
            println!("cargo:rustc-link-search=native={}", vendored.display());
            println!("cargo:rustc-link-lib=static=ghostty-vt");
            return;
        }
    }

    if pkg_config::Config::new()
        .atleast_version("1.0.0")
        .probe("libghostty-vt")
        .is_ok()
    {
        return;
    }

    panic!(
        "libghostty-vt >= 1.0.0 not found. Run `bash scripts/fetch-libghostty-vt.sh` \
         (downloads prebuilt static library, no Zig needed), set GHOSTTY_VT_LIB_DIR, \
         or install system `libghostty-vt`."
    );
}

fn main() {
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");

    if let Err(err) = pkg_config::Config::new()
        .atleast_version("3.0.0")
        .probe("fcft")
    {
        panic!("fcft >= 3.0.0 is required (install fcft / libfcft-dev): {err}");
    }

    if let Err(err) = pkg_config::Config::new()
        .atleast_version("0.32.0")
        .probe("pixman-1")
    {
        panic!("pixman-1 >= 0.32.0 is required (install pixman / libpixman-1-dev): {err}");
    }

    link_libghostty_vt();
}
