//! Deterministic seeded-mutation fuzz harness for the MDLX model surface.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (built
//! below from the documented chunk framing; no original assets), matching
//! the `pcx-mpq`/`pcx-blp`/`pcx-tga`/`pcx-net` harnesses. The seed carries
//! every chunk family the readers walk — VERS/MODL/SEQS/TEXS/MTLS/GEOS/
//! BONE/CAMS/HELP/RIBB/PREM/LITE/PRE2/EVTS/CLID/GEOA/PIVT/TXAN — so size
//! and count words deep in record bodies stay reachable under mutation.
//!
//! Invariants asserted per iteration:
//! * no panic on arbitrary bytes in `Mdlx::parse`, `parse_stored_v1800`
//!   or any per-chunk reader over a parsed model;
//! * chunk framing tiles the file: offsets are cumulative, payloads are
//!   the declared spans, and the walk lands exactly on the last byte;
//! * every record-walking reader (`bones`, `cameras`, `ribbons`,
//!   `particles`, `lights`, `particles2`, `geoset_anims`, `materials`,
//!   `geosets`, `collision_shapes`, `texture_anims`, `nodes`) consumes
//!   its payload exactly (record sizes sum to the payload length);
//! * a decoded track's `raw` is exactly `count * stride` bytes, key
//!   accessors succeed for every declared key, and a `PRE2`/`CLID`
//!   record's measured sizes reproduce its declared sizes;
//! * a decoded mesh's arrays are exactly `count`-sized for their stride
//!   and every declared vertex/UV/triangle reads back;
//! * `MTLS` layers re-decode through `checked_layers` and tile the
//!   material record.

use pcx_mdl::{
    CollisionShapeKind, KNOWN_TAGS, KeyTrack, MAX_MODEL_BYTES, MODL_SIZE, Mdlx, SEQUENCE_SIZE,
    TEXTURE_SIZE, tag,
};

/// SplitMix64 PRNG (no dependency; identical stream on every platform).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % (n.max(1) as u64)) as usize
    }
    fn byte(&mut self) -> u8 {
        (self.next() >> 32) as u8
    }
    fn word(&mut self) -> u32 {
        self.next() as u32
    }
}

fn put(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|v| v.to_bits().to_le_bytes())
        .collect()
}
fn chunk(out: &mut Vec<u8>, name: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(name);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
}
fn subblock(out: &mut Vec<u8>, name: &[u8; 4], count: u32, body: &[u8]) {
    out.extend_from_slice(name);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(body);
}

/// One bone record: size word, 80-byte name, three node words, one KGTR
/// track (2 linear keys), then the geoset/geoset-anim trailer pair.
fn bone_record(object_id: u32, name: &[u8]) -> Vec<u8> {
    let mut track = Vec::new();
    track.extend_from_slice(b"KGTR");
    track.extend_from_slice(&2u32.to_le_bytes());
    track.extend_from_slice(&1u32.to_le_bytes()); // Linear: stride 4 + 3*4
    track.extend_from_slice(&(-1i32).to_le_bytes());
    for (frame, value) in [(0u32, [0.0f32, 0.0, 0.0]), (100, [1.0, 2.0, 3.0])] {
        track.extend_from_slice(&frame.to_le_bytes());
        track.extend_from_slice(&floats(&value));
    }
    let size = 96 + track.len() as u32;
    let mut rec = vec![0u8; 80];
    rec[..name.len()].copy_from_slice(name);
    let mut out = Vec::new();
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&rec);
    out.extend_from_slice(&object_id.to_le_bytes());
    out.extend_from_slice(&(-1i32).to_le_bytes());
    out.extend_from_slice(&0x100u32.to_le_bytes());
    out.extend_from_slice(&track);
    out.extend_from_slice(&(-1i32).to_le_bytes());
    out.extend_from_slice(&(-1i32).to_le_bytes());
    out
}

