//! Replay-only check of the packed data actually consumed by water_optics.wgsl.
//! A dispatch does not establish that the hull intersected any wet cells.
//! Copy only the two optical pages, after the solver and before shading.
//! Normal play has neither this system nor readback usage on the buffer.
use super::{GRID_AREA, RING0_CELL_DM, RING1_CELL_DM, WaterSimGpu, WaterSimInput, draw_water_sim};
use bevy::{
    app::SubApp,
    core_pipeline::{Core3d, Core3dSystems},
    prelude::*,
    render::{
        Render,
        render_resource::{BindingResource, Buffer, BufferDescriptor, BufferUsages, MapMode},
        renderer::{RenderContext, ViewQuery},
        view::ExtractedView,
    },
};
use render::gas::{GasCamera, GasSystems, wakes::WakeField};
use std::sync::{
    Mutex,
    mpsc::{Receiver, SyncSender, sync_channel},
};

const STRIDE: usize = 4 * (GRID_AREA + 4);
const SIZE: u64 = (2 * STRIDE) as u64;

struct Page {
    tick: u32,
    seq: u64,
    origins: [[i32; 2]; 2],
    buffer: Buffer,
}

#[derive(Resource)]
struct SendPage(SyncSender<Page>);
#[derive(Resource)]
struct Pages(Mutex<Receiver<Page>>);

pub(super) fn install(app: &mut SubApp) {
    let (tx, rx) = sync_channel(8);
    app.insert_resource(SendPage(tx))
        .insert_resource(Pages(Mutex::new(rx)))
        .add_systems(Render, report)
        .add_systems(
            Core3d,
            sample
                .in_set(Core3dSystems::MainPass)
                .after(draw_water_sim)
                .before(GasSystems::Water),
        );
}

#[allow(clippy::too_many_arguments)]
fn sample(
    _view: ViewQuery<&ExtractedView, With<GasCamera>>,
    field: Option<Res<WakeField>>,
    input: Option<Res<WaterSimInput>>,
    gpu: Option<Res<WaterSimGpu>>,
    send: Res<SendPage>,
    mut last: Local<Option<u64>>,
    mut ctx: RenderContext,
) {
    let (Some(field), Some(input), Some(gpu)) = (field, input, gpu) else {
        return;
    };
    let Some(tick) = input.profile_tick else {
        return;
    };
    let seq = input.frame_seq;
    if !input.active || gpu.pending_reset || gpu.last_stepped_seq != seq || *last == Some(seq) {
        return;
    }
    let BindingResource::Buffer(src) = field.binding() else {
        return;
    };
    if src.size.map(|n| n.get()) != Some(SIZE) {
        eprintln!("WAKE_GPU_ERROR tick={tick} seq={seq} unexpected binding size");
        return;
    }
    *last = Some(seq);
    let staging = ctx.render_device().create_buffer(&BufferDescriptor {
        label: Some("optical wake meter"),
        size: SIZE,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let encoder = ctx.command_encoder();
    encoder.copy_buffer_to_buffer(src.buffer, src.offset, &staging, 0, SIZE);
    let page = Page {
        tick,
        seq,
        origins: [input.ring0.origin, input.ring1.origin],
        buffer: staging.clone(),
    };
    let tx = send.0.clone();
    // Do not poll, map bytes, allocate or block the submission thread.
    encoder.map_buffer_on_submit(&staging, MapMode::Read, .., move |status| {
        if status.is_err() || tx.try_send(page).is_err() {
            eprintln!("WAKE_GPU_ERROR tick={tick} seq={seq} missing readback");
        }
    });
}

#[derive(Debug, Default, PartialEq)]
struct Signals {
    live: u8,
    changed: usize,
    slope: usize,
    foam: usize,
    peak_foam: u8,
    crest: usize,
}

/// Disabled rings only retire their header. Their texels may be arbitrarily
/// old. Reject shifted live pages instead of attributing them to this tick.
fn measure(raw: &[u8], origin: [i32; 2], cell_dm: f32) -> Option<Signals> {
    if raw.len() != STRIDE {
        return None;
    }
    let word = |i: usize| u32::from_le_bytes(raw[4 * i..4 * i + 4].try_into().unwrap());
    if word(0) == 0 {
        return Some(Signals::default());
    }
    if word(0) != 0x57414b45
        || [word(1) as i32, word(2) as i32] != origin
        || word(3) != cell_dm.to_bits()
    {
        return None;
    }
    let mut result = Signals {
        live: 1,
        ..default()
    };
    for p in raw[16..].chunks_exact(4) {
        if p == [0; 4] {
            continue;
        }
        // pack4x8snorm(x-slope, z-slope, non-negative foam, curvature).
        // Count both directions of each signed channel. Foam is in 0..127.
        if p[2] > 127 {
            return None;
        }
        result.changed += 1;
        result.slope += usize::from(p[0] != 0 || p[1] != 0);
        result.foam += usize::from(p[2] != 0);
        result.peak_foam = result.peak_foam.max(p[2]);
        result.crest += usize::from(p[3] != 0);
    }
    Some(result)
}

fn report(pages: Res<Pages>) {
    for Page {
        tick,
        seq,
        origins,
        buffer,
    } in pages.0.lock().unwrap().try_iter()
    {
        let bytes = buffer.slice(..).get_mapped_range();
        for (ring, cell) in [RING0_CELL_DM, RING1_CELL_DM].into_iter().enumerate() {
            let raw = &bytes[ring * STRIDE..(ring + 1) * STRIDE];
            if let Some(s) = measure(raw, origins[ring], cell) {
                println!(
                    "WAKE_GPU tick={tick} seq={seq} ring={ring} live={} changed={} slope={} foam={} peak_foam={} crest={}",
                    s.live, s.changed, s.slope, s.foam, s.peak_foam, s.crest
                );
            } else {
                eprintln!("WAKE_GPU_ERROR tick={tick} seq={seq} ring={ring} invalid page");
            }
        }
        drop(bytes);
        buffer.unmap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_stale_pages_and_count_signed_normal_foam_and_curvature_separately() {
        let mut raw = vec![0u8; STRIDE];
        let origin = [-47, 19];
        raw[16..20].copy_from_slice(&[0xff, 0, 0, 0]);
        raw[20..24].copy_from_slice(&[0, 0, 12, 0]);
        raw[STRIDE - 4..].copy_from_slice(&[0, 0, 127, 0x81]);
        assert_eq!(
            measure(&raw, origin, RING0_CELL_DM),
            Some(Signals::default())
        );
        for (dest, word) in raw.chunks_exact_mut(4).zip([
            0x57414b45u32,
            origin[0] as u32,
            origin[1] as u32,
            RING0_CELL_DM.to_bits(),
        ]) {
            dest.copy_from_slice(&word.to_le_bytes());
        }
        assert_eq!(
            measure(&raw, origin, RING0_CELL_DM),
            Some(Signals {
                live: 1,
                changed: 3,
                slope: 1,
                foam: 2,
                peak_foam: 127,
                crest: 1
            })
        );
        assert_eq!(measure(&raw, [0; 2], RING0_CELL_DM), None);
        assert_eq!(measure(&raw, origin, RING1_CELL_DM), None);
        assert_eq!(measure(&raw[4..], origin, RING0_CELL_DM), None);
        raw[18] = 0xff;
        assert_eq!(measure(&raw, origin, RING0_CELL_DM), None);
    }
}
