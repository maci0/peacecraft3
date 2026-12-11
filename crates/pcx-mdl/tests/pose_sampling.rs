use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
};

use pcx_mdl::{
    Bone, BoneTrack, Interpolation, Pose, TrackKind, sample_bone_pose, sample_bone_track,
};

struct Counting;
thread_local! {
    // Const TLS avoids allocation and excludes the test runner's other threads.
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}

fn count_allocation() {
    let _ = ALLOCATIONS.try_with(|count| {
        if let Some(n) = count.get() {
            count.set(Some(n.saturating_add(1)));
        }
    });
}

// GlobalAlloc is required to test actual allocations during borrowed sampling.
// SAFETY: System receives unchanged layouts and valid pointers from GlobalAlloc callers;
// const TLS counters cannot allocate and try_with tolerates thread teardown.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count_allocation();
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn track(kind: TrackKind, interpolation: Interpolation, count: u32) -> BoneTrack {
    let width = if kind == TrackKind::Rotation { 4 } else { 3 };
    let tangents = matches!(
        interpolation,
        Interpolation::Hermite | Interpolation::Bezier
    );
    let mut raw = Vec::new();
    for (time, value) in [(10_u32, 2_f32), (110, 6.)]
        .into_iter()
        .take(count as usize)
    {
        raw.extend(time.to_le_bytes());
        for base in [value, -3., 9.]
            .into_iter()
            .take(if tangents { 3 } else { 1 })
        {
            for component in 0..width {
                raw.extend((base + component as f32).to_le_bytes());
            }
        }
    }
    BoneTrack {
        kind,
        count,
        interpolation,
        global_sequence_id: 0,
        offset: 0,
        stride: 4 + width * 4 * if tangents { 3 } else { 1 },
        raw,
    }
}

fn bone(tracks: Vec<BoneTrack>) -> Bone {
    Bone {
        offset: 0,
        span: 0,
        name: String::new(),
        object_id: 7,
        parent_id: -1,
        flags: 0,
        tracks,
        geoset_id: -1,
        geoset_anim_id: -1,
    }
}

fn expected(kind: TrackKind, value: f32) -> Pose {
    let mut pose = Pose::default();
    match kind {
        TrackKind::Translation => pose.translation = [value, value + 1., value + 2.],
        TrackKind::Scaling => pose.scale = [value, value + 1., value + 2.],
        TrackKind::Rotation => {
            // Rotation keys are quaternions: sampling returns the unit form.
            let q = [value, value + 1., value + 2., value + 3.];
            let n = q
                .iter()
                .map(|v| f64::from(*v) * f64::from(*v))
                .sum::<f64>()
                .sqrt();
            pose.rotation = q.map(|v| (f64::from(v) / n) as f32);
        }
    }
    pose
}

// Only the current thread's sampling window is counted.
#[test]
fn borrowed_sampling_preserves_curves_identities_and_allocates_nothing() {
    let mut tracks = Vec::new();
    for kind in [
        TrackKind::Translation,
        TrackKind::Rotation,
        TrackKind::Scaling,
    ] {
        for (interpolation, midpoint) in [
            (Interpolation::None, 2.),
            (Interpolation::Linear, 4.),
            (Interpolation::Hermite, 5.5),
            (Interpolation::Bezier, 3.25),
        ] {
            let t = track(kind, interpolation, 2);
            // Rotation midpoints are quaternion curves; see the rotation test below.
            let frames = [(0, 2.), (10, 2.), (60, midpoint), (110, 6.), (200, 6.)];
            for (frame, value) in frames
                .into_iter()
                .filter(|&(frame, _)| kind != TrackKind::Rotation || frame != 60)
            {
                assert_eq!(sample_bone_track(&t, frame), expected(kind, value));
                assert_eq!(
                    sample_bone_pose(&bone(vec![t.clone()]), frame),
                    expected(kind, value)
                );
            }
            let empty = track(kind, interpolation, 0);
            let mut empty_pose = Pose::default();
            match kind {
                TrackKind::Translation => empty_pose.translation = [0.; 3],
                TrackKind::Rotation => empty_pose.rotation = [0., 0., 0., 1.],
                TrackKind::Scaling => empty_pose.scale = [0.; 3],
            }
            assert_eq!(sample_bone_track(&empty, 60), empty_pose);
            let single = track(kind, interpolation, 1);
            assert_eq!(sample_bone_track(&single, 200), expected(kind, 2.));
            tracks.extend([t, empty, single]);
        }
    }
    let mut later = track(TrackKind::Translation, Interpolation::Linear, 2);
    later.raw[4..8].copy_from_slice(&20_f32.to_le_bytes());
    let repeated = bone(vec![tracks[0].clone(), later]);
    assert_eq!(
        sample_bone_pose(&repeated, 10),
        expected(TrackKind::Translation, 2.)
    );

    ALLOCATIONS.set(Some(0));
    for frame in 0..1000 {
        for t in &tracks {
            black_box(sample_bone_track(black_box(t), frame));
        }
        black_box(sample_bone_pose(black_box(&repeated), frame));
    }
    let allocations = ALLOCATIONS.replace(None).unwrap();
    assert_eq!(allocations, 0);
}

