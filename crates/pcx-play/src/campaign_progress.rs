//! Recreation-owned explicit mission availability and completion, not an
//! original profile importer.
use std::collections::BTreeMap;

const MAGIC: &[u8] = b"PCXPROGRESS1\n";
const MAGIC_COMPLETION: &[u8] = b"PCXPROGRESS2\n";
const MAGIC_CAMPAIGN: &[u8] = b"PCXPROGRESS3\n";
const MAGIC_EXTENDED: &[u8] = b"PCXPROGRESS4\n";
pub(crate) const MAX_ENTRIES: usize = 65536;
pub(crate) const MAX_BYTES: usize = 8 << 20;

/// Only executed assignments are known. Missing entries do not invent fresh-profile unlocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    missions: BTreeMap<(i32, i32), bool>,
    completed: BTreeMap<(i32, i32), bool>,
    campaigns: BTreeMap<i32, bool>,
    tutorial_cleared: Option<bool>,
    op_cinematics: BTreeMap<i32, bool>,
    ed_cinematics: BTreeMap<i32, bool>,
}

impl Progress {
    pub fn mission_available(&self, campaign: i32, mission: i32) -> Option<bool> {
        self.missions.get(&(campaign, mission)).copied()
    }

    /// Campaign-level availability written by `SetCampaignAvailable`, keyed by the
    /// script's campaign number. `None` until a script assigns it.
    pub fn campaign_available(&self, campaign: i32) -> Option<bool> {
        self.campaigns.get(&campaign).copied()
    }

    pub(crate) fn set_campaign(&mut self, campaign: i32, available: bool) -> Result<(), String> {
        if campaign < 0 {
            return Err("negative campaign index is not admitted".into());
        }
        if !self.campaigns.contains_key(&campaign) && self.campaigns.len() >= MAX_ENTRIES {
            return Err("campaign availability entry policy exceeded".into());
        }
        self.campaigns.insert(campaign, available);
        Ok(())
    }

    pub fn tutorial_cleared(&self) -> Option<bool> {
        self.tutorial_cleared
    }

    pub(crate) fn set_tutorial_cleared(&mut self, cleared: bool) {
        self.tutorial_cleared = Some(cleared);
    }

    pub fn op_cinematic_available(&self, campaign: i32) -> Option<bool> {
        self.op_cinematics.get(&campaign).copied()
    }

    pub(crate) fn set_op_cinematic(
        &mut self,
        campaign: i32,
        available: bool,
    ) -> Result<(), String> {
        if campaign < 0 {
            return Err("negative campaign index is not admitted".into());
        }
        if !self.op_cinematics.contains_key(&campaign) && self.op_cinematics.len() >= MAX_ENTRIES {
            return Err("opening cinematic availability entry policy exceeded".into());
        }
        self.op_cinematics.insert(campaign, available);
        Ok(())
    }

    pub fn ed_cinematic_available(&self, campaign: i32) -> Option<bool> {
        self.ed_cinematics.get(&campaign).copied()
    }

    pub(crate) fn set_ed_cinematic(
        &mut self,
        campaign: i32,
        available: bool,
    ) -> Result<(), String> {
        if campaign < 0 {
            return Err("negative campaign index is not admitted".into());
        }
        if !self.ed_cinematics.contains_key(&campaign) && self.ed_cinematics.len() >= MAX_ENTRIES {
            return Err("ending cinematic availability entry policy exceeded".into());
        }
        self.ed_cinematics.insert(campaign, available);
        Ok(())
    }

    /// Authored `DefaultOpen` availability refined by executed assignments.
    /// An explicit `SetMissionAvailable` value wins; unknown missions fall back
    /// to the campaign index's authored default. Fresh-profile unlocks remain
    /// unknown and are not invented here.
    pub fn availability(&self, campaign: i32, mission: i32, default_open: bool) -> bool {
        self.mission_available(campaign, mission)
            .unwrap_or(default_open)
    }

    pub(crate) fn set(
        &mut self,
        campaign: i32,
        mission: i32,
        available: bool,
    ) -> Result<(), String> {
        if campaign < 0 || mission < 0 {
            return Err("negative campaign/mission indices are not admitted".into());
        }
        if !self.missions.contains_key(&(campaign, mission)) && self.missions.len() >= MAX_ENTRIES {
            return Err("campaign progress entry policy exceeded".into());
        }
        self.missions.insert((campaign, mission), available);
        Ok(())
    }

