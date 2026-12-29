//! Gives GTOpen.exe its icon (also the one beside the clock) and its name.

fn main() {
    println!("cargo:rerun-if-changed=../../tools/gtopen.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("../../tools/gtopen.ico")
        .set("ProductName", "GTOpen")
        .set("FileDescription", "GTOpen")
        .compile()
        .expect("the icon of GTOpen.exe");
}
