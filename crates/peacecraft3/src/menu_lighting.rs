//! Menu Gouraud lighting in numeric source channels, before texture modulation.
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use pcx_play::menu_lighting::Parameters;

// Local parsing/work ceiling, independent of original record measurements.
const MAX_LIGHT_BYTES: usize = 1024 * 1024;

pub(crate) fn client_version_string(install: Option<&std::path::Path>) -> Result<String, String> {
    with_client_image(install, |source, bytes| {
        let [a, b, c, d] =
            pe_file_version_quad(bytes).map_err(|e| format!("{source}: version info: {e}"))?;
        Ok(format!("{a}.{b}.{c}.{d}"))
    })
}

/// Parses `VS_FIXEDFILEINFO` `dwFileVersionMS`/`dwFileVersionLS` from the PE
/// `RT_RESOURCE` -> `RT_VERSION` (16) tree. Pure std, bounded slice checks.
fn pe_file_version_quad(bytes: &[u8]) -> Result<[u16; 4], &'static str> {
    const RT_VERSION: u32 = 16;
    const VS_FFI_SIGNATURE: u32 = 0xFEEF_04BD;
    let u16_at = |at: usize| -> Result<u16, &'static str> {
        let end = at.checked_add(2).ok_or("offset overflow")?;
        let slice = bytes.get(at..end).ok_or("truncated u16")?;
        Ok(u16::from_le_bytes([slice[0], slice[1]]))
    };
    let u32_at = |at: usize| -> Result<u32, &'static str> {
        let end = at.checked_add(4).ok_or("offset overflow")?;
        let slice = bytes.get(at..end).ok_or("truncated u32")?;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return Err("not a PE image");
    }
    let pe = u32_at(0x3c)? as usize;
    if pe
        .checked_add(24)
        .is_none_or(|end| end > bytes.len() || &bytes[pe..pe + 4] != b"PE\0\0")
    {
        return Err("missing PE signature");
    }
    let nsec = usize::from(u16_at(pe + 6)?);
    let opt_size = usize::from(u16_at(pe + 20)?);
    let opt = pe + 24;
    let opt_magic = u16_at(opt)?;
    let dd = match opt_magic {
        0x10b => opt + 96,
        0x20b => opt + 112,
        _ => return Err("unsupported PE optional header"),
    };
    // Data directory 2 is IMAGE_DIRECTORY_ENTRY_RESOURCE.
    let res_rva = u32_at(dd + 2 * 8)?;
    let res_size = u32_at(dd + 2 * 8 + 4)?;
    if res_rva == 0 || res_size == 0 {
        return Err("no resource directory");
    }
    let secs = opt.checked_add(opt_size).ok_or("section table overflow")?;
    let rva_to_off = |rva: u32| -> Result<usize, &'static str> {
        for i in 0..nsec {
            let b = secs.checked_add(i * 40).ok_or("section offset overflow")?;
            let (vs, va, rs, raw) = (
                u32_at(b + 8)?,
                u32_at(b + 12)?,
                u32_at(b + 16)?,
                u32_at(b + 20)?,
            );
            let span = vs.max(rs);
            if va != 0 && rva >= va && rva < va.saturating_add(span) {
                return Ok((u64::from(raw) + u64::from(rva - va)) as usize);
            }
        }
        Err("unmapped RVA")
    };
    let res_base = rva_to_off(res_rva)?;
    let child_entry = |dir_off: usize, want_id: Option<u32>| -> Result<(u32, bool), &'static str> {
        let named = usize::from(u16_at(dir_off + 12)?);
        let id_count = usize::from(u16_at(dir_off + 14)?);
        let total = named
            .checked_add(id_count)
            .ok_or("resource count overflow")?;
        for idx in 0..total {
            let entry = dir_off
                .checked_add(16 + idx * 8)
                .ok_or("resource entry overflow")?;
            let name_or_id = u32_at(entry)?;
            let data_off = u32_at(entry + 4)?;
            let is_dir = (data_off & 0x8000_0000) != 0;
            let rel = data_off & 0x7FFF_FFFF;
            if let Some(id) = want_id
                && (idx < named || name_or_id != id)
            {
                continue;
            }
            return Ok((rel, is_dir));
        }
        Err("resource entry not found")
    };
    let (type_rel, true) = child_entry(res_base, Some(RT_VERSION))? else {
        return Err("RT_VERSION is not a directory");
    };
    let (name_rel, true) = child_entry(
        res_base
            .checked_add(type_rel as usize)
            .ok_or("dir overflow")?,
        None,
    )?
    else {
        return Err("RT_VERSION name entry is not a directory");
    };
    let (lang_rel, false) = child_entry(
        res_base
            .checked_add(name_rel as usize)
            .ok_or("dir overflow")?,
        None,
    )?
    else {
        return Err("RT_VERSION lang entry is not data");
    };
    let data_entry = res_base
        .checked_add(lang_rel as usize)
        .ok_or("data entry overflow")?;
    let payload_rva = u32_at(data_entry)?;
    let payload_off = rva_to_off(payload_rva)?;
    let sig = u32_at(payload_off.checked_add(40).ok_or("ffi overflow")?)?;
    if sig != VS_FFI_SIGNATURE {
        return Err("missing VS_FIXEDFILEINFO signature");
    }
    let ms = u32_at(payload_off + 48)?;
    let ls = u32_at(payload_off + 52)?;
    Ok([(ms >> 16) as u16, ms as u16, (ls >> 16) as u16, ls as u16])
}

pub(crate) fn parameters(install: Option<&std::path::Path>) -> Result<Parameters, String> {
    with_client_image(install, read_parameters)
}

pub(crate) fn with_client_image<T>(
    install: Option<&std::path::Path>,
    read: impl FnOnce(&str, &[u8]) -> Result<T, String>,
) -> Result<T, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = install;
        crate::browser::with_committed_client_image(read)
            .unwrap_or_else(|| Err("menu lighting: selected client image unavailable".into()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::io::Read;
        let path = install
            .ok_or("menu lighting: selected installation unavailable")?
            .join("Warcraft III.exe");
        let mut file =
            std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut bytes = Vec::new();
        // Local resource ceiling, not an original asset measurement.
        file.by_ref()
            .take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        read(&path.display().to_string(), &bytes)
    }
}

fn read_parameters(source: &str, bytes: &[u8]) -> Result<Parameters, String> {
    Parameters::read(
        bytes,
        pcx_play::scripts::AssetIdentity {
            source: source.into(),
            edition: "selected menu client".into(),
            version: "reviewed Legacy 1.29.2.9231 uncapped D3D9 profile".into(),
        },
    )
    .map_err(|e| e.to_string())
}

struct Light {
    position: Vec3,
    node: Option<pcx_gfx::mdx_runtime::JointPlan>,
    colour: [f32; 3],
    intensity: f32,
    ambient_colour: [f32; 3],
    ambient_intensity: f32,
    tracks: Vec<pcx_mdl::AnimTrack>,
}

pub(crate) struct Lighting {
    directional: Option<pcx_play::day_night::Sun>,
    source: String,
    parameters: Parameters,
    lights: Vec<Light>,
    durations: Vec<u32>,
    interval: [u32; 2],
    lit: Vec<bool>,
}

