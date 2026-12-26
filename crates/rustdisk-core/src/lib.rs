//! Shared RustDisk domain types and validated storage primitives.
//!
//! This crate contains platform-independent logic. It does not perform network
//! access, file I/O, or device I/O.

pub mod block;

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
