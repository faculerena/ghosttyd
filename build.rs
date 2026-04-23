fn main() {
    println!("cargo:rustc-link-lib=ghostty-vt");
    println!("cargo:rustc-link-search=native=/usr/lib");
    println!("cargo:rerun-if-changed=build.rs");
}