impl Lighting {
    pub(crate) fn checked(
        source: &str,
        model: &pcx_mdl::Mdlx,
        bytes: &[u8],
        runtime: &pcx_gfx::mdx_runtime::RuntimePlan,
        interval: [u32; 2],
        parameters: Parameters,
    ) -> Result<Self, String> {
        let fail = |reason: &str| format!("{source}: LITE: {reason}");
        if interval[0] > interval[1] {
            return Err(fail("invalid selected clip interval"));
        }
        if model
            .payload(bytes, pcx_mdl::tag::LITE)
            .is_some_and(|data| data.len() > MAX_LIGHT_BYTES)
        {
            return Err(fail("light source byte budget exceeded"));
        }
        let input = model.lights(bytes).map_err(|e| fail(&e.to_string()))?;
        // Selection beyond the source slot budget needs its light-ranking caller.
        if input.len() > parameters.max_lights {
            return Err(fail(
                "light slot budget exceeded; source light ranking is unsupported",
            ));
        }
        let mut lights = Vec::new();
        let mut ids = std::collections::BTreeSet::new();
        for l in input {
            if !ids.insert(l.object_id) || runtime.joints.index_of(l.object_id).is_some() {
                return Err(fail("duplicate light node identity"));
            }
            if l.kind != pcx_mdl::LightKind::Omnidirectional {
                return Err(fail("only point lights are supported"));
            }
            // Parented point lights (the Bonus backdrop) ride their authored
            // rest pivot when the parent joint is static. An animated parent
            // would move the light through poses this sampler does not own, so
            // it stays a reported refusal instead of an invented transform.
            // A parent that is not a joint at all is malformed input.
            if l.parent_id != -1 {
                let parent = runtime
                    .joints
                    .joints()
                    .iter()
                    .find(|joint| joint.object_id == l.parent_id as u32)
                    .ok_or_else(|| fail("missing authored light parent joint"))?;
                if !parent.tracks.is_empty() {
                    return Err(fail("animated light parents are unsupported"));
                }
            }
            let position = runtime
                .joints
                .pivots()
                .position(l.object_id)
                .ok_or_else(|| fail("missing authored light pivot"))?;
            if !position.iter().all(|n| n.is_finite())
                || ![
                    l.attenuation_start,
                    l.attenuation_end,
                    l.intensity,
                    l.ambient_intensity,
                ]
                .iter()
                .all(|n| n.is_finite() && *n >= 0.0)
                || !l
                    .colour
                    .iter()
                    .chain(&l.ambient_colour)
                    .all(|n| n.is_finite() && (0.0..=1.0).contains(n))
            {
                return Err(fail("unusable source light value"));
            }
            let node = if l.node_tracks.is_empty() {
                None
            } else {
                let node = pcx_mdl::Node {
                    offset: l
                        .offset
                        .checked_add(4)
                        .ok_or_else(|| fail("light node offset"))?,
                    size: l.node_size,
                    name: l.name,
                    object_id: l.object_id,
                    parent_id: l.parent_id,
                    flags: l.flags,
                    tracks: l.node_tracks,
                };
                let plan =
                    pcx_gfx::mdx_runtime::JointPlan::checked(&[], &[node], runtime.joints.pivots())
                        .map_err(|e| fail(&e.to_string()))?;
                let mut kinds = std::collections::BTreeSet::new();
                for track in &plan.joints()[0].tracks {
                    if !kinds.insert(track.kind as u8)
                        || (track.global_sequence_id >= 0
                            && runtime
                                .global_sequences
                                .get(track.global_sequence_id as usize)
                                .is_none_or(|n| *n == 0))
                    {
                        return Err(fail("duplicate node transform or invalid global clock"));
                    }
                }
                Some(plan)
            };
            let mut tracks = Vec::new();
            for track in l.tracks {
                let width = match &track.magic {
                    b"KLAC" | b"KLBC" => 3,
                    b"KLAI" | b"KLBI" | b"KLAV" => 1,
                    _ => return Err(fail("unsupported light state track")),
                };
                let tangent_count = if track.interpolation.has_tangents() {
                    3
                } else {
                    1
                };
                let stride = 4 + width * 4 * tangent_count;
                if track.width != width
                    || track.stride != stride
                    || track.count == 0
                    || track.raw.len() != track.count as usize * stride
                    || tracks
                        .iter()
                        .any(|t: &pcx_mdl::AnimTrack| t.magic == track.magic)
                    || (track.global_seq_id != pcx_mdl::NO_ID
                        && runtime
                            .global_sequences
                            .get(track.global_seq_id as usize)
                            .is_none_or(|n| *n == 0))
                {
                    return Err(fail("invalid light track layout or global clock"));
                }
                let mut previous = None;
                for key in track.raw.chunks_exact(stride) {
                    let frame = u32::from_le_bytes(key[..4].try_into().unwrap());
                    if frame > i32::MAX as u32
                        || previous.replace(frame).is_some_and(|old| frame <= old)
                        || key[4..]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .any(|n| !f32::from_le_bytes(*n).is_finite())
                    {
                        return Err(fail("invalid light key or tangent"));
                    }
                }
                if track.magic == *b"KLAV"
                    && (track.interpolation != pcx_mdl::Interpolation::None
                        || track.raw.chunks_exact(stride).any(|key| {
                            !matches!(f32::from_le_bytes(key[4..8].try_into().unwrap()), 0.0 | 1.0)
                        }))
                {
                    return Err(fail(
                        "fractional/interpolated light visibility is unsupported",
                    ));
                }
                let raw: Vec<u8> = if track.global_seq_id == pcx_mdl::NO_ID {
                    track
                        .raw
                        .chunks_exact(stride)
                        .filter(|key| {
                            let frame = u32::from_le_bytes(key[..4].try_into().unwrap());
                            (interval[0]..=interval[1]).contains(&frame)
                        })
                        .flatten()
                        .copied()
                        .collect()
                } else {
                    let duration = runtime.global_sequences[track.global_seq_id as usize];
                    if track
                        .raw
                        .chunks_exact(stride)
                        .any(|key| u32::from_le_bytes(key[..4].try_into().unwrap()) > duration)
                    {
                        return Err(fail("light key exceeds its global clock"));
                    }
                    track.raw
                };
                if raw.is_empty() {
                    return Err(fail("no light state keys in selected clip"));
                }
                tracks.push(pcx_mdl::AnimTrack {
                    magic: track.magic,
                    count: (raw.len() / stride) as u32,
                    interpolation: track.interpolation,
                    global_seq_id: track.global_seq_id,
                    raw,
                });
            }
            lights.push(Light {
                position: position.into(),
                node,
                colour: l.colour,
                intensity: l.intensity,
                ambient_colour: l.ambient_colour,
                ambient_intensity: l.ambient_intensity,
                tracks,
            });
        }
        Ok(Self {
            directional: None,
            source: source.into(),
            parameters,
            lights,
            durations: runtime.global_sequences.clone(),
            interval,
            lit: Vec::new(),
        })
    }

    pub(crate) fn count(&self) -> usize {
        self.lights.len() + usize::from(self.directional.is_some())
    }

    pub(crate) fn with_directional(mut self, light: pcx_play::day_night::Sun) -> Self {
        self.directional = Some(light);
        self
    }

