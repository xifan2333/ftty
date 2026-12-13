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
}
