fn main() {
    // Compile the checked-in rules with the very same engine as the shell.
    // Ship the snapshot inside the executable so renderers need no file access.
    println!("cargo:rerun-if-changed=../blocker/lists");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let rules = browsella_blocker::Blocker::bundled().serialized_rules();
    std::fs::write(out.join("bundled-rules.dat"), rules).expect("write bundled rules");
    let root = std::env::var("BROWSELLA_CEF_LIB").expect("Run scripts/build-cef.sh");
    println!("cargo:rerun-if-env-changed=BROWSELLA_CEF_LIB");
    println!("cargo:rustc-link-search=native={root}");
    println!("cargo:rustc-link-lib=dylib=cef");
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
}
