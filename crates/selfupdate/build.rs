fn main() {
    // The triple this crate is compiled for, which is the binary's own.
    println!(
        "cargo:rustc-env=SELFUPDATE_TARGET={}",
        std::env::var("TARGET").expect("cargo sets TARGET for build scripts")
    );
}
