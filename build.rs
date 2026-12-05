//! Release builds compile the Elm app (`elm make --optimize`) and embed it.
//! Debug builds do nothing here: the dev server reads `static/` and
//! `frontend/dist/main.js` from disk on each request, so editing Elm or CSS
//! never recompiles Rust, and editing Rust never re-runs Elm.

use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-check-cfg=cfg(embed_frontend)");
    println!("cargo:rerun-if-env-changed=CHEESE_EMBED");
    let release = env::var("PROFILE").map(|p| p == "release").unwrap_or(false);
    if !release && env::var_os("CHEESE_EMBED").is_none() {
        return;
    }
    println!("cargo:rerun-if-changed=frontend/src");
    println!("cargo:rerun-if-changed=frontend/elm.json");
    println!("cargo:rerun-if-changed=static");
    // The browser's engine (local/, built by scripts/wasm.sh first).
    let wasm = PathBuf::from("local/target/wasm32-unknown-unknown/release/cheese_local.wasm");
    println!("cargo:rerun-if-changed={}", wasm.display());
    assert!(wasm.exists(), "build the browser engine first: scripts/wasm.sh");
    println!("cargo:rustc-cfg=embed_frontend");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("main.js");
    let elm = env::var("ELM").unwrap_or_else(|_| "elm".into());
    let status = Command::new(&elm)
        .current_dir("frontend")
        .args(["make", "src/Main.elm", "--optimize", "--output"])
        .arg(&out)
        .status()
        .unwrap_or_else(|e| panic!("could not run `{elm}` (install Elm 0.19.1 or set ELM=/path/to/elm): {e}"));
    assert!(status.success(), "elm make failed");

    // Precompress the big text assets (no build-dependency: shell out to gzip).
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    std::fs::copy(&wasm, out_dir.join("cheese.wasm")).unwrap();
    for (src, name) in [(out.clone(), "main.js"), (PathBuf::from("static/app.css"), "app.css"), (wasm, "cheese.wasm")] {
        let gz = std::fs::File::create(out_dir.join(format!("{name}.gz"))).unwrap();
        let ok = Command::new("gzip").args(["-9", "-n", "-c"]).arg(&src).stdout(gz).status();
        assert!(ok.map(|s| s.success()).unwrap_or(false), "gzip failed for {name}");
    }
    // Every piece set under static/pieces/<set>/, as a match on the served name.
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut arms = String::new();
    let mut sets: Vec<_> = std::fs::read_dir(root.join("static/pieces")).unwrap().flatten().filter(|e| e.path().is_dir()).collect();
    sets.sort_by_key(|e| e.file_name());
    for set in sets {
        let mut files: Vec<_> = std::fs::read_dir(set.path()).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files.into_iter().filter(|f| f.extension().is_some_and(|x| x == "svg")) {
            let name = format!("pieces/{}/{}", set.file_name().to_string_lossy(), f.file_name().unwrap().to_string_lossy());
            arms.push_str(&format!("        {name:?} => Some(include_bytes!({:?})),\n", f.display().to_string()));
        }
    }
    std::fs::write(
        out_dir.join("pieces.rs"),
        format!("pub fn piece(name: &str) -> Option<&'static [u8]> {{\n    match name {{\n{arms}        _ => None,\n    }}\n}}\n"),
    )
    .unwrap();

    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    println!("cargo:rustc-env=CHEESE_BUILD_ID={id}");
}