    fn directional_colour(&self, normal: Vec3) -> Vec3 {
        self.directional.map_or(Vec3::ZERO, |light| {
            let direction = Vec3::from_array(light.direction).normalize();
            Vec3::from_array(light.ambient_colour) * light.ambient_intensity
                + Vec3::from_array(light.colour) * light.intensity * normal.dot(-direction).max(0.)
        })
    }

    /// Retain authored shading flags before the materials switch off PBR.
    pub(crate) fn bind(
        &mut self,
        bound: &[crate::mainmenu_scene::BoundGeoset],
        materials: &Assets<crate::menu_material::MenuMaterial>,
    ) {
        self.lit = bound
            .iter()
            .map(|(_, _, h)| {
                !materials
                    .get(h)
                    .expect("newly allocated menu material")
                    .base
                    .unlit
            })
            .collect();
    }

    pub(crate) fn apply(
        &self,
        model: &pcx_gfx::LoadedModel,
        skeleton: &pcx_gfx::Skeleton,
        (handles, bound): (&[Handle<Mesh>], &[crate::mainmenu_scene::BoundGeoset]),
        (frame, elapsed_ms): (u32, u64),
        (meshes, materials): (
            &mut Assets<Mesh>,
            &mut Assets<crate::menu_material::MenuMaterial>,
        ),
    ) -> Result<(), String> {
        if model.meshes.len() != handles.len()
            || handles.len() != bound.len()
            || bound.len() != self.lit.len()
        {
            return Err(format!("{}: lighting binding count mismatch", self.source));
        }
        let lights = self.sample(frame, elapsed_ms)?;
        let mut colours = Vec::new();
        for (index, ((rest, handle), (_, _, material))) in
            model.meshes.iter().zip(handles).zip(bound).enumerate()
        {
            if !self.lit[index] {
                continue;
            }
            let current_mat = materials
                .get(material)
                .ok_or("menu lighting material ownership lost")?;
            let colour = current_mat.base.base_color.to_linear().to_f32_array();
            if colour[3] == 0.0 {
                continue;
            }
            let current_mesh = meshes
                .get(handle)
                .ok_or("menu lighting mesh ownership lost")?;
            let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
                current_mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                return Err(format!("{}: missing posed vertex positions", self.source));
            };
            let normals = normals(rest, skeleton).map_err(|e| format!("{}: {e}", self.source))?;
            if positions.iter().any(|p| p.iter().any(|v| !v.is_finite())) {
                return Err(format!("{}: nonfinite posed vertex position", self.source));
            }
            if positions.len() != normals.len() {
                return Err(format!("{}: vertex/normal count mismatch", self.source));
            }
            colours.clear();
            colours.reserve(positions.len());
            for (p, n) in positions.iter().zip(normals) {
                let mut rgb = self.directional_colour(n);
                for light in &lights {
                    let delta = light.position - Vec3::from(*p);
                    let distance = delta.length();
                    let lambert = delta
                        .try_normalize()
                        .map_or(0.0, |direction| n.dot(direction).max(0.0));
                    rgb += (light.ambient + light.diffuse * lambert)
                        * self.parameters.attenuation(distance);
                }
                let rgb = (rgb * Vec3::from_array([colour[0], colour[1], colour[2]]))
                    .clamp(Vec3::ZERO, Vec3::ONE);
                colours.push([rgb.x, rgb.y, rgb.z, 1.0]);
            }
            let unchanged = matches!(
                current_mesh.attribute(Mesh::ATTRIBUTE_COLOR),
                Some(VertexAttributeValues::Float32x4(old)) if old == &colours
            );
            if !unchanged {
                let mut mesh = meshes.get_mut(handle).expect("checked mesh");
                if let Some(VertexAttributeValues::Float32x4(existing)) =
                    mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
                    && existing.len() == colours.len()
                {
                    existing.copy_from_slice(&colours);
                } else {
                    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colours.clone());
                }
            }
            let white = crate::menu_composition::colour([1.0, 1.0, 1.0, colour[3]]);
            if current_mat.base.base_color != white || !current_mat.base.unlit {
                let mut mat = materials.get_mut(material).expect("checked material");
                mat.base.base_color = white;
                mat.base.unlit = true;
            }
        }
        Ok(())
    }

    /// Zero-allocation variant of [`Lighting::apply`] using a precompiled rig and scratch buffers.
    pub(crate) fn apply_compiled(
        &self,
        model: &pcx_gfx::LoadedModel,
        compiled: &pcx_gfx::CompiledRig,
        matrices: &[[f32; 16]],
        (handles, bound): (&[Handle<Mesh>], &[crate::mainmenu_scene::BoundGeoset]),
        (frame, elapsed_ms): (u32, u64),
        out: CompiledLightOut<'_>,
    ) -> Result<(), String> {
        let CompiledLightOut {
            meshes,
            materials,
            colours,
            normal_groups,
        } = out;
        if model.meshes.len() != handles.len()
            || handles.len() != bound.len()
            || bound.len() != self.lit.len()
            || compiled.geosets.len() != model.meshes.len()
        {
            return Err(format!("{}: lighting binding count mismatch", self.source));
        }
        let lights = self.sample(frame, elapsed_ms)?;
        for (index, ((rest, handle), (_, _, material))) in
            model.meshes.iter().zip(handles).zip(bound).enumerate()
        {
            if !self.lit[index] {
                continue;
            }
            let current_mat = materials
                .get(material)
                .ok_or("menu lighting material ownership lost")?;
            let colour = current_mat.base.base_color.to_linear().to_f32_array();
            if colour[3] == 0.0 {
                continue;
            }
            let current_mesh = meshes
                .get(handle)
                .ok_or("menu lighting mesh ownership lost")?;
            let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
                current_mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                return Err(format!("{}: missing posed vertex positions", self.source));
            };
            if positions.len() != rest.normals.len() {
                return Err(format!("{}: vertex/normal count mismatch", self.source));
            }
            normal_groups.clear();
            let first_bone = &compiled.geosets[index].first_bone;
            normal_groups.reserve(first_bone.len());
            for &bone_idx in first_bone {
                let matrix = bone_idx.and_then(|i| matrices.get(i as usize));
                let normal_mat = match matrix {
                    Some(m) => {
                        let m4 = Mat4::from_cols_array(m);
                        if !m4.is_finite() {
                            return Err(format!("{}: unusable posed normal matrix", self.source));
                        }
                        let m3 = Mat3::from_cols(
                            m4.x_axis.truncate(),
                            m4.y_axis.truncate(),
                            m4.z_axis.truncate(),
                        );
                        if m3.determinant().abs() <= f32::EPSILON {
                            None
                        } else {
                            Some(m3.inverse().transpose())
                        }
                    }
                    None => None,
                };
                normal_groups.push(normal_mat);
            }
            if positions.iter().any(|p| p.iter().any(|v| !v.is_finite())) {
                return Err(format!("{}: nonfinite posed vertex position", self.source));
            }
            colours.clear();
            colours.reserve(positions.len());
            let groups = normal_groups.as_slice();
            let vgroups = rest.vertex_groups.as_slice();
            let tint = Vec3::from_array([colour[0], colour[1], colour[2]]);
            for (i, (p, raw_n)) in positions.iter().zip(&rest.normals).enumerate() {
                let n = Vec3::from(*raw_n);
                let n = vgroups
                    .get(i)
                    .and_then(|&g| groups.get(g as usize))
                    .and_then(Option::as_ref)
                    .map_or(n, |m| *m * n);
                let n = n
                    .try_normalize()
                    .ok_or_else(|| format!("{}: nonfinite or zero posed normal", self.source))?;
                let mut rgb = self.directional_colour(n);
                for light in &lights {
                    let delta = light.position - Vec3::from(*p);
                    let distance = delta.length();
                    let lambert = delta
                        .try_normalize()
                        .map_or(0.0, |direction| n.dot(direction).max(0.0));
                    rgb += (light.ambient + light.diffuse * lambert)
                        * self.parameters.attenuation(distance);
                }
                let rgb = (rgb * tint).clamp(Vec3::ZERO, Vec3::ONE);
                colours.push([rgb.x, rgb.y, rgb.z, 1.0]);
            }
            let unchanged = matches!(
                current_mesh.attribute(Mesh::ATTRIBUTE_COLOR),
                Some(VertexAttributeValues::Float32x4(old)) if old == colours
            );
            if !unchanged {
                let mut mesh = meshes.get_mut(handle).expect("checked mesh");
                if let Some(VertexAttributeValues::Float32x4(existing)) =
                    mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
                    && existing.len() == colours.len()
                {
                    existing.copy_from_slice(colours);
                } else {
                    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colours.clone());
                }
            }
            let white = crate::menu_composition::colour([1.0, 1.0, 1.0, colour[3]]);
            if current_mat.base.base_color != white || !current_mat.base.unlit {
                let mut mat = materials.get_mut(material).expect("checked material");
                mat.base.base_color = white;
                mat.base.unlit = true;
            }
        }
        Ok(())
    }

    fn sample(&self, frame: u32, elapsed_ms: u64) -> Result<Vec<Sample>, String> {
        self.lights
            .iter()
            .map(|l| {
                let position = if let Some(node) = &l.node {
                    let joint = &node.joints()[0];
                    let pose = crate::mainmenu_scene::tracked_pose(
                        joint,
                        frame,
                        elapsed_ms as u32,
                        &self.durations,
                        self.interval,
                    );
                    let pivot = node.pivots().position(joint.object_id).unwrap_or([0.0; 3]);
                    let matrix = pcx_mdl::compose(pcx_mdl::identity(), pose, pivot);
                    Mat4::from_cols_array(&matrix).transform_point3(l.position)
                } else {
                    l.position
                };
                if !position.is_finite() {
                    return Err(format!("{}: nonfinite sampled light position", self.source));
                }
                let mut colour = l.colour;
                let mut ambient_colour = l.ambient_colour;
                let mut intensity = l.intensity;
                let mut ambient_intensity = l.ambient_intensity;
                let mut visibility = 1.0;
                for t in &l.tracks {
                    let time = if t.global_seq_id == pcx_mdl::NO_ID {
                        frame.clamp(self.interval[0], self.interval[1])
                    } else {
                        (elapsed_ms % u64::from(self.durations[t.global_seq_id as usize])) as u32
                    };
                    match &t.magic {
                        b"KLAC" => colour = pcx_mdl::sample_colour(t, time),
                        b"KLBC" => ambient_colour = pcx_mdl::sample_colour(t, time),
                        b"KLAI" => intensity = pcx_mdl::sample_scalar(t, time),
                        b"KLBI" => ambient_intensity = pcx_mdl::sample_scalar(t, time),
                        b"KLAV" => visibility = pcx_mdl::sample_scalar(t, time),
                        _ => unreachable!("checked light track"),
                    }
                }
                if ![intensity, ambient_intensity, visibility]
                    .iter()
                    .all(|n| n.is_finite() && *n >= 0.0)
                    || !colour
                        .iter()
                        .chain(&ambient_colour)
                        .all(|n| n.is_finite() && (0.0..=1.0).contains(n))
                {
                    return Err(format!("{}: unusable sampled light state", self.source));
                }
                let enabled = if visibility > 0.0 { 1.0 } else { 0.0 };
                Ok(Sample {
                    position,
                    diffuse: channels(colour)
                        * (intensity * self.parameters.channel_scale)
                        * enabled,
                    ambient: channels(ambient_colour)
                        * (ambient_intensity * self.parameters.channel_scale)
                        * enabled,
                })
            })
            .collect()
    }
}

