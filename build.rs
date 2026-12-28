use std::{env, fs, path::Path};

const YEAR: &str = "2026";

fn main() {
    let cargo = |name: &str| env::var(format!("CARGO_PKG_{name}")).unwrap();
    let copyright = format!("Copyright (C) {YEAR} {}", cargo("AUTHORS"));
    println!("cargo:rustc-env=COPYRIGHT={copyright}");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=res/app.ico");
    println!("cargo:rerun-if-changed=res/app.rc");
    let icon = std::path::absolute("res/app.ico").unwrap();
    let numbers = ["VERSION_MAJOR", "VERSION_MINOR", "VERSION_PATCH"].map(cargo).join(",") + ",0";
    let rc = fs::read_to_string("res/app.rc")
        .unwrap()
        .replace("@ICON@", &icon.display().to_string().replace('\\', "/"))
        .replace("@NUMBERS@", &numbers)
        .replace("@VERSION@", &cargo("VERSION"))
        .replace("@DESCRIPTION@", &cargo("DESCRIPTION"))
        .replace("@COPYRIGHT@", &copyright);
    let filled = Path::new(&env::var("OUT_DIR").unwrap()).join("app.rc");
    fs::write(&filled, rc).unwrap();
    embed_resource::compile(&filled, embed_resource::NONE).manifest_required().unwrap();

    println!("cargo:rerun-if-changed=res/app.manifest");
    let manifest = std::path::absolute("res/app.manifest").unwrap();
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
}
