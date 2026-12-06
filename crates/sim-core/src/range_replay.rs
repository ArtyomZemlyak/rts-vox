//! Portable laboratory replay tape. The caller owns the file and drives time.
use crate::blast::{
    battle::commands::{
        runtime::{read_recorded_command, save_recorded_command},
        Command, CommandPhase, Outcome, Producer, Record,
    },
    BlastRange,
};
use modding::{battle_ai_ml::{Tuning, MAX_RON_BYTES}, explosion::ExplosionConfig};
use std::sync::Arc;

pub const MAX_COMMANDS: usize = 16_384;
pub const MAX_SNAPSHOT: usize = 128 * 1024 * 1024;
pub const MAX_FILE: usize = 192 * 1024 * 1024;
pub const MAX_LIVE_COMMAND_BYTES: usize = 8192;
pub const MAX_TACTIC_PACKS: usize = 32;
pub const MAX_TACTIC_SWITCHES: usize = 1024;
const MAGIC: &[u8; 8] = b"RTSLAB01";

pub struct Tape {
    pub snapshot: Vec<u8>,
    pub config: ExplosionConfig,
    pub start: u32,
    pub end: u32,
    pub records: Vec<Record>,
    pub end_hash: u64,
    pub tactics: Option<Tactics>,
}

pub struct Tactics {
    packs: Vec<Arc<Tuning>>,
    initial: [u32; 2],
    switches: Vec<[u32; 3]>,
}

impl Tactics {
    pub fn new(packs: Vec<Arc<Tuning>>, initial: [u32; 2]) -> Option<Self> {
        if packs.len() > MAX_TACTIC_PACKS || initial.iter().any(|&id| id as usize >= packs.len()) {
            return None;
        }
        Some(Self { packs, initial, switches: Vec::new() })
    }

    fn valid_switches(&self, switches: &[[u32; 3]], start: u32, frontier: u32) -> bool {
        let mut previous = start;
        switches.len() <= MAX_TACTIC_SWITCHES && switches.iter().all(|&[tick, blue, red]| {
            let valid = tick > previous && tick < frontier
                && (blue as usize) < self.packs.len() && (red as usize) < self.packs.len();
            previous = tick;
            valid
        })
    }

    pub fn switches(&self) -> &[[u32; 3]] {
        &self.switches
    }

    pub fn update_live(&mut self, switches: &[[u32; 3]], start: u32, old: u32, new: u32) -> bool {
        if !self.valid_switches(switches, start, new) || !switches.starts_with(&self.switches)
            || switches.get(self.switches.len()).is_some_and(|switch| switch[0] < old)
        {
            return false;
        }
        self.switches.extend_from_slice(&switches[self.switches.len()..]);
        true
    }

    /// Choices applied by the last simulated step, or the initial choices at the start.
    pub fn choices_at(&self, tick: u32) -> [u32; 2] {
        let before = self.switches.partition_point(|switch| switch[0] < tick);
        before.checked_sub(1).map_or(self.initial, |i| [self.switches[i][1], self.switches[i][2]])
    }

    fn encode(&self, blob: &mut fx::blob::Blob) {
        blob.u32(self.packs.len() as u32);
        for pack in &self.packs {
            let ron = pack.to_ron_string().expect("tactic pack serialization");
            blob.u32(ron.len() as u32);
            blob.v.extend_from_slice(ron.as_bytes());
        }
        for id in self.initial {
            blob.u32(id);
        }
        blob.u32(self.switches.len() as u32);
        for switch in &self.switches {
            for value in switch {
                blob.u32(*value);
            }
        }
    }

    fn decode(reader: &mut Reader<'_>, initial: &BlastRange, end: u32) -> Option<Self> {
        let count = reader.u32()? as usize;
        if !(1..=MAX_TACTIC_PACKS).contains(&count) {
            return None;
        }
        let mut packs = Vec::with_capacity(count);
        for _ in 0..count {
            let size = reader.u32()? as usize;
            if size > MAX_RON_BYTES {
                return None;
            }
            let ron = std::str::from_utf8(reader.take(size)?).ok()?;
            packs.push(Arc::new(Tuning::from_ron(ron).ok()?));
        }
        let choices = [reader.u32()?, reader.u32()?];
        let mut tactics = Self::new(packs, choices)?;
        if tactics.packs[choices[0] as usize].as_ref() != initial.battle_ai_ml_tuning(true)
            || tactics.packs[choices[1] as usize].as_ref() != initial.battle_ai_ml_tuning(false)
        {
            return None;
        }
        let count = reader.u32()? as usize;
        if count > MAX_TACTIC_SWITCHES {
            return None;
        }
        for _ in 0..count {
            tactics.switches.push([reader.u32()?, reader.u32()?, reader.u32()?]);
        }
        tactics.valid_switches(&tactics.switches, initial.tick, end).then_some(tactics)
    }
}
fn checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325u64, |a, b| {
        (a ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}
fn outcome_code(o: Outcome) -> u8 {
    match o {
        Outcome::Rejected => 0,
        Outcome::Unchanged => 1,
        Outcome::Applied => 2,
        Outcome::Queued => 3,
        Outcome::PathFailed => 4,
        Outcome::Busy => 5,
    }
}
fn outcome_from(c: u8) -> Option<Outcome> {
    Some(match c {
        0 => Outcome::Rejected,
        1 => Outcome::Unchanged,
        2 => Outcome::Applied,
        3 => Outcome::Queued,
        4 => Outcome::PathFailed,
        5 => Outcome::Busy,
        _ => return None,
    })
}
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let v = self.data.get(self.at..end)?;
        self.at = end;
        Some(v)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn command(&mut self) -> Option<Command> {
        let (c, n) = read_recorded_command(self.data.get(self.at..)?)?;
        self.take(n)?;
        Some(c)
    }
}
fn write_record(blob: &mut fx::blob::Blob, record: &Record) {
    blob.u32(record.assigned_tick);
    blob.u8(outcome_code(record.outcome));
    save_recorded_command(blob, record.command);
}

