//! Script special effects attached to executed units. The renderer resolves and
//! draws the model; this host owns identity, target and lifetime.
use super::{Entry, Error, Failure, ObjectHost, below};
use pcx_script::{HandleId, Value};

const ADD: &str = "AddSpecialEffectTarget";
const DESTROY: &str = "DestroyEffect";
const ADD_AT: &str = "AddSpecialEffectLoc";
const ADD_XY: &str = "AddSpecialEffect";

/// One live effect as executed: authored model string and attach point, verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitEffect<'a> {
    pub model: &'a str,
    pub unit: HandleId,
    pub attach_point: &'a str,
}

impl ObjectHost {
    /// Requires the unit catalog; the natives must share its declaration source.
    /// `AddSpecialEffect` and `AddSpecialEffectLoc` are admitted when declared;
    /// `AddSpecialEffectLoc` also needs the location arena.
    pub fn with_unit_effects(mut self) -> Result<Self, Error> {
        let source = self
            .units
            .as_ref()
            .and(self.inner.program.natives().get("CreateUnit"))
            .map(|n| n.source.clone())
            .ok_or_else(|| {
                self.inner
                    .error(ADD, Failure::UnitState("unit catalog required"))
            })?;
        if self.effects || !below(&self.inner.program, "effect", "agent") {
            return Err(self.inner.error(ADD, Failure::Signature));
        }
        for (name, args, result) in [
            (ADD, &["string", "widget", "string"][..], "effect"),
            (DESTROY, &["effect"][..], "nothing"),
        ] {
            Self::contract(&self.inner, name, args, result, false, Some("effect"))?;
            if self.inner.program.natives().get(name).map(|n| &n.source) != Some(&source) {
                return Err(self.inner.error(name, Failure::Source));
            }
        }
        if let Some(native) = self.inner.program.natives().get(ADD_XY) {
            Self::contract(
                &self.inner,
                ADD_XY,
                &["string", "real", "real"],
                "effect",
                false,
                Some("effect"),
            )?;
            if native.source != source {
                return Err(self.inner.error(ADD_XY, Failure::Source));
            }
        }
        if let Some(native) = self.inner.program.natives().get(ADD_AT) {
            Self::contract(
                &self.inner,
                ADD_AT,
                &["string", "location"],
                "effect",
                false,
                Some("effect"),
            )?;
            if native.source != source {
                return Err(self.inner.error(ADD_AT, Failure::Source));
            }
            if !self.locations {
                return Err(self
                    .inner
                    .error(ADD_AT, Failure::UnitState("location arena required")));
            }
        }
        self.effects = true;
        Ok(self)
    }

