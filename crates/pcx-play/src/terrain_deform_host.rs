//! Terrain deformation craters (`TerrainDeformCrater`): identity and retained parameters
//! matching Legacy Warcraft III 1.29.2.9231 (`0x4acc90` -> `0x7061d0`).
//!
//! No terrain-mesh deformation consumer applies craters yet; callers read recorded craters
//! from [`ObjectHost::terrain_deformations`].
use super::{Entry, Error, Failure, ObjectHost, below};
use pcx_script::{HandleId, Value};

const FAMILY: &str = "terraindeformation";
const CRATER: &str = "TerrainDeformCrater";
const PARAMS: [&str; 6] = ["real", "real", "real", "real", "integer", "boolean"];

/// A recorded terrain deformation request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainDeform {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub depth: f32,
    pub duration_ms: i32,
    pub permanent: bool,
}

impl ObjectHost {
    /// Live terrain deformations in creation order.
    pub fn terrain_deformations(&self) -> impl Iterator<Item = (HandleId, &TerrainDeform)> {
        self.inner
            .arena
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| match entry {
                Entry::TerrainDeform(Some(deform)) => Some((
                    self.inner.id(i, CRATER).expect("allocated identity"),
                    deform,
                )),
                _ => None,
            })
    }

    pub(super) fn terrain_deform_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if name != CRATER {
            return None;
        }
        self.inner.program.natives().get(name)?;
        Some(self.terrain_deform_crater(args))
    }

    fn terrain_deform_crater(&mut self, args: &[Value]) -> Result<Value, Error> {
        if !below(&self.inner.program, FAMILY, "handle") {
            return Err(self.inner.error(CRATER, Failure::Signature));
        }
        Self::contract_in(&self.inner, CRATER, &PARAMS, FAMILY, false, None, false)?;
        let [
            x,
            y,
            radius,
            depth,
            Value::Int(duration_ms),
            Value::Bool(permanent),
        ] = args
        else {
            return Err(self.inner.error(CRATER, Failure::Signature));
        };
        let finite = |value: &Value| match value {
            Value::Real(r) if r.is_finite() => Ok(*r),
            _ => Err(self.inner.error(CRATER, Failure::Signature)),
        };
        let deform = TerrainDeform {
            x: finite(x)?,
            y: finite(y)?,
            radius: finite(radius)?,
            depth: finite(depth)?,
            duration_ms: *duration_ms,
            permanent: *permanent,
        };
        self.inner
            .allocate(Entry::TerrainDeform(Some(deform)), CRATER)
            .map(Value::Handle)
    }
}
