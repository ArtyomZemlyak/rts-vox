//! Local-only shot instrumentation. Never add a diagnostic ID to Round.
//! Live slots follow the compacted round vector, including unobserved slots
//! from a checkpoint or deferred beams. IDs are scoped to trace_shots(true).
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forecast {
    Hit { step: u32, receiver: ContactReceiver, alive: Option<bool> },
    Expired,
    Limited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShotLink {
    pub ticket: u64,
    pub bounces: u32,
    /// Actual first obstruction with all poses frozen at launch.
    pub predicted: Forecast,
    /// Historical (side, alive) of the eventual impact body, if it existed.
    pub before: Option<(bool, bool)>,
}

#[derive(Clone)]
struct Track {
    ticket: u64,
    bounces: u32,
    predicted: Forecast,
    roster: std::sync::Arc<[(bool, bool)]>,
}

#[derive(Clone, Default)]
pub(crate) struct ShotLog {
    pub(super) events: Vec<ShotAudit>,
    serial: u64,
    live: Vec<Option<Track>>,
    incoming: Vec<Option<Track>>,
}

impl ShotLog {
    pub(super) fn launch(
        &mut self,
        r: &BlastRange,
        first: usize,
        rounds: &[Round],
        gravity: i32,
    ) -> u64 {
        // Do not invent a ticket for a round already in flight on restore.
        self.live.resize_with(first, || None);
        let roster: std::sync::Arc<[(bool, bool)]> = r.units.iter().enumerate()
            .map(|(i, u)| (r.allied(i), u.status.alive)).collect();
        let first_ticket = self.serial + 1;
        for shot in rounds {
            self.serial += 1;
            self.live.push(Some(Track {
                ticket: self.serial,
                bounces: 0,
                predicted: fire_lane::forecast(r, shot, gravity),
                roster: roster.clone(),
            }));
        }
        first_ticket
    }

    pub(super) fn begin_flight(&mut self) {
        std::mem::swap(&mut self.incoming, &mut self.live);
        self.live.clear();
    }

    pub(super) fn keep(&mut self, index: usize, dest: usize, bounced: bool) {
        let mut track = self.incoming.get_mut(index).and_then(Option::take);
        if let Some(t) = track.as_mut() {
            t.bounces += u32::from(bounced);
        }
        // Deferred laser fronts are not projectile launches but occupy
        // slots in the same flight array. Never shift a ticket over them.
        self.live.resize_with(dest, || None);
        self.live.push(track);
    }

    pub(super) fn link(&self, index: usize, body: Option<usize>) -> Option<ShotLink> {
        let t = self.incoming.get(index)?.as_ref()?;
        Some(ShotLink {
            ticket: t.ticket,
            bounces: t.bounces,
            predicted: t.predicted,
            before: body.and_then(|i| t.roster.get(i).copied()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shot_tickets_survive_compaction_ricochet_and_unknown_restored_slots() {
        let mut log = ShotLog::default();
        let track = |ticket| Some(Track {
            ticket,
            bounces: 0,
            predicted: Forecast::Limited,
            roster: vec![(false, true), (true, false)].into(),
        });
        log.live = vec![None, track(11), track(12), track(13)];
        log.begin_flight();
        assert_eq!(log.link(0, Some(1)), None);
        assert_eq!(log.link(1, Some(1)).unwrap().before, Some((true, false)));
        assert_eq!(log.link(2, Some(2)).unwrap().before, None);
        // The unknown projectile survives, 11 expires, 12 bounces,
        // a deferred beam occupies 2, and 13 survives without bouncing.
        log.keep(0, 0, false);
        log.keep(2, 1, true);
        log.keep(3, 3, false);
        log.begin_flight();
        assert_eq!(log.link(0, None), None);
        let linked = log.link(1, Some(0)).unwrap();
        assert_eq!((linked.ticket, linked.bounces, linked.before), (12, 1, Some((false, true))));
        assert_eq!(log.link(2, None), None);
        assert_eq!(log.link(3, None).unwrap().ticket, 13);
        assert_eq!(log.link(3, None).unwrap().bounces, 0);
    }
}
