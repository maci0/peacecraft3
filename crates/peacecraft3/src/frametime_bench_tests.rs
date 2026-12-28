//! Synthetic fixed-work frametime & allocation benchmarks (no original game assets).
//!
//! Run on a `sortie` VM with:
//! `cargo test -p peacecraft3 --bin peacecraft3 --features test-fixtures --profile profiling frametime_bench_tests -- --ignored --nocapture --test-threads=1`
use crate::{
    counting_allocator::totals,
    mainmenu_scene::{BoundGeoset, Rig, skin_geosets, skin_geosets_compiled},
    menu_lighting::{CompiledSunOut, SunGeosets, apply_sun, apply_sun_compiled},
    menu_material::MenuMaterial,
};
use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
};
use std::time::Instant;

struct SyntheticRigScene {
    model: pcx_gfx::LoadedModel,
    bones: Vec<pcx_mdl::Bone>,
    pivots: pcx_mdl::Pivots,
    meshes: Assets<Mesh>,
    materials: Assets<MenuMaterial>,
    handles: Vec<Handle<Mesh>>,
    bound: Vec<BoundGeoset>,
}

fn synthetic_rig_scene(
    bones_count: usize,
    geosets_count: usize,
    verts_per_geoset: usize,
) -> SyntheticRigScene {
    let mut bones = Vec::with_capacity(bones_count);
    let mut pivots = Vec::with_capacity(bones_count);
    for i in 0..bones_count {
        let mut tracks = Vec::new();
        // Give bones 1..bones_count/2 an active rotation track; leave the upper half static
        // (matching typical WC3 models where some geosets sit on static bones).
        if i > 0 && i < bones_count / 2 {
            let mut raw = Vec::new();
            // Two keyframes (t=0 and t=1000) with linear quaternion rotation.
            raw.extend_from_slice(&0u32.to_le_bytes());
            for v in [0.0f32, 0.0, 0.0, 1.0] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            raw.extend_from_slice(&1000u32.to_le_bytes());
            let angle = 0.35f32 + (i as f32) * 0.02;
            for v in [0.0f32, 0.0, angle.sin(), angle.cos()] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            tracks.push(pcx_mdl::BoneTrack {
                kind: pcx_mdl::TrackKind::Rotation,
                count: 2,
                interpolation: pcx_mdl::Interpolation::Linear,
                global_sequence_id: -1,
                offset: 0,
                stride: 20,
                raw,
            });
        }
        bones.push(pcx_mdl::Bone {
            offset: 0,
            span: 0,
            name: format!("Bone_{i:02}"),
            object_id: i as u32,
            parent_id: if i == 0 { -1 } else { (i - 1) as i32 },
            flags: 0,
            tracks,
            geoset_id: -1,
            geoset_anim_id: -1,
        });
        pivots.push([(i as f32) * 0.5, 0.0, (i as f32) * 0.25]);
    }

    let mut loaded_meshes = Vec::with_capacity(geosets_count);
    let mut meshes = Assets::<Mesh>::default();
    let mut materials = Assets::<MenuMaterial>::default();
    let mut handles = Vec::with_capacity(geosets_count);
    let mut bound = Vec::with_capacity(geosets_count);

    for g in 0..geosets_count {
        let mut positions = Vec::with_capacity(verts_per_geoset);
        let mut normals = Vec::with_capacity(verts_per_geoset);
        let mut tex_coords = Vec::with_capacity(verts_per_geoset);
        let mut vertex_groups = Vec::with_capacity(verts_per_geoset);
        let mut indices = Vec::with_capacity(verts_per_geoset);

        // Geoset 0 uses animated bones; geoset 1 uses static root bone 0; geoset 2 is hidden.
        let bone_indices = if g == 1 {
            vec![0u32]
        } else {
            let b0 = ((g + 1) % bones_count.max(2)) as u32;
            let b1 = ((g + 2) % bones_count.max(2)) as u32;
            vec![b0, b1]
        };
        let group_counts = if g == 1 { vec![1u32] } else { vec![1u32, 1u32] };

        for v in 0..verts_per_geoset {
            let f = v as f32 * 0.01;
            positions.push([f, f * 0.5, 1.0 - f * 0.25]);
            normals.push([0.0, 0.0, 1.0]);
            tex_coords.push([0.0, 0.0]);
            vertex_groups.push((v % group_counts.len()) as u8);
            indices.push((v % verts_per_geoset) as u16);
        }

        let mut bevy_mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        bevy_mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
        bevy_mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals.clone());
        bevy_mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, tex_coords.clone());
        bevy_mesh.insert_indices(Indices::U16(indices.clone()));

        let handle = meshes.add(bevy_mesh);
        let mat_handle = materials.add(MenuMaterial::default());
        handles.push(handle);
        bound.push((g, Entity::PLACEHOLDER, mat_handle));
        loaded_meshes.push(pcx_gfx::LoadedMesh {
            positions,
            normals,
            tex_coords,
            indices,
            vertex_groups,
            bone_indices,
            group_counts,
            geoset: g,
            material_id: 0,
        });
    }

    let model = pcx_gfx::LoadedModel {
        name: "SyntheticUnit".into(),
        minimum_extent: [-32.0, -32.0, 0.0],
        maximum_extent: [32.0, 32.0, 64.0],
        meshes: loaded_meshes,
        bone_names: bones.iter().map(|b| b.name.clone()).collect(),
        bone_parents: bones.iter().map(|b| b.parent_id).collect(),
        sequences: Vec::new(),
    };
    SyntheticRigScene {
        model,
        bones,
        pivots: pcx_mdl::Pivots(pivots),
        meshes,
        materials,
        handles,
        bound,
    }
}

