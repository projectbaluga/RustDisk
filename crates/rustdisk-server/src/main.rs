fn main() {
    println!(
        "{} server scaffold v{}",
        rustdisk_core::PRODUCT_NAME,
        rustdisk_core::VERSION
    );
    println!("No PXE, iSCSI, or storage services are enabled in this scaffold.");
}