/// A two-word effect-node record (RIBB/PREM/LITE/PRE2 framing).
fn effect_record(body: &[u8], object_id: u32, name: &[u8]) -> Vec<u8> {
    let mut rec = vec![0u8; 80];
    rec[..name.len()].copy_from_slice(name);
    let mut out = Vec::new();
    out.extend_from_slice(&(4 + 96 + body.len() as u32).to_le_bytes());
    out.extend_from_slice(&96u32.to_le_bytes());
    out.extend_from_slice(&rec);
    out.extend_from_slice(&object_id.to_le_bytes());
    out.extend_from_slice(&(-1i32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn geoset_data() -> Vec<u8> {
    let mut d = Vec::new();
    subblock(&mut d, b"VRTX", 2, &floats(&[0.0, 0.0, 0.0, 1.0, 2.0, 3.0]));
    subblock(&mut d, b"NRMS", 2, &floats(&[0.0, 0.0, 1.0, 0.0, 1.0, 0.0]));
    subblock(&mut d, b"PTYP", 1, &4u32.to_le_bytes());
    subblock(&mut d, b"PCNT", 1, &6u32.to_le_bytes());
    let mut pvtx = Vec::new();
    for v in [0u16, 1, 2] {
        pvtx.extend_from_slice(&v.to_le_bytes());
    }
    subblock(&mut d, b"PVTX", 3, &pvtx);
    subblock(&mut d, b"GNDX", 2, &[0, 0]);
    subblock(&mut d, b"MTGC", 1, &2u32.to_le_bytes());
    // MATS: one node index, then the 44-byte trailer (v800: no LoD field).
    let mut mats = Vec::new();
    mats.extend_from_slice(&0u32.to_le_bytes()); // node index body
    mats.extend_from_slice(&0u32.to_le_bytes()); // materialId
    mats.extend_from_slice(&0u32.to_le_bytes()); // selectionGroup
    mats.extend_from_slice(&0u32.to_le_bytes()); // unselectable
    mats.extend_from_slice(&floats(&[1.0])); // boundsRadius
    mats.extend_from_slice(&floats(&[-1.0, -1.0, -1.0])); // minimum extent
    mats.extend_from_slice(&floats(&[1.0, 1.0, 1.0])); // maximum extent
    mats.extend_from_slice(&0u32.to_le_bytes()); // seqBoundsCount
    subblock(&mut d, b"MATS", 1, &mats);
    subblock(&mut d, b"UVAS", 1, &[]);
    subblock(&mut d, b"UVBS", 2, &floats(&[0.0, 0.0, 1.0, 1.0]));
    d
}

fn mtls_payload() -> Vec<u8> {
    let mut tracks = Vec::new();
    tracks.extend_from_slice(b"KMTA");
    tracks.extend_from_slice(&1u32.to_le_bytes());
    tracks.extend_from_slice(&2u32.to_le_bytes()); // Hermite: tangents, stride 16
    tracks.extend_from_slice(&u32::MAX.to_le_bytes());
    tracks.extend_from_slice(&floats(&[0.0, 1.0, 0.5, 0.25]));
    tracks.extend_from_slice(b"KMTF");
    tracks.extend_from_slice(&1u32.to_le_bytes());
    tracks.extend_from_slice(&0u32.to_le_bytes());
    tracks.extend_from_slice(&u32::MAX.to_le_bytes());
    tracks.extend_from_slice(&5u32.to_le_bytes());
    tracks.extend_from_slice(&0u32.to_le_bytes());
    let mut layer = Vec::new();
    for w in [28 + tracks.len() as u32, 4, 16, 3, u32::MAX, 7] {
        layer.extend_from_slice(&w.to_le_bytes());
    }
    layer.extend_from_slice(&0.75f32.to_bits().to_le_bytes());
    layer.extend_from_slice(&tracks);
    let mut data = Vec::new();
    data.extend_from_slice(&0i32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(b"LAYS");
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(&layer);
    let mut payload = Vec::new();
    payload.extend_from_slice(&(data.len() as u32 + 4).to_le_bytes());
    payload.extend_from_slice(&data);
    payload
}

/// Synthetic version-800 model carrying every chunk family.
fn seed(version: u32) -> Vec<u8> {
    let mut out = b"MDLX".to_vec();

    chunk(&mut out, tag::VERS, &version.to_le_bytes());

    let mut modl = vec![0u8; MODL_SIZE];
    modl[..6].copy_from_slice(b"fuzz\0\0");
    let extents = 0x158usize;
    modl[extents..extents + 24].copy_from_slice(&floats(&[-1.0, -2.0, -3.0, 4.0, 5.0, 6.0]));
    put(&mut modl, extents + 24, 100);
    chunk(&mut out, tag::MODL, &modl);

    let mut seq = vec![0u8; SEQUENCE_SIZE];
    seq[..6].copy_from_slice(b"stand\0");
    put(&mut seq, 80, 10);
    put(&mut seq, 84, 110);
    seq[88..92].copy_from_slice(&1.5f32.to_bits().to_le_bytes());
    put(&mut seq, 92, 1);
    for i in 0..7u32 {
        put(&mut seq, 104 + 4 * i as usize, i);
    }
    chunk(&mut out, tag::SEQS, &seq);
    chunk(&mut out, tag::GLBS, &0u32.to_le_bytes());

    let mut tex = vec![0u8; TEXTURE_SIZE];
    let tex_path = b"ReplaceableTextures\\Fuzz\\fuzz.blp\0";
    tex[4..4 + tex_path.len()].copy_from_slice(tex_path);
    put(&mut tex, 264, 3);
    chunk(&mut out, tag::TEXS, &tex);

    chunk(&mut out, tag::MTLS, &mtls_payload());

    let geoset = geoset_data();
    let mut geos = Vec::new();
    geos.extend_from_slice(&(geoset.len() as u32 + 4).to_le_bytes());
    geos.extend_from_slice(&geoset);
    chunk(&mut out, tag::GEOS, &geos);

    let mut bones = bone_record(0, b"bone0");
    bones.extend_from_slice(&bone_record(1, b""));
    chunk(&mut out, tag::BONE, &bones);

    let mut cam = vec![0u8; 120];
    put(&mut cam, 0, 120);
    cam[4..8].copy_from_slice(b"cam\0");
    chunk(&mut out, tag::CAMS, &cam);

    let mut help = vec![0u8; 96];
    put(&mut help, 0, 96);
    help[4..9].copy_from_slice(b"help\0");
    put(&mut help, 84, 3);
    put(&mut help, 88, u32::MAX);
    put(&mut help, 92, 0x100);
    chunk(&mut out, tag::HELP, &help);

    chunk(
        &mut out,
        tag::RIBB,
        &effect_record(&[0u8; 52], 4, b"ribbon"),
    );
    let mut prem_body = vec![0u8; 284];
    prem_body[16..16 + 10].copy_from_slice(b"fuzz.blp\0\0");
    chunk(&mut out, tag::PREM, &effect_record(&prem_body, 5, b"prem"));
    chunk(&mut out, tag::LITE, &effect_record(&[0u8; 44], 6, b"lite"));

    let mut pre2_body = vec![0u8; 171];
    pre2_body.extend_from_slice(b"KP2L");
    pre2_body.extend_from_slice(&1u32.to_le_bytes());
    pre2_body.extend_from_slice(&0u32.to_le_bytes());
    pre2_body.extend_from_slice(&u32::MAX.to_le_bytes());
    pre2_body.extend_from_slice(&0u32.to_le_bytes());
    pre2_body.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
    chunk(&mut out, tag::PRE2, &effect_record(&pre2_body, 7, b"pre2"));

    let mut evts = vec![0u8; 96];
    put(&mut evts, 0, 96);
    evts[4..9].copy_from_slice(b"evt\0\0");
    put(&mut evts, 84, 8);
    put(&mut evts, 88, u32::MAX);
    evts.extend_from_slice(b"KEVT");
    evts.extend_from_slice(&1u32.to_le_bytes());
    evts.extend_from_slice(&0u32.to_le_bytes());
    evts.extend_from_slice(&123u32.to_le_bytes());
    chunk(&mut out, tag::EVTS, &evts);

    let mut clid = vec![0u8; 96];
    put(&mut clid, 0, 96);
    clid[4..9].copy_from_slice(b"clid\0");
    put(&mut clid, 84, 9);
    put(&mut clid, 88, u32::MAX);
    clid.extend_from_slice(&0u32.to_le_bytes()); // kind: box
    clid.extend_from_slice(&floats(&[-1.0, -1.0, -1.0, 1.0, 1.0, 1.0]));
    chunk(&mut out, tag::CLID, &clid);

    let mut geoa_rec = Vec::new();
    geoa_rec.extend_from_slice(&1.0f32.to_bits().to_le_bytes()); // static alpha
    geoa_rec.extend_from_slice(&0u32.to_le_bytes()); // flags
    geoa_rec.extend_from_slice(&floats(&[0.0, 0.0, 0.0])); // static colour
    geoa_rec.extend_from_slice(&0u32.to_le_bytes()); // geoset id
    geoa_rec.extend_from_slice(b"KGAA");
    geoa_rec.extend_from_slice(&1u32.to_le_bytes());
    geoa_rec.extend_from_slice(&0u32.to_le_bytes());
    geoa_rec.extend_from_slice(&u32::MAX.to_le_bytes());
    geoa_rec.extend_from_slice(&0u32.to_le_bytes());
    geoa_rec.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
    let mut geoa = Vec::new();
    geoa.extend_from_slice(&(geoa_rec.len() as u32 + 4).to_le_bytes());
    geoa.extend_from_slice(&geoa_rec);
    chunk(&mut out, tag::GEOA, &geoa);

    chunk(&mut out, tag::PIVT, &floats(&[0.0, 0.0, 0.0]));

    let mut txan_track = Vec::new();
    txan_track.extend_from_slice(b"KTAT");
    txan_track.extend_from_slice(&1u32.to_le_bytes());
    txan_track.extend_from_slice(&0u32.to_le_bytes());
    txan_track.extend_from_slice(&u32::MAX.to_le_bytes());
    txan_track.extend_from_slice(&0u32.to_le_bytes());
    txan_track.extend_from_slice(&floats(&[0.0, 0.0, 0.0]));
    let mut txan = Vec::new();
    txan.extend_from_slice(&(txan_track.len() as u32 + 4).to_le_bytes());
    txan.extend_from_slice(&txan_track);
    chunk(&mut out, tag::TXAN, &txan);

    out
}

fn mutate(rng: &mut Rng, original: &[u8]) -> Vec<u8> {
    let mut data = original.to_vec();
    for _ in 0..(1 + rng.below(10)) {
        match rng.below(8) {
            0 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] ^= 1u8 << rng.below(8);
            }
            1 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] = rng.byte();
            }
            2 if data.len() > 8 => data.truncate(1 + rng.below(data.len())),
            3 => data.extend((0..rng.below(24)).map(|_| rng.byte())),
            4 if data.len() >= 4 => {
                // Size/count words: the fields that size allocations and walks.
                let at = rng.below(data.len() - 3);
                let word = match rng.below(10) {
                    0 => 0,
                    1 => u32::MAX,
                    2 => 1,
                    3 => 4,
                    4 => 96,
                    5 => 800,
                    6 => 1800,
                    7 => 0x7FFF_FFFF,
                    8 => 0x8000_0000,
                    _ => rng.word(),
                };
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            5 if data.len() >= 4 => {
                // Tag targeting keeps deeper chunk readers reachable.
                let at = rng.below(data.len() - 3);
                let known = KNOWN_TAGS[rng.below(KNOWN_TAGS.len())];
                data[at..at + 4].copy_from_slice(known);
            }
            6 if data.len() >= 8 => {
                let at = rng.below(data.len() - 7);
                data[at..at + 8].copy_from_slice(&rng.next().to_le_bytes());
            }
            _ if !data.is_empty() => {
                let at = rng.below(data.len());
                for i in at..(at + 1 + rng.below(4)).min(data.len()) {
                    data[i] = rng.byte();
                }
            }
            _ => {}
        }
    }
    data
}

fn check_key_tracks(tracks: &[KeyTrack]) {
    for t in tracks {
        assert_eq!(
            t.raw.len(),
            t.count as usize * t.stride,
            "track raw span must be count*stride"
        );
        let _ = t.times_are_ordered();
        let _ = t.has_negative_frame();
        for i in 0..t.count as usize {
            assert!(t.frame(i).is_some(), "declared key {i} must read a frame");
            assert!(t.value(i).is_some(), "declared key {i} must read a value");
            let _ = t.scalar(i);
            let _ = t.vec3(i);
            let _ = t.in_tangent(i);
            let _ = t.out_tangent(i);
        }
    }
}

fn payload_len(m: &Mdlx, data: &[u8], name: &[u8; 4]) -> usize {
    m.payload(data, name).map_or(0, <[u8]>::len)
}

fn check(data: &[u8]) {
    // The stored-v1800 container is a second entry point over the same bytes.
    let _ = Mdlx::parse_stored_v1800(data);
    let Ok(m) = Mdlx::parse(data) else {
        return;
    };
    // Chunk walk tiles the file exactly and VERS is present (parse proved it).
    let mut at = 4usize;
    for c in &m.chunks {
        assert_eq!(c.offset, at, "chunk offsets must be cumulative");
        assert_eq!(c.payload_offset, at + 8);
        assert_eq!(c.payload(data).len(), c.size);
        at = c.payload_offset + c.size;
    }
    assert_eq!(at, data.len(), "chunk walk must land on the last byte");
    assert!(m.has(tag::VERS));

    if let Ok(model) = m.model(data) {
        let p = m.payload(data, tag::MODL).expect("MODL chunk present");
        assert!(p.len() >= MODL_SIZE);
        assert!(model.name.len() < p.len(), "MODL name lives inside payload");
    }
    if let Ok(bones) = m.bones(data) {
        let total = payload_len(&m, data, tag::BONE);
        let mut end = 0usize;
        for b in &bones {
            assert_eq!(b.offset, end, "bone records must tile the payload");
            assert!(b.span >= 104, "bone span covers fixed fields + trailer");
            assert!(b.offset + b.span <= total);
            for t in &b.tracks {
                assert_eq!(t.raw.len(), t.count as usize * t.stride);
                let _ = t.times_are_ordered();
                for i in 0..t.count as usize {
                    assert!(t.key_time(i).is_some());
                    assert!(t.value(i).is_some());
                    let _ = t.in_tangent(i);
                    let _ = t.out_tangent(i);
                }
            }
            let _ = sample_pose_of(b);
            end = b.offset + b.span;
        }
        assert_eq!(end, total, "bone walk must consume the payload exactly");
        assert_eq!(
            pcx_mdl::sample_skeleton(&bones, 123).len(),
            bones.len(),
            "one pose per bone"
        );
    }
    if let Ok(seqs) = m.sequences(data) {
        let total = payload_len(&m, data, tag::SEQS);
        assert_eq!(total % SEQUENCE_SIZE, 0);
        assert_eq!(seqs.len(), total / SEQUENCE_SIZE);
        for s in &seqs {
            let _ = s.duration();
            let _ = s.rarity();
        }
    }
    if let Ok(textures) = m.textures(data) {
        let total = payload_len(&m, data, tag::TEXS);
        assert_eq!(total % TEXTURE_SIZE, 0);
        assert_eq!(textures.len(), total / TEXTURE_SIZE);
        for t in &textures {
            assert!(t.path.len() <= 260, "texture path fits its field");
        }
    }
    if let Ok(materials) = m.materials(data) {
        let total = payload_len(&m, data, tag::MTLS);
        let mut end = 0usize;
        for mat in &materials {
            assert_eq!(mat.offset, end, "material records must tile");
            assert_eq!(mat.data.len(), mat.len as usize - 4);
            // Pair assertion across the decode boundary: re-decode exactly.
            let layers = mat
                .checked_layers()
                .expect("materials() already validated layers");
            assert_eq!(mat.layer_lengths().len(), layers.len());
            assert_eq!(mat.tex_layers().len(), layers.len());
            for layer in &layers {
                assert!(layer.offset + layer.size as usize <= mat.data.len());
                for t in &layer.alpha_tracks {
                    assert_eq!(t.raw.len(), t.count as usize * t.key_len());
                    for i in 0..t.count as usize {
                        let _ = t.frame(i);
                        let _ = t.value(i);
                        if t.interpolation.has_tangents() {
                            let _ = t.in_tangent(i);
                            let _ = t.out_tangent(i);
                        }
                        if matches!(
                            &t.magic[..],
                            b"KGAC" | b"KLAC" | b"KLBC" | b"KCTR" | b"KTTR"
                        ) {
                            let _ = t.colour(i);
                        }
                    }
                }
            }
            end += mat.len as usize;
        }
        assert_eq!(end, total, "material walk must consume the payload exactly");
    }
    if let Ok(geosets) = m.geosets(data) {
        let total = payload_len(&m, data, tag::GEOS);
        let mut end = 0usize;
        for g in &geosets {
            assert_eq!(g.offset, end, "geoset records must tile");
            assert_eq!(g.data.len(), g.size as usize - 4);
            end += g.size as usize;
            let _ = m.geoset_streams_v1800(g);
            if let Ok(mesh) = m.mesh(data, g) {
                assert_eq!(mesh.vertices.raw.len(), mesh.vertices.count as usize * 12);
                assert_eq!(mesh.normals.raw.len(), mesh.normals.count as usize * 12);
                assert_eq!(mesh.triangles.raw.len(), mesh.triangles.count as usize * 2);
                assert_eq!(
                    mesh.tex_coords.raw.len(),
                    mesh.tex_coords.count as usize * 8
                );
                assert!(
                    mesh.matrix_indices.len() <= mesh.matrix_span_u32s,
                    "skinning trim keeps at most the declared indices"
                );
                assert!(mesh.seq_bounds.len() * 28 <= g.data.len());
                assert_eq!(
                    mesh.vertices.iter().count(),
                    mesh.vertices.count as usize,
                    "every declared vertex reads back"
                );
                for i in 0..mesh.vertices.count as usize {
                    assert!(mesh.vertices.get(i).is_some());
                }
                for i in 0..mesh.normals.count as usize {
                    assert!(mesh.normals.get(i).is_some());
                }
                for i in 0..mesh.tex_coords.count as usize {
                    assert!(mesh.tex_coords.get(i).is_some());
                }
                for t in 0..mesh.triangles.triangle_count() {
                    assert!(mesh.triangles.triangle(t).is_some());
                }
            }
        }
        assert_eq!(end, total, "geoset walk must consume the payload exactly");
    }
    if let Ok(anims) = m.geoset_anims(data) {
        let total = payload_len(&m, data, tag::GEOA);
        let mut end = 0usize;
        for a in &anims {
            assert_eq!(a.offset, end, "GEOA records must tile");
            let tracks_bytes: usize = a
                .tracks
                .iter()
                .map(|t| 16 + t.count as usize * t.key_len())
                .sum();
            assert_eq!(
                24 + tracks_bytes + a.trailing,
                a.len as usize - 4,
                "GEOA record is header + tracks + trailing"
            );
            for t in &a.tracks {
                assert_eq!(t.raw.len(), t.count as usize * t.key_len());
                for i in 0..t.count as usize {
                    let _ = t.frame(i);
                    let _ = t.value(i);
                    if t.interpolation.has_tangents() {
                        let _ = t.in_tangent(i);
                        let _ = t.out_tangent(i);
                    }
                    if matches!(
                        &t.magic[..],
                        b"KGAC" | b"KLAC" | b"KLBC" | b"KCTR" | b"KTTR"
                    ) {
                        let _ = t.colour(i);
                    }
                }
            }
            end += a.len as usize;
        }
        assert_eq!(end, total, "GEOA walk must consume the payload exactly");
    }
    if let Ok(pivots) = m.pivots(data) {
        let total = payload_len(&m, data, tag::PIVT);
        assert_eq!(total % 12, 0);
        assert_eq!(pivots.0.len(), total / 12);
    }
    if let Ok(nodes) = m.nodes(data, tag::HELP) {
        let total = payload_len(&m, data, tag::HELP);
        let sum: usize = nodes.iter().map(|n| n.size as usize).sum();
        assert_eq!(sum, total, "HELP records must tile the payload");
        for n in &nodes {
            check_key_tracks(&n.tracks);
        }
    }
    if let Ok(events) = m.event_nodes(data, tag::EVTS) {
        for e in &events {
            assert!(e.header_size >= 96, "event header covers the node fields");
        }
    }
    if let Ok(shapes) = m.collision_shapes(data) {
        let total = payload_len(&m, data, tag::CLID);
        let mut end = 0usize;
        for s in &shapes {
            assert_eq!(
                96 + s.node_track_bytes(),
                s.header_size as usize,
                "CLID header accounts for its node animation"
            );
            assert!(s.header_accounts_for_its_animation());
            match s.kind {
                CollisionShapeKind::Box => {
                    assert_eq!(s.vertices.len(), 2);
                    assert!(s.radius.is_none());
                }
                CollisionShapeKind::Sphere => {
                    assert_eq!(s.vertices.len(), 1);
                    assert!(s.radius.is_some());
                }
            }
            let _ = s.volume();
            let _ = s.first_vertex();
            let _ = s.second_vertex();
            check_key_tracks(&s.tracks);
            end += s.size();
        }
        assert_eq!(end, total, "CLID walk must consume the payload exactly");
        let _ = m.event_nodes(data, tag::CLID);
    }
    if let Ok(cams) = m.cameras(data) {
        let total = payload_len(&m, data, tag::CAMS);
        let sum: usize = cams.iter().map(|c| c.size as usize).sum();
        assert_eq!(sum, total, "CAMS records must tile the payload");
        for c in &cams {
            check_key_tracks(&c.tracks);
        }
    }
    if let Ok(ribbons) = m.ribbons(data) {
        let total = payload_len(&m, data, tag::RIBB);
        let mut end = 0usize;
        for r in &ribbons {
            assert_eq!(r.offset, end, "RIBB records must tile");
            assert!(r.total_size as usize >= 4 + 96 + 52);
            check_key_tracks(&r.node_tracks);
            check_key_tracks(&r.tracks);
            end += r.total_size as usize;
        }
        assert_eq!(end, total);
    }
    if let Ok(particles) = m.particles(data) {
        let total = payload_len(&m, data, tag::PREM);
        let mut end = 0usize;
        for p in &particles {
            assert_eq!(p.offset, end, "PREM records must tile");
            assert!(p.total_size as usize >= 4 + 96 + 284);
            check_key_tracks(&p.node_tracks);
            check_key_tracks(&p.tracks);
            end += p.total_size as usize;
        }
        assert_eq!(end, total);
    }
    if let Ok(lights) = m.lights(data) {
        let total = payload_len(&m, data, tag::LITE);
        let mut end = 0usize;
        for l in &lights {
            assert_eq!(l.offset, end, "LITE records must tile");
            assert!(l.total_size as usize >= 4 + 96 + 44);
            check_key_tracks(&l.node_tracks);
            check_key_tracks(&l.tracks);
            end += l.total_size as usize;
        }
        assert_eq!(end, total);
    }
    if let Ok(emitters) = m.particles2(data) {
        let total = payload_len(&m, data, tag::PRE2);
        let mut end = 0usize;
        for p in &emitters {
            assert_eq!(p.offset, end, "PRE2 records must tile");
            assert_eq!(p.measured_size(), p.total_size as usize);
            assert_eq!(p.measured_node_size(), p.node_size as usize);
            check_key_tracks(&p.node_tracks);
            check_key_tracks(&p.tracks);
            end += p.total_size as usize;
        }
        assert_eq!(end, total);
    }
    if let Ok(anims) = m.texture_anims(data) {
        let total = payload_len(&m, data, tag::TXAN);
        let mut end = 0usize;
        for a in &anims {
            assert_eq!(a.offset, end, "TXAN records must tile");
            check_key_tracks(&a.tracks);
            end += a.len as usize;
        }
        assert_eq!(end, total);
    }
}

fn sample_pose_of(bone: &pcx_mdl::Bone) -> pcx_mdl::Pose {
    pcx_mdl::sample_bone_pose(bone, 0)
}

#[test]
fn seeds_decode_to_documented_shapes() {
    // Pin the seeds: a seed that stopped decoding would silently neuter
    // every mutation below.
    for version in [800u32, 1800] {
        let data = seed(version);
        let m = Mdlx::parse(&data).expect("seed parses");
        assert_eq!(m.version, version);
        assert_eq!(m.model(&data).expect("MODL").name, "fuzz");
        assert_eq!(m.sequences(&data).expect("SEQS").len(), 1);
        assert_eq!(m.textures(&data).expect("TEXS").len(), 1);
        assert_eq!(m.bones(&data).expect("BONE").len(), 2);
        assert_eq!(m.cameras(&data).expect("CAMS").len(), 1);
        assert_eq!(m.ribbons(&data).expect("RIBB").len(), 1);
        assert_eq!(m.particles(&data).expect("PREM").len(), 1);
        assert_eq!(m.lights(&data).expect("LITE").len(), 1);
        assert_eq!(m.particles2(&data).expect("PRE2").len(), 1);
        assert_eq!(m.geoset_anims(&data).expect("GEOA").len(), 1);
        assert_eq!(m.collision_shapes(&data).expect("CLID").len(), 1);
        assert_eq!(m.pivots(&data).expect("PIVT").0.len(), 1);
        if version == 800 {
            let mats = m.materials(&data).expect("MTLS");
            assert_eq!(mats.len(), 1);
            assert_eq!(mats[0].checked_layers().expect("LAYS").len(), 1);
        } else {
            // v1800 MTLS is a distinct reader; the v800 one must refuse.
            assert!(m.materials(&data).is_err());
        }
        let geosets = m.geosets(&data).expect("GEOS");
        assert_eq!(geosets.len(), 1);
        if version == 800 {
            let mesh = m.mesh(&data, &geosets[0]).expect("v800 mesh");
            assert_eq!(mesh.vertices.count, 2);
            assert_eq!(mesh.triangles.triangle_count(), 1);
            assert_eq!(mesh.matrix_indices, [0]);
        }
        check(&data);
    }
}

#[test]
fn fuzz_seed_mutations_never_panic_and_keep_invariants() {
    let seeds = [seed(800), seed(1800)];
    let mut rng = Rng(0x4D44_4C58_0001_0002);
    for i in 0..3000 {
        let original = &seeds[rng.below(seeds.len())];
        let data = mutate(&mut rng, original);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&data)))
            .unwrap_or_else(|_| panic!("panic mutating seed at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_garbage_and_magic_grid_never_panic() {
    let mut rng = Rng(0x4D44_4C58_0003_0004);
    for i in 0..2000 {
        let len = rng.below(600);
        let mut data: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        if i % 2 == 0 && data.len() >= 4 {
            data[..4].copy_from_slice(b"MDLX");
        }
        check(&data);
    }
}

fn patch_after(data: &[u8], needle: &[u8], value: u32) -> Option<Vec<u8>> {
    let at = data.windows(needle.len()).position(|w| w == needle)?;
    let mut out = data.to_vec();
    out[at + needle.len()..at + needle.len() + 4].copy_from_slice(&value.to_le_bytes());
    Some(out)
}

#[test]
fn oversized_words_are_refused_before_slicing() {
    let data = seed(800);
    let m = Mdlx::parse(&data).unwrap();
    // A chunk claiming more than the file holds is a framing refusal.
    let bad_header = patch_after(&data, b"VERS", u32::MAX).expect("VERS present");
    assert!(Mdlx::parse(&bad_header).is_err());
    // A whole-file claim past the ceiling is refused by parse itself.
    let mut huge = data.clone();
    huge.resize(MAX_MODEL_BYTES + 1, 0);
    assert!(Mdlx::parse(&huge).is_err());
    // Bone record size past the payload refuses in the bone reader.
    let bone_at = data
        .windows(8)
        .position(|w| w == b"BONE\x00\x00\x00\x00" || &w[..4] == b"BONE")
        .expect("BONE chunk present");
    let mut bad_bone = data.clone();
    put(&mut bad_bone, bone_at + 8, u32::MAX);
    assert!(bad_bone.len() > bone_at + 12);
    let parsed = Mdlx::parse(&bad_bone).expect("chunk framing still tiles");
    assert!(parsed.bones(&bad_bone).is_err());
    assert_eq!(m.version, 800);
    // MATS node-index count past the geoset refuses in the mesh reader.
    let bad_mats = patch_after(&data, b"MATS", u32::MAX).expect("MATS present");
    if let Ok(parsed) = Mdlx::parse(&bad_mats)
        && let Ok(geosets) = parsed.geosets(&bad_mats)
    {
        for g in &geosets {
            assert!(parsed.mesh(&bad_mats, g).is_err());
        }
    }
    // A track key count past its record refuses in the track reader.
    let bad_track = patch_after(&data, b"KGTR", 1).expect("KGTR present");
    // (patch_after lands on the count word after the magic)
    if let Ok(parsed) = Mdlx::parse(&bad_track) {
        assert!(parsed.bones(&bad_track).is_err());
    }
}