/// Positions follow the average of a group's bones, normals its first bone.
#[test]
fn sun_lighting_follows_the_first_bone_when_the_average_stands_still() {
    let mut scene = synthetic_rig_scene(2, 1, 4);
    let turn = |angle: f32| {
        let mut raw = Vec::new();
        for (time, angle) in [(0u32, angle), (1000, -angle)] {
            raw.extend(time.to_le_bytes());
            for v in [0.0, 0.0, angle.sin(), angle.cos()] {
                raw.extend(v.to_le_bytes());
            }
        }
        pcx_mdl::BoneTrack {
            kind: pcx_mdl::TrackKind::Rotation,
            count: 2,
            interpolation: pcx_mdl::Interpolation::Linear,
            global_sequence_id: -1,
            offset: 0,
            stride: 20,
            raw,
        }
    };
    for (bone, angle) in scene.bones.iter_mut().zip([0.4, -0.4]) {
        bone.parent_id = -1;
        bone.tracks = vec![turn(angle)];
    }
    scene.pivots.0.fill([0.0; 3]);
    let mesh = &mut scene.model.meshes[0];
    mesh.bone_indices = vec![0, 1];
    mesh.group_counts = vec![2];
    mesh.vertex_groups.fill(0);
    mesh.normals.fill([1.0, 0.0, 0.0]);
    let compiled = pcx_gfx::CompiledRig::new(&scene.model, &scene.bones, &scene.pivots);
    let mut scratch = pcx_gfx::SkinScratch::default();
    let (mut colours, mut normal_groups, mut sun_keys) = (Vec::new(), Vec::new(), Vec::new());
    let sun = pcx_play::day_night::Sun {
        direction: [0.0, -1.0, 0.0],
        colour: [1.0; 3],
        intensity: 1.0,
        ambient_colour: [0.0; 3],
        ambient_intensity: 0.0,
    };
    let params = crate::menu_lighting::tests::parameters();
    let mut poses = [0, 1000].map(|frame| {
        skin_geosets_compiled(
            Rig {
                blend: None,
                interval: [0, 1000],
                model: &scene.model,
                bones: &scene.bones,
                pivots: &scene.pivots,
                global_durations: &[],
                camera_pose: None,
                look_at: None,
                hidden: &[],
            },
            &compiled,
            &mut scratch,
            &scene.handles,
            frame,
            frame,
            &mut scene.meshes,
        )
        .unwrap();
        apply_sun_compiled(
            "synthetic",
            &scene.model,
            &compiled,
            &scratch.matrices,
            SunGeosets {
                handles: &scene.handles,
                bound: &scene.bound,
                lit: &[true],
                hidden: &[],
            },
            &[[1.0; 4]],
            (Vec3::from_array(sun.direction), &sun, &params),
            CompiledSunOut {
                meshes: &mut scene.meshes,
                materials: &mut scene.materials,
                colours: &mut colours,
                normal_groups: &mut normal_groups,
                sun_keys: &mut sun_keys,
            },
        )
        .unwrap();
        let mesh = scene.meshes.get(&scene.handles[0]).unwrap();
        let Some(VertexAttributeValues::Float32x4(lit)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("the geoset is lit");
        };
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        (positions.as_float3().unwrap().to_vec(), lit[0][0])
    });
    let [(start, towards), (end, away)] = &mut poses;
    assert_eq!(start, end, "the average must stand still");
    assert!(*towards > 0.0, "the first bone turns the normal to the sun");
    assert_eq!(*away, 0.0, "then away from it");
}

