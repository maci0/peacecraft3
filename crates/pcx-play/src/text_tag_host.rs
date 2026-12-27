//! Floating text tags (`CreateTextTag`, `DestroyTextTag`, and `SetTextTag*`):
//! identity and retained state only, matching Legacy Warcraft III 1.29.2.9231
//! (`0x48eac0`, `0x48f560`, `0x4aa9b0..0x4aacf0`).
//!
//! No rendering consumer draws text tags yet; presentation callers read live tags
//! from [`ObjectHost::text_tags`]. Unset fields stay `None`.
use super::{Entry, Error, Failure, ObjectHost, below};
use pcx_script::{HandleId, Value};

const FAMILY: &str = "texttag";
const CREATE: &str = "CreateTextTag";
const DESTROY: &str = "DestroyTextTag";

pub(super) const NATIVES: [(&str, &[&str], &str); 13] = [
    (CREATE, &[], FAMILY),
    (DESTROY, &[FAMILY], "nothing"),
    ("SetTextTagAge", &[FAMILY, "real"], "nothing"),
    (
        "SetTextTagColor",
        &[FAMILY, "integer", "integer", "integer", "integer"],
        "nothing",
    ),
    ("SetTextTagFadepoint", &[FAMILY, "real"], "nothing"),
    ("SetTextTagLifespan", &[FAMILY, "real"], "nothing"),
    ("SetTextTagPermanent", &[FAMILY, "boolean"], "nothing"),
    (
        "SetTextTagPos",
        &[FAMILY, "real", "real", "real"],
        "nothing",
    ),
    ("SetTextTagPosUnit", &[FAMILY, "unit", "real"], "nothing"),
    ("SetTextTagSuspended", &[FAMILY, "boolean"], "nothing"),
    ("SetTextTagText", &[FAMILY, "string", "real"], "nothing"),
    ("SetTextTagVelocity", &[FAMILY, "real", "real"], "nothing"),
    ("SetTextTagVisibility", &[FAMILY, "boolean"], "nothing"),
];

/// A live text tag as executed. `None` fields were never set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextTag {
    pub text: Option<pcx_script::ScriptString>,
    pub height: Option<f32>,
    pub pos: Option<[f32; 3]>,
    pub unit_anchor: Option<(HandleId, f32)>,
    pub velocity: Option<[f32; 2]>,
    /// Low-byte RGBA channels matching `0x4aa9f0` (`mov cl, BYTE PTR [ebp+...]`).
    pub color: Option<[u8; 4]>,
    pub age: Option<f32>,
    pub fadepoint: Option<f32>,
    pub lifespan: Option<f32>,
    pub permanent: Option<bool>,
    pub suspended: Option<bool>,
    pub visible: Option<bool>,
}

