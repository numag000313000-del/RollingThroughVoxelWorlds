//! Development builds only (cfg(dev_tools)): GPU timestamps per pass and the auto-exposure
//! state, read back for the diagnostic window title. The release exe records no queries and
//! copies nothing back.

use windows::core::Result;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT;

use crate::d3d12::{create_buffer, weak_ref};

/// GPU timestamps per frame slot: frame start, one after every dispatch, frame end
const STAMPS_PER_SLOT: u32 = 32;
/// Per-segment GPU times kept in `pass_ms` (dispatches + final copy/present)
pub const MAX_PASS_TIMES: usize = STAMPS_PER_SLOT as usize - 1;

/// The gated passes one frame recorded (main.rs record_passes): the shallow-water steps and
/// the water pass (after the resolve), the light-shaft passes (after the bloom)
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct PassLayout {
    pub sim: usize,
    pub water: usize,
    pub shafts: usize,
}

/// Segments of a frame with no gated pass: the irradiance update, raymarch, shadow temporal,
/// shadow filter x2, resolve, auto exposure, bloom x7, tone map, CAS, copy / present
pub const BASE_SEGMENTS: usize = 17;

impl PassLayout {
    pub fn segments(&self) -> usize {
        BASE_SEGMENTS + self.sim + self.water + self.shafts
    }
}
// The longest frame (every shallow-water step, the water and the shafts): every segment has
// its timestamp
const _: () = assert!(MAX_PASS_TIMES >= BASE_SEGMENTS + crate::water::SIM_MAX_STEPS as usize + 1 + 4);

/// Read-back buffers of one in-flight frame slot
struct SlotReadback {
    /// Timestamps (frame start, after each dispatch, end) of the slot's last frame
    stamps: ID3D12Resource,
    /// Timestamps that frame wrote (0: nothing to read, e.g. after a bake)
    stamp_count: u32,
    /// Its gated passes
    layout: PassLayout,
    /// That frame's auto-exposure state
    exposure: ID3D12Resource,
    exposure_copied: bool,
    /// Its number (frames started before it: see `frames_started`)
    frame: u64,
}

pub struct GpuDiag {
    query_heap: ID3D12QueryHeap,
    freq: u64,
    slots: Vec<SlotReadback>,
    /// Next timestamp index within the current slot
    stamp_index: u32,
    /// Frames started so far (the number the next frame gets)
    frames_started: u64,
    /// The number of the frame whose timestamps the last `collect` took (None: it took none,
    /// e.g. the slot's last use was a bake): --bench-log matches its rows by it
    pub collected_frame: Option<u64>,
    /// GPU time of the most recently completed frame (all passes + copy), in ms
    pub gpu_ms: f32,
    /// That frame's GPU time per dispatch in recording order, then the final copy/present
    pub pass_ms: [f32; MAX_PASS_TIMES],
    pub pass_count: usize,
    /// That frame's gated passes (None: a frame of another shape, e.g. a bake)
    pub layout: Option<PassLayout>,
    /// GPU time of the last bake: [CSBakeSdf, CSBakeSkyVis] and the irradiance build, in ms
    pub bake_ms: [f32; 2],
    pub bake_irr_ms: f32,
    /// That frame's auto-exposure state (see Tex::Exposure0)
    pub exposure_state: [f32; 4],
}

