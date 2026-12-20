//! Offline assembly data for a particular registered rest pose.
//! A pin is the lower cell and positive face axis. A socket is an actual
//! pair of neighbouring cells expressed in their respective local grids.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type Cell = [u8; 3];
pub type Region = (String, Vec<(Cell, Cell)>);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grid {
    /// 0 is the hull, n+1 is segment n in the registered rig.
    pub frame: u8,
    pub mm: u16,
    /// Fingerprint of the *occupied* volume, including dimensions.
    pub shape: u64,
    pub base: String,
    /// Optional sacrificial mounts on a moving hull. A dead subsystem
    /// alone does not release these; loss of the complete core does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub release_base: bool,
    /// Half-open local cuboids. The base owns the complement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Region>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<(Cell, u8)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sockets: Vec<(Cell, Cell)>,
    /// Optional named running gear members on this grid (wheels or tracks).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drive: Vec<String>,
    /// Optional intra-grid fastener thresholds: (parent, child, min_live_pins).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retention: Vec<(String, String, u16)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Assembly {
    pub grids: Vec<Grid>,
}

impl Assembly {
    pub fn valid(&self) -> bool {
        let mut frames = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut drives = 0usize;
        let mut records = 0;
        (1..=64).contains(&self.grids.len())
            && self.grids.iter().all(|g| {
                let member =
                    |m: &str| m == g.base.as_str() || g.parts.iter().any(|(n, _)| n.as_str() == m);
                if !frames.insert(g.frame)
                    || g.pins.len() > 4096
                    || g.pins.iter().any(|(_, a)| *a >= 3)
                    || g.pins.iter().collect::<BTreeSet<_>>().len() != g.pins.len()
                    || (g.release_base && (g.frame != 0 || g.parts.is_empty()))
                    || (g.frame != 0 && g.sockets.is_empty())
                    || g.parts.len() > 254
                    || g.mm == 0
                    || g.sockets.len() > 256
                    || (g.frame == 0 && !g.sockets.is_empty())
                    || g.sockets.iter().collect::<BTreeSet<_>>().len() != g.sockets.len()
                    || g.drive.len() > 8
                    || g.drive.iter().collect::<BTreeSet<_>>().len() != g.drive.len()
                    || g.drive.iter().any(|d| !member(d))
                    || g.retention.len() > 64
                    || g.retention.iter().any(|(p, c, m)| {
                        *m == 0
                            || usize::from(*m) > g.pins.len()
                            || p == c
                            || !member(p)
                            || !member(c)
                    })
                    || g.retention
                        .iter()
                        .map(|(p, c, _)| if p <= c { (p, c) } else { (c, p) })
                        .collect::<BTreeSet<_>>()
                        .len()
                        != g.retention.len()
                {
                    return false;
                }
                drives += g.drive.len();
                records += g.pins.len() + g.sockets.len() + g.retention.len();
                for (_, boxes) in &g.parts {
                    if boxes.is_empty()
                        || boxes.len() > 128
                        || boxes.iter().any(|(lo, hi)| (0..3).any(|a| lo[a] >= hi[a]))
                    {
                        return false;
                    }
                    records += boxes.len();
                }
                drives <= 8
                    && records <= 16384
                    && std::iter::once(&g.base)
                        .chain(g.parts.iter().map(|p| &p.0))
                        .all(|name| {
                            (1..=64).contains(&name.len())
                                && name
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                                && names.insert(name)
                        })
            })
            && frames.contains(&0)
    }

    pub fn from_ron(data: &str) -> Result<Self, String> {
        let a: Self = ron::from_str(data).map_err(|e| e.to_string())?;
        a.valid()
            .then_some(a)
            .ok_or_else(|| "invalid assembly layout".into())
    }
}