#[test]
fn compiled_skinning_and_sun_lighting_match_legacy_bit_for_bit() {
    let SyntheticRigScene {
        model,
        bones,
        pivots,
        meshes: mut legacy_meshes,
        materials: mut legacy_mats,
        handles: legacy_handles,
        bound: legacy_bound,
    } = synthetic_rig_scene(16, 3, 128);
    let SyntheticRigScene {
        meshes: mut opt_meshes,
        materials: mut opt_mats,
        handles: opt_handles,
        bound: opt_bound,
        ..
    } = synthetic_rig_scene(16, 3, 128);

    let compiled = pcx_gfx::CompiledRig::new(&model, &bones, &pivots);
    let mut scratch = pcx_gfx::SkinScratch::default();
    let mut legacy_colours = Vec::new();
    let mut opt_colours = Vec::new();
    let mut normal_groups = Vec::new();
    let mut sun_keys = Vec::new();
    let lit = [true, true, true];
    let hidden = [false, false, true];
    let tints = [[1.0, 0.95, 0.9, 1.0]; 3];
    let sun = pcx_play::day_night::Sun {
        direction: [0.3, -0.5, -0.8],
        ambient_intensity: 0.4,
        ambient_colour: [0.6, 0.65, 0.7],
        intensity: 0.9,
        colour: [1.0, 0.95, 0.85],
    };
    let params = crate::menu_lighting::tests::parameters();

    for frame in [0u32, 250, 500, 750, 1000] {
        let skippable: &[bool] = if frame == 0 { &[] } else { &hidden };
        let skeleton = skin_geosets(
            Rig {
                blend: None,
                interval: [0, 1000],
                model: &model,
                bones: &bones,
                pivots: &pivots,
                global_durations: &[],
                camera_pose: None,
                look_at: None,
                hidden: skippable,
            },
            &legacy_handles,
            frame,
            frame,
            &mut legacy_meshes,
        )
        .unwrap();
        apply_sun(
            "synthetic",
            &model,
            &skeleton,
            SunGeosets {
                handles: &legacy_handles,
                bound: &legacy_bound,
                lit: &lit,
                hidden: skippable,
            },
            &tints,
            (Vec3::from_array(sun.direction), &sun, &params),
            (&mut legacy_meshes, &mut legacy_mats, &mut legacy_colours),
        )
        .unwrap();

        skin_geosets_compiled(
            Rig {
                blend: None,
                interval: [0, 1000],
                model: &model,
                bones: &bones,
                pivots: &pivots,
                global_durations: &[],
                camera_pose: None,
                look_at: None,
                hidden: skippable,
            },
            &compiled,
            &mut scratch,
            &opt_handles,
            frame,
            frame,
            &mut opt_meshes,
        )
        .unwrap();
        apply_sun_compiled(
            "synthetic",
            &model,
            &compiled,
            &scratch.matrices,
            SunGeosets {
                handles: &opt_handles,
                bound: &opt_bound,
                lit: &lit,
                hidden: skippable,
            },
            &tints,
            (Vec3::from_array(sun.direction), &sun, &params),
            CompiledSunOut {
                meshes: &mut opt_meshes,
                materials: &mut opt_mats,
                colours: &mut opt_colours,
                normal_groups: &mut normal_groups,
                sun_keys: &mut sun_keys,
            },
        )
        .unwrap();

        for g in 0..2 {
            let l_mesh = legacy_meshes.get(&legacy_handles[g]).unwrap();
            let o_mesh = opt_meshes.get(&opt_handles[g]).unwrap();
            let l_pos = l_mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(VertexAttributeValues::as_float3)
                .unwrap();
            let o_pos = o_mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(VertexAttributeValues::as_float3)
                .unwrap();
            assert_eq!(l_pos.len(), o_pos.len());
            for (a, b) in l_pos.iter().zip(o_pos) {
                assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits));
            }
            let Some(VertexAttributeValues::Float32x4(l_col)) =
                l_mesh.attribute(Mesh::ATTRIBUTE_COLOR)
            else {
                panic!("missing legacy colors");
            };
            let Some(VertexAttributeValues::Float32x4(o_col)) =
                o_mesh.attribute(Mesh::ATTRIBUTE_COLOR)
            else {
                panic!("missing opt colors");
            };
            assert_eq!(l_col, o_col);
        }
    }
}

