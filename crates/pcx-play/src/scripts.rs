//! Compile an explicitly identified map's actual script sources, without I/O.
//! The caller reads local archives; no source bytes enter a trace.
use pcx_script::{Host, NullHost, OwnedVm, Prelude, Program, Value, Vm};
use pcx_trig::wts::Table;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetIdentity {
    pub edition: String,
    pub version: String,
    /// Archive/install identity supplied by the importer, never guessed from a path.
    pub source: String,
}
#[derive(Clone, Copy)]
pub struct ScriptAsset<'a> {
    /// Archive + member identity, retained in diagnostics and trace provenance.
    pub label: &'a str,
    pub bytes: &'a [u8],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDigest {
    pub label: String,
    /// FNV-1a is a reproducibility checksum, not authentication.
    pub hash: u64,
}

pub struct MapScripts {
    pub identity: AssetIdentity,
    pub digests: Vec<SourceDigest>,
    source_fingerprint: [u8; 32],
    program: Arc<Program>,
    sources: BTreeMap<String, String>,
    map_label: String,
    wts: Option<Table>,
    wts_label: Option<String>,
}
impl MapScripts {
    /// Load precisely one install's preludes and one map. No edition unions.
    pub fn compile(
        identity: AssetIdentity,
        common: ScriptAsset<'_>,
        blizzard: ScriptAsset<'_>,
        map: ScriptAsset<'_>,
        wts: Option<ScriptAsset<'_>>,
    ) -> Result<Self, String> {
        if identity.edition.is_empty() || identity.version.is_empty() || identity.source.is_empty()
        {
            return Err("edition, version and asset source must be explicit".into());
        }
        for prelude in [common, blizzard] {
            if prelude.label == "the map script" {
                return Err(format!(
                    "{}: prelude label aliases the VM main source identity",
                    prelude.label
                ));
            }
        }
        use sha2::Digest;
        let mut fingerprint = sha2::Sha256::new();
        fingerprint.update(b"PC3SCRIPT\0\x01");
        let mut sources = BTreeMap::new();
        let mut digests = Vec::new();
        let mut trees = Vec::new();
        for asset in [common, blizzard, map] {
            fingerprint.update(
                u64::try_from(asset.bytes.len())
                    .map_err(|_| "script source length overflow")?
                    .to_le_bytes(),
            );
            fingerprint.update(asset.bytes);
            if asset.bytes.is_empty() {
                return Err(format!("{}: script asset is empty", asset.label));
            }
            if asset.label.is_empty() || sources.contains_key(asset.label) {
                return Err(format!(
                    "missing or duplicate script source {:?}",
                    asset.label
                ));
            }
            let source = std::str::from_utf8(asset.bytes).map_err(|e| {
                format!(
                    "{}: script is not UTF-8 at byte {}",
                    asset.label,
                    e.valid_up_to()
                )
            })?;
            let tree = pcx_script::parse(source)
                .map_err(|e| format!("{}:{}", asset.label, e.render(source)))?;
            sources.insert(asset.label.to_string(), source.to_string());
            digests.push(SourceDigest {
                label: asset.label.into(),
                hash: pcx_script::fnv1a64(asset.bytes),
            });
            trees.push(tree);
        }
        let program = pcx_script::resolve_with_diagnostics(
            &trees[2],
            &[
                Prelude::new(common.label, &trees[0]),
                Prelude::new(blizzard.label, &trees[1]),
            ],
        )
        .map_err(|diagnostic| {
            let label = diagnostic.source_label.as_deref().unwrap_or(map.label);
            match sources.get(label) {
                Some(source) => format!("{label}:{}", diagnostic.error.render(source)),
                None => format!("{label}:{}", diagnostic.error),
            }
        })?;
        fingerprint.update([u8::from(wts.is_some())]);
        let wts_label = wts.map(|w| w.label.to_string());
        let wts = wts
            .map(|asset| {
                fingerprint.update(
                    u64::try_from(asset.bytes.len())
                        .map_err(|_| "WTS source length overflow")?
                        .to_le_bytes(),
                );
                fingerprint.update(asset.bytes);
                if asset.label.is_empty() || sources.contains_key(asset.label) {
                    return Err(format!("missing or duplicate WTS source {:?}", asset.label));
                }
                let table =
                    Table::parse(asset.bytes).map_err(|e| format!("{}: {e}", asset.label))?;
                if !table.ids_are_unique() {
                    return Err(format!("{}: duplicate WTS ids", asset.label));
                }
                digests.push(SourceDigest {
                    label: asset.label.into(),
                    hash: pcx_script::fnv1a64(asset.bytes),
                });
                Ok(table)
            })
            .transpose()?;
        Ok(Self {
            identity,
            digests,
            source_fingerprint: fingerprint.finalize().into(),
            program: Arc::new(program),
            sources,
            map_label: map.label.into(),
            wts,
            wts_label,
        })
    }
    /// Ordered source content and optional raw WTS, independent of diagnostic locations.
    /// Other map assets and selected native policies belong to the whole-root source manifest.
    pub fn source_fingerprint(&self) -> [u8; 32] {
        self.source_fingerprint
    }
    pub fn program(&self) -> &Program {
        &self.program
    }
    /// Exact retained source selected by a resolved declaration's source label.
    pub fn source(&self, label: &str) -> Option<&str> {
        self.sources.get(label).map(String::as_str)
    }
    /// Resolve presentation strings through the same retained map table as JASS.
    pub fn table_string(&self, id: u32) -> Result<Option<String>, String> {
        resolve_table_string(self.wts.as_ref(), self.wts_label.as_deref(), id)
    }
    pub(crate) fn native_table_string(&self, id: u32) -> Result<Option<String>, String> {
        resolve_native_table_string(self.wts.as_ref(), self.wts_label.as_deref(), id)
    }
    /// Share this exact compiled program with a session-owned Host.
    pub fn shared_program(&self) -> Arc<Program> {
        Arc::clone(&self.program)
    }
    pub fn vm<H: Host>(&self, host: H) -> Vm<'_, LocalizedHost<'_, H>> {
        Vm::new(
            &self.program,
            LocalizedHost {
                inner: host,
                table: self.wts.as_ref(),
                label: self.wts_label.as_deref(),
            },
        )
    }
    /// Retain this map's program, localization and diagnostic sources across calls.
    pub fn owned_vm<H: Host>(self: Arc<Self>, host: H) -> OwnedVm<OwnedLocalizedHost<H>> {
        OwnedVm::new_owned(
            Arc::clone(&self.program),
            OwnedLocalizedHost {
                inner: host,
                context: self,
            },
        )
    }
    pub fn diagnostic<H: Host>(&self, vm: &Vm<'_, H>, error: &pcx_script::Error) -> String {
        self.render_diagnostic(vm.error_source(), error)
    }
    pub(crate) fn render_diagnostic(
        &self,
        source: Option<&str>,
        error: &pcx_script::Error,
    ) -> String {
        let label = match source {
            Some("the map script") | None => &self.map_label,
            Some(label) => label,
        };
        match self.sources.get(label) {
            Some(source) => format!("{label}:{}", error.render(source)),
            None => format!("{label}:{error}"),
        }
    }
    /// A useful fail-closed probe: load globals, config, then main with no game host.
    /// This returns the first genuine unsupported native, never synthetic success.
    pub fn probe(&self) -> Result<(), String> {
        let mut vm = self.vm(NullHost);
        for function in ["config", "main"] {
            vm.call(function, &[])
                .map_err(|e| self.diagnostic(&vm, &e))?;
        }
        Ok(())
    }
}

