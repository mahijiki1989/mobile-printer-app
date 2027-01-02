//! Finds the model files to embed, and on Windows compiles the icon, manifest and version info.
use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let models = std::env::var("BOLO_MODELS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("../BoloType/app/src/main/assets/models"));
    for f in ["hi-mr-ur.tzf.gz", "en-ru-uk.tzf.gz", "silero_vad.onnx.gz", "tinylid.bin.gz"] {
        if !models.join(f).exists() {
            panic!("model file {} missing: run ../BoloType/scripts/fetch_models.sh, or set BOLO_MODELS", models.join(f).display());
        }
    }
    let models = models.canonicalize().unwrap();
    println!("cargo:rustc-env=BOLO_MODELS_DIR={}", models.display());
    println!("cargo:rerun-if-env-changed=BOLO_MODELS");
    println!("cargo:rerun-if-changed=res");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let obj = out.join("res.o");
        let windres = std::env::var("WINDRES").unwrap_or_else(|_| {
            if cfg!(windows) { "windres".into() } else { "x86_64-w64-mingw32-windres".into() }
        });
        let st = std::process::Command::new(&windres)
            .current_dir(root.join("res"))
            .args(["res.rc", "-O", "coff", "-o"])
            .arg(&obj)
            .status()
            .unwrap_or_else(|e| panic!("cannot run {windres}: {e}"));
        assert!(st.success(), "windres failed");
        println!("cargo:rustc-link-arg-bins={}", obj.display());
    }
}
