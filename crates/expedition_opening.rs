//! Single scripted opening for the Amber playthrough and its replay audit.
//! This is a test player, never a background order source in the client.
use super::{BlastRange, Order};
use modding::range::RangeLayout;

pub(super) fn issue(
    sim: &mut BlastRange,
    map: &RangeLayout,
    previous: Option<usize>,
    next: Option<usize>,
) {
    if previous == next {
        return;
    }
    let m = map.expedition.as_ref().expect("Amber objective");
    if next.is_none() {
        assert!(sim.battle_order(m.carrier, Order::Dig(m.face(map)), None));
    }
    for id in 0..m.first_guard {
        if id == m.carrier || id == m.base || !sim.units[id].status.alive {
            continue;
        }
        if let Some(guard) = next {
            sim.battle_order(id, Order::Attack(guard), None);
        } else {
            // Place survivors across the road, keeping the original slot
            // even if another escort has already been destroyed.
            let spread = (id as i32 - 5) * 110;
            let point = [m.site[0] + 320 + spread, m.site[1] + 320 - spread];
            sim.battle_order(id, Order::Move, Some(point));
        }
    }
}