pub struct LocalizedHost<'a, H> {
    pub inner: H,
    table: Option<&'a Table>,
    label: Option<&'a str>,
}
impl<'a, H> LocalizedHost<'a, H> {
    pub(crate) fn new(inner: H, table: Option<&'a Table>, label: Option<&'a str>) -> Self {
        Self {
            inner,
            table,
            label,
        }
    }
}
/// A localized host retaining precisely the compiled map context its VM uses.
pub struct OwnedLocalizedHost<H> {
    pub inner: H,
    context: Arc<MapScripts>,
}
impl<H> OwnedLocalizedHost<H> {
    pub fn context(&self) -> &Arc<MapScripts> {
        &self.context
    }

    /// Render the VM's error using its retained source label and source text.
    pub fn diagnostic(&self, source: Option<&str>, error: &pcx_script::Error) -> String {
        self.context.render_diagnostic(source, error)
    }
}
/// String-table access for [`LocalizedHost`] and [`OwnedLocalizedHost`]: the
/// borrowed host reads through references, the owned host through its retained
/// `MapScripts`. The remaining `Host` methods forward to `inner` unchanged.
trait StringTableHost: Host {
    fn inner_mut(&mut self) -> &mut dyn Host;
    fn inner_ref(&self) -> &dyn Host;
    fn native_string(&self, id: u32) -> Result<Option<String>, String>;
    fn table_string_resolved(&self, id: u32) -> Result<Option<String>, String>;
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Value, String>;
}

