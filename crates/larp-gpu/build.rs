//! Builds the Linux Vulkan probe and its shaders, or the Windows D3D12 allocator.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        for stage in ["offscreen.vert", "sampled.frag"] {
            let source = format!("../../tests/native-vulkan/{stage}");
            println!("cargo:rerun-if-changed={source}");
            let status = std::process::Command::new("glslangValidator")
                .args(["-V", "--target-env", "vulkan1.0", "-o"])
                .arg(out.join(format!("{stage}.spv")))
                .arg(source)
                .status()
                .expect("glslangValidator required for native Vulkan");
            assert!(status.success(), "failed to compile {stage}");
        }
        println!("cargo:rerun-if-changed=src/vulkan.c");
        cc::Build::new()
            .std("c11")
            .pic(true)
            .file("src/vulkan.c")
            .compile("aura_vulkan");
        println!("cargo:rustc-link-lib=vulkan");
        return;
    }
    println!("cargo:rerun-if-changed=d3d12ma");
    // The directory line covers files added or removed; these name the files
    // compiled below and the header both of them include, so an edit of one
    // reruns the build even where a directory timestamp would not.
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.cpp");
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.h");
    println!("cargo:rerun-if-changed=d3d12ma/shim.cpp");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include("d3d12ma")
        .file("d3d12ma/D3D12MemAlloc.cpp")
        .file("d3d12ma/shim.cpp")
        .warnings(false)
        .compile("larp_d3d12ma");
}
