//! Minimal RustDisk shared core scaffold.
//!
//! This crate intentionally contains no networking or storage implementation yet.

pub const PRODUCT_NAME: &str = "RustDisk";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::{PRODUCT_NAME, VERSION};

    #[test]
    fn product_name_is_stable() {
        assert_eq!(PRODUCT_NAME, "RustDisk");
    }

    #[test]
    fn version_is_available() {
        assert!(!VERSION.is_empty());
    }
}
