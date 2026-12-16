fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    // cfg!(windows) would test the *host*; cross-compiling needs the target.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("winresource");
    }
}
