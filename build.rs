// On Macs with only the Command Line Tools (no full Xcode), the Swift
// compatibility libraries used by the call-audio bridge live in
// <developer dir>/usr/lib/swift/macosx; tell the linker where to look.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let mut dirs = vec![];
    if let Ok(out) = std::process::Command::new("xcode-select").arg("-p").output() {
        if out.status.success() {
            let dev = String::from_utf8_lossy(&out.stdout).trim().to_string();
            dirs.push(format!("{dev}/usr/lib/swift/macosx"));
            dirs.push(format!(
                "{dev}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx"
            ));
        }
    }
    dirs.push("/Library/Developer/CommandLineTools/usr/lib/swift/macosx".into());
    for d in dirs {
        if std::path::Path::new(&d).join("libswiftCompatibility56.a").exists() {
            println!("cargo:rustc-link-search=native={d}");
            break;
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
