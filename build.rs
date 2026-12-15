fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    {
        static_vcruntime::build();
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("winresource");
    }
}
