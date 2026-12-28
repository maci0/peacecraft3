//! `IssueImmediateOrder(unit, "ambush")`: Night Elf Shadowmeld (`Sshm` / `Ashm`,
//! `CAbilityShadowMeld`) and Hide (`Ahid`, `CAbilityHide`).
//!
//! Native evidence (`Warcraft III.exe` 1.29.2.9231, `native-code` + `shipped-byte`):
//! - `CAbilityShadowMeld` (`0xc43e50` `'Ashm'`, `0xc43e70` order `0xd00a3` `"ambush"`,
//!   `vt[+0x314]` `0xc43e80` = `0x4000001` immediate self order, zero mana/cooldown).
//! - `CAbilityHide` (`0xc44910` `'Ahid'`, `0xc44930` order `0xd00a3` `"ambush"`,
//!   `vt[+0x314]` `0xc44940` = `0x4000001`).
//! - `AbilityData.slk [Sshm]` has `code = 'Ashm'`, `Order = ambush` (`NightElfAbilityFunc.txt`).
//! - `CAbilityShadowMeld::Execute` (`vt[+0x348]` `0xc44560`) cancels the current attack
//!   target (`0xb1dd90`), stops movement/orders (`0x699720`), and records `0xd00a3`.
//!
//! Deferred: nighttime gating (`0xc441b0`), fade-timer invisibility (`DataA`/`DataB`/`DataC`),
//! and breaking stealth on subsequent orders (`0xc45480`) depend on the unimplemented
//! invisibility/detection state (`docs/re-notes/invisibility-detection.md`).
use super::{Entry, Error, ObjectHost};
use pcx_script::{HandleId, Value};

const ORDER_NAME: &str = "ambush";
const SHADOWMELD_CLASS: &str = "Ashm";
const HIDE_CLASS: &str = "Ahid";

impl ObjectHost {
    pub(super) fn shadowmeld_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if !matches!(name, "IssueImmediateOrder" | "IssueImmediateOrderById") {
            return None;
        }
        let [unit, order] = args else { return None };
        let ambush_id = self.order_registry.as_ref()?.id(ORDER_NAME)?;
        let order_id = match (name, order) {
            ("IssueImmediateOrder", Value::Str(text)) => self.order_registry.as_ref()?.id(text)?,
            ("IssueImmediateOrderById", Value::Int(id)) => *id,
            _ => return None,
        };
        if order_id != ambush_id {
            return None;
        }
        match unit {
            Value::Null => Some(Ok(Value::Bool(false))),
            Value::Handle(caster) => Some(self.issue_shadowmeld(*caster, name)),
            _ => None,
        }
    }

    pub(crate) fn issue_shadowmeld(
        &mut self,
        caster: HandleId,
        name: &str,
    ) -> Result<Value, Error> {
        if matches!(self.inner.entry(caster)?, Entry::RemovedUnit { .. }) {
            return Ok(Value::Bool(false));
        }
        let Some(record) = self.live(caster) else {
            return Ok(Value::Bool(false));
        };
        if record.paused_since.is_some() || !self.has_shadowmeld(caster) {
            return Ok(Value::Bool(false));
        }
        let has_activity = self.unit_activity.is_some()
            && self
                .executed_unit(caster)
                .ok()
                .is_some_and(|u| u.position.is_some() && u.activity.is_some());
        self.clear_combat_target(caster);
        if has_activity {
            self.steer_unit_in_range(caster, None, 0.0, name)?;
        }
        Ok(Value::Bool(true))
    }

    fn has_shadowmeld(&self, caster: HandleId) -> bool {
        let Ok(record) = self.executed_unit(caster) else {
            return false;
        };
        let Some(abilities) = record.abilities.as_ref() else {
            return false;
        };
        let aliases: Vec<[u8; 4]> = abilities
            .levels()
            .filter_map(|(alias, level)| (level >= 1).then_some(alias))
            .collect();
        for alias in aliases {
            // Skip synthetic pseudo-abilities (e.g. `AHer`) that have no `AbilityData.slk` row.
            let Ok(parent) = self.ability_parent_code(alias) else {
                continue;
            };
            let Ok(code) = self.ability_data_text(parent, "code") else {
                continue;
            };
            if matches!(code.trim(), SHADOWMELD_CLASS | HIDE_CLASS) {
                return true;
            }
        }
        false
    }
}
