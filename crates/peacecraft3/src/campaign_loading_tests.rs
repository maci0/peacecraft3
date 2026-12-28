use super::*;
use crate::{
    campaign_startup::CampaignHostSupply,
    map_requests::{MapOutcome, MapRequests, RequestFailure},
};
use pcx_assets::{Addon, AssetMode, Behaviour, Build, GameMode, OverrideDirectory};
use std::path::PathBuf;

const TABLE: &str = "[LoadingScreens]\nNumScreens=2\n\
    00=0,WESTRING_A,0,UI\\Loading\\A.mdl\n01=0,WESTRING_B,3,UI\\Loading\\B.mdl\n";

const RULES: ProgressRules = ProgressRules {
    fast_step: 0.5,
    slow_step: 0.125,
    full: 2.0,
};

const MIN_DISPLAY: MinDisplay = MinDisplay {
    cap: 300.0,
    base: 3.0,
    per_char: 0.1,
};

const LOADED: Signals = Signals {
    admitted: true,
    prepared: true,
    published: true,
    ready: true,
    failed: false,
};

static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A selected source holding the given files, removed when dropped.
struct Source(PathBuf);

impl Source {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.scratch/loading-fixtures")
            .join(format!(
                "{}-{}-{name}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            let at = root.join(path.replace('\\', "/"));
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }
        Self(root)
    }

