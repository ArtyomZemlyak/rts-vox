//! Canonical Russian display names, deck callsigns and strategic badge codes.
#![allow(dead_code)]
use modding::range::RangeUnitKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitNames {
    pub full: &'static str,
    pub short: &'static str,
    pub code: &'static str,
}

/// Registered foundry bodies and explicitly bound imports resolve to a polygon pack.
pub fn picture(sim: &sim_core::blast::BlastRange, id: usize) -> Option<&'static render::model::polygon::Pack> {
    let source = sim.units.get(id)?.authored_template()?;
    #[cfg(feature = "foundry")]
    if sim_core::blast::foundry::kind_of(source).is_some() {
        return render::model::polygon::bound(source);
    }
    if sim.units[id].kind.studio_chassis() {
        return render::model::polygon::bound(source);
    }
    let def = sim.layout.as_ref()?.unit_body(id)?;
    if !def.micro.is_empty() { return None; }
    // Studio's ordered cuboids can be serialized as parts without a voxel
    // string. Only a verified explicit set admits such a binding.
    if let Some(pack) = render::model::polygon::studio_set::bound(source, sim.units[id].kind) {
        return Some(pack);
    }
    if def.voxels.is_none() { return None; }
    render::model::polygon::bound(source)
}

/// Custom imported polygon packs only; registered foundry bodies keep canonical display names.
pub fn custom_picture(
    sim: &sim_core::blast::BlastRange,
    id: usize,
) -> Option<&'static render::model::polygon::Pack> {
    #[cfg(feature = "foundry")]
    if sim
        .units
        .get(id)
        .and_then(|u| u.authored_template())
        .is_some_and(|source| sim_core::blast::foundry::kind_of(source).is_some())
    {
        return None;
    }
    picture(sim, id)
}

/// Detail overlays are a property of the original kind only. An imported
/// body sharing a locomotion class must never inherit its stock equipment.
pub fn supports_models(sim: &sim_core::blast::BlastRange, id: usize) -> bool {
    sim.units.get(id).is_some_and(|u| {
        if u.authored_template().is_some() {
            picture(sim, id).is_some() || super::witness::holdfast::supports(sim, id)
        } else {
            render::model::polygon::series::available(u.kind)
        }
    })
}