    /// Record an executed full-mission victory for `(campaign, mission)`.
    /// Only script-observed victories are known; this never invents a win.
    pub fn mark_complete(&mut self, campaign: i32, mission: i32) -> Result<(), String> {
        if campaign < 0 || mission < 0 {
            return Err("negative campaign/mission indices are not admitted".into());
        }
        if !self.completed.contains_key(&(campaign, mission)) && self.completed.len() >= MAX_ENTRIES
        {
            return Err("campaign completion entry policy exceeded".into());
        }
        self.completed.insert((campaign, mission), true);
        Ok(())
    }

    /// True only after an executed `mark_complete` for the same key.
    pub fn is_complete(&self, campaign: i32, mission: i32) -> bool {
        self.completed
            .get(&(campaign, mission))
            .copied()
            .unwrap_or(false)
    }

    pub fn completed_missions(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.completed
            .iter()
            .filter(|(_, done)| **done)
            .map(|(key, _)| *key)
    }

    /// Next uncompleted mission in caller-supplied authored order. The order
    /// slice carries `(campaign, mission)` keys in index order (for example
    /// the admitted `CampaignList` positions); no campaign sequence is
    /// hard-coded here. Returns `None` when every listed mission is complete.
    pub fn next_incomplete(&self, ordered: &[(i32, i32)]) -> Option<(i32, i32)> {
        ordered
            .iter()
            .copied()
            .find(|(campaign, mission)| !self.is_complete(*campaign, *mission))
    }

    /// True when every mission in the caller-supplied authored order is
    /// complete. An empty order never reports completion.
    pub fn order_complete(&self, ordered: &[(i32, i32)]) -> bool {
        !ordered.is_empty() && self.next_incomplete(ordered).is_none()
    }

