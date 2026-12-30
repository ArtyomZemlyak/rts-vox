use super::super::super::mycelium::Config;
use super::*;

#[test]
fn mycelium_front_capacity_and_sym2_cursor_roundtrip() {
    for max_nodes in [8192, 12_288, 16_384, 24_576, MAX_NODES] {
        let cfg = Config {
            max_nodes,
            search_budget: 24,
            growth_budget: 4,
            packet_limit: 4,
            hops_per_tick: 1,
            reinforcement: 8,
            decay: 1,
        };
        let network = Network::foraging([64, 4, 64], cfg, 48).unwrap();
        let assaults = Assaults {
            node_cursor: max_nodes as usize - 1,
            ..Default::default()
        };
        let mut bytes = Blob::new();
        network.save(&mut bytes);
        assaults.save(&mut bytes);
        let mut s = Scan::new(&bytes.v);
        let restored = Network::load(&mut s).unwrap();
        let scan = Assaults::load(&mut s).unwrap();
        assert_eq!(s.left(), 0);
        assert_eq!(restored, network);
        assert_eq!(scan.node_cursor, assaults.node_cursor);
        let mut again = Blob::new();
        restored.save(&mut again);
        scan.save(&mut again);
        assert_eq!(again.v, bytes.v);
        let mut spoof = bytes.v;
        spoof[4..8].copy_from_slice(&(MAX_NODES + 1).to_le_bytes());
        assert!(Network::load(&mut Scan::new(&spoof)).is_none());
    }
    let mut bytes = Blob::new();
    Assaults {
        node_cursor: MAX_NODES as usize + 1,
        ..Default::default()
    }
    .save(&mut bytes);
    assert!(Assaults::load(&mut Scan::new(&bytes.v)).is_none());
}
