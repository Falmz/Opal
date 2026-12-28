//! Keep the single-file app below the size limit of existing updaters.
use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    // Standalone rustc tools read the unpacked dictionaries directly.
    println!("cargo::rustc-check-cfg=cfg(opal_packed)");
    println!("cargo::rustc-cfg=opal_packed");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    for file in ["forms.txt", "protected.txt", "en_context.txt", "ru_context.txt", "en_written.bin", "ru_written.bin"] {
        let source = format!("src/typing/{file}");
        println!("cargo::rerun-if-changed={source}");
        let data = fs::read(source)?;
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
        fs::write(out.join(format!("{file}.zlib")), packed)?;
    }
    Ok(())
}
