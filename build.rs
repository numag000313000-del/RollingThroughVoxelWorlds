use std::env;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The compute kernels of shaders/fractal_voxel.hlsl (cs_6_0): entry point, and the index
/// constant src/dxil.rs gets for it (the order of the packed blob).
const SHADERS: &[(&str, &str)] = &[
    ("CSRaymarch", "CS_RAYMARCH"),
    ("CSTemporal", "CS_TEMPORAL"),
    ("CSAtrous", "CS_ATROUS"),
    ("CSResolve", "CS_RESOLVE"),
    ("CSCAS", "CS_CAS"),
    ("CSBakeSdf", "CS_BAKE_SDF"),
    ("CSBakeSkyVis", "CS_BAKE_SKYVIS"),
    ("CSUpdateIrradiance", "CS_UPDATE_IRR"),
    ("CSBakeIrradiance", "CS_BAKE_IRR"),
    ("CSSmoothIrradiance", "CS_SMOOTH_IRR"),
    ("CSBloomDown", "CS_BLOOM_DOWN"),
    ("CSBloomUp", "CS_BLOOM_UP"),
    ("CSToneMap", "CS_TONEMAP"),
    ("CSAutoExposure", "CS_AUTO_EXPOSURE"),
    ("CSShaftMask", "CS_SHAFT_MASK"),
    ("CSShaftBlur", "CS_SHAFT_BLUR"),
    ("CSWater", "CS_WATER"),
    ("CSWaterSim", "CS_WATER_SIM"),
];
const SOURCE: &str = "shaders/fractal_voxel.hlsl";
const SHADER_PROFILE: &str = "cs_6_0";

/// ntdll compression (Windows 8+): XPRESS Huffman, the maximum-ratio engine for packing
const COMPRESSION_FORMAT_XPRESS_HUFF: u16 = 0x0004;
const COMPRESSION_ENGINE_MAXIMUM: u16 = 0x0100;

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn RtlGetCompressionWorkSpaceSize(format_and_engine: u16, buffer_workspace: *mut u32, fragment_workspace: *mut u32) -> i32;
    fn RtlCompressBuffer(
        format_and_engine: u16,
        uncompressed: *const u8,
        uncompressed_size: u32,
        compressed: *mut u8,
        compressed_size: u32,
        chunk_size: u32,
        final_size: *mut u32,
        workspace: *mut c_void,
    ) -> i32;
    fn RtlDecompressBufferEx(
        format: u16,
        uncompressed: *mut u8,
        uncompressed_size: u32,
        compressed: *const u8,
        compressed_size: u32,
        final_size: *mut u32,
        workspace: *mut c_void,
    ) -> i32;
}

/// Workspace for a compression call with `format_and_engine` (the larger of the two sizes)
fn workspace(format_and_engine: u16) -> Vec<u64> {
    let (mut buffer_ws, mut fragment_ws) = (0u32, 0u32);
    let status = unsafe { RtlGetCompressionWorkSpaceSize(format_and_engine, &mut buffer_ws, &mut fragment_ws) };
    assert!(status >= 0, "RtlGetCompressionWorkSpaceSize({format_and_engine:#x}) failed: NTSTATUS {status:#x}");
    vec![0u64; (buffer_ws.max(fragment_ws) as usize).div_ceil(8)]
}

/// XPRESS Huffman, maximum engine; checked by unpacking it again (bit-exact)
fn pack(data: &[u8]) -> Vec<u8> {
    let format = COMPRESSION_FORMAT_XPRESS_HUFF | COMPRESSION_ENGINE_MAXIMUM;
    let mut ws = workspace(format);
    let mut packed = vec![0u8; data.len() + data.len() / 8 + 4096];
    let mut packed_len = 0u32;
    let status = unsafe {
        RtlCompressBuffer(
            format,
            data.as_ptr(),
            data.len() as u32,
            packed.as_mut_ptr(),
            packed.len() as u32,
            4096,
            &mut packed_len,
            ws.as_mut_ptr().cast(),
        )
    };
    assert!(status >= 0, "RtlCompressBuffer failed: NTSTATUS {status:#x}");
    packed.truncate(packed_len as usize);

    let mut ws = workspace(COMPRESSION_FORMAT_XPRESS_HUFF);
    let mut back = vec![0u8; data.len()];
    let mut back_len = 0u32;
    let status = unsafe {
        RtlDecompressBufferEx(
            COMPRESSION_FORMAT_XPRESS_HUFF,
            back.as_mut_ptr(),
            back.len() as u32,
            packed.as_ptr(),
            packed.len() as u32,
            &mut back_len,
            ws.as_mut_ptr().cast(),
        )
    };
    assert!(status >= 0, "RtlDecompressBufferEx failed: NTSTATUS {status:#x}");
    assert!(back_len as usize == data.len() && back == data, "packed DXIL does not unpack to the original");
    packed
}

