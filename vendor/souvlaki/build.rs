// VK Fast patch: decided by the target, not by the system the build runs on,
// so a build for iOS or macOS made on Linux links MediaPlayer too.
fn main() {
    if std::env::var("TARGET").is_ok_and(|target| target.contains("-apple-")) {
        println!("cargo:rustc-link-lib=framework=MediaPlayer");
    }
}
