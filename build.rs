use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let local_config = manifest.join("config.toml");
    let example_config = manifest.join("config.example.toml");
    let source = if local_config.exists() {
        local_config.clone()
    } else {
        example_config.clone()
    };
    let output_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let bundled = output_dir.join("config.toml");

    fs::copy(&source, &bundled).unwrap_or_else(|error| {
        panic!(
            "no se pudo copiar {} a {}: {error}",
            source.display(),
            bundled.display()
        )
    });

    println!("cargo:rerun-if-changed={}", local_config.display());
    println!("cargo:rerun-if-changed={}", example_config.display());
    println!(
        "cargo:rustc-env=INVERSOR_DEFAULT_CONFIG={}",
        bundled.display()
    );
    println!(
        "cargo:rustc-env=INVERSOR_SOURCE_CONFIG={}",
        source.display()
    );
    println!(
        "cargo:rustc-env=INVERSOR_CONFIG_PATH={}",
        local_config.display()
    );
}