impl ObjectHost {
    /// Live text tags in creation order.
    pub fn text_tags(&self) -> impl Iterator<Item = (HandleId, &TextTag)> {
        self.inner
            .arena
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| match entry {
                Entry::TextTag(Some(tag)) => {
                    Some((self.inner.id(i, CREATE).expect("allocated identity"), tag))
                }
                _ => None,
            })
    }

    pub(super) fn text_tag_native(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Option<Result<Value, Error>> {
        let (_, params, result) = NATIVES.iter().find(|(native, ..)| *native == name)?;
        self.inner.program.natives().get(name)?;
        Some(self.apply_text_tag(name, params, result, args, strings))
    }

    fn apply_text_tag(
        &mut self,
        name: &str,
        params: &[&str],
        result: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Result<Value, Error> {
        if !below(&self.inner.program, FAMILY, "handle") {
            return Err(self.inner.error(name, Failure::Signature));
        }
        Self::contract_in(
            &self.inner,
            name,
            params,
            result,
            false,
            if name == CREATE { None } else { Some(FAMILY) },
            false,
        )?;
        if name == CREATE {
            if !args.is_empty() {
                return Err(self.inner.error(name, Failure::Signature));
            }
            return self
                .inner
                .allocate(Entry::TextTag(Some(TextTag::default())), name)
                .map(Value::Handle);
        }
        let Some(first) = args.first() else {
            return Err(self.inner.error(name, Failure::Signature));
        };
        if args.len() != params.len() {
            return Err(self.inner.error(name, Failure::Signature));
        }
        // Validate argument payloads before checking null/destroyed tags so bad calls still refuse.
        let id = match first {
            Value::Null => None,
            Value::Handle(id) => Some(*id),
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        };
        let tail = &args[1..];
        let finite = |value: &Value| match value {
            Value::Real(r) if r.is_finite() => Ok(*r),
            _ => Err(self.inner.error(name, Failure::Signature)),
        };
        if name == DESTROY {
            if let Some(id) = id {
                match self.inner.entry_mut(id)? {
                    Entry::TextTag(slot) => {
                        slot.take();
                    }
                    _ => return Err(self.inner.error(name, Failure::WrongFamily)),
                }
            }
            return Ok(Value::Null);
        }
        let Some(id) = id else {
            return Ok(Value::Null);
        };
        match self.inner.entry(id)? {
            Entry::TextTag(Some(_)) => {}
            Entry::TextTag(None) => return Ok(Value::Null),
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        }
        match (name, tail) {
            ("SetTextTagAge", [age]) => {
                let age = finite(age)?;
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.age = Some(age);
            }
            ("SetTextTagFadepoint", [fadepoint]) => {
                let fadepoint = finite(fadepoint)?;
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.fadepoint = Some(fadepoint);
            }
            ("SetTextTagLifespan", [lifespan]) => {
                let lifespan = finite(lifespan)?;
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.lifespan = Some(lifespan);
            }
            ("SetTextTagColor", [Value::Int(r), Value::Int(g), Value::Int(b), Value::Int(a)]) => {
                let rgba = [*r as u8, *g as u8, *b as u8, *a as u8];
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.color = Some(rgba);
            }
            ("SetTextTagPermanent", [Value::Bool(flag)]) => {
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.permanent = Some(*flag);
            }
            ("SetTextTagSuspended", [Value::Bool(flag)]) => {
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.suspended = Some(*flag);
            }
            ("SetTextTagVisibility", [Value::Bool(flag)]) => {
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.visible = Some(*flag);
            }
            ("SetTextTagPos", [x, y, z]) => {
                let pos = [finite(x)?, finite(y)?, finite(z)?];
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.pos = Some(pos);
                tag.unit_anchor = None;
            }
            ("SetTextTagPosUnit", [unit, height_offset]) => {
                let height_offset = finite(height_offset)?;
                let unit = match unit {
                    Value::Null => return Ok(Value::Null),
                    Value::Handle(unit) => *unit,
                    _ => return Err(self.inner.error(name, Failure::WrongFamily)),
                };
                match self.inner.entry(unit)? {
                    Entry::Unit { .. } => {}
                    Entry::RemovedUnit { .. } => return Ok(Value::Null),
                    _ => return Err(self.inner.error(name, Failure::WrongFamily)),
                }
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.unit_anchor = Some((unit, height_offset));
                tag.pos = None;
            }
            ("SetTextTagText", [Value::Str(text), height]) => {
                let height = finite(height)?;
                let text = pcx_script::text::native_map_bytes(text.as_bytes(), strings)
                    .map_err(|why| self.inner.error(name, Failure::ScriptString(why)))?
                    .into_owned();
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.text = Some(text.into());
                tag.height = Some(height);
            }
            ("SetTextTagVelocity", [vx, vy]) => {
                let vel = [finite(vx)?, finite(vy)?];
                let Entry::TextTag(Some(tag)) = self.inner.entry_mut(id)? else {
                    unreachable!("validated texttag")
                };
                tag.velocity = Some(vel);
            }
            _ => return Err(self.inner.error(name, Failure::Signature)),
        }
        Ok(Value::Null)
    }
}