struct Sample {
    position: Vec3,
    diffuse: Vec3,
    ambient: Vec3,
}

// Original light submission reads packed colour bytes before intensity scaling.
fn channels(colour: [f32; 3]) -> Vec3 {
    Vec3::from_array(colour.map(|n| f32::from((n * f32::from(u8::MAX)) as u8)))
}

/// Shared packed-channel sun conversion, preserving authored intensity.
pub(crate) fn sun_channels(
    sun: &pcx_play::day_night::Sun,
    parameters: &Parameters,
) -> (Vec3, Vec3) {
    (
        channels(sun.colour) * (sun.intensity * parameters.channel_scale),
        channels(sun.ambient_colour) * (sun.ambient_intensity * parameters.channel_scale),
    )
}

/// The geosets [`apply_sun`] lights, parallel to the model's meshes.
pub(crate) struct SunGeosets<'a> {
    pub(crate) handles: &'a [Handle<Mesh>],
    pub(crate) bound: &'a [crate::mainmenu_scene::BoundGeoset],
    /// Whether each geoset's authored material is lit.
    pub(crate) lit: &'a [bool],
    /// Geosets drawn nowhere this pose; empty means none.
    pub(crate) hidden: &'a [bool],
}

/// Gouraud lighting by one directional sun, in the client's packed channels:
/// `clamp(ambient + diffuse * max(0, n . -direction)) * material colour`.
pub(crate) struct CompiledLightOut<'a> {
    pub meshes: &'a mut Assets<Mesh>,
    pub materials: &'a mut Assets<crate::menu_material::MenuMaterial>,
    pub colours: &'a mut Vec<[f32; 4]>,
    pub normal_groups: &'a mut Vec<Option<Mat3>>,
}

/// What a geoset's vertex colours were last computed from.
#[derive(Default)]
pub(crate) struct SunKey {
    light: Option<[u32; 13]>,
    /// The bones that turn its normals. Positions follow the average of each
    /// group, which can stand still while these move.
    bones: Vec<Option<[f32; 16]>>,
}

pub(crate) struct CompiledSunOut<'a> {
    pub meshes: &'a mut Assets<Mesh>,
    pub materials: &'a mut Assets<crate::menu_material::MenuMaterial>,
    pub colours: &'a mut Vec<[f32; 4]>,
    pub normal_groups: &'a mut Vec<Option<Mat3>>,
    pub sun_keys: &'a mut Vec<SunKey>,
}

