use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
};

struct Counting;
thread_local! { static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) }; }
fn count() {
    let _ = ALLOCATIONS.try_with(|n| {
        if let Some(value) = n.get() {
            n.set(Some(value.saturating_add(1)));
        }
    });
}
// SAFETY: layouts and valid allocator pointers pass unchanged to System;
// the const thread-local counter neither allocates nor unwinds.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn normalized_paths_allocate_once_and_keep_unicode_and_validation() {
    ALLOCATIONS.set(Some(0));
    for _ in 0..1000 {
        black_box(pcx_assets::AssetPath::new(black_box("Textures\\Ä\\SOME.BLP")).unwrap());
    }
    let allocations = ALLOCATIONS.replace(None).unwrap();
    eprintln!("asset-path allocations={allocations}");
    assert_eq!(allocations, 1000, "one owned normalized path per request");
    assert_eq!(
        pcx_assets::AssetPath::new("Textures\\Ä\\SOME.BLP")
            .unwrap()
            .as_str(),
        "textures/Ä/some.blp"
    );
}

#[test]
fn a_repeated_preload_of_a_retained_winner_does_not_reenter_its_source() {
    use pcx_assets::{
        ArchiveLayer, ContentSource, GameMode, LayerKind, Resolver, SourceContent, SourceError,
        SourceInfo,
    };
    use std::sync::{Arc, Mutex};

    struct CountingSource {
        info: SourceInfo,
        reads: Arc<Mutex<usize>>,
    }
    impl ContentSource for CountingSource {
        fn info(&self) -> &SourceInfo {
            &self.info
        }
        fn paths(&self) -> Result<Vec<String>, SourceError> {
            Ok(vec!["art/model.mdx".into()])
        }
        fn read(&self, _m: &str) -> Result<Option<SourceContent>, SourceError> {
            *self.reads.lock().unwrap() += 1;
            Ok(Some(SourceContent {
                bytes: b"selected".to_vec(),
                declared_length: 8,
                locator: "art/model.mdx".into(),
            }))
        }
        fn read_bounded(
            &self,
            member: &str,
            limit: u64,
        ) -> Result<Option<SourceContent>, SourceError> {
            if limit < 8 {
                return Err(SourceError::Limit {
                    requested: 8,
                    limit,
                });
            }
            self.read(member)
        }
    }

    let reads = Arc::new(Mutex::new(0usize));
    let mode: GameMode = "1.29b-tft-vanilla-vanilla".parse().unwrap();
    let reader = Resolver::new(
        mode,
        None,
        vec![ArchiveLayer {
            priority: 1,
            source: Box::new(CountingSource {
                info: SourceInfo {
                    id: "counting".into(),
                    kind: LayerKind::Mpq,
                    origin: "synthetic".into(),
                    version: None,
                },
                reads: Arc::clone(&reads),
            }),
        }],
    )
    .unwrap();
    assert_eq!(reader.preload_bounded("art/model.mdx", 8).unwrap(), 8);
    assert_eq!(reader.preload_bounded("art/model.mdx", 8).unwrap(), 8);
    assert_eq!(
        *reads.lock().unwrap(),
        1,
        "the second preload must serve the retained bytes, not re-extract"
    );
    assert!(reader.preload_bounded("art/model.mdx", 7).is_err());
}