    fn resolver(&self) -> Arc<Resolver> {
        let mode = GameMode {
            build: Build::V1_29b,
            addon: Addon::Tft,
            assets: AssetMode::Vanilla,
            behaviour: Behaviour::Vanilla,
        };
        Arc::new(
            Resolver::new(
                mode,
                Some(OverrideDirectory::open(&self.0, "loading-test", None).unwrap()),
                Vec::new(),
            )
            .unwrap(),
        )
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A version 25 header whose loading fields are the arguments.
fn info(background: u32, custom: &str, text: &str, title: &str) -> MapInfo {
    let mut data = Vec::new();
    for word in [25u32, 11, 12] {
        data.extend(word.to_le_bytes());
    }
    for string in ["map", "author", "description", "recommended"] {
        data.extend(string.as_bytes());
        data.push(0);
    }
    for value in 0..8 {
        data.extend((value as f32).to_le_bytes());
    }
    for word in [1u32, 2, 3, 4, 32, 64, 7] {
        data.extend(word.to_le_bytes());
    }
    data.push(b'L');
    data.extend(background.to_le_bytes());
    for string in [custom, text, title, "sub"] {
        data.extend(string.as_bytes());
        data.push(0);
    }
    data.extend(0u32.to_le_bytes());
    data.extend([0u8; 4]);
    data.extend(2u32.to_le_bytes());
    for value in [1f32, 2., 3.] {
        data.extend(value.to_le_bytes());
    }
    data.extend(0u32.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    data.extend(b"sound\0");
    data.push(b'A');
    data.extend(0u32.to_le_bytes());
    for _ in 0..5 {
        data.extend(0u32.to_le_bytes());
    }
    data.extend(1u32.to_le_bytes());
    data.extend(42u32.to_le_bytes());
    data.extend(b"items\0");
    for word in [2u32, 1, 33, 0x4142_4344, 0] {
        data.extend(word.to_le_bytes());
    }
    MapInfo::from_bytes(data).unwrap()
}

fn request() -> LoadingRequest {
    let source = Source::new("request", &[(TABLE_PATH, TABLE)]);
    LoadingRequest::read(
        source.resolver(),
        None,
        &info(1, "", "words", "Title"),
        None,
        RULES,
        &MIN_DISPLAY,
        false,
    )
    .unwrap()
}

fn begun() -> CampaignLoading {
    let mut loading = CampaignLoading::default();
    loading.begin(request(), &MapRequests::default(), None, false);
    loading
}

#[test]
fn a_request_follows_the_header_through_the_selected_table() {
    let source = Source::new(
        "selects",
        &[
            (TABLE_PATH, TABLE),
            (
                SKIN_PATH,
                "[Default]\nLoadingMeleeBackground=UI\\Loading\\M.mdl\n",
            ),
        ],
    );
    let request = LoadingRequest::read(
        source.resolver(),
        None,
        &info(1, "", "words", "Title"),
        None,
        RULES,
        &MIN_DISPLAY,
        false,
    )
    .unwrap();
    let LoadingKind::Campaign { screen, text } = &request.kind else {
        panic!("a numbered header selects the campaign screen");
    };
    assert_eq!(screen.model, "UI\\Loading\\B.mdl");
    assert_eq!(screen.sequence, 3);
    assert_eq!(text.text, "words");
    assert_eq!(text.title, "Title");
    assert_eq!(text.subtitle, "sub");
    // No number and no custom path is the melee panel, with the map's slots.
    // One synthetic player record stands in for the map's authored roster.
    let mut melee = info(u32::MAX, "", "words", "Title");
    melee.players.push(pcx_map::info::Player {
        controller: 0,
        race: 1,
        start_point: 1,
        colour: 0,
        name: "Player 1".into(),
        start_x: 0.0,
        start_y: 0.0,
        ally_priorities: 0,
        ally_mask: 0,
    });
    let melee = LoadingRequest::read(
        source.resolver(),
        None,
        &melee,
        None,
        RULES,
        &MIN_DISPLAY,
        false,
    )
    .unwrap();
    let LoadingKind::Melee(panel) = &melee.kind else {
        panic!("a header with no number and no model is the melee panel");
    };
    assert_eq!(panel.map_name, "map");
    assert_eq!(panel.slots.len(), 1);
    assert!(melee.custom.is_none());
}

#[test]
fn a_missing_table_or_screen_refuses_with_its_name() {
    let empty = Source::new("empty", &[]);
    let error = LoadingRequest::read(
        empty.resolver(),
        None,
        &info(0, "", "", ""),
        None,
        RULES,
        &MIN_DISPLAY,
        false,
    )
    .err()
    .unwrap();
    assert!(error.contains(TABLE_PATH), "{error}");
    let source = Source::new("range", &[(TABLE_PATH, TABLE)]);
    let error = LoadingRequest::read(
        source.resolver(),
        None,
        &info(2, "", "", ""),
        None,
        RULES,
        &MIN_DISPLAY,
        false,
    )
    .err()
    .unwrap();
    assert!(error.contains("loading screen 2"), "{error}");
}

#[test]
fn stages_fill_the_bar_in_equal_shares_and_the_view_ends_the_load() {
    let mut loading = begun();
    assert_eq!(loading.phase(), Phase::Loading);
    assert!(loading.holds_simulation());
    assert_eq!(loading.fraction(), 0.0);
    loading.observe(Signals {
        admitted: true,
        ..Signals::default()
    });
    assert_eq!(loading.reached, 1);
    // A stage reached out of order waits for the ones before it.
    loading.observe(Signals {
        published: true,
        ..Signals::default()
    });
    assert_eq!(loading.reached, 1);
    loading.observe(LOADED);
    assert_eq!(loading.reached, STAGES);
    assert_eq!(loading.phase(), Phase::AwaitKey);
    assert_eq!(loading.fraction(), 1.0);
    assert!(loading.holds_simulation());
}

#[test]
fn only_a_loaded_screen_ends_on_a_press() {
    let mut loading = begun();
    assert!(!loading.press());
    assert_eq!(loading.phase(), Phase::Loading);
    loading.observe(LOADED);
    assert!(loading.press());
    assert_eq!(loading.phase(), Phase::Idle);
    assert!(!loading.holds_simulation());
    assert!(loading.request().is_none());
}

#[test]
fn a_failed_stage_drops_the_screen_without_starting() {
    let mut loading = begun();
    loading.observe(Signals {
        failed: true,
        ..Signals::default()
    });
    assert_eq!(loading.phase(), Phase::Idle);
}

#[test]
fn a_failure_already_on_display_at_the_launch_is_not_this_load() {
    let failure = |label: &str| MapOutcome {
        label: label.into(),
        identity: None,
        binding_revision: None,
        result: Err(RequestFailure::MissingBindings),
    };
    let mut requests = MapRequests {
        last_outcome: Some(failure("old")),
        ..MapRequests::default()
    };
    let mut loading = CampaignLoading::default();
    loading.begin(request(), &requests, None, false);
    assert!(!loading.fresh_outcome_failed(&requests));
    requests.last_outcome = Some(failure("new"));
    assert!(loading.fresh_outcome_failed(&requests));
}

#[test]
fn the_signals_wait_for_this_loads_revision_and_session() {
    let mut loading = begun();
    let requests = MapRequests::default();
    let supply = CampaignHostSupply::default();
    let startup = CampaignStartup::default();
    let ready = ViewState {
        ready: true,
        failed: false,
    };
    let none = signals(&loading, &requests, &supply, &startup, None, ready, false);
    assert_eq!(none, Signals::default());
    // A session that was already running at the launch is not this load's.
    let old = Arc::new(());
    loading.session = Some(Arc::downgrade(&old));
    let same = signals(
        &loading,
        &requests,
        &supply,
        &startup,
        Some(Arc::downgrade(&old)),
        ready,
        false,
    );
    assert!(!same.published && !same.ready);
}

fn fixture_requests(revision: u64) -> MapRequests {
    use crate::map_binding::{AssetReceipt, BindingLimits, BindingReceipts, OverlayLimits};
    use crate::map_requests::{BoundCatalog, BoundScript, MapBindings};
    use pcx_assets::{AssetPath, LayerKind, Provenance, SourceInfo};
    use pcx_play::map_admission::MapAdmissionBudget;
    use pcx_play::map_scripts_import::MapScriptBudget;
    use pcx_play::scripts::AssetIdentity;

    struct UnusedCatalog;
    impl pcx_sim::world::ObjectCatalog for UnusedCatalog {
        fn resolve(
            &self,
            _: pcx_objects::Fourcc,
        ) -> Result<pcx_sim::world::Definition, pcx_sim::world::ResolutionProblem> {
            Err(pcx_sim::world::ResolutionProblem::InvalidRawcode)
        }
    }

    let identity = AssetIdentity {
        edition: "roc".into(),
        version: "1.29.2".into(),
        source: "fixture-archive".into(),
    };
    let receipt = |member: &str, hash: u64| AssetReceipt {
        path: AssetPath::new(member).unwrap(),
        provenance: Provenance {
            source: SourceInfo {
                id: "fixture-archive".into(),
                kind: LayerKind::Mpq,
                origin: "fixture-archive".into(),
                version: Some("1.29.2".into()),
            },
            archive_priority: Some(0),
            locator: member.into(),
            byte_length: 1,
        },
        hash,
    };
    let budget = MapAdmissionBudget {
        scripts: MapScriptBudget {
            max_script_bytes: 1,
            max_wts_bytes: 1,
            max_archive_bytes: 1,
            max_archive_table_bytes: 1,
            max_raw_packed_bytes: 1,
            max_decoded_bytes: 1,
            max_prelude_bytes: 1,
            max_aggregate_input_bytes: 1,
        },
        terrain_bytes: 1,
        info_bytes: 1,
        pathing_bytes: 1,
        units_bytes: 1,
        aggregate_input_bytes: 1,
        required_fields: 1,
    };
    MapRequests {
        bindings: Some(MapBindings {
            map_identity: identity.clone(),
            map_label: "fixture".into(),
            receipts: Arc::new(BindingReceipts {
                map: receipt("maps/fixture.w3m", 1),
                common: receipt("scripts/common.j", 2),
                blizzard: receipt("scripts/blizzard.j", 3),
                catalog: Vec::new(),
                missing_catalog: Vec::new(),
                units: None,
                items: None,
            }),
            resolver: None,
            catalog_map_bytes: Arc::<[u8]>::from([]),
            revision,
            common: BoundScript {
                identity: identity.clone(),
                label: "common".into(),
                bytes: Vec::new(),
            },
            blizzard: BoundScript {
                identity: identity.clone(),
                label: "blizzard".into(),
                bytes: Vec::new(),
            },
            catalog_identity: identity.clone(),
            catalog_label: "fixture".into(),
            catalog_sources: Vec::new(),
            required_catalog_tables: Vec::new(),
            catalog: BoundCatalog(Arc::new(UnusedCatalog)),
            required_fields: Vec::new(),
            trigger_catalog: None,
            budget,
            max_map_file_bytes: 1,
            limits: BindingLimits {
                reader: pcx_objects::editor::EditorReadLimits {
                    max_listed_paths: 1,
                    max_asset_bytes: 1,
                    max_aggregate_input_bytes: 1,
                },
                overlay: OverlayLimits {
                    unit_bytes: 1,
                    item_bytes: 1,
                    aggregate_bytes: 1,
                },
                admission: budget,
                max_map_file_bytes: 1,
                max_resolver_input_bytes: 1,
            },
        }),
        last_outcome: Some(MapOutcome {
            label: "fixture".into(),
            identity: None,
            binding_revision: Some(revision),
            result: Ok(()),
        }),
        ..Default::default()
    }
}

#[test]
fn an_admitted_live_session_counts_as_published_for_its_bindings() {
    // A re-begun screen that snapshots its already-admitted session (the
    // continuation path) can never observe a post-begin replacement: the
    // session it waits for is already running for these bindings.
    const REVISION: u64 = 7;
    let requests = fixture_requests(REVISION);
    let supply = CampaignHostSupply {
        revision: REVISION,
        inputs: None,
    };
    let startup = CampaignStartup::default();
    let ready = ViewState {
        ready: true,
        failed: false,
    };
    let live = Arc::new(());
    let mut loading = CampaignLoading::default();
    loading.begin(request(), &requests, Some(Arc::downgrade(&live)), true);
    // Renewal alone still waits: the captured live witness is not a restart.
    let stalled = signals(
        &loading,
        &requests,
        &supply,
        &startup,
        Some(Arc::downgrade(&live)),
        ready,
        false,
    );
    assert!(!stalled.published && !stalled.ready);
    // The admitted live session for these bindings is already running.
    let current = signals(
        &loading,
        &requests,
        &supply,
        &startup,
        Some(Arc::downgrade(&live)),
        ready,
        true,
    );
    assert_eq!(current, LOADED);
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>();
    crate::map_requests::install(&mut app);
    crate::campaign_startup::install(&mut app);
    install(&mut app);
    app
}

#[test]
fn a_press_ends_the_loaded_screen_and_never_reaches_the_game() {
    let mut app = app();
    let mut loading = begun();
    loading.observe(LOADED);
    app.insert_resource(loading);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    app.update();
    assert_eq!(
        app.world().resource::<CampaignLoading>().phase(),
        Phase::Idle
    );
    assert!(
        !app.world()
            .resource::<ButtonInput<MouseButton>>()
            .just_pressed(MouseButton::Left),
        "the press that ends the screen is consumed"
    );
}

#[test]
fn dismissing_a_prelaunch_screen_records_the_admitted_bindings_revision() {
    let mut app = app();
    app.insert_resource(fixture_requests(7));
    // Pre-launch begin ran before the inbox delivered revision 7.
    let mut loading = begun();
    assert_eq!(loading.revision(), None);
    loading.observe(LOADED);
    app.insert_resource(loading);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    app.update();
    let loading = app.world().resource::<CampaignLoading>();
    assert_eq!(loading.phase(), Phase::Idle);
    assert_eq!(loading.revision(), Some(7));
}

#[test]
fn a_press_while_the_map_is_still_loading_is_consumed_and_ends_nothing() {
    let mut app = app();
    app.insert_resource(begun());
    for key in [KeyCode::KeyA, KeyCode::Escape] {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(key);
        app.update();
        assert_eq!(
            app.world().resource::<CampaignLoading>().phase(),
            Phase::Loading
        );
        assert!(
            !app.world()
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(key)
        );
    }
}

#[test]
fn a_map_without_a_camera_setup_still_ends_the_load_on_its_terrain() {
    let context = Arc::new(());
    // Terrain published for the running session: ready, whatever the camera does.
    let ok = view_state(true, false, Some(&context), Some(&context));
    assert_eq!(
        ok,
        ViewState {
            ready: true,
            failed: false
        }
    );
    let mut loading = begun();
    loading.observe(Signals {
        admitted: true,
        prepared: true,
        published: true,
        ready: ok.ready,
        failed: ok.failed,
    });
    assert_eq!(loading.phase(), Phase::AwaitKey);
}

#[test]
fn a_refused_terrain_for_this_load_ends_the_screen_but_the_mounted_one_does_not() {
    let (mounted, current) = (Arc::new(()), Arc::new(()));
    // An error beside another context's ground: this load's terrain was refused.
    assert!(view_state(false, true, Some(&mounted), Some(&current)).failed);
    // An error left over from a replacement that this ground already supersedes.
    assert!(!view_state(true, true, Some(&current), Some(&current)).failed);
    assert!(!view_state(false, false, Some(&mounted), Some(&current)).failed);
    // No ground yet and an error is a refusal as well.
    assert!(view_state(false, true, None, Some(&current)).failed);
}