    /// Encodes the `PCXPROGRESS3` layout when no tutorial/cinematic assignments exist,
    /// or `PCXPROGRESS4` (adding tutorial flag + op/ed cinematic 5-byte tables) otherwise.
    pub(crate) fn encode(&self) -> Result<Vec<u8>, String> {
        let extended = self.tutorial_cleared.is_some()
            || !self.op_cinematics.is_empty()
            || !self.ed_cinematics.is_empty();
        let magic = if extended {
            MAGIC_EXTENDED
        } else {
            MAGIC_CAMPAIGN
        };
        let header_len = if extended { 21 } else { 12 };
        let extra_len = if extended {
            self.op_cinematics
                .len()
                .checked_add(self.ed_cinematics.len())
                .and_then(|n| n.checked_mul(5))
                .ok_or("campaign progress byte policy exceeded")?
        } else {
            0
        };
        let length = self
            .missions
            .len()
            .checked_add(self.completed.len())
            .and_then(|n| n.checked_mul(9))
            .and_then(|size| size.checked_add(self.campaigns.len().checked_mul(5)?))
            .and_then(|size| size.checked_add(extra_len))
            .and_then(|size| size.checked_add(magic.len() + header_len))
            .filter(|size| *size <= MAX_BYTES)
            .ok_or("campaign progress byte policy exceeded")?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|e| e.to_string())?;
        bytes.extend_from_slice(magic);
        for count in [
            self.missions.len(),
            self.completed.len(),
            self.campaigns.len(),
        ] {
            bytes.extend_from_slice(
                &u32::try_from(count)
                    .map_err(|e| e.to_string())?
                    .to_le_bytes(),
            );
        }
        if extended {
            bytes.push(match self.tutorial_cleared {
                None => 2,
                Some(false) => 0,
                Some(true) => 1,
            });
            for count in [self.op_cinematics.len(), self.ed_cinematics.len()] {
                bytes.extend_from_slice(
                    &u32::try_from(count)
                        .map_err(|e| e.to_string())?
                        .to_le_bytes(),
                );
            }
        }
        for (&(campaign, mission), &available) in &self.missions {
            bytes.extend_from_slice(&campaign.to_le_bytes());
            bytes.extend_from_slice(&mission.to_le_bytes());
            bytes.push(u8::from(available));
        }
        for (campaign, mission) in self.completed.keys() {
            bytes.extend_from_slice(&campaign.to_le_bytes());
            bytes.extend_from_slice(&mission.to_le_bytes());
            bytes.push(1);
        }
        for (&campaign, &available) in &self.campaigns {
            bytes.extend_from_slice(&campaign.to_le_bytes());
            bytes.push(u8::from(available));
        }
        if extended {
            for (&campaign, &available) in &self.op_cinematics {
                bytes.extend_from_slice(&campaign.to_le_bytes());
                bytes.push(u8::from(available));
            }
            for (&campaign, &available) in &self.ed_cinematics {
                bytes.extend_from_slice(&campaign.to_le_bytes());
                bytes.push(u8::from(available));
            }
        }
        Ok(bytes)
    }

    fn decode_v1_body(value: &mut Self, body: &[u8]) -> Result<(), String> {
        let count = body.len() / 9;
        if count > MAX_ENTRIES || count.checked_mul(9) != Some(body.len()) {
            return Err("campaign progress count/length policy".into());
        }
        for entry in body.as_chunks::<9>().0 {
            let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
            let mission = i32::from_le_bytes(entry[4..8].try_into().unwrap());
            let available = match entry[8] {
                0 => false,
                1 => true,
                _ => return Err("invalid mission availability boolean".into()),
            };
            if value.mission_available(campaign, mission).is_some() {
                return Err("duplicate campaign progress entry".into());
            }
            value.set(campaign, mission, available)?;
        }
        Ok(())
    }

    fn decode_v3(bytes: &[u8]) -> Result<Self, String> {
        let header = bytes
            .get(MAGIC_CAMPAIGN.len()..MAGIC_CAMPAIGN.len() + 12)
            .ok_or("truncated campaign progress header")?;
        let count = |at: usize| -> Result<usize, String> {
            let n = usize::try_from(u32::from_le_bytes(header[at..at + 4].try_into().unwrap()))
                .map_err(|e| e.to_string())?;
            if n > MAX_ENTRIES {
                return Err("campaign progress count/length policy".into());
            }
            Ok(n)
        };
        let (available, done, campaigns) = (count(0)?, count(4)?, count(8)?);
        let body = &bytes[MAGIC_CAMPAIGN.len() + 12..];
        let expected = available
            .checked_add(done)
            .and_then(|n| n.checked_mul(9))
            .and_then(|m| m.checked_add(campaigns.checked_mul(5)?));
        if expected != Some(body.len()) {
            return Err("campaign progress count/length policy".into());
        }
        let (missions, rest) = body.split_at(available * 9);
        let (completions, campaign_entries) = rest.split_at(done * 9);
        let mut value = Self::default();
        for entry in missions.as_chunks::<9>().0 {
            let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
            let mission = i32::from_le_bytes(entry[4..8].try_into().unwrap());
            let available = match entry[8] {
                0 => false,
                1 => true,
                _ => return Err("invalid mission availability boolean".into()),
            };
            if value.mission_available(campaign, mission).is_some() {
                return Err("duplicate campaign progress entry".into());
            }
            value.set(campaign, mission, available)?;
        }
        for entry in completions.as_chunks::<9>().0 {
            let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
            let mission = i32::from_le_bytes(entry[4..8].try_into().unwrap());
            if entry[8] != 1 {
                return Err("invalid mission completion boolean".into());
            }
            if value.is_complete(campaign, mission) {
                return Err("duplicate campaign completion entry".into());
            }
            value.mark_complete(campaign, mission)?;
        }
        for entry in campaign_entries.as_chunks::<5>().0 {
            let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
            let available = match entry[4] {
                0 => false,
                1 => true,
                _ => return Err("invalid campaign availability boolean".into()),
            };
            if value.campaign_available(campaign).is_some() {
                return Err("duplicate campaign availability entry".into());
            }
            value.set_campaign(campaign, available)?;
        }
        Ok(value)
    }

    fn decode_v4(bytes: &[u8]) -> Result<Self, String> {
        let header = bytes
            .get(MAGIC_EXTENDED.len()..MAGIC_EXTENDED.len() + 21)
            .ok_or("truncated campaign progress header")?;
        let count = |at: usize| -> Result<usize, String> {
            let n = usize::try_from(u32::from_le_bytes(header[at..at + 4].try_into().unwrap()))
                .map_err(|e| e.to_string())?;
            if n > MAX_ENTRIES {
                return Err("campaign progress count/length policy".into());
            }
            Ok(n)
        };
        let (available, done, campaigns) = (count(0)?, count(4)?, count(8)?);
        let tutorial_cleared = match header[12] {
            0 => Some(false),
            1 => Some(true),
            2 => None,
            _ => return Err("invalid tutorial cleared flag".into()),
        };
        let (op_count, ed_count) = (count(13)?, count(17)?);
        let body = &bytes[MAGIC_EXTENDED.len() + 21..];
        let expected = available
            .checked_add(done)
            .and_then(|n| n.checked_mul(9))
            .and_then(|m| {
                campaigns
                    .checked_add(op_count)?
                    .checked_add(ed_count)?
                    .checked_mul(5)?
                    .checked_add(m)
            });
        if expected != Some(body.len()) {
            return Err("campaign progress count/length policy".into());
        }
        let (missions, rest) = body.split_at(available * 9);
        let (completions, rest) = rest.split_at(done * 9);
        let (campaign_entries, rest) = rest.split_at(campaigns * 5);
        let (op_entries, ed_entries) = rest.split_at(op_count * 5);
        let mut value = Self {
            tutorial_cleared,
            ..Self::default()
        };
        for entry in missions.as_chunks::<9>().0 {
            let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
            let mission = i32::from_le_bytes(entry[4..8].try_into().unwrap());
            let available = match entry[8] {
                0 => false,
                1 => true,
                _ => return Err("invalid mission availability boolean".into()),
            };
            if value.mission_available(campaign, mission).is_some() {
                return Err("duplicate campaign progress entry".into());
            }
            value.set(campaign, mission, available)?;
        }
        for entry in completions.as_chunks::<9>().0 {
            let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
            let mission = i32::from_le_bytes(entry[4..8].try_into().unwrap());
            if entry[8] != 1 {
                return Err("invalid mission completion boolean".into());
            }
            if value.is_complete(campaign, mission) {
                return Err("duplicate campaign completion entry".into());
            }
            value.mark_complete(campaign, mission)?;
        }
        for (entries, is_op, is_ed) in [
            (campaign_entries, false, false),
            (op_entries, true, false),
            (ed_entries, false, true),
        ] {
            for entry in entries.as_chunks::<5>().0 {
                let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
                let available = match entry[4] {
                    0 => false,
                    1 => true,
                    _ => return Err("invalid availability boolean".into()),
                };
                if is_op {
                    if value.op_cinematic_available(campaign).is_some() {
                        return Err("duplicate opening cinematic availability entry".into());
                    }
                    value.set_op_cinematic(campaign, available)?;
                } else if is_ed {
                    if value.ed_cinematic_available(campaign).is_some() {
                        return Err("duplicate ending cinematic availability entry".into());
                    }
                    value.set_ed_cinematic(campaign, available)?;
                } else {
                    if value.campaign_available(campaign).is_some() {
                        return Err("duplicate campaign availability entry".into());
                    }
                    value.set_campaign(campaign, available)?;
                }
            }
        }
        Ok(value)
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err("unsupported campaign progress format/byte policy".into());
        }
        if bytes.starts_with(MAGIC_EXTENDED) {
            return Self::decode_v4(bytes);
        }
        if bytes.starts_with(MAGIC_CAMPAIGN) {
            return Self::decode_v3(bytes);
        }
        if bytes.starts_with(MAGIC_COMPLETION) {
            let header = bytes
                .get(MAGIC_COMPLETION.len()..MAGIC_COMPLETION.len() + 8)
                .ok_or("truncated campaign progress header")?;
            let avail = usize::try_from(u32::from_le_bytes(header[..4].try_into().unwrap()))
                .map_err(|e| e.to_string())?;
            let done = usize::try_from(u32::from_le_bytes(header[4..8].try_into().unwrap()))
                .map_err(|e| e.to_string())?;
            let body = &bytes[MAGIC_COMPLETION.len() + 8..];
            if avail > MAX_ENTRIES
                || done > MAX_ENTRIES
                || avail
                    .checked_add(done)
                    .is_none_or(|n| n.checked_mul(9) != Some(body.len()))
            {
                return Err("campaign progress count/length policy".into());
            }
            let mut value = Self::default();
            let (first, second) = body.split_at(avail * 9);
            for entry in first.as_chunks::<9>().0 {
                let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
                let mission = i32::from_le_bytes(entry[4..8].try_into().unwrap());
                let available = match entry[8] {
                    0 => false,
                    1 => true,
                    _ => return Err("invalid mission availability boolean".into()),
                };
                if value.mission_available(campaign, mission).is_some() {
                    return Err("duplicate campaign progress entry".into());
                }
                value.set(campaign, mission, available)?;
            }
            for entry in second.as_chunks::<9>().0 {
                let campaign = i32::from_le_bytes(entry[..4].try_into().unwrap());
                let mission = i32::from_le_bytes(entry[4..8].try_into().unwrap());
                if entry[8] != 1 {
                    return Err("invalid mission completion boolean".into());
                }
                if value.is_complete(campaign, mission) {
                    return Err("duplicate campaign completion entry".into());
                }
                value.mark_complete(campaign, mission)?;
            }
            return Ok(value);
        }
        if !bytes.starts_with(MAGIC) {
            return Err("unsupported campaign progress format/byte policy".into());
        }
        let count = bytes
            .get(MAGIC.len()..MAGIC.len() + 4)
            .ok_or("truncated campaign progress header")?;
        let count = usize::try_from(u32::from_le_bytes(count.try_into().unwrap()))
            .map_err(|e| e.to_string())?;
        let body = &bytes[MAGIC.len() + 4..];
        if count > MAX_ENTRIES || count.checked_mul(9) != Some(body.len()) {
            return Err("campaign progress count/length policy".into());
        }
        let mut value = Self::default();
        Self::decode_v1_body(&mut value, body)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_false_unknown_and_round_trip_remain_distinct() {
        let mut progress = Progress::default();
        assert_eq!(progress.mission_available(3, 7), None);
        progress.set(3, 7, false).unwrap();
        progress.set(9, 2, true).unwrap();
        assert_eq!(
            Progress::decode(&progress.encode().unwrap()).unwrap(),
            progress
        );
        assert_eq!(progress.mission_available(3, 7), Some(false));
        assert_eq!(progress.mission_available(3, 8), None);
        assert!(progress.set(-1, 2, true).is_err());
    }
    #[test]
    fn malformed_counts_entries_and_trailing_data_refuse() {
        let mut progress = Progress::default();
        progress.set(3, 7, true).unwrap();
        let valid = progress.encode().unwrap();
        for end in 0..valid.len() {
            assert!(Progress::decode(&valid[..end]).is_err());
        }
        let mut extra = valid.clone();
        extra.push(0);
        assert!(Progress::decode(&extra).is_err());
        let mut boolean = valid.clone();
        *boolean.last_mut().unwrap() = 2;
        assert!(Progress::decode(&boolean).is_err());
        let mut duplicate = valid.clone();
        duplicate[MAGIC_CAMPAIGN.len()..MAGIC_CAMPAIGN.len() + 4]
            .copy_from_slice(&2u32.to_le_bytes());
        duplicate.extend_from_slice(&valid[MAGIC_CAMPAIGN.len() + 12..]);
        assert!(Progress::decode(&duplicate).is_err());
        let mut negative = valid;
        negative[MAGIC_CAMPAIGN.len() + 12..MAGIC_CAMPAIGN.len() + 16]
            .copy_from_slice(&(-1i32).to_le_bytes());
        assert!(Progress::decode(&negative).is_err());
    }

    #[test]
    fn campaign_availability_is_distinct_from_missions_and_round_trips() {
        let mut progress = Progress::default();
        assert_eq!(progress.campaign_available(4), None);
        progress.set_campaign(4, false).unwrap();
        progress.set_campaign(4, true).unwrap();
        progress.set(4, 0, false).unwrap();
        assert_eq!(progress.campaign_available(4), Some(true));
        assert_eq!(progress.mission_available(4, 0), Some(false));
        assert_eq!(progress.campaign_available(5), None);
        assert!(progress.set_campaign(-1, true).is_err());
        assert_eq!(
            Progress::decode(&progress.encode().unwrap()).unwrap(),
            progress
        );
    }

    #[test]
    fn campaign_entries_refuse_bad_booleans_duplicates_and_truncation() {
        let mut progress = Progress::default();
        progress.set_campaign(2, true).unwrap();
        let valid = progress.encode().unwrap();
        assert_eq!(valid.len(), MAGIC_CAMPAIGN.len() + 12 + 5);
        for end in 0..valid.len() {
            assert!(Progress::decode(&valid[..end]).is_err());
        }
        let mut boolean = valid.clone();
        *boolean.last_mut().unwrap() = 3;
        assert!(Progress::decode(&boolean).is_err());
        let mut duplicate = Vec::from(MAGIC_CAMPAIGN);
        duplicate.extend_from_slice(&0u32.to_le_bytes());
        duplicate.extend_from_slice(&0u32.to_le_bytes());
        duplicate.extend_from_slice(&2u32.to_le_bytes());
        for _ in 0..2 {
            duplicate.extend_from_slice(&2i32.to_le_bytes());
            duplicate.push(1);
        }
        assert!(Progress::decode(&duplicate).is_err());
    }

    #[test]
    fn legacy_v2_profiles_still_decode_without_campaign_availability() {
        let mut legacy = Vec::from(MAGIC_COMPLETION);
        legacy.extend_from_slice(&1u32.to_le_bytes());
        legacy.extend_from_slice(&0u32.to_le_bytes());
        legacy.extend_from_slice(&3i32.to_le_bytes());
        legacy.extend_from_slice(&7i32.to_le_bytes());
        legacy.push(1);
        let decoded = Progress::decode(&legacy).unwrap();
        assert_eq!(decoded.mission_available(3, 7), Some(true));
        assert_eq!(decoded.campaign_available(3), None);
    }
}
