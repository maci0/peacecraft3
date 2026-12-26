use pcx_trig::{TriggerArity, wtg_v7};

fn arity() -> TriggerArity {
    let mut a = TriggerArity::new();
    a.insert(b"DoNothing", 0).unwrap();
    a
}

fn base() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(b"WTG!");
    v.extend_from_slice(&7u32.to_le_bytes());
    // one category
    v.extend_from_slice(&1u32.to_le_bytes());
    v.extend_from_slice(&5u32.to_le_bytes());
    v.extend_from_slice(b"C\0");
    v.extend_from_slice(&0u32.to_le_bytes()); // is_comment
    v.extend_from_slice(&1u32.to_le_bytes()); // is_expandable
    v.extend_from_slice(&0u32.to_le_bytes()); // parent
    // unknown root
    v.extend_from_slice(&1u32.to_le_bytes());
    // one variable
    v.extend_from_slice(&1u32.to_le_bytes());
    v.extend_from_slice(b"v\0");
    v.extend_from_slice(b"integer\0");
    v.extend_from_slice(&1u32.to_le_bytes()); // unknown
    v.extend_from_slice(&1u32.to_le_bytes()); // is_array
    v.extend_from_slice(&3u32.to_le_bytes()); // array_size
    v.extend_from_slice(&0u32.to_le_bytes()); // is_initialized
    v.extend_from_slice(b"\0"); // initial value
    // one trigger
    v.extend_from_slice(&1u32.to_le_bytes());
    v.extend_from_slice(b"T\0");
    v.extend_from_slice(b"\0"); // description
    v.extend_from_slice(&0u32.to_le_bytes()); // is_comment
    v.extend_from_slice(&0u32.to_le_bytes()); // id
    v.extend_from_slice(&1u32.to_le_bytes()); // enabled
    v.extend_from_slice(&0u32.to_le_bytes()); // custom
    v.extend_from_slice(&0u32.to_le_bytes()); // initially off
    v.extend_from_slice(&0u32.to_le_bytes()); // run on init
    v.extend_from_slice(&5u32.to_le_bytes()); // parent id
    v.extend_from_slice(&1u32.to_le_bytes()); // eca count
    // one ECA (action, top-level: no group)
    v.extend_from_slice(&2u32.to_le_bytes()); // kind action
    v.extend_from_slice(b"DoNothing\0");
    v.extend_from_slice(&1u32.to_le_bytes()); // enabled
    v.extend_from_slice(&0u32.to_le_bytes()); // child_branch
    v.extend_from_slice(&0u32.to_le_bytes()); // child count
    v
}

#[test]
fn parses_and_round_trips() {
    let b = base();
    let w = wtg_v7::WtgV7::parse(&b, &arity()).unwrap();
    assert_eq!(w.version(), 7);
    assert_eq!(w.categories().len(), 1);
    assert_eq!(w.variables()[0].array_size, 3);
    assert_eq!(w.triggers()[0].ecas.len(), 1);
    assert_eq!(w.canonical_bytes(), b);
}

/// 10,000 nested child ECAs must be refused by the depth cap, not
/// recurse until the stack overflows.
#[test]
fn deeply_nested_child_ecas_are_refused() {
    let mut a = arity();
    a.insert(b"Wrapper", 0).unwrap();
    // Build from base()'s prefix up to (not including) its lone ECA:
    // find the DoNothing ECA by its kind word position.
    let mut b = base();
    let pos = b.windows(9).position(|w| w == b"DoNothing").unwrap();
    b.truncate(pos - 4); // drop kind word + name + enabled + branch + count tail
    b.extend_from_slice(&2u32.to_le_bytes()); // kind action
    b.extend_from_slice(b"Wrapper\0");
    b.extend_from_slice(&1u32.to_le_bytes()); // enabled
    b.extend_from_slice(&0u32.to_le_bytes()); // child_branch
    b.extend_from_slice(&1u32.to_le_bytes()); // child count 1
    for _ in 0..10_000 {
        b.extend_from_slice(&2u32.to_le_bytes()); // kind action
        b.extend_from_slice(&1u32.to_le_bytes()); // group (child)
        b.extend_from_slice(b"Wrapper\0");
        b.extend_from_slice(&1u32.to_le_bytes()); // enabled
        b.extend_from_slice(&0u32.to_le_bytes()); // child_branch
        b.extend_from_slice(&1u32.to_le_bytes()); // child count 1
    }
    let got = wtg_v7::WtgV7::parse(&b, &a);
    assert!(
        matches!(got, Err(wtg_v7::Error::NestingTooDeep { .. })),
        "{got:?}"
    );
}

#[test]
fn rejects_bad_version() {
    let mut b = base();
    b[4..8].copy_from_slice(&4u32.to_le_bytes());
    assert!(matches!(
        wtg_v7::WtgV7::parse(&b, &arity()),
        Err(wtg_v7::Error::BadVersion { .. })
    ));
}

#[test]
fn preserves_child_eca() {
    let mut b = base();
    let n = b.len();
    b[n - 4..n].copy_from_slice(&1u32.to_le_bytes());
    // child: kind action, group 1, name DoNothing, enabled 1, no params, branch 0, 0 children
    b.extend_from_slice(&2u32.to_le_bytes()); // kind
    b.extend_from_slice(&1u32.to_le_bytes()); // group
    b.extend_from_slice(b"DoNothing\0");
    b.extend_from_slice(&1u32.to_le_bytes()); // enabled
    b.extend_from_slice(&0u32.to_le_bytes()); // branch
    b.extend_from_slice(&0u32.to_le_bytes()); // child count
    let w = wtg_v7::WtgV7::parse(&b, &arity()).unwrap();
    assert_eq!(w.triggers()[0].ecas[0].child_ecas.len(), 1);
    assert_eq!(w.triggers()[0].ecas[0].child_ecas[0].group, Some(1));
    assert_eq!(w.canonical_bytes(), b);
}

#[test]
fn oversized_counts_are_refused_without_allocating() {
    // Declared category count of u32::MAX on a 12-byte buffer.
    let mut cats = Vec::new();
    cats.extend_from_slice(b"WTG!");
    cats.extend_from_slice(&7u32.to_le_bytes());
    cats.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        wtg_v7::WtgV7::parse(&cats, &arity()),
        Err(wtg_v7::Error::Truncated {
            what: "categories",
            ..
        })
    ));

    // Declared child ECA count exceeding remaining bytes.
    let mut child = base();
    let n = child.len();
    child[n - 4..n].copy_from_slice(&100u32.to_le_bytes());
    assert!(matches!(
        wtg_v7::WtgV7::parse(&child, &arity()),
        Err(wtg_v7::Error::Truncated {
            what: "child ECAs",
            ..
        })
    ));

    // BadEcaKind reports the offset of the kind word itself.
    let mut bad_kind = base();
    let pos = bad_kind.windows(9).position(|w| w == b"DoNothing").unwrap() - 4;
    bad_kind[pos..pos + 4].copy_from_slice(&99u32.to_le_bytes());
    assert!(matches!(
        wtg_v7::WtgV7::parse(&bad_kind, &arity()),
        Err(wtg_v7::Error::BadEcaKind { got: 99, at }) if at == pos
    ));
}