pub const fn names(kind: RangeUnitKind) -> UnitNames {
    use RangeUnitKind::*;
    match kind {
        EclipseT1 => UnitNames { full: "Затмение", short: "ЗАТМЕНИЕ", code: "ЗАТ·1" },
        AegisVortexT1 => UnitNames { full: "Эгида", short: "ЭГИДА", code: "ЭГД·1" },
        BehemothT3 => UnitNames { full: "Бегемот Т3", short: "БЕГЕМОТ", code: "БГМ·3" },
        NimbusT4 => UnitNames { full: "Нимб Т4", short: "НИМБ", code: "НМБ·4" },
        Meridian => UnitNames { full: "Меридиан", short: "МЕРИД.", code: "МРД" },
        Iris => UnitNames { full: "Ирис", short: "ИРИС", code: "ИРС" },
        Fumarole => UnitNames { full: "Фумарола", short: "ФУМАР.", code: "ФМЛ" },
        Tank => UnitNames { full: "Танк", short: "ТАНК", code: "ТАНК" },
        Strider => UnitNames { full: "Шагоход", short: "ШАГ", code: "ШАГ·2" },
        Spider => UnitNames { full: "Паук", short: "ПАУК", code: "ПАУК" },
        Artillery => UnitNames { full: "Артиллерия", short: "АРТ", code: "АРТ·1" },
        TurretT1 => UnitNames { full: "Турель", short: "ТУР Т1", code: "ТУР·1" },
        TurretT2 => UnitNames { full: "Энерготурель", short: "ТУР Т2", code: "ТУР·2" },
        Base => UnitNames { full: "Командная база", short: "БАЗА", code: "БАЗА" },
        ArtilleryT2 => UnitNames { full: "Картечная артиллерия", short: "АРТ Т2", code: "АРТ·2" },
        ArtilleryTurretT2 => UnitNames { full: "Артиллерийская башня", short: "БАШ Т2", code: "БАШ·2" },
        ArtilleryTurretT3 => UnitNames { full: "Осадная башня", short: "ОСАДА Т3", code: "ОСД·3" },
        NuclearSilo => UnitNames { full: "Ядерная шахта", short: "ШАХТА", code: "ШАХТА" },
        Crawler => UnitNames { full: "Краулер", short: "КРАУЛЕР", code: "КРЛ" },
        LightningTank => UnitNames { full: "Электротанк", short: "Э-ТАНК", code: "ЭТК" },
        PryahaT4 => UnitNames { full: "Пряха Т4", short: "Пряха", code: "ПРЯ·4" },
        KupelT4 => UnitNames { full: "Купель Т4", short: "КУПЕЛЬ", code: "КУП·4" },
        EidolonTank => UnitNames { full: "Скат", short: "СКАТ", code: "СКАТ" },
        Walker04 => UnitNames { full: "Тяжёлый шагоход", short: "ШАГ Т3", code: "ШАГ·3" },
        RazlomT3 => UnitNames { full: "Разлом", short: "РАЗЛОМ", code: "РЗЛ·3" },
        GrebenStorage => UnitNames { full: "Гребень · склад", short: "ГРЕБЕНЬ", code: "ГРБ" },
        KilFactoryT1 => UnitNames { full: "Киль · завод", short: "КИЛЬ", code: "КИЛ·1" },
        KilFactoryT2 => UnitNames { full: "Киль · завод", short: "КИЛЬ", code: "КИЛ·2" },
        KilFactoryT3 => UnitNames { full: "Киль · завод", short: "КИЛЬ", code: "КИЛ·3" },
        KilFactoryT4 => UnitNames { full: "Киль · завод", short: "КИЛЬ", code: "КИЛ·4" },
        SkobaDrone => UnitNames { full: "Скоба · инженер", short: "СКОБА", code: "СКБ" },
        Commander => UnitNames { full: "Командир", short: "КОМ", code: "КОМ" },
        PowerPlantT1 => UnitNames { full: "Электростанция T1", short: "ЭСТ", code: "ЭСТ·1" },
        PowerPlantT2 => UnitNames { full: "Электростанция T2", short: "ЭСТ", code: "ЭСТ·2" },
        PowerPlantT3 => UnitNames { full: "Электростанция T3", short: "ЭСТ", code: "ЭСТ·3" },
        RailLoco => UnitNames { full: "Локомотив", short: "ЛОКОМОТИВ", code: "ЛОК" },
        RailWagon => UnitNames { full: "Рудный вагон", short: "ВАГОН", code: "ВАГ" },
        RailDeck => UnitNames { full: "Платформа", short: "ПЛАТФОРМА", code: "ПЛТ" },
        RailBorer => UnitNames { full: "Крот · бур", short: "КРОТ", code: "КРОТ" },
        RailLoader => UnitNames { full: "Погрузочный портал", short: "ПОРТАЛ", code: "ПРТ" },
        RailDepot => UnitNames { full: "Ж/Д Депо", short: "ДЕПО", code: "ДЕПО" },
        RailFieldFactory => UnitNames { full: "Полевой цех", short: "ЦЕХ", code: "ЦЕХ" },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_unit_has_non_empty_names_and_compact_cyrillic_code() {
        for (i, kind) in RangeUnitKind::ALL.into_iter().enumerate() {
            let entry = names(kind);
            assert!(!entry.full.is_empty(), "{kind:?} full name is empty");
            assert!(!entry.short.is_empty(), "{kind:?} short name is empty");
            assert!(!entry.short.contains('·'), "{kind:?} short name must not contain middle dot");
            assert!(!entry.code.is_empty(), "{kind:?} code is empty");
            assert!(
                entry.code.chars().count() <= 5,
                "{kind:?} code {:?} exceeds 5 chars",
                entry.code
            );
            assert!(
                entry.code.chars().all(|ch| matches!(ch, 'А'..='Я' | 'Ё' | '0'..='9' | '·')),
                "{kind:?} code {:?} contains unexpected character",
                entry.code
            );
            for other in RangeUnitKind::ALL.into_iter().skip(i + 1) {
                assert_ne!(
                    entry.code,
                    names(other).code,
                    "duplicate strategic code {:?} between {kind:?} and {other:?}",
                    entry.code
                );
            }
        }
        assert!(!names(RangeUnitKind::Walker04).code.contains('4'));
        assert!(!names(RangeUnitKind::Walker04).short.contains('4'));
    }

    #[test]
    fn display_names_do_not_leak_old_studio_names() {
        let walker = names(RangeUnitKind::Walker04);
        for field in [walker.full, walker.short, walker.code] {
            assert!(!field.contains('4'));
            assert!(!field.to_ascii_lowercase().contains("walker"));
        }
        let skate = names(RangeUnitKind::EidolonTank);
        for field in [skate.full, skate.short, skate.code] {
            assert!(!field.to_ascii_lowercase().contains("eidolon"));
            assert!(!field.contains("Эйдолон"));
            assert!(!field.contains("эйдолон"));
        }
        for kind in RangeUnitKind::ALL {
            let entry = names(kind);
            for field in [entry.full, entry.short, entry.code] {
                let lower = field.to_ascii_lowercase();
                assert!(!lower.contains("studio"), "{kind:?} leaks studio in {field:?}");
                assert!(!lower.contains("foundry"), "{kind:?} leaks foundry in {field:?}");
            }
        }
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_registered_arc_binds_only_exact_template() {
        assert!(!RangeUnitKind::Tank.studio_chassis());
        assert!(sim_core::blast::foundry::registered(RangeUnitKind::Tank));
        let registered = sim_core::blast::foundry::template(RangeUnitKind::Tank)
            .expect("registered foundry Tank template");
        assert_eq!(
            sim_core::blast::foundry::kind_of(registered),
            Some(RangeUnitKind::Tank)
        );
        assert!(render::model::polygon::bound(registered).is_some());

        let imported = std::sync::Arc::new((**registered).clone());
        assert_eq!(sim_core::blast::foundry::kind_of(&imported), None);
    }
}
