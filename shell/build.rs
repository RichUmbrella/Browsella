fn main() {
    // Compile the checked-in rules with the very same engine as the shell.
    // Ship the snapshot inside the executable so renderers need no file access.
    println!("cargo:rerun-if-changed=../blocker/lists");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let rules = browsella_blocker::Blocker::bundled().serialized_rules();
    std::fs::write(out.join("bundled-rules.dat"), rules).expect("write bundled rules");
    let page_rules = browsella_blocker::Blocker::bundled_cosmetic().serialized_rules();
    // Marks the page rules a profile compiles: a build that translates rules differently must not use old ones.
    let id = std::hash::BuildHasher::hash_one(&std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default(), &page_rules);
    std::fs::write(out.join("page-rules.id"), id.to_be_bytes()).expect("write page rules id");
    std::fs::write(out.join("page-rules.dat"), page_rules).expect("write page rules");
    std::fs::write(out.join("socket-hosts.dat"), browsella_blocker::listed_hosts(&browsella_blocker::BUNDLED_LISTS)).expect("write socket hosts");
    let root = std::env::var("BROWSELLA_CEF_LIB").expect("Run scripts/build-cef.sh");
    println!("cargo:rerun-if-env-changed=BROWSELLA_CEF_LIB");
    println!("cargo:rustc-link-search=native={root}");
    // Before libc, as here, or Chromium's close() wrapper can't find libc's ("close symbol missing").
    // Unit tests keep it linked through `KEEP_LIBCEF` in main.rs.
    println!("cargo:rustc-link-lib=dylib=cef");
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
}