impl<H: Host> StringTableHost for LocalizedHost<'_, H> {
    fn inner_mut(&mut self) -> &mut dyn Host {
        &mut self.inner
    }
    fn inner_ref(&self) -> &dyn Host {
        &self.inner
    }
    fn native_string(&self, id: u32) -> Result<Option<String>, String> {
        resolve_native_table_string(self.table, self.label, id)
    }
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let (table, label) = (self.table, self.label);
        let lookup = |id| resolve_native_table_string(table, label, id);
        self.inner.native_with_strings(name, args, &lookup)
    }
    fn table_string_resolved(&self, id: u32) -> Result<Option<String>, String> {
        resolve_table_string(self.table, self.label, id)
    }
}

impl<H: Host> StringTableHost for OwnedLocalizedHost<H> {
    fn inner_mut(&mut self) -> &mut dyn Host {
        &mut self.inner
    }
    fn inner_ref(&self) -> &dyn Host {
        &self.inner
    }
    fn native_string(&self, id: u32) -> Result<Option<String>, String> {
        self.context.native_table_string(id)
    }
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let context = &self.context;
        let lookup = |id| context.native_table_string(id);
        self.inner.native_with_strings(name, args, &lookup)
    }
    fn table_string_resolved(&self, id: u32) -> Result<Option<String>, String> {
        resolve_table_string(
            self.context.wts.as_ref(),
            self.context.wts_label.as_deref(),
            id,
        )
    }
}

