//! Local text messages owned by the published script session.
use super::{Error, Failure, ObjectHost};
use pcx_script::Value;

/// Retained live messages and their aggregate script bytes, independent of game limits.
#[derive(Clone, Copy, Debug)]
pub struct MessageBudget {
    pub records: usize,
    pub text_bytes: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TimedMessage {
    pub sequence: u64,
    pub position: [f32; 2],
    pub text: pcx_script::ScriptString,
    pub started_at: f64,
    pub expires_at: f64,
}
impl TimedMessage {
    pub fn visible_at(&self, now: f64) -> bool {
        now.is_finite() && now >= self.started_at && now < self.expires_at
    }
}
pub struct MessageState {
    budget: MessageBudget,
    revision: u64,
    entries: Vec<TimedMessage>,
}
impl MessageState {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Expiration is sampled from game time; rendering never advances it.
    pub fn visible(&self, now: f64) -> impl DoubleEndedIterator<Item = &TimedMessage> {
        self.entries
            .iter()
            .filter(move |entry| entry.visible_at(now))
    }
}
const TIMED: &str = "DisplayTimedTextToPlayer";
const FROM: &str = "DisplayTimedTextFromPlayer";
const CLEAR: &str = "ClearTextMessages";
/// Legacy `DisplayTimedTextFromPlayer` (`0x48fb00`) formats into a 0x400-byte stack buffer.
const MAX_FORMATTED_BYTES: usize = 0x3ff;

fn format_from_player(template: &[u8], sender_name: &[u8]) -> Result<Vec<u8>, ()> {
    let mut out = Vec::new();
    out.try_reserve(template.len().min(MAX_FORMATTED_BYTES))
        .map_err(|_| ())?;
    let mut i = 0usize;
    let mut used_name = false;
    while i < template.len() && out.len() < MAX_FORMATTED_BYTES {
        let byte = template[i];
        if byte == b'%' && i + 1 < template.len() {
            match template[i + 1] {
                b'%' => {
                    out.try_reserve(1).map_err(|_| ())?;
                    out.push(b'%');
                    i += 2;
                    continue;
                }
                b's' if !used_name => {
                    used_name = true;
                    let room = MAX_FORMATTED_BYTES - out.len();
                    let chunk = &sender_name[..sender_name.len().min(room)];
                    out.try_reserve(chunk.len()).map_err(|_| ())?;
                    out.extend_from_slice(chunk);
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.try_reserve(1).map_err(|_| ())?;
        out.push(byte);
        i += 1;
    }
    Ok(out)
}
impl ObjectHost {
    /// Optional declarations must belong to the same source as the timer/player APIs.
    /// Automatic-duration text remains unsupported.
    pub fn admit_messages(&mut self, budget: MessageBudget) -> Result<(), Error> {
        let fail = |why| self.inner.error(CLEAR, why);
        if self.messages.is_some() {
            return Err(fail(Failure::Message("already admitted")));
        }
        std::alloc::Layout::array::<TimedMessage>(budget.records)
            .map_err(|_| fail(Failure::Capacity))?;
        let source = &self
            .inner
            .program
            .natives()
            .get("CreateTimer")
            .ok_or_else(|| fail(Failure::Signature))?
            .source;
        let mut found = false;
        for (name, params) in [
            (CLEAR, &[][..]),
            (TIMED, &["player", "real", "real", "real", "string"][..]),
            (FROM, &["player", "real", "real", "real", "string"][..]),
        ] {
            if self.inner.program.natives().get(name).is_none()
                && self.inner.program.natives().ambiguous(name).is_none()
            {
                continue;
            }
            Self::contract(&self.inner, name, params, "nothing", false, None)?;
            let native = self
                .inner
                .program
                .natives()
                .get(name)
                .expect("checked declaration");
            if &native.source != source {
                return Err(self.inner.error(name, Failure::Source));
            }
            if name == TIMED || name == FROM {
                Self::contract(
                    &self.inner,
                    "Player",
                    &["integer"],
                    "player",
                    true,
                    Some("player"),
                )?;
                if &self
                    .inner
                    .program
                    .natives()
                    .get("Player")
                    .expect("checked player")
                    .source
                    != source
                {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
            found = true;
        }
        if found {
            self.messages = Some(MessageState {
                budget,
                revision: 0,
                entries: Vec::new(),
            });
        }
        Ok(())
    }
    pub fn messages(&self) -> Option<&MessageState> {
        self.messages.as_ref()
    }
    pub(super) fn message_native(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Option<Result<Value, Error>> {
        self.messages.as_ref()?;
        if !matches!(name, TIMED | FROM | CLEAR) {
            return None;
        }
        self.inner.program.natives().get(name)?;
        Some(self.message_call(name, args, strings))
    }
    fn message_call(
        &mut self,
        name: &str,
        args: &[Value],
        strings: Option<&pcx_script::text::NativeStringLookup<'_>>,
    ) -> Result<Value, Error> {
        let fail = |why| self.inner.error(name, Failure::Message(why));
        let state = self.messages.as_ref().expect("admitted messages");
        let revision = state
            .revision
            .checked_add(1)
            .ok_or_else(|| fail("sequence exhausted"))?;
        if name == CLEAR {
            if !args.is_empty() {
                return Err(fail("expected no arguments"));
            }
            let state = self.messages.as_mut().expect("admitted messages");
            state.entries.clear();
            state.revision = revision;
            return Ok(Value::Null);
        }
        let (player, x, y, duration, text) = match args {
            [
                Value::Null,
                Value::Real(x),
                Value::Real(y),
                Value::Real(duration),
                Value::Str(text),
            ] if name == FROM => {
                if !x.is_finite()
                    || !y.is_finite()
                    || !duration.is_finite()
                    || *duration < 0.0
                    || text.as_bytes().contains(&0)
                {
                    return Err(fail("invalid position, duration or text"));
                }
                return Ok(Value::Null);
            }
            [
                Value::Handle(player),
                Value::Real(x),
                Value::Real(y),
                Value::Real(duration),
                Value::Str(text),
            ] => (player, x, y, duration, text),
            _ => return Err(fail("arguments do not match the declaration")),
        };
        if !x.is_finite()
            || !y.is_finite()
            || !duration.is_finite()
            || *duration < 0.0
            || text.as_bytes().contains(&0)
        {
            return Err(fail("invalid position, duration or text"));
        }
        let settings = self
            .player_settings(*player)
            .map_err(|error| self.inner.error(name, error.failure))?;
        let text = if name == FROM {
            let raw = pcx_script::text::native_map_bytes(text.as_bytes(), strings)
                .map_err(|why| self.inner.error(name, Failure::ScriptString(why)))?;
            let fallback_name;
            let sender_name: &[u8] = match settings.name.as_ref().map(|s| s.as_bytes()) {
                Some(bytes) if !bytes.is_empty() => bytes,
                _ => {
                    fallback_name = format!("PLAYER {}", settings.number + 1);
                    fallback_name.as_bytes()
                }
            };
            std::borrow::Cow::Owned(
                format_from_player(&raw, sender_name)
                    .map_err(|_| self.inner.error(name, Failure::Capacity))?,
            )
        } else {
            let local = self
                .local_player_number()
                .ok_or_else(|| fail("local client is not admitted"))?;
            if settings.number != local {
                return Ok(Value::Null);
            }
            pcx_script::text::native_map_bytes(text.as_bytes(), strings)
                .map_err(|why| self.inner.error(name, Failure::ScriptString(why)))?
        };
        let now = self
            .timer_game_time()
            .ok_or_else(|| fail("logical clock is not admitted"))?;
        let expires_at = now + f64::from(*duration);
        if !expires_at.is_finite() {
            return Err(fail("unrepresentable deadline"));
        }
        let mut count = 0usize;
        let mut bytes = text.len();
        for entry in state.visible(now) {
            count += 1;
            bytes = bytes
                .checked_add(entry.text.len())
                .ok_or_else(|| fail("text budget exceeded"))?;
        }
        if bytes > state.budget.text_bytes || count >= state.budget.records {
            return Err(fail("live message budget exceeded"));
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(text.len())
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        copy.extend_from_slice(&text);
        let state = self.messages.as_mut().expect("admitted messages");
        state
            .entries
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        state.entries.retain(|entry| entry.visible_at(now));
        state.entries.push(TimedMessage {
            sequence: revision,
            position: [x.max(0.0), y.max(0.0)],
            text: copy.into(),
            started_at: now,
            expires_at,
        });
        state.revision = revision;
        Ok(Value::Null)
    }
}
