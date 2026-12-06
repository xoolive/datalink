//! Generates the Swift bindings: `cargo run -p datalink-ffi --features bindgen
//! --bin uniffi-bindgen -- generate --library <libdatalink_ffi.a|dylib> --language swift --out-dir <dir>`.
fn main() {
    uniffi::uniffi_bindgen_main()
}