#[test]
fn local_sequence_sampling_excludes_other_clips_without_allocating() {
    use pcx_mdl::sample_bone_track_in_interval as sample;
    for kind in [
        TrackKind::Translation,
        TrackKind::Rotation,
        TrackKind::Scaling,
    ] {
        for interpolation in [
            Interpolation::None,
            Interpolation::Linear,
            Interpolation::Hermite,
            Interpolation::Bezier,
        ] {
            let t = track(kind, interpolation, 2);
            assert_eq!(sample(&t, 0, [0, 9]), Pose::default());
            assert_eq!(sample(&t, 70, [11, 109]), Pose::default());
            assert_eq!(sample(&t, 200, [111, 200]), Pose::default());
            assert_eq!(sample(&t, 80, [0, 10]), expected(kind, 2.));
            assert_eq!(sample(&t, 80, [110, 200]), expected(kind, 6.));
            for frame in [0, 10, 60, 110, 200] {
                assert_eq!(sample(&t, frame, [10, 110]), sample_bone_track(&t, frame));
            }
            ALLOCATIONS.with(|count| count.set(Some(0)));
            black_box(sample(black_box(&t), 60, [11, 109]));
            black_box(sample(black_box(&t), 60, [10, 110]));
            let allocated = ALLOCATIONS.with(|count| count.replace(None).unwrap());
            assert_eq!(allocated, 0);
        }
    }
}

#[test]
fn independent_bone_composition_has_bounded_scratch_allocations() {
    let bones: Vec<_> = (0..100)
        .map(|id| {
            let mut b = bone(Vec::new());
            b.object_id = id;
            b.parent_id = -1;
            b
        })
        .collect();
    let poses = vec![Pose::default(); bones.len()];
    ALLOCATIONS.set(Some(0));
    // Sink: without it the compiler may delete the unobserved composition
    // and the allocation count below would read 0 for work never done.
    let matrices = black_box(pcx_mdl::bone_matrices_from_poses(
        black_box(&bones),
        &|_| None,
        &pcx_mdl::Pivots(Vec::new()),
        black_box(&poses),
    ));
    let allocations = ALLOCATIONS.replace(None).unwrap();
    eprintln!("independent-bones allocations={allocations}");
    assert!(
        allocations <= 4,
        "scratch allocation must not scale with root count"
    );
    assert_eq!(matrices.len(), bones.len());
    assert!(
        matrices
            .iter()
            .all(|m| *m == pcx_mdl::compose(pcx_mdl::identity(), Pose::default(), [0.; 3]))
    );
}

/// Rotation keys interpolate on the unit sphere along the shorter arc, also
/// when consecutive keys are stored with opposite signs.
#[test]
fn rotation_keys_interpolate_as_unit_quaternions() {
    let half = std::f32::consts::FRAC_1_SQRT_2;
    // 0° then 90° about Y, the second stored negated.
    let keys = [[0., 0., 0., 1.], [0., -half, 0., -half]];
    for interpolation in [
        Interpolation::Linear,
        Interpolation::Hermite,
        Interpolation::Bezier,
    ] {
        let tangents = interpolation != Interpolation::Linear;
        let mut raw = Vec::new();
        for (time, key) in [10_u32, 110].into_iter().zip(keys) {
            raw.extend(time.to_le_bytes());
            // Tangents equal to their key reduce squad to slerp.
            for _ in 0..if tangents { 3 } else { 1 } {
                raw.extend(key.iter().flat_map(|v: &f32| v.to_le_bytes()));
            }
        }
        let t = BoneTrack {
            kind: TrackKind::Rotation,
            count: 2,
            interpolation,
            global_sequence_id: 0,
            offset: 0,
            stride: 4 + 16 * if tangents { 3 } else { 1 },
            raw,
        };
        let q = sample_bone_track(&t, 60).rotation;
        let length = q.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((length - 1.).abs() < 1e-5, "{interpolation:?}: {q:?}");
        // 45° about Y, up to sign.
        let expected = [
            0.,
            (std::f32::consts::PI / 8.).sin(),
            0.,
            (std::f32::consts::PI / 8.).cos(),
        ];
        let dot: f32 = q.iter().zip(expected).map(|(a, b)| a * b).sum();
        assert!((dot.abs() - 1.).abs() < 1e-5, "{interpolation:?}: {q:?}");
    }
}