    /// Live point effects: authored model string and the location point copied at creation.
    pub fn point_effects(&self) -> impl Iterator<Item = (HandleId, &str, [f32; 2])> {
        self.inner
            .arena
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| match entry {
                Entry::PointEffect {
                    model,
                    point,
                    live: true,
                } => Some((
                    self.inner.id(i, ADD_AT).expect("allocated identity"),
                    model.as_str(),
                    *point,
                )),
                _ => None,
            })
    }

    /// Live effects at the current game time. An effect with `expires_at` is over once the
    /// clock reaches it, so its state is derived from the clock rather than stored.
    pub fn unit_effects(&self) -> impl Iterator<Item = (HandleId, UnitEffect<'_>)> {
        let now = self.timer_game_time();
        self.inner
            .arena
            .iter()
            .enumerate()
            .filter_map(move |(i, entry)| match entry {
                Entry::Effect {
                    model,
                    unit,
                    attach_point,
                    live: true,
                    expires_at,
                } if !expires_at.zip(now).is_some_and(|(end, now)| now >= end) => Some((
                    self.inner.id(i, ADD).expect("allocated identity"),
                    UnitEffect {
                        model,
                        unit: *unit,
                        attach_point,
                    },
                )),
                _ => None,
            })
    }

    /// Any effect identity ever attached to `unit`, including destroyed and expired
    /// entries, which remain in the arena.
    pub(super) fn unit_has_effect_history(&self, unit: HandleId) -> bool {
        self.inner.arena.iter().any(|entry| {
            matches!(
                entry,
                Entry::Effect {
                    unit: attached, ..
                } if *attached == unit
            )
        })
    }

    #[cfg(test)]
    pub(crate) fn test_record_effect_history(
        &mut self,
        unit: HandleId,
        live: bool,
        expires_at: Option<f64>,
    ) {
        self.inner
            .allocate(
                Entry::Effect {
                    model: "synthetic-history".into(),
                    unit,
                    attach_point: "origin".into(),
                    live,
                    expires_at,
                },
                ADD,
            )
            .unwrap();
    }

    /// Attaches a live effect to an executed unit. Scripts and spell art share this path.
    pub(super) fn add_unit_effect(
        &mut self,
        model: impl AsRef<[u8]>,
        unit: HandleId,
        attach_point: impl AsRef<[u8]>,
        expires_at: Option<f64>,
    ) -> Result<HandleId, Error> {
        self.executed_unit(unit)
            .map_err(|e| self.inner.error(ADD, e.failure))?;
        let model = std::str::from_utf8(model.as_ref()).map_err(|e| {
            self.inner.error(
                ADD,
                Failure::ScriptString(format!("effect model is not UTF-8: {e}")),
            )
        })?;
        let attach_point = std::str::from_utf8(attach_point.as_ref()).map_err(|e| {
            self.inner.error(
                ADD,
                Failure::ScriptString(format!("effect attachment is not UTF-8: {e}")),
            )
        })?;
        let entry = Entry::Effect {
            model: model.into(),
            unit,
            attach_point: attach_point.into(),
            live: true,
            expires_at,
        };
        self.inner.allocate(entry, ADD)
    }

    pub(super) fn effect_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if !self.effects || !matches!(name, ADD | ADD_AT | ADD_XY | DESTROY) {
            return None;
        }
        if matches!(name, ADD_AT | ADD_XY) && self.inner.program.natives().get(name).is_none() {
            return None;
        }
        Some((|| match (name, args) {
            (ADD_XY, [Value::Str(model), Value::Real(x), Value::Real(y)]) => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(self.inner.error(
                        name,
                        Failure::UnitState("effect coordinates must be finite"),
                    ));
                }
                let model = model.as_utf8().map_err(|e| {
                    self.inner.error(
                        name,
                        Failure::ScriptString(format!("effect model is not UTF-8: {e}")),
                    )
                })?;
                self.inner
                    .allocate(
                        Entry::PointEffect {
                            model: model.to_owned(),
                            point: [*x, *y],
                            live: true,
                        },
                        name,
                    )
                    .map(Value::Handle)
            }
            (ADD_AT, [Value::Str(model), location]) => {
                let point = self.location_point(location, name)?;
                let model = model.as_utf8().map_err(|e| {
                    self.inner.error(
                        name,
                        Failure::ScriptString(format!("effect model is not UTF-8: {e}")),
                    )
                })?;
                self.inner
                    .allocate(
                        Entry::PointEffect {
                            model: model.to_owned(),
                            point,
                            live: true,
                        },
                        name,
                    )
                    .map(Value::Handle)
            }
            (
                ADD,
                [
                    Value::Str(model),
                    Value::Handle(unit),
                    Value::Str(attach_point),
                ],
            ) => self
                .add_unit_effect(model, *unit, attach_point, None)
                .map(Value::Handle),
            (ADD, [Value::Str(_), Value::Null, Value::Str(_)]) => Err(self.inner.error(
                name,
                Failure::UnitState("null target behavior is not established"),
            )),
            // Human01 destroys the same effect variable twice; null and destroyed
            // effects are accepted without change.
            (DESTROY, [Value::Null]) => Ok(Value::Null),
            (DESTROY, [Value::Handle(id)]) => match self.inner.entry_mut(*id)? {
                Entry::Effect { live, .. } | Entry::PointEffect { live, .. } => {
                    *live = false;
                    Ok(Value::Null)
                }
                _ => Err(self.inner.error(name, Failure::WrongFamily)),
            },
            _ => Err(self.inner.error(name, Failure::Signature)),
        })())
    }
}
