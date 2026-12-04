fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedForSoftwareRenderer);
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