/// Zero-allocation sun lighting using a precompiled rig and posed bone matrices.
///
/// Produces identical vertex colours and material updates to [`apply_sun`] while avoiding
/// per-frame `skeleton.ids` linear scans, 4x4 matrix inverses, temporary normal `Vec`s,
/// unchanged-geoset relighting, and vertex-colour buffer reallocations.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_sun_compiled(
    source: &str,
    model: &pcx_gfx::LoadedModel,
    compiled: &pcx_gfx::CompiledRig,
    matrices: &[[f32; 16]],
    SunGeosets {
        handles,
        bound,
        lit,
        hidden,
    }: SunGeosets,
    tints: &[[f32; 4]],
    (direction, sun, parameters): (Vec3, &pcx_play::day_night::Sun, &Parameters),
    out: CompiledSunOut<'_>,
) -> Result<(), String> {
    let CompiledSunOut {
        meshes,
        materials,
        colours,
        normal_groups,
        sun_keys,
    } = out;
    if model.meshes.len() != handles.len()
        || handles.len() != bound.len()
        || bound.len() != lit.len()
        || lit.len() != tints.len()
        || compiled.geosets.len() != model.meshes.len()
    {
        return Err(format!("{source}: sun lighting binding count mismatch"));
    }
    if sun_keys.len() != model.meshes.len() {
        sun_keys.clear();
        sun_keys.resize_with(model.meshes.len(), SunKey::default);
    }
    let towards = -direction.try_normalize().ok_or("zero sun direction")?;
    let (diffuse, ambient) = sun_channels(sun, parameters);
    for (index, ((rest, handle), (_, _, material))) in
        model.meshes.iter().zip(handles).zip(bound).enumerate()
    {
        if !lit[index] {
            continue;
        }
        if materials.get(material).is_none() {
            return Err("sun lighting material ownership lost".into());
        }
        let [red, green, blue, alpha] = tints[index];
        if !hidden.get(index).copied().unwrap_or(false) {
            let light = [
                towards.x.to_bits(),
                towards.y.to_bits(),
                towards.z.to_bits(),
                diffuse.x.to_bits(),
                diffuse.y.to_bits(),
                diffuse.z.to_bits(),
                ambient.x.to_bits(),
                ambient.y.to_bits(),
                ambient.z.to_bits(),
                red.to_bits(),
                green.to_bits(),
                blue.to_bits(),
                alpha.to_bits(),
            ];
            let bones = compiled.geosets[index]
                .first_bone
                .iter()
                .map(|bone| bone.and_then(|i| matrices.get(i as usize).copied()));
            let key = &mut sun_keys[index];
            if key.light != Some(light) || !key.bones.iter().copied().eq(bones.clone()) {
                let current = meshes
                    .get(handle)
                    .ok_or("sun lighting mesh ownership lost")?;
                normal_groups.clear();
                normal_groups.reserve(bones.len());
                for matrix in bones.clone() {
                    let normal_mat = match matrix {
                        Some(m) => {
                            let m4 = Mat4::from_cols_array(&m);
                            if !m4.is_finite() {
                                return Err(format!("{source}: unusable posed normal matrix"));
                            }
                            let m3 = Mat3::from_cols(
                                m4.x_axis.truncate(),
                                m4.y_axis.truncate(),
                                m4.z_axis.truncate(),
                            );
                            if m3.determinant().abs() <= f32::EPSILON {
                                None
                            } else {
                                Some(m3.inverse().transpose())
                            }
                        }
                        None => None,
                    };
                    normal_groups.push(normal_mat);
                }
                let tint = Vec3::new(red, green, blue);
                colours.clear();
                colours.reserve(rest.normals.len());
                let groups = normal_groups.as_slice();
                let vgroups = rest.vertex_groups.as_slice();
                for (i, n) in rest.normals.iter().enumerate() {
                    let n = Vec3::from(*n);
                    let n = vgroups
                        .get(i)
                        .and_then(|&g| groups.get(g as usize))
                        .and_then(Option::as_ref)
                        .map_or(n, |m| *m * n);
                    let n = n
                        .try_normalize()
                        .ok_or_else(|| format!("{source}: nonfinite or zero posed normal"))?;
                    let rgb = ((ambient + diffuse * n.dot(towards).max(0.0)) * tint)
                        .clamp(Vec3::ZERO, Vec3::ONE);
                    colours.push([rgb.x, rgb.y, rgb.z, 1.0]);
                }
                let unchanged = matches!(
                    current.attribute(Mesh::ATTRIBUTE_COLOR),
                    Some(VertexAttributeValues::Float32x4(old)) if old == colours
                );
                if !unchanged {
                    let mut mesh = meshes.get_mut(handle).expect("checked mesh");
                    if let Some(VertexAttributeValues::Float32x4(existing)) =
                        mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
                        && existing.len() == colours.len()
                    {
                        existing.copy_from_slice(colours);
                    } else {
                        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colours.clone());
                    }
                }
                key.light = Some(light);
                key.bones.clear();
                key.bones.extend(bones);
            }
        }
        let white = crate::menu_composition::colour([1.0, 1.0, 1.0, alpha]);
        let material_current = materials.get(material).expect("checked material");
        if material_current.base.base_color != white || !material_current.base.unlit {
            let mut material = materials.get_mut(material).expect("checked material");
            material.base.base_color = white;
            material.base.unlit = true;
        }
    }
    Ok(())
}

/// `direction` is the sun's travel direction in the model's own space. Geosets
/// whose authored material is unlit (`lit[i] == false`) keep their colour. Hidden geosets get the
/// material state but no vertex colours.
#[cfg(test)]
pub(crate) fn apply_sun(
    source: &str,
    model: &pcx_gfx::LoadedModel,
    skeleton: &pcx_gfx::Skeleton,
    SunGeosets {
        handles,
        bound,
        lit,
        hidden,
    }: SunGeosets,
    tints: &[[f32; 4]],
    (direction, sun, parameters): (Vec3, &pcx_play::day_night::Sun, &Parameters),
    (meshes, materials, colours): (
        &mut Assets<Mesh>,
        &mut Assets<crate::menu_material::MenuMaterial>,
        &mut Vec<[f32; 4]>,
    ),
) -> Result<(), String> {
    if model.meshes.len() != handles.len()
        || handles.len() != bound.len()
        || bound.len() != lit.len()
        || lit.len() != tints.len()
    {
        return Err(format!("{source}: sun lighting binding count mismatch"));
    }
    let towards = -direction.try_normalize().ok_or("zero sun direction")?;
    let (diffuse, ambient) = sun_channels(sun, parameters);
    for (index, ((rest, handle), (_, _, material))) in
        model.meshes.iter().zip(handles).zip(bound).enumerate()
    {
        if !lit[index] {
            continue;
        }
        if materials.get(material).is_none() {
            return Err("sun lighting material ownership lost".into());
        }
        let [red, green, blue, alpha] = tints[index];
        // A geoset drawn nowhere this pose keeps its last vertex colours; the material state
        // below does not depend on them.
        if !hidden.get(index).copied().unwrap_or(false) {
            let current = meshes
                .get(handle)
                .ok_or("sun lighting mesh ownership lost")?;
            let normals = normals(rest, skeleton).map_err(|e| format!("{source}: {e}"))?;
            let tint = Vec3::new(red, green, blue);
            colours.clear();
            colours.extend(normals.iter().map(|n| {
                let rgb = ((ambient + diffuse * n.dot(towards).max(0.0)) * tint)
                    .clamp(Vec3::ZERO, Vec3::ONE);
                [rgb.x, rgb.y, rgb.z, 1.0]
            }));
            let unchanged = matches!(
                current.attribute(Mesh::ATTRIBUTE_COLOR),
                Some(VertexAttributeValues::Float32x4(old)) if old == colours
            );
            if !unchanged {
                meshes
                    .get_mut(handle)
                    .expect("checked mesh")
                    .insert_attribute(Mesh::ATTRIBUTE_COLOR, colours.clone());
            }
        }
        let white = crate::menu_composition::colour([1.0, 1.0, 1.0, alpha]);
        let material_current = materials.get(material).expect("checked material");
        if material_current.base.base_color != white || !material_current.base.unlit {
            let mut material = materials.get_mut(material).expect("checked material");
            material.base.base_color = white;
            material.base.unlit = true;
        }
    }
    Ok(())
}