#[test]
#[ignore = "synthetic frametime benchmark; run explicitly with --ignored --nocapture"]
fn bench_skinning_and_sun_lighting_campaign_scale() {
    const ACTORS: usize = 71;
    const FRAMES: usize = 256;
    let SyntheticRigScene {
        model,
        bones,
        pivots,
        meshes: mut legacy_meshes,
        materials: mut legacy_mats,
        handles: legacy_handles,
        bound: legacy_bound,
    } = synthetic_rig_scene(24, 3, 300);
    let SyntheticRigScene {
        meshes: mut opt_meshes,
        materials: mut opt_mats,
        handles: opt_handles,
        bound: opt_bound,
        ..
    } = synthetic_rig_scene(24, 3, 300);

    let compiled = pcx_gfx::CompiledRig::new(&model, &bones, &pivots);
    let mut scratches: Vec<(pcx_gfx::SkinScratch, Vec<crate::menu_lighting::SunKey>)> = (0..ACTORS)
        .map(|_| (pcx_gfx::SkinScratch::default(), Vec::new()))
        .collect();
    let mut legacy_colours = Vec::new();
    let mut opt_colours = Vec::new();
    let mut normal_groups = Vec::new();
    let lit = [true, true, true];
    let hidden = [false, false, true];
    let tints = [[1.0, 0.95, 0.9, 1.0]; 3];
    let sun = pcx_play::day_night::Sun {
        direction: [0.3, -0.5, -0.8],
        ambient_intensity: 0.4,
        ambient_colour: [0.6, 0.65, 0.7],
        intensity: 0.9,
        colour: [1.0, 0.95, 0.85],
    };
    let params = crate::menu_lighting::tests::parameters();

    // Warm up 1 frame so first-pose allocation is outside steady-state measurement.
    for (scratch, sun_keys) in &mut scratches {
        skin_geosets_compiled(
            Rig {
                blend: None,
                interval: [0, 1000],
                model: &model,
                bones: &bones,
                pivots: &pivots,
                global_durations: &[],
                camera_pose: None,
                look_at: None,
                hidden: &[],
            },
            &compiled,
            scratch,
            &opt_handles,
            0,
            0,
            &mut opt_meshes,
        )
        .unwrap();
        apply_sun_compiled(
            "synthetic",
            &model,
            &compiled,
            &scratch.matrices,
            SunGeosets {
                handles: &opt_handles,
                bound: &opt_bound,
                lit: &lit,
                hidden: &[],
            },
            &tints,
            (Vec3::from_array(sun.direction), &sun, &params),
            CompiledSunOut {
                meshes: &mut opt_meshes,
                materials: &mut opt_mats,
                colours: &mut opt_colours,
                normal_groups: &mut normal_groups,
                sun_keys,
            },
        )
        .unwrap();
    }

    let before_legacy = totals();
    let t0 = Instant::now();
    for f in 1..=FRAMES {
        let frame = ((f * 16) % 1000) as u32;
        for _ in 0..ACTORS {
            let skeleton = skin_geosets(
                Rig {
                    blend: None,
                    interval: [0, 1000],
                    model: &model,
                    bones: &bones,
                    pivots: &pivots,
                    global_durations: &[],
                    camera_pose: None,
                    look_at: None,
                    hidden: &hidden,
                },
                &legacy_handles,
                frame,
                frame,
                &mut legacy_meshes,
            )
            .unwrap();
            apply_sun(
                "synthetic",
                &model,
                &skeleton,
                SunGeosets {
                    handles: &legacy_handles,
                    bound: &legacy_bound,
                    lit: &lit,
                    hidden: &hidden,
                },
                &tints,
                (Vec3::from_array(sun.direction), &sun, &params),
                (&mut legacy_meshes, &mut legacy_mats, &mut legacy_colours),
            )
            .unwrap();
        }
    }
    let legacy_elapsed = t0.elapsed();
    let legacy_allocs = totals() - before_legacy;

    let before_opt = totals();
    let t1 = Instant::now();
    for f in 1..=FRAMES {
        let frame = ((f * 16) % 1000) as u32;
        for (scratch, sun_keys) in &mut scratches {
            skin_geosets_compiled(
                Rig {
                    blend: None,
                    interval: [0, 1000],
                    model: &model,
                    bones: &bones,
                    pivots: &pivots,
                    global_durations: &[],
                    camera_pose: None,
                    look_at: None,
                    hidden: &hidden,
                },
                &compiled,
                scratch,
                &opt_handles,
                frame,
                frame,
                &mut opt_meshes,
            )
            .unwrap();
            apply_sun_compiled(
                "synthetic",
                &model,
                &compiled,
                &scratch.matrices,
                SunGeosets {
                    handles: &opt_handles,
                    bound: &opt_bound,
                    lit: &lit,
                    hidden: &hidden,
                },
                &tints,
                (Vec3::from_array(sun.direction), &sun, &params),
                CompiledSunOut {
                    meshes: &mut opt_meshes,
                    materials: &mut opt_mats,
                    colours: &mut opt_colours,
                    normal_groups: &mut normal_groups,
                    sun_keys,
                },
            )
            .unwrap();
        }
    }
    let opt_elapsed = t1.elapsed();
    let opt_allocs = totals() - before_opt;

    println!(
        "SKIN+SUN ({ACTORS} actors x {FRAMES} frames):\n  legacy: allocs={}, bytes={}, elapsed_ms={:.2} ({:.1} us/frame)\n  opt:    allocs={}, bytes={}, elapsed_ms={:.2} ({:.1} us/frame)\n  speedup: {:.2}x, alloc_reduction: {:.4}%",
        legacy_allocs.calls + legacy_allocs.reallocations,
        legacy_allocs.bytes,
        legacy_elapsed.as_secs_f64() * 1000.0,
        legacy_elapsed.as_secs_f64() * 1_000_000.0 / FRAMES as f64,
        opt_allocs.calls + opt_allocs.reallocations,
        opt_allocs.bytes,
        opt_elapsed.as_secs_f64() * 1000.0,
        opt_elapsed.as_secs_f64() * 1_000_000.0 / FRAMES as f64,
        legacy_elapsed.as_secs_f64() / opt_elapsed.as_secs_f64().max(1e-9),
        100.0
            * (1.0
                - (opt_allocs.calls + opt_allocs.reallocations) as f64
                    / (legacy_allocs.calls + legacy_allocs.reallocations).max(1) as f64),
    );
    // Only Bevy's internal AssetEvent queue growth (doubling a few times over 18k writes)
    // can allocate when Assets<Mesh> is driven outside a full Bevy App event-drain loop.
    assert!(
        opt_allocs.calls + opt_allocs.reallocations <= 16,
        "unexpected steady-state allocations: {}",
        opt_allocs.calls + opt_allocs.reallocations
    );
}

