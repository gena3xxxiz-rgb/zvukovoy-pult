fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let obj = out.join("sound.o");
    let lib = out.join("libsound.a");
    let arch = if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    for input in ["native/sound.m", "Info.plist"] {
        println!("cargo:rerun-if-changed={input}");
    }
    assert!(std::process::Command::new("xcrun")
        .args([
            "clang",
            "-arch",
            arch,
            "-mmacosx-version-min=12.0",
            "-O2",
            "-fobjc-arc",
            "-fblocks",
            "-Wall",
            "-Wextra",
            "-Wno-unused-parameter",
            "-c",
            "native/sound.m",
            "-o"
        ])
        .arg(&obj)
        .status()
        .unwrap()
        .success());
    assert!(std::process::Command::new("xcrun")
        .args(["ar", "crs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .unwrap()
        .success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=sound");
    for f in [
        "AppKit",
        "AVFoundation",
        "CoreAudio",
        "AudioToolbox",
        "ServiceManagement",
    ] {
        println!("cargo:rustc-link-lib=framework={f}");
    }
    let plist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Info.plist");
    // Pass the path as its own argument: Craft project paths contain spaces.
    for a in [
        "-sectcreate",
        "__TEXT",
        "__info_plist",
        plist.to_str().unwrap(),
    ] {
        println!("cargo:rustc-link-arg=-Xlinker");
        println!("cargo:rustc-link-arg={a}");
    }
}
