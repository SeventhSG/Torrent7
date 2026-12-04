fn main() {
    // Fonts are not baked in: torrent names come in every script, so the software renderer
    // has to draw them from the system's fonts as it runs.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/main.slint", config).expect("the interface did not compile");

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/Torrent7.ico");
        let mut resources = winresource::WindowsResource::new();
        resources.set_icon("assets/Torrent7.ico");
        resources.set("ProductName", "Torrent7");
        resources.set("FileDescription", "Torrent7");
        resources.set("CompanyName", "SeventhSG");
        resources.set("LegalCopyright", "SeventhSG, MIT licence");
        resources.compile().expect("the icon resource did not compile");
    }
}
