use super::{Entry, Error, Failure, ObjectHost};
use pcx_script::Value;

const IN_TRANSPORT: &str = "IsUnitInTransport";
const LOADED: &str = "IsUnitLoaded";
const SET_SCALE: &str = "SetUnitScale";

impl ObjectHost {
    pub(super) fn unit_transport_scale_declarations(&self, source: &str) -> Result<(), Error> {
        for (name, params, result, constant) in [
            (IN_TRANSPORT, &["unit", "unit"][..], "boolean", true),
            (LOADED, &["unit"][..], "boolean", true),
            (
                SET_SCALE,
                &["unit", "real", "real", "real"][..],
                "nothing",
                false,
            ),
        ] {
            let Some(native) = self.inner.program.natives().get(name) else {
                continue;
            };
            Self::contract(&self.inner, name, params, result, constant, Some("unit"))?;
            if native.source != source {
                return Err(self.inner.error(name, Failure::Source));
            }
        }
        Ok(())
    }

    /// Uniform model scale last stored by `SetUnitScale` (`scaleX`), if any.
    pub fn unit_model_scale(&self, unit: pcx_script::HandleId) -> Option<f32> {
        self.unit_model_scale.get(&unit).copied()
    }

    /// `IsUnitInTransport` (`0x499f10` -> `0x6d7c10`), `IsUnitLoaded` (`0x499fd0`,
    /// unit state bit `0x10` at `[unit+0x164]`), and `SetUnitScale` (`0x4abb60` ->
    /// `0x96cd30(model, 2, scaleX)`).
    ///
    /// Null and removed units return `false` for the queries and no-op for `SetUnitScale`.
    /// `SetUnitScale` stores uniform `scaleX` only: Legacy 1.29.2.9231 ignores `scaleY` and
    /// `scaleZ` completely (`0x4abb7e..0x4abb8d`). Cargo load/unload mutation is not yet
    /// wired, so `unit_loaded_in` remains empty unless set by a caller or fixture.
    pub(super) fn unit_transport_scale_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if !matches!(name, IN_TRANSPORT | LOADED | SET_SCALE)
            || self.inner.program.natives().get(name).is_none()
        {
            return None;
        }
        Some(match name {
            IN_TRANSPORT => self.is_unit_in_transport(args),
            LOADED => self.is_unit_loaded(args),
            SET_SCALE => self.set_unit_scale(args),
            _ => unreachable!("matched above"),
        })
    }

    fn is_unit_in_transport(&self, args: &[Value]) -> Result<Value, Error> {
        let [unit, transport] = args else {
            return Err(self.inner.error(IN_TRANSPORT, Failure::Signature));
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => *id,
            _ => return Err(self.inner.error(IN_TRANSPORT, Failure::WrongFamily)),
        };
        let transport = match transport {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => *id,
            _ => return Err(self.inner.error(IN_TRANSPORT, Failure::WrongFamily)),
        };
        match self.inner.entry(unit)? {
            Entry::Unit { .. } => {}
            Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
            _ => return Err(self.inner.error(IN_TRANSPORT, Failure::WrongFamily)),
        }
        match self.inner.entry(transport)? {
            Entry::Unit { .. } => {}
            Entry::RemovedUnit { .. } => return Ok(Value::Bool(false)),
            _ => return Err(self.inner.error(IN_TRANSPORT, Failure::WrongFamily)),
        }
        Ok(Value::Bool(
            self.unit_loaded_in.get(&unit).copied() == Some(transport),
        ))
    }

    fn is_unit_loaded(&self, args: &[Value]) -> Result<Value, Error> {
        let [unit] = args else {
            return Err(self.inner.error(LOADED, Failure::Signature));
        };
        let unit = match unit {
            Value::Null => return Ok(Value::Bool(false)),
            Value::Handle(id) => *id,
            _ => return Err(self.inner.error(LOADED, Failure::WrongFamily)),
        };
        let loaded = match self.inner.entry(unit)? {
            Entry::Unit { .. } => self.unit_loaded_in.contains_key(&unit),
            Entry::RemovedUnit { .. } => false,
            _ => return Err(self.inner.error(LOADED, Failure::WrongFamily)),
        };
        Ok(Value::Bool(loaded))
    }

    fn set_unit_scale(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [unit, scale_x, scale_y, scale_z] = args else {
            return Err(self.inner.error(SET_SCALE, Failure::Signature));
        };
        let scale_x = finite_scale(scale_x).map_err(|f| self.inner.error(SET_SCALE, f))?;
        let _ = finite_scale(scale_y).map_err(|f| self.inner.error(SET_SCALE, f))?;
        let _ = finite_scale(scale_z).map_err(|f| self.inner.error(SET_SCALE, f))?;
        let unit = match unit {
            Value::Null => return Ok(Value::Null),
            Value::Handle(id) => *id,
            _ => return Err(self.inner.error(SET_SCALE, Failure::WrongFamily)),
        };
        match self.inner.entry(unit)? {
            Entry::Unit { .. } => {
                self.unit_model_scale.insert(unit, scale_x);
            }
            Entry::RemovedUnit { .. } => {}
            _ => return Err(self.inner.error(SET_SCALE, Failure::WrongFamily)),
        }
        Ok(Value::Null)
    }

    #[cfg(test)]
    pub(crate) fn set_test_loaded_in(
        &mut self,
        unit: pcx_script::HandleId,
        transport: Option<pcx_script::HandleId>,
    ) {
        if let Some(transport) = transport {
            self.unit_loaded_in.insert(unit, transport);
        } else {
            self.unit_loaded_in.remove(&unit);
        }
    }
}

fn finite_scale(value: &Value) -> Result<f32, Failure> {
    match value {
        Value::Real(real) if real.is_finite() => Ok(*real),
        Value::Real(_) => Err(Failure::UnitState(
            "recreation policy: finite real required",
        )),
        _ => Err(Failure::Signature),
    }
}
