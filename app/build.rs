fn main() {
    println!("cargo:rustc-check-cfg=cfg(windows)");
}
