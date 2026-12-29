//! Optional reference readings for the same frame as the paused light
//! card. Meshes receive their low dust layer later than terrain. Read the
//! linear view on both sides of composition, before local exposure, bloom
//! and tone mapping. There are no readback systems in a normal run.
use super::Scene;
use bevy::{
    core_pipeline::{Core3d, Core3dSystems},
    prelude::*,
    render::{
        render_resource::{
            Buffer, BufferDescriptor, BufferUsages, MapMode, TexelCopyBufferInfo,
            TexelCopyBufferLayout, TextureFormat, TextureUsages,
        },
        renderer::{RenderContext, ViewQuery},
        view::ViewTarget,
        Extract, ExtractSchedule, RenderApp,
    },
};
use render::gas::{GasCamera, GasSystems};
use std::{
    io::Write,
    path::Path,
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Mutex,
    },
};

// world_light_meter uses a fixed native viewport. 10,240 bytes per row is
// already copy-aligned. Reject a resized window instead of reinterpreting it.
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const PITCH: u32 = 8 * WIDTH;
const SIZE: u64 = PITCH as u64 * HEIGHT as u64;

#[derive(Resource, Default)]
struct Requests {
    seen: usize,
    next: [Option<usize>; 2],
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct CompositeCard;

type Completed = (usize, usize, Buffer);
const STAGES: [&str; 2] = ["main", "composite"];

#[derive(Resource)]
struct Return(SyncSender<Completed>);

#[derive(Resource)]
struct Readbacks(Mutex<Receiver<Completed>>);

pub(super) fn install(app: &mut App) {
    if std::env::var("RTS_VOX_METER_LINEAR").as_deref() != Ok("1") {
        return;
    }
    let (tx, rx) = sync_channel(4);
    app.insert_resource(Readbacks(Mutex::new(rx)))
        .add_systems(Last, write_ready);
    app.sub_app_mut(RenderApp)
        .insert_resource(Return(tx))
        .init_resource::<Requests>()
        .add_systems(ExtractSchedule, extract)
        .add_systems(
            Core3d,
            (
                read::<0>
                    .after(Core3dSystems::MainPass)
                    .before(GasSystems::Composite)
                    .before(Core3dSystems::EarlyPostProcess),
                read::<1>
                    .in_set(CompositeCard)
                    .after(GasSystems::Composite)
                    .before(render::nuclear_volume::NuclearVolumetricSystems::Render)
                    .before(Core3dSystems::EarlyPostProcess),
            ),
        );
}

impl Requests {
    fn observe(&mut self, completed: usize) {
        let next = if completed == self.seen.saturating_add(1) && completed > 0 {
            Some(completed - 1)
        } else {
            None
        };
        self.next = [next; 2];
        self.seen = completed;
    }
}

fn extract(scene: Extract<Res<Scene>>, mut requests: ResMut<Requests>) {
    if scene.paused && scene.out.is_some() {
        // capture increments only after requesting this very PNG. Do not
        // infer a frame number from callback order, delays or camera motion.
        requests.observe(scene.captured);
    }
}

fn read<const PASS: usize>(
    view: ViewQuery<&ViewTarget, With<GasCamera>>,
    mut requests: ResMut<Requests>,
    deliver: Res<Return>,
    mut ctx: RenderContext,
) {
    let Some(index) = requests.next[PASS].take() else {
        return;
    };
    let texture = view.into_inner().main_texture();
    let size = texture.size();
    if texture.format() != TextureFormat::Rgba16Float
        || !texture.usage().contains(TextureUsages::COPY_SRC)
        || texture.sample_count() != 1
        || (size.width, size.height, size.depth_or_array_layers) != (WIDTH, HEIGHT, 1)
    {
        eprintln!(
            "METER_LINEAR unavailable index={index} size={size:?} format={:?}",
            texture.format()
        );
        return;
    }
    let staging = ctx.render_device().create_buffer(&BufferDescriptor {
        label: Some("linear light card"),
        size: SIZE,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let encoder = ctx.command_encoder();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &staging,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(PITCH),
                rows_per_image: Some(HEIGHT),
            },
        },
        size,
    );
    let ready = staging.clone();
    let send = deliver.0.clone();
    // Never poll the device here. Transfer ownership only, no file I/O or
    // allocations on the submission thread. A lost frame fails verification.
    encoder.map_buffer_on_submit(&staging, MapMode::Read, .., move |status| {
        if status.is_err() || send.try_send((index, PASS, ready)).is_err() {
            eprintln!("METER_LINEAR readback failed index={index}");
        }
    });
}

fn write_ready(scene: Res<Scene>, queue: Res<Readbacks>) {
    let Some(dir) = scene.out.as_deref() else {
        return;
    };
    let Ok(queue) = queue.0.lock() else { return };
    for (index, pass, buffer) in queue.try_iter() {
        let stage = STAGES[pass];
        let path = Path::new(dir).join(format!("{index:04}.{stage}.rgba16f"));
        let result = {
            let bytes = buffer.slice(..).get_mapped_range();
            std::fs::File::create_new(&path).and_then(|mut file| file.write_all(&bytes))
        };
        buffer.unmap();
        match result {
            Ok(()) => println!(
                "METER_LINEAR index={index} stage={stage} rgba16f={WIDTH}x{HEIGHT} bytes={SIZE}"
            ),
            Err(e) => eprintln!("METER_LINEAR write failed index={index} {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linear_meter_issues_once_per_png_and_never_renumbers_skips() {
        assert_eq!(PITCH & 255, 0);
        let mut r = Requests::default();
        for (n, want) in [
            (0, None),
            (0, None),
            (1, Some(0)),
            (1, None),
            (2, Some(1)),
            (4, None),
            (5, Some(4)),
            (5, None),
        ] {
            r.observe(n);
            assert_eq!(r.next[0].take(), want);
            assert_eq!(r.next[0].take(), None);
            assert_eq!(r.next[1].take(), want);
            assert_eq!(r.next[1].take(), None);
        }
    }
}