fn read_record(reader: &mut Reader<'_>, sequence: usize) -> Option<Record> {
    let tick = reader.u32()?;
    Some(Record {
        requested_tick: tick,
        assigned_tick: tick,
        phase: CommandPhase::BetweenTicks,
        producer: Producer::Player,
        sequence: sequence as u64,
        outcome: outcome_from(reader.u8()?)?,
        command: reader.command()?,
    })
}

/// A cumulative replay command prefix, published without the initial snapshot.
pub fn encode_live_commands(records: &[Record]) -> Vec<u8> {
    let mut blob = fx::blob::Blob::new();
    for record in records {
        write_record(&mut blob, record);
    }
    blob.v
}

pub fn decode_live_commands(bytes: &[u8], start: u32, frontier: u32) -> Option<Vec<Record>> {
    if bytes.len() > MAX_LIVE_COMMAND_BYTES {
        return None;
    }
    let mut reader = Reader { data: bytes, at: 0 };
    let mut previous = start;
    let mut records = Vec::new();
    while reader.at < bytes.len() {
        let record = read_record(&mut reader, records.len())?;
        // The frontier is a world state that already includes every preceding command.
        if record.assigned_tick < previous || record.assigned_tick >= frontier {
            return None;
        }
        previous = record.assigned_tick;
        records.push(record);
    }
    Some(records)
}
impl Tape {
    pub fn apply_tactics(&self, world: &mut BlastRange) {
        let Some(tactics) = &self.tactics else { return };
        if let Ok(index) = tactics.switches.binary_search_by_key(&world.tick, |switch| switch[0]) {
            let [_, blue, red] = tactics.switches[index];
            world.set_battle_ai_ml_overrides(
                Some(Arc::clone(&tactics.packs[blue as usize])),
                Some(Arc::clone(&tactics.packs[red as usize])),
            );
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut b = fx::blob::Blob::new();
        b.v.extend_from_slice(MAGIC);
        b.u32(if self.tactics.is_some() { 2 } else { 1 });
        b.u32(self.start);
        b.u32(self.end);
        b.u64(self.end_hash);
        save_recorded_command(
            &mut b,
            Command::ConfigureWeapon {
                config: self.config,
            },
        );
        b.u64(self.snapshot.len() as u64);
        b.v.extend_from_slice(&self.snapshot);
        b.u32(self.records.len() as u32);
        for r in &self.records {
            write_record(&mut b, r);
        }
        if let Some(tactics) = &self.tactics {
            tactics.encode(&mut b);
        }
        b.u64(checksum(&b.v));
        b.v
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_FILE || bytes.len() < 36 {
            return None;
        }
        let end = bytes.len().checked_sub(8)?;
        let payload = &bytes[..end];
        if u64::from_le_bytes(bytes[end..].try_into().ok()?) != checksum(payload) {
            return None;
        }
        let mut r = Reader {
            data: payload,
            at: 0,
        };
        if r.take(8)? != MAGIC {
            return None;
        }
        let version = r.u32()?;
        if !matches!(version, 1 | 2) {
            return None;
        }
        let start = r.u32()?;
        let end = r.u32()?;
        let end_hash = r.u64()?;
        if start > end {
            return None;
        }
        let Command::ConfigureWeapon { config } = r.command()? else {
            return None;
        };
        let n = usize::try_from(r.u64()?).ok()?;
        if n > MAX_SNAPSHOT {
            return None;
        }
        let snapshot = r.take(n)?.to_vec();
        let count = r.u32()? as usize;
        if count > MAX_COMMANDS || count > r.data.len().saturating_sub(r.at) / 6 {
            return None;
        }
        let mut records = Vec::with_capacity(count);
        let mut previous = start;
        for sequence in 0..count {
            let record = read_record(&mut r, sequence)?;
            if record.assigned_tick < previous || record.assigned_tick > end {
                return None;
            }
            previous = record.assigned_tick;
            records.push(record);
        }
        let initial = BlastRange::restore(config, &snapshot)?;
        if initial.tick != start {
            return None;
        }
        let tactics = if version == 2 {
            Some(Tactics::decode(&mut r, &initial, end)?)
        } else {
            None
        };
        if r.at != payload.len() {
            return None;
        }
        Some(Self {
            snapshot,
            config,
            start,
            end,
            records,
            end_hash,
            tactics,
        })
    }
}