macro_rules! host_forward {
    ($ty:ty) => {
        impl<H: Host> Host for $ty {
            fn begin_script_call(
                &mut self,
                name: &str,
                args: &[Value],
            ) -> Result<Option<pcx_script::ScriptCall>, String> {
                self.inner_mut().begin_script_call(name, args)
            }
            fn begin_initialized_script_call(
                &mut self,
                name: &str,
                args: &[Value],
                owner: pcx_script::eval::InitializedVmCall<'_>,
            ) -> Result<Option<pcx_script::ScriptCall>, String> {
                self.inner_mut()
                    .begin_initialized_script_call(name, args, owner)
            }
            fn continue_script_call(
                &mut self,
                value: Value,
            ) -> Result<pcx_script::ScriptCall, String> {
                self.inner_mut().continue_script_call(value)
            }
            fn abort_script_calls(&mut self) {
                self.inner_mut().abort_script_calls()
            }
            fn real_ops(&self) -> Option<&dyn pcx_script::RealOps> {
                self.inner_ref().real_ops()
            }
            fn script_entry_error(&self) -> Option<String> {
                self.inner_ref().script_entry_error()
            }
            fn retain_script_failure(&mut self, diagnostic: &str) {
                self.inner_mut().retain_script_failure(diagnostic)
            }
            fn checkpoint(&mut self, name: &str, args: &[Value]) -> Result<bool, String> {
                self.inner_mut().checkpoint(name, args)
            }
            fn suspend(&mut self, name: &str, args: &[Value]) -> bool {
                self.inner_mut().suspend(name, args)
            }
            fn park_thread(&mut self) -> Result<u64, String> {
                self.inner_mut().park_thread()
            }
            fn resume_thread(&mut self, ticket: u64) -> Result<(), String> {
                self.inner_mut().resume_thread(ticket)
            }
            fn leave_thread(&mut self) -> Result<(), String> {
                self.inner_mut().leave_thread()
            }
            fn after_script_spawn(&mut self) -> Result<Option<pcx_script::ScriptCall>, String> {
                self.inner_mut().after_script_spawn()
            }
            fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
                self.call_native(name, args)
            }
            fn string_hash(&self, bytes: &[u8]) -> Result<i32, String> {
                self.inner_ref().string_hash(bytes)
            }
            fn string_case(
                &self,
                bytes: &[u8],
                upper: bool,
            ) -> Result<pcx_script::ScriptString, String> {
                self.inner_ref().string_case(bytes, upper)
            }
            fn substring(
                &self,
                bytes: &[u8],
                start: i32,
                end: i32,
            ) -> Result<Option<pcx_script::ScriptString>, String> {
                self.inner_ref().substring(bytes, start, end)
            }
            fn native_table_string(&self, id: u32) -> Result<Option<String>, String> {
                self.native_string(id)
            }
            fn resolve_table_string(&self, id: u32) -> Result<Option<String>, String> {
                self.table_string_resolved(id)
            }
            fn code_tag(&self, tag: &str) -> Option<String> {
                self.inner_ref().code_tag(tag)
            }
        }
    };
}

