//! Compiles the C pieces (nanosvg rasterizer) and, for the TV, links the TV's shared libraries by
//! soname through generated link-only stubs (see `link_tv_stubs`).
use std::path::PathBuf;

fn main() {
    let target = std::env::var("TARGET").unwrap();
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../vendor/plx/src/svg.c");

    cc::Build::new()
        .file(root.join("vendor/plx/src/svg.c"))
        .include(root.join("vendor/nanosvg"))
        .define("_GNU_SOURCE", None)
        .opt_level(2)
        .warnings(false)
        .compile("rdsvg");

    // ---- TV link set (portability) --------------------------------------------------------
    if target == "armv7-unknown-linux-gnueabi" {
        link_tv_stubs(&root);
    }
    // ---- end TV link set ----------------------------------------------------------------------

    if target.ends_with("windows-msvc") {
        windows_sim(&root);
    }
    // Linux desktop simulator (`--features sim` on x86_64 Linux): SDL2, SDL2_ttf and libGL come
    // from the system through plx_gfx's host link (vendor/plx/rust-modules/build_support).
    if target == "x86_64-unknown-linux-gnu" && std::env::var_os("CARGO_FEATURE_SIM").is_some() {
        stage_pkg();
    }
}

/// The Windows desktop simulator: link SDL2 / SDL2_ttf from `third_party/win` (fetched by
/// `tools/fetch-sim-deps.ps1`), generate the GL forwarding trampolines, and stage the DLLs and
/// fonts next to the built exe (the app loads fonts from its own directory).
fn windows_sim(root: &std::path::Path) {
    let tp = root.join("third_party/win");
    let find = |prefix: &str| -> PathBuf {
        std::fs::read_dir(&tp)
            .ok()
            .and_then(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(prefix)))
                    .max()
            })
            .unwrap_or_else(|| panic!("third_party/win/{prefix}* is missing: run tools/fetch-sim-deps.ps1 once"))
            .join("lib/x64")
    };
    let (sdl, ttf) = (find("SDL2-"), find("SDL2_ttf-"));
    println!("cargo:rerun-if-changed={}", tp.display());
    println!("cargo:rustc-link-search=native={}", sdl.display());
    println!("cargo:rustc-link-search=native={}", ttf.display());
    println!("cargo:rustc-link-lib=dylib=SDL2");
    println!("cargo:rustc-link-lib=dylib=SDL2_ttf");

    // GL trampolines: `jmp [table + 8*i]` per name, the table filled after context creation.
    let names_file = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/sim/gl_names.txt");
    println!("cargo:rerun-if-changed={}", names_file.display());
    let names: Vec<String> = std::fs::read_to_string(&names_file)
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect();
    let mut asm = String::from(".text\n");
    for (i, n) in names.iter().enumerate() {
        asm.push_str(&format!(".globl {n}\n.p2align 4\n{n}:\n    jmp qword ptr [rip + {{t}} + {}]\n", i * 8));
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let code = format!(
        "pub const GL_NAMES: [&str; {n}] = {names:?};\n\
         #[no_mangle]\n\
         pub static mut YTSIM_GL_TABLE: [usize; {n}] = [0; {n}];\n\
         std::arch::global_asm!({asm:?}, t = sym YTSIM_GL_TABLE);\n",
        n = names.len(),
    );
    std::fs::write(out.join("gl_shim.rs"), code).unwrap();

    // Stage runtime files next to the exe: OUT_DIR is target/<profile>/build/<pkg>-<hash>/out.
    let exe_dir = profile_dir(&out);
    let copy = |from: PathBuf| {
        if let Some(name) = from.file_name() {
            let _ = std::fs::copy(&from, exe_dir.join(name));
        }
    };
    copy(sdl.join("SDL2.dll"));
    copy(ttf.join("SDL2_ttf.dll"));
    stage_pkg();
}

/// Simulator: the app loads its fonts (and reads appinfo.json) from its own directory, so the
/// package files are copied next to the built exe (OUT_DIR is target/<profile>/build/<pkg>-<hash>/out).
/// `target/<profile>`, where the exe goes: the parent of Cargo's `build` folder (how deep `OUT_DIR` is in it
/// depends on Cargo's version).
fn profile_dir(out: &std::path::Path) -> PathBuf {
    out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).and_then(|p| p.parent()).unwrap_or(out).to_path_buf()
}

fn stage_pkg() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let exe_dir = profile_dir(&out);
    let pkg = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("pkg");
    println!("cargo:rerun-if-changed={}", pkg.display());
    for e in std::fs::read_dir(&pkg).unwrap().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) == Some("ttf") || p.file_name().and_then(|n| n.to_str()) == Some("appinfo.json") {
            let _ = std::fs::copy(&p, exe_dir.join(p.file_name().unwrap()));
        }
    }
}

// ---- TV link set (portability) ------------------------------------------------------------
/// Links the TV libraries by soname against link-only stubs generated from `ci/symbols/*.txt`
/// (tools/gen-stubs.py), never against LG's binaries: the build needs nothing from a TV (CI links
/// the same way), and DT_NEEDED names `libGLESv2.so.2` rather than one GPU vendor's driver. On the
/// TV the real libGLESv2 pulls in its own driver (libmali on today's sets). Whether every import
/// exists on real firmware is checked by `cargo xtask symcheck` / `fwcompat` (docs/debugging.md).
fn link_tv_stubs(root: &std::path::Path) {
    println!("cargo:rerun-if-changed=../../ci/symbols");
    println!("cargo:rerun-if-changed=../../tools/gen-stubs.py");
    println!("cargo:rerun-if-env-changed=RDTNATIVE_STUBS_DIR");
    let stubs = std::env::var("RDTNATIVE_STUBS_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("target/stubs"));
    let python = std::env::var("PYTHON").unwrap_or_else(|_| if cfg!(windows) { "python".into() } else { "python3".into() });
    let st = std::process::Command::new(python)
        .arg(root.join("tools/gen-stubs.py"))
        .arg("--out")
        .arg(&stubs)
        .status()
        .expect("running python tools/gen-stubs.py");
    assert!(st.success(), "tools/gen-stubs.py failed");
    println!("cargo:rustc-link-search=native={}", stubs.display());
    for so in [
        "libSDL2-2.0.so.0",
        "libSDL2_ttf-2.0.so.0",
        "libGLESv2.so.2",
        "libwayland-client.so.0",
        "libluna-service2.so.3",
        "libglib-2.0.so.0",
    ] {
        println!("cargo:rustc-link-arg=-l:{so}");
    }
    // The stubs have no dependencies of their own; the real ones are resolved on the TV.
    println!("cargo:rustc-link-arg=-Wl,--allow-shlib-undefined");
}
// ---- end TV link set ----------------------------------------------------------------------
