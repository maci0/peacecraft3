//! `DestroyBoolExpr`, `DestroyCondition`, and `DestroyFilter`: free a filter or
//! condition wrapper (`Warcraft III.exe` 1.29.2.9231 `0x48f310`, `0x48f330`,
//! `0x48f3d0`). Null is the declared native's no-op. A live wrapper becomes
//! `Entry::DeadBoolExpr`, so every later lookup refuses with `Identity`.
//! Destroying a dead wrapper refuses too. Handles are never reused.
//!
//! A wrapper that a stored registration still names is not freed. The arena keeps the
//! registration's handle. `TriggerRemoveCondition` and `TriggerClearConditions`
//! release trigger associations, allowing later wrapper destruction when no other
//! registration names it. Engine ownership of a retained wrapper is not verified, so
//! destruction refuses instead of guessing. Queued fired events keep the resolved
//! callback, not the handle, so they do not block destruction.
use super::super::{Entry, Error, Failure};
use super::ObjectHost;
use pcx_script::{HandleId, Value};

const NATIVE: &str = "DestroyBoolExpr";
const DESTROY_CONDITION: &str = "DestroyCondition";
const DESTROY_FILTER: &str = "DestroyFilter";

/// Whether a stored arena record names `id` as a boolean expression.
fn names(entry: &Entry, id: HandleId) -> bool {
    match entry {
        Entry::TriggerCondition(r) => r.condition == id,
        Entry::RegisteredPlayerUnitEvent(r) => r.filter == Some(id),
        Entry::RegisteredUnitInRange(r) => r.filter == Some(id),
        Entry::RegisteredRegionEvent(r) => r.filter == Some(id),
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum DestroyKind {
    Any,
    Condition,
    Filter,
}

impl ObjectHost {
    pub(super) fn destroy_boolexpr(&mut self, args: &[Value]) -> Result<Value, Error> {
        self.destroy_boolexpr_kind(NATIVE, DestroyKind::Any, args)
    }

    pub(super) fn destroy_condition(&mut self, args: &[Value]) -> Result<Value, Error> {
        self.destroy_boolexpr_kind(DESTROY_CONDITION, DestroyKind::Condition, args)
    }

    pub(super) fn destroy_filter(&mut self, args: &[Value]) -> Result<Value, Error> {
        self.destroy_boolexpr_kind(DESTROY_FILTER, DestroyKind::Filter, args)
    }

    fn destroy_boolexpr_kind(
        &mut self,
        native: &'static str,
        kind: DestroyKind,
        args: &[Value],
    ) -> Result<Value, Error> {
        let [value] = args else {
            return Err(self.inner.error(native, Failure::Arguments));
        };
        let id = match value {
            Value::Null => return Ok(Value::Null),
            Value::Handle(id) => *id,
            _ => return Err(self.inner.error(native, Failure::Arguments)),
        };
        match (kind, self.inner.entry(id)?) {
            (
                DestroyKind::Any,
                Entry::Filter { .. } | Entry::Condition { .. } | Entry::BoolExpr { .. },
            )
            | (DestroyKind::Condition, Entry::Condition { .. })
            | (DestroyKind::Filter, Entry::Filter { .. }) => {}
            (_, Entry::DeadBoolExpr) => return Err(self.inner.error(native, Failure::Identity)),
            _ => return Err(self.inner.error(native, Failure::WrongFamily)),
        }
        if self.inner.arena.iter().any(|entry| names(entry, id)) {
            return Err(self.inner.error(
                native,
                Failure::TriggerState(
                    "wrapper is named by a stored registration; destruction is unverified",
                ),
            ));
        }
        *self.inner.entry_mut(id)? = Entry::DeadBoolExpr;
        Ok(Value::Null)
    }
}

#[cfg(test)]
#[path = "boolexpr_destroy_tests.rs"]
mod tests;