fn normals(
    mesh: &pcx_gfx::LoadedMesh,
    skeleton: &pcx_gfx::Skeleton,
) -> Result<Vec<Vec3>, &'static str> {
    // shortcut: match position skinning's first matrix; upgrade both for multi-matrix groups.
    let mut groups = Vec::new();
    let mut at = 0usize;
    for &count in &mesh.group_counts {
        let matrix = mesh
            .bone_indices
            .get(at)
            .and_then(|id| skeleton.ids.iter().position(|n| n == id))
            .and_then(|i| skeleton.matrices.get(i))
            .map(Mat4::from_cols_array);
        let normal = match matrix {
            Some(m) if !m.is_finite() => return Err("unusable posed normal matrix"),
            // Zero-scale/singular bones hide geometry at rest/birth (e.g. HumanCampaign3D);
            // keep the unrotated normal instead of rejecting the entire scene model.
            Some(m) if m.determinant().abs() <= f32::EPSILON => None,
            Some(m) => Some(m.inverse().transpose()),
            None => None,
        };
        groups.push(normal);
        at = at
            .checked_add(count as usize)
            .ok_or("normal group count overflow")?;
    }
    mesh.normals
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let n = Vec3::from(*n);
            let n = mesh
                .vertex_groups
                .get(i)
                .and_then(|g| groups.get(*g as usize))
                .and_then(Option::as_ref)
                .map_or(n, |m| m.transform_vector3(n));
            n.try_normalize().ok_or("nonfinite or zero posed normal")
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) fn parameters() -> Parameters {
        Parameters {
            origin: pcx_play::scripts::AssetIdentity {
                source: "synthetic".into(),
                edition: "fixture".into(),
                version: "fixture".into(),
            },
            image_sha256: [71; 32],
            cutout_reference: 0.6,
            constant: 2.0,
            linear: 0.0,
            quadratic: 0.0,
            range: 10.0,
            channel_scale: 1.0 / f32::from(u8::MAX),
            max_lights: 4,
            particle_appearance: pcx_play::menu_lighting::ParticleAppearance {
                phase_scale: 1.,
                phase_bias: 0.,
                colour_scale: 255.,
                packing_bias: 1024.,
                packing_shift: 13,
            },
        }
    }
    pub(crate) fn lighting() -> Lighting {
        Lighting {
            directional: None,
            source: "synthetic".into(),
            parameters: parameters(),
            lights: vec![Light {
                position: Vec3::Z * 2.0,
                node: None,
                colour: [1.0, 0.5, 0.25],
                intensity: 8.0,
                ambient_colour: [1.0; 3],
                ambient_intensity: 0.0,
                tracks: vec![],
            }],
            durations: vec![],
            interval: [0, 100],
            lit: vec![],
        }
    }
    #[test]
    fn shared_directional_light_illuminates_a_model_without_embedded_lights() {
        let mut plan = lighting();
        plan.lights.clear();
        let plan = plan.with_directional(pcx_play::day_night::Sun {
            direction: [0., 0., -2.],
            colour: [0.5, 0.25, 0.75],
            intensity: 0.8,
            ambient_colour: [0.2, 0.4, 0.6],
            ambient_intensity: 0.5,
        });
        assert_eq!(plan.count(), 1);
        assert!((plan.directional_colour(Vec3::Z) - Vec3::new(0.5, 0.4, 0.9)).length() < 1e-6);
        assert!((plan.directional_colour(-Vec3::Z) - Vec3::new(0.1, 0.2, 0.3)).length() < 1e-6);
    }
    fn mesh() -> pcx_gfx::LoadedMesh {
        pcx_gfx::LoadedMesh {
            positions: vec![[0.0; 3]; 2],
            normals: vec![[0.0, 0.0, 1.0], [0.0, 0.0, -1.0]],
            tex_coords: vec![[0.0; 2]; 2],
            indices: vec![],
            vertex_groups: vec![],
            bone_indices: vec![],
            group_counts: vec![],
            geoset: 0,
            material_id: 0,
        }
    }
    #[test]
    fn hidden_geosets_get_their_material_state_but_no_vertex_colours() {
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<crate::menu_material::MenuMaterial>::default();
        let handles: Vec<_> = (0..2)
            .map(|_| meshes.add(pcx_gfx::to_bevy_mesh(&mesh())))
            .collect();
        let bound: Vec<_> = (0..2)
            .map(|geoset| {
                (
                    geoset,
                    Entity::PLACEHOLDER,
                    materials.add(crate::menu_material::MenuMaterial::default()),
                )
            })
            .collect();
        let model = pcx_gfx::LoadedModel {
            name: "synthetic".into(),
            minimum_extent: [0.; 3],
            maximum_extent: [0.; 3],
            meshes: vec![mesh(), mesh()],
            bone_names: vec![],
            bone_parents: vec![],
            sequences: vec![],
        };
        let skeleton = pcx_gfx::Skeleton {
            matrices: vec![],
            ids: vec![],
            names: vec![],
        };
        let sun = pcx_play::day_night::Sun {
            direction: [0., 0., -1.],
            colour: [1.; 3],
            intensity: 1.,
            ambient_colour: [0.; 3],
            ambient_intensity: 0.,
        };
        apply_sun(
            "synthetic",
            &model,
            &skeleton,
            SunGeosets {
                handles: &handles,
                bound: &bound,
                lit: &[true, true],
                hidden: &[false, true],
            },
            &[[1.; 4], [1.; 4]],
            (Vec3::new(0., 0., -1.), &sun, &parameters()),
            (&mut meshes, &mut materials, &mut Vec::new()),
        )
        .unwrap();
        let has_colours = |index: usize| {
            meshes
                .get(&handles[index])
                .unwrap()
                .attribute(Mesh::ATTRIBUTE_COLOR)
                .is_some()
        };
        assert!(has_colours(0));
        assert!(!has_colours(1));
        for (_, _, material) in &bound {
            assert!(materials.get(material).unwrap().base.unlit);
        }
    }
    fn fixture_record(track: &[u8]) -> Vec<u8> {
        let mut record = Vec::new();
        record.extend((144u32 + track.len() as u32).to_le_bytes());
        record.extend(96u32.to_le_bytes());
        record.extend([0; 80]);
        for value in [0u32, u32::MAX, 0x200, 0] {
            record.extend(value.to_le_bytes());
        }
        for value in [2.0f32, 9.0, 0.5, 0.25, 0.75, 4.0, 1.0, 1.0, 1.0, 0.25] {
            record.extend(value.to_le_bytes());
        }
        record.extend(track);
        record
    }
    fn checked_fixture(
        records: &[u8],
        pivots: Vec<[f32; 3]>,
        interval: [u32; 2],
    ) -> Result<Lighting, String> {
        let mut bytes = b"MDLXVERS".to_vec();
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(800u32.to_le_bytes());
        bytes.extend(b"LITE");
        bytes.extend((records.len() as u32).to_le_bytes());
        bytes.extend(records);
        let mdx = pcx_mdl::Mdlx::parse(&bytes).unwrap();
        let runtime =
            pcx_gfx::mdx_runtime::RuntimePlan::checked(pcx_gfx::mdx_runtime::RuntimeInput {
                bones: vec![],
                helpers: vec![],
                pivots: pcx_mdl::Pivots(pivots),
                geosets: vec![],
                geoset_animations: vec![],
                materials: vec![],
                textures: vec![],
                texture_animations: vec![],
                global_sequences: vec![],
            })
            .unwrap();
        Lighting::checked("synthetic", &mdx, &bytes, &runtime, interval, parameters())
    }
    fn visibility_track(value: f32, global: u32) -> Vec<u8> {
        let mut track = b"KLAV".to_vec();
        for n in [2u32, 0, global] {
            track.extend(n.to_le_bytes());
        }
        for (frame, value) in [(0u32, value), (100, 1.0)] {
            track.extend(frame.to_le_bytes());
            track.extend(value.to_le_bytes());
        }
        track
    }
    #[test]
    fn source_light_admission_refuses_missing_or_inconsistent_inputs() {
        assert!(
            checked_fixture(&vec![0; MAX_LIGHT_BYTES + 1], vec![[0.0; 3]], [0, 100])
                .err()
                .unwrap()
                .contains("budget")
        );
        let record = fixture_record(&[]);
        assert_eq!(
            checked_fixture(&record, vec![[0.0; 3]], [0, 100])
                .unwrap()
                .count(),
            1
        );
        assert!(
            checked_fixture(&record, vec![], [0, 100])
                .err()
                .unwrap()
                .contains("pivot")
        );
        assert!(checked_fixture(&record, vec![[0.0; 3]], [100, 0]).is_err());
        let mut duplicate = record.clone();
        duplicate.extend(&record);
        assert!(
            checked_fixture(&duplicate, vec![[0.0; 3]], [0, 100])
                .err()
                .unwrap()
                .contains("identity")
        );
        for (offset, bits) in [(92, 0u32), (100, 1), (124, f32::NAN.to_bits())] {
            let mut bad = record.clone();
            bad[offset..offset + 4].copy_from_slice(&bits.to_le_bytes());
            assert!(checked_fixture(&bad, vec![[0.0; 3]], [0, 100]).is_err());
        }
    }
    #[test]
    fn animated_light_nodes_move_the_authored_pivot_through_the_shared_clip_sampler() {
        let mut track = b"KGTR".to_vec();
        for word in [2u32, 1, pcx_mdl::NO_ID] {
            track.extend(word.to_le_bytes());
        }
        for (frame, point) in [(0u32, [5f32, 7., 11.]), (100, [9., 13., 23.])] {
            track.extend(frame.to_le_bytes());
            for value in point {
                track.extend(value.to_le_bytes());
            }
        }
        let mut record = fixture_record(&[]);
        record.splice(100..100, track.iter().copied());
        record[..4].copy_from_slice(&(144u32 + track.len() as u32).to_le_bytes());
        record[4..8].copy_from_slice(&(96u32 + track.len() as u32).to_le_bytes());
        let plan = checked_fixture(&record, vec![[37., 91., 153.]], [0, 100]).unwrap();
        assert_eq!(
            plan.sample(0, 0).unwrap()[0].position,
            Vec3::new(42., 98., 164.)
        );
        assert_eq!(
            plan.sample(50, 50).unwrap()[0].position,
            Vec3::new(44., 101., 170.)
        );
        assert_eq!(
            plan.sample(100, 100).unwrap()[0].position,
            Vec3::new(46., 104., 176.)
        );
        record[112..116].copy_from_slice(&0u32.to_le_bytes());
        assert!(
            checked_fixture(&record, vec![[37., 91., 153.]], [0, 100]).is_err(),
            "a missing global clock cannot be replaced with local time"
        );
    }

    #[test]
    fn visibility_admission_preserves_discrete_keys_and_refuses_guessed_thresholds() {
        let record = fixture_record(&visibility_track(0.0, pcx_mdl::NO_ID));
        let lighting = checked_fixture(&record, vec![[0.0; 3]], [0, 100]).unwrap();
        assert_eq!(lighting.sample(50, 0).unwrap()[0].diffuse, Vec3::ZERO);
        assert!(lighting.sample(100, 0).unwrap()[0].diffuse.length() > 0.0);
        for (value, global) in [(0.5, pcx_mdl::NO_ID), (0.0, 0)] {
            let record = fixture_record(&visibility_track(value, global));
            assert!(checked_fixture(&record, vec![[0.0; 3]], [0, 100]).is_err());
        }
    }
    fn skeleton() -> pcx_gfx::Skeleton {
        pcx_gfx::Skeleton {
            matrices: vec![],
            ids: vec![],
            names: vec![],
        }
    }
    #[test]
    fn vertex_lighting_clamps_after_material_colour_without_an_ambient_floor() {
        let mut lighting = lighting();
        let rest = mesh();
        let model = pcx_gfx::LoadedModel {
            name: "fixture".into(),
            minimum_extent: [0.0; 3],
            maximum_extent: [0.0; 3],
            meshes: vec![rest.clone()],
            bone_names: vec![],
            bone_parents: vec![],
            sequences: vec![],
        };
        let mut meshes = Assets::<Mesh>::default();
        let handle = meshes.add(pcx_gfx::to_bevy_mesh(&rest));
        let mut materials = Assets::<crate::menu_material::MenuMaterial>::default();
        let material = materials.add(
            crate::menu_material::checked_source_mode(
                StandardMaterial {
                    base_color: crate::menu_composition::colour([0.25, 0.5, 0.75, 0.37]),
                    unlit: false,
                    ..default()
                },
                0,
                0,
            )
            .unwrap(),
        );
        let bound = vec![(0, Entity::PLACEHOLDER, material.clone())];
        lighting.bind(&bound, &materials);
        lighting
            .apply(
                &model,
                &skeleton(),
                (std::slice::from_ref(&handle), &bound),
                (0, 0),
                (&mut meshes, &mut materials),
            )
            .unwrap();
        let Some(bevy::mesh::VertexAttributeValues::Float32x4(values)) = meshes
            .get(&handle)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing lighting output")
        };
        let expected = [1.0, 127.0 / 255.0 * 2.0, 63.0 / 255.0 * 3.0, 1.0];
        for (got, expected) in values[0].iter().zip(expected) {
            assert!((got - expected).abs() < 0.000001, "{got} != {expected}");
        }
        assert_eq!(values[1], [0.0, 0.0, 0.0, 1.0]);
        let material = &materials.get(&material).unwrap().base;
        assert!(material.unlit);
        assert_eq!(
            material.base_color.to_linear().to_f32_array(),
            [1.0, 1.0, 1.0, 0.37]
        );
    }
    #[test]
    fn global_light_state_uses_elapsed_time_and_packed_source_channels() {
        let mut l = lighting();
        l.durations = vec![80];
        let mut raw = Vec::new();
        for (frame, value) in [(0u32, 0.0f32), (80, 8.0)] {
            raw.extend(frame.to_le_bytes());
            raw.extend(value.to_le_bytes());
        }
        l.lights[0].tracks.push(pcx_mdl::AnimTrack {
            magic: *b"KLAI",
            count: 2,
            interpolation: pcx_mdl::Interpolation::Linear,
            global_seq_id: 0,
            raw,
        });
        assert_eq!(l.sample(50, 0).unwrap()[0].diffuse, Vec3::ZERO);
        let a = l.sample(0, 40).unwrap()[0].diffuse;
        let b = l.sample(100, 120).unwrap()[0].diffuse;
        assert_eq!(a, b);
        assert_eq!(a.x, 4.0);
        assert_eq!(channels([0.5, 1.0, 0.0]), Vec3::new(127.0, 255.0, 0.0));
    }
    #[test]
    fn animated_light_colours_keep_all_three_channels() {
        for magic in [*b"KLAC", *b"KLBC"] {
            let mut lighting = lighting();
            lighting.lights[0].ambient_intensity = 2.0;
            let mut raw = Vec::new();
            for (frame, values) in [(0u32, [0.0f32, 0.0, 1.0]), (100, [1.0, 1.0, 0.0])] {
                raw.extend(frame.to_le_bytes());
                for value in values {
                    raw.extend(value.to_le_bytes());
                }
            }
            lighting.lights[0].tracks.push(pcx_mdl::AnimTrack {
                magic,
                count: 2,
                interpolation: pcx_mdl::Interpolation::Linear,
                global_seq_id: pcx_mdl::NO_ID,
                raw,
            });
            let sampled = lighting.sample(50, 50).unwrap();
            let (got, intensity) = if magic == *b"KLAC" {
                (sampled[0].diffuse, 8.0)
            } else {
                (sampled[0].ambient, 2.0)
            };
            let expected = 127.0 * (intensity / 255.0);
            assert!((got - Vec3::splat(expected)).length() < 0.000001);
        }
    }

    #[test]
    fn normal_pose_resolves_sparse_joint_ids_and_excludes_translation() {
        let mut mesh = mesh();
        mesh.vertex_groups = vec![0; 2];
        mesh.group_counts = vec![1];
        mesh.bone_indices = vec![19];
        let matrix = Mat4::from_translation(Vec3::splat(73.0))
            * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let skeleton = pcx_gfx::Skeleton {
            matrices: vec![matrix.to_cols_array()],
            ids: vec![19],
            names: vec!["fixture".into()],
        };
        let normals = normals(&mesh, &skeleton).unwrap();
        assert!((normals[0] - Vec3::X).length() < 0.000001);
        assert!((normals[1] + Vec3::X).length() < 0.000001);
    }
    #[test]
    #[ignore = "requires explicitly selected original client and MDX files"]
    fn selected_original_light_plan_is_admitted_without_substituted_values() {
        let client = std::env::var("PCX_LIGHTING_CLIENT_IMAGE").expect("PCX_LIGHTING_CLIENT_IMAGE");
        let model = std::env::var("PCX_LIGHTING_MODEL").expect("PCX_LIGHTING_MODEL");
        let parameters = read_parameters(&client, &std::fs::read(&client).unwrap()).unwrap();
        let bytes = std::fs::read(&model).unwrap();
        let mdx = pcx_mdl::Mdlx::parse(&bytes).unwrap();
        let runtime = pcx_gfx::mdx_runtime::RuntimePlan::parse(&bytes).unwrap();
        let camera = mdx.cameras(&bytes).unwrap().remove(0);
        let camera = Transform::from_translation(Vec3::from(camera.eye))
            .looking_at(Vec3::from(camera.target), Vec3::Z);
        let camera_pose =
            pcx_gfx::mdx_billboard::CameraPosePlan::checked(&runtime.joints, camera.rotation)
                .unwrap();
        let clips = mdx.sequences(&bytes).unwrap();
        let clip = clips.iter().find(|c| c.name == "Stand").unwrap();
        let mut lighting = Lighting::checked(
            &model,
            &mdx,
            &bytes,
            &runtime,
            [clip.interval_start, clip.interval_end],
            parameters,
        )
        .unwrap();
        assert_eq!(lighting.count(), mdx.lights(&bytes).unwrap().len());
        for elapsed in [0, 1, 137, 1001, 16000] {
            assert_eq!(
                lighting.sample(clip.interval_start, elapsed).unwrap().len(),
                lighting.count()
            );
        }
        let loaded = pcx_gfx::load_model(&bytes, &model).unwrap();
        let source_materials = mdx.materials(&bytes).unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(
            &runtime,
            [clip.interval_start, clip.interval_end],
        )
        .unwrap();
        let mut meshes = Assets::<Mesh>::default();
        let handles: Vec<_> = loaded
            .meshes
            .iter()
            .map(|m| meshes.add(pcx_gfx::to_bevy_mesh(m)))
            .collect();
        let mut materials = Assets::<crate::menu_material::MenuMaterial>::default();
        let bound: Vec<_> = loaded
            .meshes
            .iter()
            .map(|m| {
                let flags =
                    crate::mainmenu_scene::layer_flags(&source_materials, m.material_id as usize);
                let material = materials.add(
                    crate::menu_material::checked_source_mode(
                        StandardMaterial {
                            unlit: flags.unshaded,
                            alpha_mode: flags.alpha_mode,
                            ..default()
                        },
                        runtime.materials[m.material_id as usize].layers[0]
                            .properties
                            .filter_mode,
                        runtime.materials[m.material_id as usize].layers[0]
                            .properties
                            .shading_flags,
                    )
                    .unwrap(),
                );
                (m.geoset, Entity::PLACEHOLDER, material)
            })
            .collect();
        lighting.bind(&bound, &materials);
        for step in 0..=100u64 {
            let elapsed = u64::from(clip.interval_end - clip.interval_start) * step / 100;
            let frame = clip.interval_start + elapsed as u32;
            for (geo, _, handle) in &bound {
                let rgb = opacity
                    .sample_material_colour(*geo, frame, elapsed)
                    .unwrap();
                let alpha = opacity.sample(*geo, frame, elapsed).unwrap();
                materials.get_mut(handle).unwrap().base.base_color =
                    crate::menu_composition::colour([rgb[0], rgb[1], rgb[2], alpha]);
            }
            let skeleton = crate::mainmenu_scene::skin_geosets(
                crate::mainmenu_scene::Rig {
                    blend: None,
                    interval: [clip.interval_start, clip.interval_end],
                    model: &loaded,
                    bones: runtime.joints.joints(),
                    pivots: runtime.joints.pivots(),
                    global_durations: &runtime.global_sequences,
                    look_at: None,
                    hidden: &[],
                    camera_pose: Some(&camera_pose),
                },
                &handles,
                frame,
                elapsed as u32,
                &mut meshes,
            )
            .unwrap();
            lighting
                .apply(
                    &loaded,
                    &skeleton,
                    (&handles, &bound),
                    (frame, elapsed),
                    (&mut meshes, &mut materials),
                )
                .unwrap_or_else(|e| panic!("source frame {frame}: {e}"));
        }
        println!(
            "admitted {} original lights, 101 CPU lighting frames; no model or engine parameter values substituted",
            lighting.count()
        );
    }
}