#[test]
#[ignore = "synthetic frametime benchmark; run explicitly with --ignored --nocapture"]
fn bench_transparent_phase_ordering() {
    use crate::menu_particle_order::{
        BenchOrderScratch, SourceKind, SourceOrder, SourceOrderView, order_phase,
        order_view_for_bench,
    };
    use bevy::core_pipeline::core_3d::{Transparent3d, TransparentSortingInfo3d};
    use bevy::render::{
        render_phase::{DrawFunctionId, PhaseItemExtraIndex, SortedRenderPhase},
        render_resource::CachedRenderPipelineId,
        sync_world::{MainEntity, MainEntityHashMap},
    };
    use std::collections::HashSet;
    use std::sync::Arc;

    const OWNERS: usize = 20;
    const ITEMS_PER_OWNER: usize = 6;
    const FRAMES: usize = 256;

    let mut world = World::new();
    let owners: Vec<MainEntity> = (0..OWNERS)
        .map(|_| world.spawn_empty().id().into())
        .collect();
    let mut orders = MainEntityHashMap::default();
    let mut base_items = Vec::new();
    for (oi, &owner) in owners.iter().enumerate() {
        for ii in 0..ITEMS_PER_OWNER {
            let e: MainEntity = world.spawn_empty().id().into();
            orders.insert(
                e,
                SourceOrder {
                    owner,
                    priority_plane: (ii % 3) as i32,
                    kind: if ii % 2 == 0 {
                        SourceKind::Geometry
                    } else {
                        SourceKind::Particle
                    },
                    ordinal: ii as u32,
                    sort_far_z: ii % 2 == 1,
                },
            );
            base_items.push((e, (oi * ITEMS_PER_OWNER + ii) as f32));
        }
    }
    let view = SourceOrderView {
        owners: Arc::from(owners.as_slice()),
        source: Arc::from("synthetic"),
        orders: Arc::new(orders),
        max_phase_items: 1024,
    };
    let make_phase = || {
        let mut phase = SortedRenderPhase::<Transparent3d>::default();
        for &(e, dist) in &base_items {
            phase.add_retained(Transparent3d {
                sorting_info: TransparentSortingInfo3d::Sorted {
                    mesh_center: Vec3::new(0.0, 0.0, dist),
                    depth_bias: 0.0,
                },
                distance: dist,
                pipeline: CachedRenderPipelineId::INVALID,
                entity: (Entity::PLACEHOLDER, e),
                draw_function: DrawFunctionId(0),
                batch_range: 0..1,
                extra_index: PhaseItemExtraIndex::None,
                indexed: true,
            });
        }
        phase
    };

    let mut legacy_phase = make_phase();
    let before_legacy = totals();
    let t0 = Instant::now();
    for _ in 0..FRAMES {
        for &owner in view.owners.iter() {
            let _ = order_phase(&mut legacy_phase, owner, &view.orders, view.max_phase_items);
        }
    }
    let legacy_elapsed = t0.elapsed();
    let legacy_allocs = totals() - before_legacy;

    let mut opt_phase = make_phase();
    let mut reported = HashSet::new();
    let mut scratch = BenchOrderScratch::default();
    // Warm up 1 frame.
    order_view_for_bench(&mut opt_phase, &view, &mut reported, &mut scratch);

    let before_opt = totals();
    let t1 = Instant::now();
    for _ in 0..FRAMES {
        order_view_for_bench(&mut opt_phase, &view, &mut reported, &mut scratch);
    }
    let opt_elapsed = t1.elapsed();
    let opt_allocs = totals() - before_opt;

    let legacy_ids: Vec<MainEntity> = legacy_phase.items.values().map(|i| i.entity.1).collect();
    let opt_ids: Vec<MainEntity> = opt_phase.items.values().map(|i| i.entity.1).collect();
    assert_eq!(legacy_ids, opt_ids);

    println!(
        "TRANSPARENT ORDER ({OWNERS} owners x {} items x {FRAMES} frames):\n  legacy: allocs={}, bytes={}, elapsed_ms={:.2} ({:.1} us/frame)\n  opt:    allocs={}, bytes={}, elapsed_ms={:.2} ({:.1} us/frame)\n  speedup: {:.2}x, alloc_reduction: {:.4}%",
        OWNERS * ITEMS_PER_OWNER,
        legacy_allocs.calls + legacy_allocs.reallocations,
        legacy_allocs.bytes,
        legacy_elapsed.as_secs_f64() * 1000.0,
        legacy_elapsed.as_secs_f64() * 1_000_000.0 / FRAMES as f64,
        opt_allocs.calls + opt_allocs.reallocations,
        opt_allocs.bytes,
        opt_elapsed.as_secs_f64() * 1000.0,
        opt_elapsed.as_secs_f64() * 1_000_000.0 / FRAMES as f64,
        legacy_elapsed.as_secs_f64() / opt_elapsed.as_secs_f64().max(1e-9),
        100.0
            * (1.0
                - (opt_allocs.calls + opt_allocs.reallocations) as f64
                    / (legacy_allocs.calls + legacy_allocs.reallocations).max(1) as f64),
    );
    // Only Bevy's internal AssetEvent queue growth (doubling a few times over 18k writes)
    // can allocate when Assets<Mesh> is driven outside a full Bevy App event-drain loop.
    assert!(
        opt_allocs.calls + opt_allocs.reallocations <= 16,
        "unexpected steady-state allocations: {}",
        opt_allocs.calls + opt_allocs.reallocations
    );
}
