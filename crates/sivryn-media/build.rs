fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=src/amf.cpp");
        println!("cargo:rerun-if-changed=../../vendor/amf");
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .include("../../vendor/amf")
            .flag_if_supported("/EHsc")
            .file("src/amf.cpp")
            .file("src/pip.cpp")
            .compile("sivryn_amf");
        println!("cargo:rerun-if-changed=src/pip.cpp");
        println!("cargo:rustc-link-lib=user32");
        println!("cargo:rustc-link-lib=gdi32");
        println!("cargo:rustc-link-lib=dxgi");
        println!("cargo:rustc-link-lib=d3d11");
    }
}