impl GpuDiag {
    pub fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue, slot_count: u32) -> Result<Self> {
        let mut query_heap: Option<ID3D12QueryHeap> = None;
        unsafe {
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: STAMPS_PER_SLOT * slot_count,
                    NodeMask: 0,
                },
                &mut query_heap,
            )?;
        }
        let readback = |size| create_buffer(device, D3D12_HEAP_TYPE_READBACK, size, D3D12_RESOURCE_STATE_COPY_DEST);
        let slots = (0..slot_count)
            .map(|_| {
                Ok(SlotReadback {
                    stamps: readback(8 * STAMPS_PER_SLOT as u64)?,
                    stamp_count: 0,
                    layout: PassLayout::default(),
                    exposure: readback(256)?,
                    exposure_copied: false,
                    frame: 0,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(GpuDiag {
            query_heap: query_heap.unwrap(),
            freq: unsafe { queue.GetTimestampFrequency()? },
            slots,
            stamp_index: 0,
            frames_started: 0,
            collected_frame: None,
            gpu_ms: 0.0,
            pass_ms: [0.0; MAX_PASS_TIMES],
            pass_count: 0,
            layout: None,
            bake_ms: [0.0; 2],
            bake_irr_ms: 0.0,
            exposure_state: [0.0; 4],
        })
    }

    fn to_ms(&self, a: u64, b: u64) -> f32 {
        (b.saturating_sub(a) as f64 * 1000.0 / self.freq as f64) as f32
    }

    fn query(slot: usize, i: u32) -> u32 {
        slot as u32 * STAMPS_PER_SLOT + i
    }

    /// The slot's previous frame is complete (its fence waited on): take its timestamps and
    /// auto-exposure state
    pub fn collect(&mut self, slot: usize) {
        let s = &self.slots[slot];
        let n = s.stamp_count as usize;
        self.collected_frame = None;
        if n >= 2 && self.freq > 0 {
            let mut ptr = std::ptr::null_mut();
            unsafe {
                if s.stamps.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 8 * n }), Some(&mut ptr)).is_ok() {
                    let ts = std::slice::from_raw_parts(ptr as *const u64, n);
                    if ts[n - 1] > ts[0] {
                        self.gpu_ms = self.to_ms(ts[0], ts[n - 1]);
                        for i in 0..n - 1 {
                            self.pass_ms[i] = self.to_ms(ts[i], ts[i + 1]);
                        }
                        self.pass_count = n - 1;
                        self.layout = (s.layout.segments() == n - 1).then_some(s.layout);
                        self.collected_frame = Some(s.frame);
                    }
                    s.stamps.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
                }
            }
        }
        if s.exposure_copied {
            let mut ptr = std::ptr::null_mut();
            unsafe {
                if s.exposure.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 16 }), Some(&mut ptr)).is_ok() {
                    std::ptr::copy_nonoverlapping(ptr as *const f32, self.exposure_state.as_mut_ptr(), 4);
                    s.exposure.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
                }
            }
        }
    }

    /// The gated passes of the frame being recorded in `slot`
    pub fn set_layout(&mut self, slot: usize, layout: PassLayout) {
        self.slots[slot].layout = layout;
    }

    /// Frame start (recording has begun): the first timestamp
    pub fn frame_start(&mut self, cl: &ID3D12GraphicsCommandList, slot: usize) {
        unsafe { cl.EndQuery(&self.query_heap, D3D12_QUERY_TYPE_TIMESTAMP, Self::query(slot, 0)) };
        self.stamp_index = 1;
        self.slots[slot].frame = self.frames_started;
        self.frames_started += 1;
    }

    /// Frames started so far: the frame being (or last) recorded is number `frames_started() - 1`
    pub fn frames_started(&self) -> u64 {
        self.frames_started
    }

    /// Timestamp after a pass (the last one is kept for the end of the frame)
    pub fn stamp(&mut self, cl: &ID3D12GraphicsCommandList, slot: usize) {
        if self.stamp_index < STAMPS_PER_SLOT - 1 {
            unsafe { cl.EndQuery(&self.query_heap, D3D12_QUERY_TYPE_TIMESTAMP, Self::query(slot, self.stamp_index)) };
            self.stamp_index += 1;
        }
    }

    /// Frame end (before the command list closes): the last timestamp, resolved into the
    /// slot's read-back buffer
    pub fn frame_end(&mut self, cl: &ID3D12GraphicsCommandList, slot: usize) {
        unsafe {
            cl.EndQuery(&self.query_heap, D3D12_QUERY_TYPE_TIMESTAMP, Self::query(slot, self.stamp_index));
            cl.ResolveQueryData(
                &self.query_heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                Self::query(slot, 0),
                self.stamp_index + 1,
                &self.slots[slot].stamps,
                0,
            );
        }
        self.slots[slot].stamp_count = self.stamp_index + 1;
    }

    /// Copy the 1 x 1 auto-exposure state `tex` (in the copy-source state) into the slot's
    /// read-back buffer
    pub fn copy_exposure(&mut self, cl: &ID3D12GraphicsCommandList, slot: usize, tex: &ID3D12Resource) {
        let s = &mut self.slots[slot];
        unsafe {
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: weak_ref(tex),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: weak_ref(&s.exposure),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                            Width: 1,
                            Height: 1,
                            Depth: 1,
                            RowPitch: 256,
                        },
                    },
                },
            };
            cl.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        }
        s.exposure_copied = true;
    }

    /// Bake timestamp `i` (0 start, 1 after the SDF, 2 after the sky visibility, 3 after the
    /// irradiance build); `i` 3 also resolves the four
    pub fn bake_stamp(&self, cl: &ID3D12GraphicsCommandList, slot: usize, i: u32) {
        unsafe {
            cl.EndQuery(&self.query_heap, D3D12_QUERY_TYPE_TIMESTAMP, Self::query(slot, i));
            if i == 3 {
                cl.ResolveQueryData(&self.query_heap, D3D12_QUERY_TYPE_TIMESTAMP, Self::query(slot, 0), 4, &self.slots[slot].stamps, 0);
            }
        }
    }

    /// After the bake finished on the GPU: its kernel times. The slot's read-back now holds
    /// bake stamps, not a frame's.
    pub fn read_bake(&mut self, slot: usize) {
        let s = &self.slots[slot];
        let mut ptr = std::ptr::null_mut();
        unsafe {
            if self.freq > 0 && s.stamps.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 32 }), Some(&mut ptr)).is_ok() {
                let ts = std::slice::from_raw_parts(ptr as *const u64, 4);
                self.bake_ms = [self.to_ms(ts[0], ts[1]), self.to_ms(ts[1], ts[2])];
                self.bake_irr_ms = self.to_ms(ts[2], ts[3]);
                s.stamps.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            }
        }
        self.slots[slot].stamp_count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_layout_segments() {
        assert_eq!(PassLayout::default().segments(), 17);
        assert_eq!(PassLayout { sim: 0, water: 1, shafts: 0 }.segments(), 18);
        assert_eq!(PassLayout { sim: 0, water: 0, shafts: 4 }.segments(), 21);
        assert_eq!(PassLayout { sim: 2, water: 1, shafts: 4 }.segments(), 24);
        // the longest frame keeps a timestamp for every segment
        let longest = PassLayout { sim: crate::water::SIM_MAX_STEPS as usize, water: 1, shafts: 4 };
        assert!(longest.segments() <= MAX_PASS_TIMES);
    }
}
