//! The compute shaders' DXIL. build.rs compiles every kernel, concatenates the blobs and packs
//! them with XPRESS Huffman (ntdll RtlCompressBuffer, maximum engine); they are unpacked once
//! at start-up with ntdll's RtlDecompressBufferEx (ntdll is imported anyway: no new DLL).

use std::ffi::c_void;

use windows::core::{Result, HRESULT};

include!(concat!(env!("OUT_DIR"), "/dxil_table.rs"));

static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dxil.bin"));

const COMPRESSION_FORMAT_XPRESS_HUFF: u16 = 0x0004;
/// The error for data that unpacks to another size ("ill-formed data"). (Error::new with a
/// message would import RoOriginateErrorW from one more DLL.)
const STATUS_BAD_COMPRESSION_BUFFER: i32 = 0xC000_0242_u32 as i32;

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn RtlGetCompressionWorkSpaceSize(format_and_engine: u16, buffer_workspace: *mut u32, fragment_workspace: *mut u32) -> i32;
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

/// The unpacked shaders; `get(CS_RAYMARCH)` etc.
pub struct Dxil(Vec<u8>);

impl Dxil {
    pub fn get(&self, shader: usize) -> &[u8] {
        let (offset, len) = SPANS[shader];
        &self.0[offset..offset + len]
    }
}

/// Unpack the embedded shaders
pub fn unpack() -> Result<Dxil> {
    unpack_from(PACKED, UNPACKED_LEN).map(Dxil)
}

/// XPRESS Huffman `packed` -> exactly `len` bytes; an error (never a partial result) if the
/// data is damaged or unpacks to another size
fn unpack_from(packed: &[u8], len: usize) -> Result<Vec<u8>> {
    let (mut buffer_ws, mut fragment_ws) = (0u32, 0u32);
    HRESULT::from_nt(unsafe { RtlGetCompressionWorkSpaceSize(COMPRESSION_FORMAT_XPRESS_HUFF, &mut buffer_ws, &mut fragment_ws) }).ok()?;
    let mut workspace = vec![0u64; (buffer_ws.max(fragment_ws) as usize).div_ceil(8)];
    let mut out = vec![0u8; len];
    let mut written = 0u32;
    HRESULT::from_nt(unsafe {
        RtlDecompressBufferEx(
            COMPRESSION_FORMAT_XPRESS_HUFF,
            out.as_mut_ptr(),
            len as u32,
            packed.as_ptr(),
            packed.len() as u32,
            &mut written,
            workspace.as_mut_ptr().cast(),
        )
    })
    .ok()?;
    if written as usize != len {
        HRESULT::from_nt(STATUS_BAD_COMPRESSION_BUFFER).ok()?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The packed blob unpacks to every compiled shader, bit for bit (both profiles: the debug
    /// build's shaders carry the F8 views, run `cargo test --release` for the shipped ones)
    #[test]
    fn packed_dxil_round_trips_bit_exact() {
        let t = std::time::Instant::now();
        let dxil = unpack().expect("unpack");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!("DXIL: {} bytes packed -> {UNPACKED_LEN} bytes in {ms:.3} ms", PACKED.len());
        assert_eq!(ORIGINALS.len(), SPANS.len());
        let mut total = 0;
        for (i, original) in ORIGINALS.iter().enumerate() {
            assert!(dxil.get(i) == *original, "shader {i} differs from the compiled DXIL");
            assert_eq!(SPANS[i].0, total, "shader {i} is not where the table puts it");
            total += original.len();
        }
        assert_eq!(total, UNPACKED_LEN);
        assert!(PACKED.len() < UNPACKED_LEN);
    }

    /// Damaged data or a wrong size is an error, not a crash or a half-filled buffer
    #[test]
    fn damaged_data_is_an_error() {
        assert!(unpack_from(&PACKED[..PACKED.len() / 2], UNPACKED_LEN).is_err());
        assert!(unpack_from(PACKED, UNPACKED_LEN + 1).is_err());
        let mut bad = PACKED.to_vec();
        for b in bad.iter_mut().take(256) {
            *b ^= 0x5A;
        }
        let r = unpack_from(&bad, UNPACKED_LEN);
        assert!(r.is_err() || r.unwrap() != unpack().unwrap().0, "damaged data unpacked to the original");
    }
}