fn find_dxc() -> PathBuf {
    if let Ok(p) = env::var("DXC_PATH") {
        let path = PathBuf::from(p);
        if path.is_file() {
            return path;
        }
    }

    if let Ok(output) = Command::new("where").arg("dxc.exe").output() {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(first) = stdout.lines().next() {
                let path = PathBuf::from(first.trim());
                if path.is_file() {
                    return path;
                }
            }
        }
    }

    // Pick the newest Windows 10/11 SDK x64\dxc.exe
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_bin) {
        let mut candidates: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path().join("x64").join("dxc.exe"))
            .filter(|p| p.is_file())
            .collect();
        candidates.sort();
        if let Some(latest) = candidates.pop() {
            return latest;
        }
    }

    panic!("dxc.exe が見つかりません。Windows SDK を導入するか環境変数 DXC_PATH を設定してください。");
}

fn main() {
    println!("cargo:rerun-if-changed=shaders");
    println!("cargo:rerun-if-env-changed=DXC_PATH");
    println!("cargo:rerun-if-env-changed=PROFILE");

    // Development tools: always in debug builds, in an optimised build with --features
    // dev-tools. One switch for both sides: the Rust code (cfg(dev_tools): debug keys, the
    // diagnostic title, GPU timestamps / read-backs) and the shaders' F8 debug views.
    let profile = env::var("PROFILE").unwrap_or_default();
    let dev_tools = profile == "debug" || env::var_os("CARGO_FEATURE_DEV_TOOLS").is_some();
    println!("cargo::rustc-check-cfg=cfg(dev_tools)");
    let mut defines: Vec<&str> = Vec::new();
    if dev_tools {
        println!("cargo:rustc-cfg=dev_tools");
        defines.push("-DENABLE_DEBUG_VIEWS");
    }

    // Release exe: no debug directory entries (POGO / COFF group info) in the image
    if profile == "release" && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for arg in ["/DEBUG:NONE", "/EMITPOGOPHASEINFO", "/NOCOFFGRPINFO"] {
            println!("cargo:rustc-link-arg-bins={arg}");
        }
    }

    let dxc = find_dxc();
    // dxil.dll must sit next to dxc.exe, otherwise the DXIL is unsigned and PSO creation fails
    if !dxc.with_file_name("dxil.dll").is_file() {
        println!(
            "cargo:warning=dxil.dll not found next to {} — shaders may be unsigned",
            dxc.display()
        );
    }
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is not set"));

    // Compile every kernel, concatenate the DXIL, pack it (src/dxil.rs unpacks it at start-up)
    let mut blob: Vec<u8> = Vec::new();
    let mut table = String::from("// Generated by build.rs: the packed compute shaders (see src/dxil.rs)\n");
    let mut spans = String::new();
    let mut originals = String::new();
    for (index, &(entry, name)) in SHADERS.iter().enumerate() {
        let out_path = out_dir.join(format!("{entry}.cso"));
        let status = Command::new(&dxc)
            .args(["-T", SHADER_PROFILE, "-E", entry, "-O3", "-Qstrip_debug", "-Qstrip_reflect", "-I", "shaders", "-Fo"])
            .arg(&out_path)
            .args(&defines)
            .arg(SOURCE)
            .status()
            .expect("dxc.exe の実行に失敗しました");
        assert!(status.success(), "HLSL コンパイル失敗: {SOURCE} (entry: {entry})");

        let dxil = fs::read(&out_path).expect("compiled shader");
        let _ = writeln!(table, "pub const {name}: usize = {index};");
        let _ = write!(spans, "({}, {}), ", blob.len(), dxil.len());
        let _ = write!(originals, "include_bytes!(r\"{}\"), ", out_path.display());
        blob.extend_from_slice(&dxil);
    }
    let packed = pack(&blob);
    fs::write(out_dir.join("dxil.bin"), &packed).expect("write dxil.bin");
    let _ = writeln!(table, "pub const UNPACKED_LEN: usize = {};", blob.len());
    let _ = writeln!(table, "/// (offset, length) of each shader in the unpacked blob");
    let _ = writeln!(table, "pub const SPANS: [(usize, usize); {}] = [{spans}];", SHADERS.len());
    let _ = writeln!(table, "/// The compiled shaders as dxc wrote them (round-trip test)");
    let _ = writeln!(table, "#[cfg(test)]\npub static ORIGINALS: [&[u8]; {}] = [{originals}];", SHADERS.len());
    fs::write(out_dir.join("dxil_table.rs"), table).expect("write dxil_table.rs");
}
