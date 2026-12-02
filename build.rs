fn main() {
    cc::Build::new()
        .file("src/skylight/platform.m")
        .file("src/skylight/sources.m")
        .flag("-fobjc-arc")
        .compile("platform");
    println!("cargo:rerun-if-changed=src/skylight/platform.m");
    println!("cargo:rerun-if-changed=src/skylight/sources.m");
    println!("cargo:rustc-link-search=framework=/System/Library/PrivateFrameworks");
}
