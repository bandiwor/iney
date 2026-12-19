use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let shaders = [
        ("shaders/sdf_uber.vert", "sdf_uber.vert.spv"),
        ("shaders/sdf_uber.frag", "sdf_uber.frag.spv"),
        ("shaders/blur.vert", "blur.vert.spv"),
        ("shaders/blur.frag", "blur.frag.spv"),
    ];

    for (src, dst) in shaders {
        println!("cargo:rerun-if-changed={src}");
        let dst_path = out_dir.join(dst);
        let status = Command::new("glslc")
            .args([
                "--target-env=vulkan1.3",
                "-O",
                src,
                "-o",
                dst_path.to_str().expect("utf8 out path"),
            ])
            .status()
            .expect(
                "failed to execute glslc — install shaderc/glslc to compile Vulkan SPIR-V shaders",
            );
        assert!(status.success(), "glslc failed to compile {src}");
    }
}
