//! Shader sources. WGSL is the single source of truth: the wgpu backend consumes it directly and
//! the native Metal backend gets MSL generated from it with naga at startup.

pub const QUAD_WGSL: &str = include_str!("quad.wgsl");
pub const GLYPH_WGSL: &str = include_str!("glyph.wgsl");

/// Metal buffer slot of the viewport uniform (`@group(0) @binding(0)`).
#[cfg(any(test, all(target_os = "macos", not(feature = "wgpu-backend"))))]
pub const MSL_VIEWPORT_BUFFER: u8 = 0;
/// Metal buffer slot of the per-instance storage buffer (`@group(0) @binding(1)`).
#[cfg(any(test, all(target_os = "macos", not(feature = "wgpu-backend"))))]
pub const MSL_INSTANCE_BUFFER: u8 = 1;
/// Metal buffer slot naga reserves for runtime-array lengths. The shaders never query a length
/// (indexing is unchecked), but the generated vertex function still declares the argument.
#[cfg(any(test, all(target_os = "macos", not(feature = "wgpu-backend"))))]
pub const MSL_SIZES_BUFFER: u8 = 2;
/// Metal texture slot of the atlas (`@group(1) @binding(0)`).
#[cfg(any(test, all(target_os = "macos", not(feature = "wgpu-backend"))))]
pub const MSL_ATLAS_TEXTURE: u8 = 0;

/// Parses and validates `wgsl` with naga and returns the equivalent Metal Shading Language source.
///
/// Entry point names are preserved. Resource slots follow the `MSL_*` constants; the atlas sampler
/// becomes an inline linear/clamp-to-edge sampler, matching the wgpu sampler configuration.
#[cfg(any(test, all(target_os = "macos", not(feature = "wgpu-backend"))))]
pub fn wgsl_to_msl(wgsl: &str) -> Result<String, String> {
    use naga::back::msl;
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.emit_to_string(wgsl))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| e.emit_to_string(wgsl))?;

    let mut resources = msl::BindingMap::new();
    resources.insert(
        naga::ResourceBinding {
            group: 0,
            binding: 0,
        },
        msl::BindTarget {
            buffer: Some(MSL_VIEWPORT_BUFFER),
            ..Default::default()
        },
    );
    resources.insert(
        naga::ResourceBinding {
            group: 0,
            binding: 1,
        },
        msl::BindTarget {
            buffer: Some(MSL_INSTANCE_BUFFER),
            ..Default::default()
        },
    );
    resources.insert(
        naga::ResourceBinding {
            group: 1,
            binding: 0,
        },
        msl::BindTarget {
            texture: Some(MSL_ATLAS_TEXTURE),
            ..Default::default()
        },
    );
    resources.insert(
        naga::ResourceBinding {
            group: 1,
            binding: 1,
        },
        msl::BindTarget {
            sampler: Some(msl::BindSamplerTarget::Inline(0)),
            ..Default::default()
        },
    );

    let mut options = msl::Options {
        lang_version: (2, 3),
        fake_missing_bindings: false,
        force_loop_bounding: false,
        inline_samplers: vec![msl::sampler::InlineSampler {
            mag_filter: msl::sampler::Filter::Linear,
            min_filter: msl::sampler::Filter::Linear,
            ..Default::default()
        }],
        ..Default::default()
    };
    for entry in &module.entry_points {
        options.per_entry_point_map.insert(
            entry.name.clone(),
            msl::EntryPointResources {
                resources: resources.clone(),
                sizes_buffer: Some(MSL_SIZES_BUFFER),
                ..Default::default()
            },
        );
    }

    let (source, translation) =
        msl::write_string(&module, &info, &options, &msl::PipelineOptions::default())
            .map_err(|e| format!("{e}"))?;
    for entry in &translation.entry_point_names {
        if let Err(e) = entry {
            return Err(format!("entry point failed: {e}"));
        }
    }
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wgsl_sources_validate_with_naga() {
        for (name, src) in [("quad", QUAD_WGSL), ("glyph", GLYPH_WGSL)] {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{name} parse: {}", e.emit_to_string(src)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} validate: {}", e.emit_to_string(src)));
        }
    }

    #[test]
    fn generated_msl_keeps_entry_points_and_slots() {
        let quad = wgsl_to_msl(QUAD_WGSL).expect("quad msl");
        assert!(quad.contains("vertex") && quad.contains("quad_vertex"));
        assert!(quad.contains("quad_fragment"));
        assert!(quad.contains("[[buffer(0)]]") && quad.contains("[[buffer(1)]]"));

        let glyph = wgsl_to_msl(GLYPH_WGSL).expect("glyph msl");
        for entry in [
            "glyph_vertex",
            "glyph_fragment",
            "color_glyph_fragment",
            "icon_fragment",
        ] {
            assert!(glyph.contains(entry), "missing {entry}");
        }
        assert!(glyph.contains("[[texture(0)]]"));
        assert!(glyph.contains("sampler"));
    }

    /// Writes the generated MSL next to the temp dir when `RULO_DUMP_MSL` names a directory, so it
    /// can be compiled with the Metal toolchain.
    #[test]
    fn dump_generated_msl_when_requested() {
        let Ok(dir) = std::env::var("RULO_DUMP_MSL") else {
            return;
        };
        std::fs::write(format!("{dir}/quad.metal"), wgsl_to_msl(QUAD_WGSL).unwrap()).unwrap();
        std::fs::write(
            format!("{dir}/glyph.metal"),
            wgsl_to_msl(GLYPH_WGSL).unwrap(),
        )
        .unwrap();
    }
}
