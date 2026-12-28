//! The dictionaries lend slices to long-lived indices. Inflate each asset
//! only when its own language and feature are requested, retaining its bytes.
macro_rules! bytes {
    ($file:literal) => {{
        static DATA: std::sync::OnceLock<Box<[u8]>> = std::sync::OnceLock::new();
        DATA.get_or_init(|| {
            let packed = include_bytes!(concat!(env!("OUT_DIR"), "/", $file, ".zlib"));
            miniz_oxide::inflate::decompress_to_vec_zlib(packed).expect(concat!("invalid embedded ", $file)).into_boxed_slice()
        })
        .as_ref()
    }};
}

macro_rules! text {
    ($file:literal) => {
        std::str::from_utf8($crate::packed::bytes!($file)).expect(concat!("invalid UTF-8 in ", $file))
    };
}

pub(crate) use {bytes, text};