#[test]
fn sampled_rotation_at_a_key_is_normalized() {
    // A non-degenerate authored key stored with length != 1 (scale 2). The
    // value [0, 0, sqrt(2), sqrt(2)] * 1.0 length 2 represents 90deg about Z.
    let q = [0.0, 0.0, std::f32::consts::SQRT_2, std::f32::consts::SQRT_2];
    for interpolation in [Interpolation::None, Interpolation::Linear] {
        let mut raw = Vec::new();
        raw.extend(10_u32.to_le_bytes());
        raw.extend(q.iter().flat_map(|v| v.to_le_bytes()));
        let t = BoneTrack {
            kind: TrackKind::Rotation,
            interpolation,
            count: 1,
            global_sequence_id: -1,
            offset: 0,
            stride: 20,
            raw: raw.clone(),
        };
        let sampled = sample_bone_track(&t, 10).rotation;
        let len = sampled.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!(
            (len - 1.0).abs() < 1e-6,
            "{interpolation:?}: len={len} sampled={sampled:?}"
        );
    }
    // Between-key Linear slerp already normalizes; also check Span::Key path via two keys at exact second key.
    let mut raw = Vec::new();
    for (time, key) in [(10_u32, [0., 0., 0., 1.]), (110, q)] {
        raw.extend(time.to_le_bytes());
        raw.extend(key.iter().flat_map(|v: &f32| v.to_le_bytes()));
    }
    let t = BoneTrack {
        kind: TrackKind::Rotation,
        interpolation: Interpolation::Linear,
        count: 2,
        global_sequence_id: -1,
        offset: 0,
        stride: 20,
        raw,
    };
    let sampled = sample_bone_track(&t, 110).rotation;
    let len = sampled.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(
        (len - 1.0).abs() < 1e-6,
        "at-last-key len={len} {sampled:?}"
    );
}

#[test]
fn duplicate_kind_tracks_are_rejected_at_parse() {
    // Build a tiny MDLX with one BONE carrying two KGTR tracks.
    // Reuse framing helpers from bone_framing tests by constructing bytes directly.
    let mut bytes = b"MDLX".to_vec();
    bytes.extend(b"VERS");
    bytes.extend(4u32.to_le_bytes());
    bytes.extend(800u32.to_le_bytes());
    bytes.extend(b"BONE");
    let mut bone = vec![0u8; 96];
    bone[..4].copy_from_slice(&176u32.to_le_bytes());
    bone[4..8].copy_from_slice(b"head");
    bone[88..92].copy_from_slice(&(-1i32).to_le_bytes());
    let mk = |bone: &mut Vec<u8>| {
        bone.extend(b"KGTR");
        bone.extend(1u32.to_le_bytes());
        bone.extend(0u32.to_le_bytes());
        bone.extend((-1i32).to_le_bytes());
        bone.extend(100u32.to_le_bytes());
        bone.extend([1f32, 0., 0.].into_iter().flat_map(f32::to_le_bytes));
    };
    mk(&mut bone);
    mk(&mut bone);
    // adjust size: 96 + 2*(16+16) + 8 trailer? Bone record size field is size excluding? Follow blended_model: size 176 with one track (96+16+64+? ) Let's just set size = bone.len()-? ; parser: span=size+BONE_TRAILER(8), tracks_end=end-8. So total record = size+8. bone vec currently without trailer bytes.
    // Append 8 trailer bytes then fix size.
    bone.extend([0u8; 8]);
    let size = (bone.len() - 8) as u32;
    bone[..4].copy_from_slice(&size.to_le_bytes());
    bytes.extend((bone.len() as u32).to_le_bytes());
    bytes.extend(&bone);
    let parsed = pcx_mdl::Mdlx::parse(&bytes).expect("parse header");
    let err = parsed.bones(&bytes);
    assert!(err.is_err(), "duplicate KGTR must be rejected, got {err:?}");
}

#[test]
fn nonfinite_key_values_are_rejected_at_parse() {
    let mut bytes = b"MDLX".to_vec();
    bytes.extend(b"VERS");
    bytes.extend(4u32.to_le_bytes());
    bytes.extend(800u32.to_le_bytes());
    bytes.extend(b"BONE");
    let mut bone = vec![0u8; 96];
    bone[..4].copy_from_slice(&176u32.to_le_bytes());
    bone[4..8].copy_from_slice(b"head");
    bone[88..92].copy_from_slice(&(-1i32).to_le_bytes());
    bone.extend(b"KGTR");
    bone.extend(1u32.to_le_bytes());
    bone.extend(0u32.to_le_bytes());
    bone.extend((-1i32).to_le_bytes());
    bone.extend(100u32.to_le_bytes());
    bone.extend([f32::NAN, 0., 0.].into_iter().flat_map(f32::to_le_bytes));
    bone.extend([0u8; 8]);
    let size = (bone.len() - 8) as u32;
    bone[..4].copy_from_slice(&size.to_le_bytes());
    bytes.extend((bone.len() as u32).to_le_bytes());
    bytes.extend(&bone);
    let parsed = pcx_mdl::Mdlx::parse(&bytes).expect("parse header");
    let err = parsed.bones(&bytes);
    assert!(err.is_err(), "NaN key must be rejected, got {err:?}");
}
