//! Cross-check the WGSL call graph against the actual fragment layouts.
//! Separate validation of the shader and the Rust descriptor misses resources
//! reached through a helper shared by two rendering passes.

use super::*;
use naga::{AddressSpace, ImageClass, ImageDimension, ScalarKind, TypeInner};

fn compatible(module: &naga::Module, var: &naga::GlobalVariable, ty: &BindingType) -> bool {
    use TextureViewDimension as View;
    match (var.space, ty) {
        (
            AddressSpace::Uniform,
            BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                ..
            },
        ) => true,
        (
            AddressSpace::Storage { access },
            BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only },
                ..
            },
        ) => !*read_only || !access.contains(naga::StorageAccess::STORE),
        (AddressSpace::Handle, BindingType::Sampler(kind)) => matches!(
            module.types[var.ty].inner,
            TypeInner::Sampler { comparison } if comparison == (*kind == SamplerBindingType::Comparison)
        ),
        (
            AddressSpace::Handle,
            BindingType::Texture {
                sample_type,
                view_dimension,
                multisampled,
            },
        ) => {
            let TypeInner::Image {
                dim,
                arrayed,
                class,
            } = module.types[var.ty].inner
            else {
                return false;
            };
            let view = match (dim, arrayed) {
                (ImageDimension::D1, false) => View::D1,
                (ImageDimension::D2, false) => View::D2,
                (ImageDimension::D2, true) => View::D2Array,
                (ImageDimension::Cube, false) => View::Cube,
                (ImageDimension::Cube, true) => View::CubeArray,
                (ImageDimension::D3, false) => View::D3,
                _ => return false,
            };
            let (matches_sample, multi) = match class {
                ImageClass::Depth { multi } => (*sample_type == TextureSampleType::Depth, multi),
                ImageClass::Sampled { kind, multi } => (
                    matches!(
                        (kind, sample_type),
                        (ScalarKind::Float, TextureSampleType::Float { .. })
                            | (ScalarKind::Uint, TextureSampleType::Uint)
                            | (ScalarKind::Sint, TextureSampleType::Sint)
                    ),
                    multi,
                ),
                _ => return false,
            };
            *view_dimension == view && multi == *multisampled && matches_sample
        }
        _ => false,
    }
}

pub(super) fn check(src: &str, passes: &[(&str, BindGroupLayoutDescriptor)]) {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let module =
        naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
    let info = Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
    for (name, layout) in passes {
        let i = module
            .entry_points
            .iter()
            .position(|entry| entry.stage == naga::ShaderStage::Fragment && entry.name == *name)
            .unwrap_or_else(|| panic!("missing fragment entry point {name}"));
        let usage = info.get_entry_point(i);
        for (h, var) in module.global_variables.iter() {
            if usage[h].is_empty() {
                continue;
            }
            let Some(slot) = &var.binding else {
                continue;
            };
            let binding = slot.binding;
            let resource = var.name.as_deref().unwrap_or("unnamed");
            assert_eq!(
                slot.group, 0,
                "{name} uses group {} for {resource}",
                slot.group
            );
            let entry = layout
                .entries
                .iter()
                .find(|e| e.binding == binding)
                .unwrap_or_else(|| panic!("{name} needs {resource} at missing binding {binding}"));
            assert!(
                entry.visibility.contains(ShaderStages::FRAGMENT)
                    && compatible(&module, var, &entry.ty),
                "{name} resource {resource} does not match binding {binding} {:?}",
                entry.ty
            );
        }
    }
}