pub fn stock(kind: crate::range::RangeUnitKind) -> Option<&'static Assembly> {
    use crate::range::RangeUnitKind;
    type Plans = Vec<(RangeUnitKind, Assembly)>;
    static PLANS: std::sync::OnceLock<Plans> = std::sync::OnceLock::new();
    PLANS
        .get_or_init(|| {
            let v: Plans = ron::from_str(include_str!(
                "../../../data/asset-studio/assemblies/fleet.ron"
            ))
            .expect("shipped assembly plans");
            let mut seen = BTreeSet::new();
            assert!(v.iter().all(|(k, a)| seen.insert(k.index()) && a.valid()));
            v
        })
        .iter()
        .find(|(k, _)| *k == kind.classic_rig())
        .map(|p| &p.1)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub transfer_pct: u32,
    pub per_section_mj: u64,
    pub max_speed_mm_s: u32,
}

pub fn response() -> &'static Response {
    static TUNING: std::sync::OnceLock<Response> = std::sync::OnceLock::new();
    TUNING.get_or_init(|| {
        let v: Response = ron::from_str(include_str!(
            "../../../data/asset-studio/assemblies/response.ron"
        ))
        .expect("shipped assembly response");
        assert!(v.transfer_pct <= 100 && v.max_speed_mm_s <= i32::MAX as u32);
        v
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_grid() -> Grid {
        Grid {
            frame: 0,
            mm: 100,
            shape: 1,
            base: "hull".into(),
            release_base: false,
            parts: vec![("plate".into(), vec![([0, 0, 0], [1, 1, 1])])],
            pins: vec![([0, 0, 0], 0), ([0, 1, 0], 0)],
            sockets: Vec::new(),
            drive: Vec::new(),
            retention: Vec::new(),
        }
    }

    #[test]
    fn retention_serde_and_validation() {
        let legacy = "(grids:[(frame:0,mm:100,shape:1,base:\"hull\",parts:[(\"plate\",[((0,0,0),(1,1,1))])],pins:[((0,0,0),0),((0,1,0),0)])])";
        let parsed = Assembly::from_ron(legacy).expect("legacy assembly without retention");
        assert_eq!(
            parsed,
            Assembly {
                grids: vec![sample_grid()]
            }
        );
        assert!(!ron::to_string(&parsed).unwrap().contains("retention"));

        let mut ok = Assembly {
            grids: vec![sample_grid()],
        };
        ok.grids[0].retention = vec![("hull".into(), "plate".into(), 2)];
        assert!(ok.valid());
        let rt = Assembly::from_ron(&ron::to_string(&ok).unwrap()).expect("roundtrip retention");
        assert_eq!(rt, ok);

        for bad in [
            vec![("hull".into(), "plate".into(), 0)],
            vec![("hull".into(), "plate".into(), 3)],
            vec![("hull".into(), "hull".into(), 1)],
            vec![("hull".into(), "missing".into(), 1)],
            vec![
                ("hull".into(), "plate".into(), 1),
                ("hull".into(), "plate".into(), 2),
            ],
            vec![
                ("hull".into(), "plate".into(), 1),
                ("plate".into(), "hull".into(), 1),
            ],
        ] {
            let mut a = Assembly {
                grids: vec![sample_grid()],
            };
            a.grids[0].retention = bad;
            assert!(!a.valid());
        }

        let mut capped = sample_grid();
        capped.parts = (0..11)
            .map(|i| (format!("p{i}"), vec![([0, 0, 0], [1, 1, 1])]))
            .collect();
        let members: Vec<String> = std::iter::once(capped.base.clone())
            .chain(capped.parts.iter().map(|(n, _)| n.clone()))
            .collect();
        let mut pairs = Vec::new();
        for i in 0..members.len() {
            for j in (i + 1)..members.len() {
                pairs.push((members[i].clone(), members[j].clone(), 1));
            }
        }
        capped.retention = pairs[..64].to_vec();
        assert!(Assembly {
            grids: vec![capped.clone()]
        }
        .valid());
        capped.retention = pairs[..65].to_vec();
        assert!(!Assembly {
            grids: vec![capped]
        }
        .valid());
    }
}