host_forward!(LocalizedHost<'_, H>);
host_forward!(OwnedLocalizedHost<H>);

fn resolve_native_table_string(
    table: Option<&Table>,
    label: Option<&str>,
    id: u32,
) -> Result<Option<String>, String> {
    let table = table.ok_or("war3map.wts source was not supplied for this map")?;
    resolve_table_string(Some(table), label, id)
}

fn resolve_table_string(
    table: Option<&Table>,
    label: Option<&str>,
    id: u32,
) -> Result<Option<String>, String> {
    let Some(table) = table else {
        return Ok(None);
    };
    let Some(body) = table.body(id) else {
        return Ok(None);
    };
    std::str::from_utf8(body)
        .map(|s| Some(s.to_string()))
        .map_err(|e| {
            format!(
                "{}: WTS entry {id} is not UTF-8 at body byte {}",
                label.unwrap_or("war3map.wts"),
                e.valid_up_to()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> AssetIdentity {
        AssetIdentity {
            edition: "synthetic".into(),
            version: "fixture-1".into(),
            source: "in-memory".into(),
        }
    }
    fn load(
        common: &[u8],
        blizzard: &[u8],
        map: &[u8],
        wts: Option<&[u8]>,
    ) -> Result<MapScripts, String> {
        let common = if common.is_empty() {
            b"native FixtureUnsupported takes nothing returns nothing\n".as_slice()
        } else {
            common
        };
        let blizzard = if blizzard.is_empty() {
            b"function FixtureBJ takes nothing returns nothing\nendfunction\n".as_slice()
        } else {
            blizzard
        };
        let map = if map.is_empty() {
            b"function main takes nothing returns nothing\nendfunction\n".as_slice()
        } else {
            map
        };
        MapScripts::compile(
            identity(),
            ScriptAsset {
                label: "common.j",
                bytes: common,
            },
            ScriptAsset {
                label: "Blizzard.j",
                bytes: blizzard,
            },
            ScriptAsset {
                label: "map/war3map.j",
                bytes: map,
            },
            wts.map(|bytes| ScriptAsset {
                label: "map/war3map.wts",
                bytes,
            }),
        )
    }
    #[test]
    fn source_lookup_keeps_exact_labels_and_text() {
        let common = b"native Capture takes string text returns nothing\n";
        let blizzard = b"function Helper takes nothing returns nothing\nendfunction\n";
        let map = b"function main takes nothing returns nothing\nendfunction\n";
        let scripts = load(common, blizzard, map, None).unwrap();
        assert_eq!(scripts.source("common.j"), std::str::from_utf8(common).ok());
        assert_eq!(
            scripts.source("Blizzard.j"),
            std::str::from_utf8(blizzard).ok()
        );
        assert_eq!(
            scripts.source("map/war3map.j"),
            std::str::from_utf8(map).ok()
        );
        assert_eq!(scripts.source("blizzard.j"), None);
        assert_eq!(scripts.source("the map script"), None);
    }

    #[test]
    fn both_localized_hosts_forward_a_park_without_executing_the_native() {
        struct Park;
        impl Host for Park {
            fn suspend(&mut self, name: &str, args: &[Value]) -> bool {
                assert_eq!(name, "Park");
                assert!(args.is_empty());
                true
            }
            fn native(&mut self, _: &str, _: &[Value]) -> Result<Value, String> {
                Err("a parked native must not run".into())
            }
        }
        let scripts = Arc::new(
            load(
                b"native Park takes nothing returns integer\n",
                b"function Inner takes nothing returns integer\nreturn Park()+1\nendfunction\n",
                b"function main takes nothing returns integer\nreturn Inner()+2\nendfunction\n",
                None,
            )
            .unwrap(),
        );
        let mut borrowed = scripts.vm(Park);
        assert_eq!(
            borrowed.invoke("main", &[]).unwrap(),
            pcx_script::Exec::Suspended
        );
        assert_eq!(
            borrowed.resume(Value::Int(4)).unwrap(),
            pcx_script::Exec::Finished(Value::Int(7))
        );
        let mut owned = Arc::clone(&scripts).owned_vm(Park);
        assert_eq!(
            owned.invoke("main", &[]).unwrap(),
            pcx_script::Exec::Suspended
        );
        assert_eq!(
            owned.resume(Value::Int(4)).unwrap(),
            pcx_script::Exec::Finished(Value::Int(7))
        );
        assert!(Arc::ptr_eq(owned.host().context(), &scripts));
    }

    #[test]
    fn both_localized_hosts_forward_initialized_owner_only_after_nested_globals() {
        #[derive(Default)]
        struct Owner(Vec<bool>);
        impl Host for Owner {
            fn native(&mut self, name: &str, _: &[Value]) -> Result<Value, String> {
                Err(name.into())
            }
            fn begin_script_call(
                &mut self,
                _: &str,
                _: &[Value],
            ) -> Result<Option<pcx_script::ScriptCall>, String> {
                self.0.push(false);
                Ok(Some(pcx_script::ScriptCall::Return(Value::Int(1))))
            }
            fn begin_initialized_script_call(
                &mut self,
                _: &str,
                _: &[Value],
                _: pcx_script::eval::InitializedVmCall<'_>,
            ) -> Result<Option<pcx_script::ScriptCall>, String> {
                self.0.push(true);
                Ok(Some(pcx_script::ScriptCall::Return(Value::Int(2))))
            }
        }
        let scripts = Arc::new(
            load(
                b"native Marker takes nothing returns integer\n",
                b"function nested takes nothing returns integer\nreturn Marker()\nendfunction\n",
                b"globals\ninteger first=nested()\nendglobals\n",
                None,
            )
            .unwrap(),
        );
        let mut borrowed = scripts.vm(Owner::default());
        borrowed.init_globals().unwrap();
        assert_eq!(borrowed.global("first"), Value::Int(1));
        assert_eq!(borrowed.call("nested", &[]).unwrap(), Value::Int(2));
        assert_eq!(borrowed.host().inner.0, [false, true]);
        let mut owned = Arc::clone(&scripts).owned_vm(Owner::default());
        owned.init_globals().unwrap();
        assert_eq!(owned.global("first"), Value::Int(1));
        assert_eq!(owned.call("nested", &[]).unwrap(), Value::Int(2));
        assert_eq!(owned.host().inner.0, [false, true]);
    }

    #[test]
    fn supplied_prelude_keeps_raw_native_arguments_and_retained_table_bytes() {
        let scripts = load(b"native Capture takes string text returns nothing\n", b"function Message takes nothing returns nothing\ncall Capture(\"TRIGSTR_5\")\nendfunction\n", b"function config takes nothing returns nothing\nendfunction\nfunction main takes nothing returns nothing\ncall Message()\nendfunction\n", Some(b"STRING 5\r\n{\r\n|cffff0000Authored|r|nText\r\n}\r\n")).unwrap();
        struct Capture(Vec<pcx_script::ScriptString>);
        impl Host for Capture {
            fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
                match (name, args) {
                    ("Capture", [Value::Str(text)]) => {
                        self.0.push(text.clone());
                        Ok(Value::Null)
                    }
                    _ => Err(name.into()),
                }
            }
        }
        let mut vm = scripts.vm(Capture(Vec::new()));
        vm.call("config", &[]).unwrap();
        vm.call("main", &[]).unwrap();
        assert_eq!(vm.host().inner.0, ["TRIGSTR_5"]);
        assert_eq!(
            scripts.table_string(5).unwrap().as_deref(),
            Some("|cffff0000Authored|r|nText")
        );
        assert_eq!(scripts.digests.len(), 4);
    }
    #[test]
    fn unsupported_native_reports_its_actual_prelude_source_and_line() {
        let scripts = load(b"native Missing takes nothing returns nothing\n", b"function BJ takes nothing returns nothing\ncall Missing()\nendfunction\n", b"function config takes nothing returns nothing\nendfunction\nfunction main takes nothing returns nothing\ncall BJ()\nendfunction\n", None).unwrap();
        let error = scripts.probe().unwrap_err();
        assert!(error.contains("Blizzard.j:2:"), "{error}");
        assert!(error.contains("Missing"));
    }
    #[test]
    fn only_used_wts_entry_needs_utf8_and_missing_is_distinct() {
        let scripts = load(
            b"native StringLength takes string s returns integer\n",
            b"",
            b"function main takes nothing returns integer\nreturn StringLength(\"TRIGSTR_8\")\nendfunction\n",
            Some(b"STRING 8\r\n{\r\n\xff\r\n}\r\n"),
        )
        .unwrap();
        let mut vm = scripts.vm(NullHost);
        let error = vm.call("main", &[]).unwrap_err();
        let error = scripts.diagnostic(&vm, &error);
        assert!(error.contains("entry 8 is not UTF-8"), "{error}");
        assert!(error.contains("map/war3map.j:2:"), "{error}");
        assert!(
            load(
                b"",
                b"",
                b"",
                Some(b"STRING 1\r\n{\r\na\r\n}\r\nSTRING 1\r\n{\r\nb\r\n}\r\n")
            )
            .err()
            .unwrap()
            .contains("duplicate WTS")
        );
    }
}

#[cfg(test)]
mod native_table_state_tests {
    use super::*;
    #[test]
    fn native_string_table_source_absence_is_distinct_from_missing_entry() {
        assert!(
            resolve_native_table_string(None, None, 7)
                .unwrap_err()
                .contains("source was not supplied")
        );
        let table = Table::parse(b"STRING 8\r\n{\r\ntext\r\n}\r\n").unwrap();
        assert_eq!(
            resolve_native_table_string(Some(&table), Some("fixture.wts"), 7).unwrap(),
            None
        );
        assert_eq!(
            resolve_native_table_string(Some(&table), Some("fixture.wts"), 8).unwrap(),
            Some("text".into())
        );
    }
}

#[cfg(test)]
mod local_original_tests {
    use super::*;
    /// Extracted files remain local. All paths and edition/version evidence are
    /// supplied explicitly; absence fails instead of silently skipping coverage.
    #[test]
    #[ignore = "requires local original script paths and measured asset identity via PEACECRAFT3_SCRIPT_* environment variables"]
    fn original_sources_compile_and_probe_fails_closed_at_first_unsupported_native() {
        let env = |name: &str| {
            std::env::var(format!("PEACECRAFT3_SCRIPT_{name}"))
                .unwrap_or_else(|_| panic!("set PEACECRAFT3_SCRIPT_{name} explicitly"))
        };
        let identity = AssetIdentity {
            edition: env("EDITION"),
            version: env("VERSION"),
            source: env("SOURCE"),
        };
        let paths = [env("COMMON"), env("BLIZZARD"), env("MAP")];
        let bytes: Vec<_> = paths
            .iter()
            .map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
            .collect();
        let asset = |i: usize| ScriptAsset {
            label: &paths[i],
            bytes: &bytes[i],
        };
        let scripts = MapScripts::compile(identity, asset(0), asset(1), asset(2), None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            !scripts.program().natives().is_empty(),
            "original common.j must declare natives"
        );
        let error = scripts
            .probe()
            .expect_err("a host-free original map may not pretend to run game natives");
        assert!(
            error.contains("native `") && error.contains("not implemented"),
            "{error}"
        );
        println!("actual original-source execution boundary: {error}");
    }
}

#[cfg(test)]
mod checkpoint_source_tests {
    use super::*;

    fn compile(moved: bool, common: &[u8], library: &[u8], wts: Option<&[u8]>) -> MapScripts {
        let labels = if moved {
            ["new/common", "new/library", "new/map", "new/table"]
        } else {
            ["old/common", "old/library", "old/map", "old/table"]
        };
        MapScripts::compile(
            AssetIdentity {
                edition: "synthetic".into(),
                version: "fixture".into(),
                source: if moved {
                    "new diagnostic location".into()
                } else {
                    "old diagnostic location".into()
                },
            },
            ScriptAsset {
                label: labels[0],
                bytes: common,
            },
            ScriptAsset {
                label: labels[1],
                bytes: library,
            },
            ScriptAsset {
                label: labels[2],
                bytes: b"function main takes nothing returns nothing\nendfunction\n",
            },
            wts.map(|bytes| ScriptAsset {
                label: labels[3],
                bytes,
            }),
        )
        .unwrap()
    }

    #[test]
    fn checkpoint_source_fingerprint_binds_ordered_content_and_raw_wts_not_diagnostic_locations() {
        let common = b"// synthetic common\n";
        let library = b"// synthetic library\n";
        let wts = b"STRING 7\r\n{\r\nunused raw body\r\n}\r\n";
        let original = compile(false, common, library, Some(wts));
        let moved = compile(true, common, library, Some(wts));
        assert_eq!(original.source_fingerprint(), moved.source_fingerprint());
        assert_ne!(original.identity.source, moved.identity.source);
        assert_ne!(original.digests[0].label, moved.digests[0].label);
        assert_ne!(
            original.source_fingerprint(),
            compile(false, library, common, Some(wts)).source_fingerprint()
        );
        assert_ne!(
            original.source_fingerprint(),
            compile(false, common, library, None).source_fingerprint()
        );
        let raw = b"STRING 7\r\n{\r\n\xff\r\n}\r\n";
        let raw = compile(false, common, library, Some(raw));
        assert_ne!(raw.source_fingerprint(), original.source_fingerprint());
        assert!(
            raw.table_string(7).is_err(),
            "unused raw WTS bytes are still fingerprinted"
        );
    }
}
