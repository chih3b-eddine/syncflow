//! Binding generator entry point, built only with `--features bindgen`
//! so the generator version always matches the `uniffi` runtime compiled
//! into the library. See `crates/generate-bindings.sh`.

fn main() {
    uniffi::uniffi_bindgen_main()
}
