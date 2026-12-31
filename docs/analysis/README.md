# Аналитический корпус и архив доказательств (`docs/analysis/`)

Ненормативный слой документации проекта (`CLAUDE.md`): обоснования архитектурных решений, рассмотренные альтернативы, методики и сырые сводки бенчмарков, аудиты производительности, отклонённые гипотезы (`*-rejected.md`) и хронологические отчёты приёмки.

> Действующие обязательные контракты перечислены в [указателе канона](../README.md). Замеры, golden-хеши и выводы архива относятся к указанным ревизиям. Отчёты 717–739 описывают в том числе рабочие срезы поверх `b7236bcd`. Fingerprint каждого прогона относится к его исходникам, поскольку состав рабочего дерева менялся независимо от публикации отчётов.

## Содержание

- [Ключевые сквозные документы](#ключевые-сквозные-документы)
- [Тематический путеводитель по сериям](#тематический-путеводитель-по-сериям)
- [Таблица устранённых коллизий нумерации (672–703)](#таблица-устранённых-коллизий-нумерации-672703)
- [Полный числовой реестр отчётов (01–757)](#полный-числовой-реестр-отчётов-01757)

## Ключевые сквозные документы

| № | Документ | Роль в проекте |
|---:|---|---|
| `01` | [01-verified-facts.md](01-verified-facts.md) | Проверенные внешние факты, пины версий крейтов и аппаратные ориентиры |
| `10` | [10-decisions-full.md](10-decisions-full.md) | Полные тексты всех ADR (контекст, основание, цена, поправки) в паре с [`../12-decisions.md`](../12-decisions.md) |
| `316` | [316-optimization-delivery-plan.md](316-optimization-delivery-plan.md) | Единственная основная очередь оптимизации движка, статусы проб и откатов |
| `427` | [427-engine-performance-review.md](427-engine-performance-review.md) | Сквозной аудит измеренных узких мест движка и приоритетов |
| `527` | [527-implementation-status-20261108.md](527-implementation-status-20261108.md) | Продуктовая сверка реализованных систем (командир, стройка, ИИ, энергия) |
| `625` | [625-scale-performance-acceptance-plan-20261116.md](625-scale-performance-acceptance-plan-20261116.md) | Протокол масштабной приёмки `128 / 1000 / 5000` юнитов × `workers 1/2/4/8` |
| `670` | [670-delivery-and-ui-qa-journal-20261120.md](670-delivery-and-ui-qa-journal-20261120.md) | Единый дедуплицированный журнал приёмки UI и поставок раундов `596–670` |
| `704` | [704-opus-ui-ux-review-and-fixes-20261121.md](704-opus-ui-ux-review-and-fixes-20261121.md) | Полное ревью UI/UX Opus 5.5, приёмка `dev-v1`/`dev-v2` и релиз раунда `671` |
| `705` | [705-chlorophyll-glassengine-splat-integration-20261121.md](705-chlorophyll-glassengine-splat-integration-20261121.md) | Интеграция 5 R&D-пакетов (Chlorophyll, GlassEngine/HŌRU, Blender 5.3 3DGS), микробенчмарки и релиз |
| `706` | [706-all-terrain-smooth-walking-20261121.md](706-all-terrain-smooth-walking-20261121.md) | Плавная всепроходная ходьба 4 классов шагоходов (`16/16` лес/холмы/кратеры), субтиковая дуга шага и релиз |
| `707` | [707-all-12-surfaces-walker-polish-20261121.md](707-all-12-surfaces-walker-polish-20261121.md) | Полная доводка всепроходной ходьбы всех 4 классов шагоходов по всем 12 поверхностям движка (`48/48`) и релиз |
| `708` | [708-biomechanical-locomotion-and-hermite-ik-20261121.md](708-biomechanical-locomotion-and-hermite-ik-20261121.md) | Биомеханическая локомоция (`0/48` простоев), `C^1` Soft-IK, мировые кэши `RimTable` и интерполяция Эрмита `200 FPS` |
| `709` | [709-walking-verification-and-dev-toolkit-20261122.md](709-walking-verification-and-dev-toolkit-20261122.md) | Единый стенд `walking-lab.py` / `walking_lab`, zero-recompile подбор `.ron`, A/B-шлюз, инспектор `200 FPS` и `walking-gate` |
| `710` | [710-walking-toolkit-v2-scenarios-grid-sweep-and-ghost-inspector-20261122.md](710-walking-toolkit-v2-scenarios-grid-sweep-and-ghost-inspector-20261122.md) | Walking Toolkit v2: 2x ускорение цикла, все 6 `.ron`-целей, декартовы `--batch`-сетки Pareto, сценарии `squad`/`crossing`/`retarget` и `200 FPS` Ghost A/B инспектор |
| `711` | [711-universal-int8-ml-walking-and-hybrid-modes-20261122.md](711-universal-int8-ml-walking-and-hybrid-modes-20261122.md) | Универсальный `INT8` ML-контроллер походки `URMA-Lite` (`v4`) и три выбираемых режима `Classical` / `Hybrid` / `Ml` (`ADR-892`) |
| `712` | [712-opus-review-biped-antitwitch-and-torture-suite-20261122.md](712-opus-review-biped-antitwitch-and-torture-suite-20261122.md) | Устранение рывков ног двуногих (`0` телепортов, `0` коротких опор), `12` torture-сценариев и `200 FPS` субтиковая паритетная интерполяция (`ADR-893`) |
| `713` | [713-locomotion-and-animation-smoothness-overhaul-20261122.md](713-locomotion-and-animation-smoothness-overhaul-20261122.md) | Межтиковая `C^1`-непрерывность стопы и торса `200 FPS`, согласованный `Soft-IK` и демпфирование наклонов шасси без потерь качества (`ADR-894`) |
| `714` | [714-intuitive-anti-hesitation-and-multiwalker-traffic-20261122.md](714-intuitive-anti-hesitation-and-multiwalker-traffic-20261122.md) | Отзывчивость приказа, манёвренность виражей, групповой разъезд `228/228` и нулевые 3D-коллизии ног всех `9` моделей (`ADR-895`) |
| `715` | [715-continuum-integration-quench-steam-and-brick-optimizations-20261123.md](715-continuum-integration-quench-steam-and-brick-optimizations-20261123.md) | Сведение континуум-физики (`continuum-fixes`), закалка конечностей и расплава в воде, объёмный пар и 3D-оптимизации (`ADR-896`) |
| `716` | [716-ml-v5-tactical-battle-ai-and-gpu-batch-integration-20261123.md](716-ml-v5-tactical-battle-ai-and-gpu-batch-integration-20261123.md) | Локомоция `v5` (`NavHead`), тактический боевой ИИ (`battle_ai_ml`) и сверяемый пакетный вычислитель `gpu::ml_batch` (`14.9x` на `RTX 5090`, `ADR-897`) |
| `742` | [742-dirt-town-physics-and-post-voxel-architecture-20261210.md](742-dirt-town-physics-and-post-voxel-architecture-20261210.md) | Dirt Town: цена отказа от вокселей, heightfield/SDF/MPM и рекомендуемый гибрид физики и рендера |
| `743` | [743-main-documentation-reconciliation-20261210.md](743-main-documentation-reconciliation-20261210.md) | Полная сверка канона, индекса и ссылок с `main@b780234a`, результаты проверок и границы доказательств |
| — | [concept-and-lore/README.md](concept-and-lore/README.md) | Пакет проработки лора, двух экономик, саморепликации гребня и математических моделей |

## Тематический путеводитель по сериям

| Тематика | Номера отчётов |
|---|---|
| Исходное исследование жанра, выбор Bevy/WGSL, копка и многомасштабность | `01–09` |
| Полное обоснование архитектурных решений (ADR) | `10` |
| Первичные замеры навигации, мешинга, видимости, связности, DDA и raymarch | `11–26` |
| Взрывной полигон, газовые поля, дым, бюджет кадра и ранние ревью | `27–140` |
| Планы и сводные ревизии производительности, реестры документов | `118`, `199–200`, `238–246`, `263`, `279–281`, `302`, `314–321`, `389`, `427`, `444`, `499`, `508`, `609`, `625`, `717` |
| Редакторы воксельных моделей (Blender / MagicaVoxel / Blockbench / Effekseer) | `401–403` |
| Физическая лаборатория, конструктор, пипетка, разрезы, вода, сыпучие породы | `404–406`, `418`, `611–612`, `659`, `664`, `676–702`, `715` |
| Удержание завалов (`Settled` / `Rubble` / `Join`) и проверенные отказы (`*-rejected`) | `410–513` |
| Экономика, баланс производства, логистика краулеров, «Гребень», «Киль», «Скоба» | `245`, `525–547`, `672`, `744` |
| Навигация, трафик, двуногая/многоногая походка, живая опора и взрывы под стопами | `528–535`, `540–545`, `551–610`, `622–624`, `648–669`, `671`, `674–675`, `703`, `706–716` |
| Оптическая/пиксельная система UI, меню, док, иконки и визуальная приёмка | `522–523`, `548–550`, `596`, `602`, `616–621`, `626–647`, `660–661`, `665`, `667`, `670`, `673`, `704` |

## Таблица устранённых коллизий нумерации (672–703)

При параллельной работе веток оптимизации (`316`) и физической лаборатории возникло `30` пар отчётов с совпадающими номерами (`104`, `105`, `410`, `420–445`, `611`) и `2` файла без номера. Основные отчёты очереди `316` и ADR сохранили прежние номера, а параллельные материалы получили уникальные сквозные номера `672–703`:

| Новый № | Файл | Прежнее имя при создании |
|---:|---|---|
| `672` | [672-building-damage-and-repair.md](672-building-damage-and-repair.md) | `building-damage-and-repair.md` (без номера) |
| `673` | [673-ui-reference-mismatch-review-20261117.md](673-ui-reference-mismatch-review-20261117.md) | `ui-reference-mismatch-review-20261117.md` (без номера) |
| `674` | [674-terrain-routes-local-hulls.md](674-terrain-routes-local-hulls.md) | `104-terrain-routes-local-hulls.md` |
| `675` | [675-flat-route-poses.md](675-flat-route-poses.md) | `105-flat-route-poses.md` |
| `676` | [676-laboratory-events-and-structural-tests.md](676-laboratory-events-and-structural-tests.md) | `410-laboratory-events-and-structural-tests.md` |
| `677`..`702` | `677-live-laboratory-tools.md` … `702-recent-systems-review.md` | Лабораторно-физическая ветка `420`–`445` (`+257` к исходному номеру) |
| `703` | [703-custom-physics-alternatives-20261115.md](703-custom-physics-alternatives-20261115.md) | `611-custom-physics-alternatives-20261115.md` |

## Полный числовой реестр отчётов (01–757)

Всего в каталоге: **745** номерных `.md`-документа (диапазон `01–757`, дубликатов номеров `0`, ненумерованных отчётов `0`; пропуски номеров `24, 257–259, 341, 395, 477, 491, 502–503, 637, 667` исторические).

### 01–99: Фундамент, решения целиком, первичные замеры и ранний полигон (98)

| № | Документ и заголовок | Строк | Вложения |
|---:|---|---:|---|
| `01` | [01-verified-facts.md](01-verified-facts.md) — Проверенные факты | 857 | — |
| `02` | [02-research-notes.md](02-research-notes.md) — Ресёрч: смежный опыт и что он меняет | 279 | — |
| `03` | [03-engine.md](03-engine.md) — Движок: что даёт, чего не даёт, цикл итерации | 153 | — |
| `04` | [04-optimization.md](04-optimization.md) — Плейбук оптимизаций | 873 | — |
| `05` | [05-mining-and-terrain.md](05-mining-and-terrain.md) — Копка как экономика: что это меняет | 244 | — |
| `06` | [06-units-as-voxels.md](06-units-as-voxels.md) — Юниты как воксельные тома | 226 | — |
| `07` | [07-voxel-scale-and-shape.md](07-voxel-scale-and-shape.md) — Динамический размер воксела и сложные формы | 228 | — |
| `08` | [08-economy-and-factions.md](08-economy-and-factions.md) — Экономика, энергия, фракции | 313 | — |
| `09` | [09-gpu-compute.md](09-gpu-compute.md) — Вычисления на GPU: что можно, что нельзя и почему | 794 | — |
| `10` | [10-decisions-full.md](10-decisions-full.md) — Решения целиком: контекст, основание, цена, поправки | 33931 | — |
| `11` | [11-eikonal-bench.md](11-eikonal-bench.md) — Эйконал: первый замер вместо оценки | 320 | — |
| `12` | [12-meshing-bench.md](12-meshing-bench.md) — Мешинг: перемер на сценах, которые игра действительно порождает | 267 | — |
| `13` | [13-vision-bench.md](13-vision-bench.md) — Видимость: строка «не определён» закрыта замером | 199 | — |
| `14` | [14-connectivity-bench.md](14-connectivity-bench.md) — Связность: каскад ADR-055 в числах | 285 | — |
| `15` | [15-tick-bench.md](15-tick-bench.md) — Тик под нагрузкой: 5000 сущностей с непустыми фазами | 207 | — |
| `16` | [16-sustained-digging.md](16-sustained-digging.md) — Устойчивая копка: три подсистемы в одном прогоне | 182 | — |
| `17` | [17-raycast-bench.md](17-raycast-bench.md) — DDA: лучи разрешения попаданий | 148 | — |
| `18` | [18-storage-bench.md](18-storage-bench.md) — Хранение чанка: три раскладки | 112 | — |
| `19` | [19-remaining-bench.md](19-remaining-bench.md) — Оставшиеся строки бюджета: щиты, энергия, горячие чанки, пустоты | 208 | — |
| `20` | [20-measurement-machine.md](20-measurement-machine.md) — Машина, на которой сделаны все замеры | 137 | — |
| `21` | [21-render-bench.md](21-render-bench.md) — Рендер: марш по пирамиде занятости | 132 | — |
| `22` | [22-gpu-batching.md](22-gpu-batching.md) — Видеокарта: цена обращения, слияние операций, расчёт пачкой | 358 | — |
| `23` | [23-cut-shape.md](23-cut-shape.md) — Форма забоя: сколько стоит рваная стена | 94 | — |
| `25` | [25-march-ms.md](25-march-ms.md) — Марш луча в миллисекундах | 99 | — |
| `26` | [26-voxel-look.md](26-voxel-look.md) — Воксельный реализм: референсы и что из них взято | 113 | — |
| `27` | [27-blast-fields.md](27-blast-fields.md) — Полигон взрыва: проверка реализации | 203 | — |
| `28` | [28-goal-progress.md](28-goal-progress.md) — Доработка игрового среза, 2026-09-13 | 1120 | — |
| `29` | [29-code-review.md](29-code-review.md) — Проверка перед слиянием в main — 2026-09-14 | 58 | — |
| `30` | [30-physics-goal.md](30-physics-goal.md) — Следующий этап физики: согласованная цель | 385 | — |
| `31` | [31-problem-backlog.md](31-problem-backlog.md) — Бэклог проблем | 2469 | — |
| `32` | [32-range-performance.md](32-range-performance.md) — Производительность километрового полигона, 20 сентября 2026 | 140 | — |
| `33` | [33-range-spikes.md](33-range-spikes.md) — Полигон: длинные приказы и пики взрывов | 187 | — |
| `34` | [34-smoke-and-rays.md](34-smoke-and-rays.md) — Крупный дым и стоимость света восьми облаков | 135 | — |
| `35` | [35-streaming-patches.md](35-streaming-patches.md) — Передача изменившихся полос карты | 82 | — |
| `36` | [36-bounded-routes.md](36-bounded-routes.md) — Ограниченный поиск и исполнение маршрута | 68 | — |
| `37` | [37-placement-preview.md](37-placement-preview.md) — Проверяемая расстановка без пересоздания карты | 60 | — |
| `38` | [38-range-sectors.md](38-range-sectors.md) — Участки единого полигона | 89 | — |
| `39` | [39-fire-and-stream-weapons.md](39-fire-and-stream-weapons.md) — Огонь и поточное оружие полигона | 56 | — |
| `40` | [40-unit-heat.md](40-unit-heat.md) — Нагрев техники на полигоне | 43 | — |
| `41` | [41-heat-exchange.md](41-heat-exchange.md) — Тепловой контакт мира и техники | 74 | — |
| `42` | [42-unit-combustion.md](42-unit-combustion.md) — Конечное горючее и пожар моторного отсека | 96 | — |
| `43` | [43-supports-and-detachment.md](43-supports-and-detachment.md) — Опоры и отделение частей полигона | 124 | — |
| `44` | [44-range-battle.md](44-range-battle.md) — Бой отрядов на полигоне | 115 | — |
| `45` | [45-range-frame-budget.md](45-range-frame-budget.md) — Полигон: расчёт опор, попадания и бюджет кадра | 145 | — |
| `46` | [46-range-cache-and-clearance.md](46-range-cache-and-clearance.md) — Полигон: кэши опор и дыма, проверка габарита | 203 | — |
| `47` | [47-range-flicker.md](47-range-flicker.md) — Мерцание танков и фона полигона | 93 | — |
| `48` | [48-range-interactions.md](48-range-interactions.md) — Паузы при расстановке, сбросе и смене участка | 123 | — |
| `49` | [49-local-terrain-reset.md](49-local-terrain-reset.md) — Локальная правка геометрии и сброс повреждённого мира | 70 | — |
| `50` | [50-content-effects-and-balance.md](50-content-effects-and-balance.md) — Фугас, сталь и читаемость струй | 57 | — |
| `51` | [51-flame-stream-and-attack-range.md](51-flame-stream-and-attack-range.md) — Струя огнемёта и дальность приказа | 55 | — |
| `52` | [52-tank-blast-landing.md](52-tank-blast-landing.md) — P-54: толчок и посадка танка от фугаса под корпусом | 44 | — |
| `53` | [53-world-battle-placement.md](53-world-battle-placement.md) — P-55: бой на километровой карте | 37 | — |
| `54` | [54-battle-pursuit-range.md](54-battle-pursuit-range.md) — P-56: преследование на большой карте | 32 | — |
| `55` | [55-crater-contact-and-floor.md](55-crater-contact-and-floor.md) — P-54/P-45: посадка у кратера и чтение высоты грунта | 40 | — |
| `56` | [56-solo-weapon-range.md](56-solo-weapon-range.md) — P-56: дальность в одиночном полигоне | 14 | — |
| `57` | [57-hull-contact-shove.md](57-hull-contact-shove.md) — P-54: передача толчка между машинами | 30 | — |
| `58` | [58-hull-motor-contact.md](58-hull-motor-contact.md) — P-54: передача толчка при упоре двигателя в танк | 22 | — |
| `59` | [59-walker-forest-and-hill.md](59-walker-forest-and-hill.md) — P-60/P-61/P-41: лес и склон для шагохода | 34 | — |
| `60` | [60-responsive-orders-and-hull-routes.md](60-responsive-orders-and-hull-routes.md) — P-63: пересчёт пути у машины и смена приказа | 17 | — |
| `61` | [61-kinetic-shell.md](61-kinetic-shell.md) — P-64: бронебойный снаряд на полигоне | 20 | — |
| `62` | [62-track-dust.md](62-track-dust.md) — P-65: пыль у гусениц | 20 | — |
| `63` | [63-laser-beam.md](63-laser-beam.md) — P-39: лазер полигона | 19 | — |
| `64` | [64-shell-gas-tempo.md](64-shell-gas-tempo.md) — P-51: темп огня и дыма малого фугаса | 55 | — |
| `65` | [65-shell-smoke-silhouette.md](65-shell-smoke-silhouette.md) — P-51: просветы большого дыма | 37 | — |
| `66` | [66-flame-tongues.md](66-flame-tongues.md) — Огнемёт: рваная струя вместо цепочки кубиков | 31 | — |
| `67` | [67-machine-gun-tracers.md](67-machine-gun-tracers.md) — Пулемёт: короткий читаемый трассер | 27 | — |
| `68` | [68-segment-armor-wear.md](68-segment-armor-wear.md) — Вмятины на навесной броне | 27 | — |
| `69` | [69-fire-radiance-continuity.md](69-fire-radiance-continuity.md) — Непрерывная яркость пламени | 21 | — |
| `70` | [70-kinetic-ricochet.md](70-kinetic-ricochet.md) — P-64: скользящий удар бронебойного снаряда по стали | 41 | — |
| `71` | [71-battle-ai.md](71-battle-ai.md) — AI противника в режиме боя | 49 | — |
| `72` | [72-reset-and-performance-audit.md](72-reset-and-performance-audit.md) — Сброс повреждений и аудит производительности после боевого AI | 81 | — |
| `73` | [73-range-reset-templates.md](73-range-reset-templates.md) — Повторная сборка юнитов при сбросе полигона | 47 | — |
| `74` | [74-compact-terrain-upload.md](74-compact-terrain-upload.md) — Компактная отправка изменённого рельефа на GPU | 55 | — |
| `75` | [75-weapon-impact-visuals.md](75-weapon-impact-visuals.md) — Визуал попаданий фугаса и энергопушки | 31 | — |
| `76` | [76-battle-occupancy-and-debris.md](76-battle-occupancy-and-debris.md) — Стоимость теней машин и осевших обломков в бою | 55 | — |
| `77` | [77-convoy-contact-and-armor-audit.md](77-convoy-contact-and-armor-audit.md) — Контакт двух движущихся машин и проверка брони фугасом | 62 | — |
| `78` | [78-spatial-motion-order.md](78-spatial-motion-order.md) — Пространственный порядок движения машин | 28 | — |
| `79` | [79-wreck-marker-batch.md](79-wreck-marker-batch.md) — Пакетное удаление старых записей обломков | 18 | — |
| `80` | [80-settled-query-mask.md](80-settled-query-mask.md) — Индекс опор обломков без сортировки ячеек запроса | 30 | — |
| `81` | [81-capture-local-map.md](81-capture-local-map.md) — Подготовленное преобразование координат для захвата взрыва | 39 | — |
| `82` | [82-range-crossroads-and-shield.md](82-range-crossroads-and-shield.md) — Перекрёсток полигона и видимый энергетический щит | 9 | — |
| `83` | [83-range-viaduct.md](83-range-viaduct.md) — Эстакада на дальнем перегоне | 9 | — |
| `84` | [84-timber-depot.md](84-timber-depot.md) — Лесной склад на северном перегоне | 9 | — |
| `85` | [85-viaduct-supports.md](85-viaduct-supports.md) — Эстакада: опоры, бортики и очередь обрушения | 23 | — |
| `86` | [86-viaduct-performance.md](86-viaduct-performance.md) — Эстакада: стоимость материалов и сборки обломков | 26 | — |
| `87` | [87-motion-and-road-queries.md](87-motion-and-road-queries.md) — Движение: контакты подвески и отрезки дорог | 46 | — |
| `88` | [88-blast-and-fragment-bounds.md](88-blast-and-fragment-bounds.md) — Захват взрыва и габариты обломков | 40 | — |
| `89` | [89-debris-query-words.md](89-debris-query-words.md) — Битовые запросы опор и геометрия обломков | 90 | — |
| `90` | [90-capture-segment-candidates.md](90-capture-segment-candidates.md) — Сегменты машин при захвате взрыва | 88 | — |
| `91` | [91-collapse-islands.md](91-collapse-islands.md) — Отделение островов без повторного обхода графа | 121 | — |
| `92` | [92-search-start-pose.md](92-search-start-pose.md) — Поиск пути после смещения корпуса | 92 | — |
| `93` | [93-partial-route-frontier.md](93-partial-route-frontier.md) — Конец частичного пути на открытом фронте | 128 | — |
| `94` | [94-route-waiting-and-braking.md](94-route-waiting-and-braking.md) — Ожидание прохода и торможение перед точками маршрута | 108 | — |
| `95` | [95-recovery-state-and-contact-exits.md](95-recovery-state-and-contact-exits.md) — Восстановление выхода из застревания и разделяющая ось контакта | 97 | — |
| `96` | [96-navigation-probe-work.md](96-navigation-probe-work.md) — Повторные проверки грунта в навигации | 91 | — |
| `97` | [97-collapse-anchor-index.md](97-collapse-anchor-index.md) — Производный индекс поиска опор | 73 | — |
| `98` | [98-flat-collapse-adjacency.md](98-flat-collapse-adjacency.md) — Плоский кэш контактов графа обрушения | 74 | — |
| `99` | [99-range-column-sky.md](99-range-column-sky.md) — Пустое небо при холодной сборке полигона | 68 | — |

### 100–199: Дальнобойный рендер карты, профилирование кадра и сквозные ревью (100)

| № | Документ и заголовок | Строк | Вложения |
|---:|---|---:|---|
| `100` | [100-anchor-candidate-pass.md](100-anchor-candidate-pass.md) — Один проход по кандидатам опор | 61 | — |
| `101` | [101-collapse-traversal-marks.md](101-collapse-traversal-marks.md) — Метки обхода при поиске опор | 57 | — |
| `102` | [102-packed-anchor-chunks.md](102-packed-anchor-chunks.md) — Упакованный индекс чанков без прямой опоры | 55 | — |
| `103` | [103-hump-contact-weights.md](103-hump-contact-weights.md) — Коэффициенты подъёма гусеницы | 60 | — |
| `104` | [104-direct-anchor-shortcut.md](104-direct-anchor-shortcut.md) — Прямой контакт с подтверждённой опорой | 54 | — |
| `105` | [105-map-camera-flicker.md](105-map-camera-flicker.md) — Камера километрового полигона и мерцание при перемещении | 35 | — |
| `106` | [106-stock-weapon-balance.md](106-stock-weapon-balance.md) — Проверка мощности штатного оружия при масштабе 1× | 35 | — |
| `107` | [107-continuous-map-rendering.md](107-continuous-map-rendering.md) — Непрерывный дальний вид километрового полигона | 110 | — |
| `108` | [108-camera-shadow-cache.md](108-camera-shadow-cache.md) — Кэш теневых ячеек при перемещении камеры | 82 | — |
| `109` | [109-mega-review.md](109-mega-review.md) — Сквозное ревью архитектуры, исправления и оптимизация | 610 | — |
| `110` | [110-rts-range-hud.md](110-rts-range-hud.md) — Игровое управление полигоном | 80 | — |
| `111` | [111-battle-160fps.md](111-battle-160fps.md) — Бой полигона: аудит цели 160 FPS | 49 | — |
| `112` | [112-group-move-latency.md](112-group-move-latency.md) — Массовый приказ: задержка клика и стоимость маршрутов | 36 | — |
| `113` | [113-large-battle-search-and-shadows.md](113-large-battle-search-and-shadows.md) — Большой бой: поиск пауков и тени вне камеры | 19 | — |
| `114` | [114-late-battle-debris.md](114-late-battle-debris.md) — Поздний бой: стоимость обломков и поиска пути | 16 | — |
| `115` | [115-route-search-tables.md](115-route-search-tables.md) — Таблицы поиска маршрута в большом бою | 12 | — |
| `116` | [116-occupancy-integer-sort.md](116-occupancy-integer-sort.md) — Сортировка занятости вокселей в большом бою | 15 | — |
| `117` | [117-world-battle-165-audit.md](117-world-battle-165-audit.md) — Бой 30 на 30: CPU-узкое место и бюджет 165 FPS | 188 | — |
| `118` | [118-world-battle-performance-backlog.md](118-world-battle-performance-backlog.md) — Производительность боя на всей карте: аудит и отдельный бэклог | 5627 | — |
| `119` | [119-selection-and-laser-regressions.md](119-selection-and-laser-regressions.md) — Рамки выделения, обломки, лазер и контакт ступней | 98 | — |
| `120` | [120-performance-observability-review.md](120-performance-observability-review.md) — Оптимизация боя: что подтверждено и почему диагностика буксовала | 237 | — |
| `121` | [121-parallel-battle-feet.md](121-parallel-battle-feet.md) — Параллельная обработка ног в бою ИИ против ИИ | 128 | — |
| `122` | [122-air-material-battle-performance.md](122-air-material-battle-performance.md) — Пустые ячейки не вычисляют процедурный материал | 118 | — |
| `123` | [123-debris-hull-candidates.md](123-debris-hull-candidates.md) — Отклонённая оптимизация обломков и контроль фокуса окна | 162 | — |
| `124` | [124-physics-worker-observability.md](124-physics-worker-observability.md) — Физические задачи в нативном профиле боя — ADR-530 | 176 | — |
| `125` | [125-performance-priority-review.md](125-performance-priority-review.md) — Повторный обзор производительности боя, 03.10.2026 | 142 | — |
| `126` | [126-fragment-history-and-rejected-physics.md](126-fragment-history-and-rejected-physics.md) — История поз обломков и отклонённые эксперименты — ADR-532 | 114 | — |
| `127` | [127-laser-and-thermal-worker-observability.md](127-laser-and-thermal-worker-observability.md) — Лазер и тепловые задачи в профиле боя — ADR-533 | 150 | — |
| `128` | [128-stall-slices-and-realtime-acceptance.md](128-stall-slices-and-realtime-acceptance.md) — Долгие тики обычного боя и приёмка без потери времени — ADR-534 | 132 | — |
| `129` | [129-phase-ring-stall-capture.md](129-phase-ring-stall-capture.md) — Ограниченный захват фаз вокруг медленного тика — ADR-535 | 128 | — |
| `130` | [130-fast-fragment-lookups.md](130-fast-fragment-lookups.md) — Таблицы ID обломков в рендере — ADR-536 | 108 | — |
| `131` | [131-rotated-armour-wave-aliasing.md](131-rotated-armour-wave-aliasing.md) — Регулярная решётка после сильного взрыва — ADR-537 | 105 | — |
| `132` | [132-fragment-render-bounds.md](132-fragment-render-bounds.md) — Размер рисунка обломков и физические габариты — ADR-538 | 91 | — |
| `133` | [133-game-fragment-lifecycle.md](133-game-fragment-lifecycle.md) — Форма и вращение обломков в игровом окне — ADR-539 | 85 | — |
| `134` | [134-performance-review-and-frame-triggers.md](134-performance-review-and-frame-triggers.md) — Повторный обзор оптимизации и пробелы диагностики — ADR-540 | 182 | — |
| `135` | [135-render-source-frame-timeline.md](135-render-source-frame-timeline.md) — Повторный обзор: привязка CPU-рендера к исходному кадру — ADR-541 | 173 | — |
| `136` | [136-render-worker-calls-and-workload.md](136-render-worker-calls-and-workload.md) — Обзор наблюдаемости: реальные render-вызовы и объём работы — ADR-542 | 162 | — |
| `137` | [137-lagging-terrain-journal.md](137-lagging-terrain-journal.md) — Уплотнение журнала terrain при отстающем рендере — ADR-543 | 140 | — |
| `138` | [138-render-trace-duration-budget.md](138-render-trace-duration-budget.md) — ADR-544 — позднее покрытие диагностической трассы рендера | 114 | — |
| `139` | [139-render-prepare-system-calls.md](139-render-prepare-system-calls.md) — Actual Bevy system calls в подготовке рендера — ADR-545 | 157 | — |
| `140` | [140-parallel-unit-poses-and-compute-pool.md](140-parallel-unit-poses-and-compute-pool.md) — ADR-546 — параллельные позы юнитов и проверка compute pool | 123 | — |
| `141` | [141-parallel-combustion-contacts.md](141-parallel-combustion-contacts.md) — ADR-547 — общий снимок геометрии и параллельные контакты горения | 142 | — |
| `142` | [142-debris-support-lower-bound.md](142-debris-support-lower-bound.md) — ADR-548 — точный ранний отсев запросов крыши | 137 | — |
| `143` | [143-parallel-unit-conduction.md](143-parallel-unit-conduction.md) — ADR-549 — параллельные чтения теплопроводности юнитов | 152 | — |
| `144` | [144-dense-parallel-fragment-poses.md](144-dense-parallel-fragment-poses.md) — Плотные слоты и параллельная подготовка поз обломков — ADR-550 | 120 | — |
| `145` | [145-packed-parallel-shadow-union.md](145-packed-parallel-shadow-union.md) — Параллельная упаковка и точное слияние теней юнитов — ADR-551 | 130 | — |
| `146` | [146-parallel-shadow-union.md](146-parallel-shadow-union.md) — Параллельное слияние масок теней — ADR-552 | 125 | — |
| `147` | [147-parallel-fire-geometry.md](147-parallel-fire-geometry.md) — Подготовка слоёв огня и дыма — ADR-553 | 171 | — |
| `148` | [148-local-rubble-proofs-and-build-provenance.md](148-local-rubble-proofs-and-build-provenance.md) — ADR-554 — локальные доказательства под корпусом и проверяемые сборки | 195 | — |
| `149` | [149-parallel-rubble-preparation.md](149-parallel-rubble-preparation.md) — ADR-555 — параллельная подготовка навигационных обломков | 151 | — |
| `150` | [150-wake-query-experiments-and-frame-cadence.md](150-wake-query-experiments-and-frame-cadence.md) — ADR-556 — проверка параллельных кандидатов и распределение кадров | 155 | — |
| `151` | [151-main-thread-tick-coordinator.md](151-main-thread-tick-coordinator.md) — ADR-557 — координатор тика вне общего render compute executor | 147 | — |
| `152` | [152-goal-clearance-and-pursuit-attribution.md](152-goal-clearance-and-pursuit-attribution.md) — ADR-558 — дешёвая проверка цели и наблюдаемое перестроение маршрута | 141 | — |
| `153` | [153-sweep-prefix-work-and-rejected-geometry-indices.md](153-sweep-prefix-work-and-rejected-geometry-indices.md) — Короткий sweep prefix и отклонённые geometry optimizations | 112 | — |
| `154` | [154-dense-fragment-history-and-rejected-picture-pool.md](154-dense-fragment-history-and-rejected-picture-pool.md) — ADR-560 — плотная история поз в параллельной подготовке обломков | 110 | — |
| `155` | [155-settled-contact-work-partition.md](155-settled-contact-work-partition.md) — ADR-561 — подготовка входов параллельного contact index | 140 | — |
| `156` | [156-camera-streaming-without-battle-pauses.md](156-camera-streaming-without-battle-pauses.md) — Камера без многосекундной остановки боя | 192 | — |
| `157` | [157-parallel-physics-experiments-and-os-pressure.md](157-parallel-physics-experiments-and-os-pressure.md) — Параллельная физика: отвергнутые варианты и диагностика внешней нагрузки | 184 | — |
| `158` | [158-reuse-phase-fragment-bounds.md](158-reuse-phase-fragment-bounds.md) — ADR-564 — повторное использование параллельно рассчитанных границ обломков | 158 | — |
| `159` | [159-worker-distribution-and-caller-details.md](159-worker-distribution-and-caller-details.md) — ADR-565 — видеть последовательную подготовку и распределение заданий | 134 | — |
| `160` | [160-local-route-inputs-and-build-context.md](160-local-route-inputs-and-build-context.md) — ADR-566: лишние входы локальных поисков и контекст сборок | 106 | — |
| `161` | [161-battle-damage-pool-pressure.md](161-battle-damage-pool-pressure.md) — ADR-567: урон, защита тяжёлых юнитов и свободное управление | 112 | — |
| `162` | [162-fracture-admission.md](162-fracture-admission.md) — ADR-568: резервирование обломков и подтверждение остановки урона | 104 | — |
| `163` | [163-connected-fracture-reservations.md](163-connected-fracture-reservations.md) — ADR-569: связные резервы повреждения под давлением debris pool | 107 | — |
| `164` | [164-settled-debris-storage.md](164-settled-debris-storage.md) — ADR-570 — отдельная вместимость осевших обломков | 178 | — |
| `165` | [165-collapse-gathering-and-backlog-attribution.md](165-collapse-gathering-and-backlog-attribution.md) — ADR-571 — сбор больших обломков и атрибуция очереди обрушений | 142 | — |
| `166` | [166-kinetic-contact-effects.md](166-kinetic-contact-effects.md) — ADR-572 — эффект бронебойного контакта | 60 | — |
| `167` | [167-strategic-projectile-markers.md](167-strategic-projectile-markers.md) — ADR-573 — экранные метки летящих снарядов | 77 | — |
| `168` | [168-t2-canister-artillery.md](168-t2-canister-artillery.md) — Артиллерия T2 с картечью | 96 | — |
| `169` | [169-world-ai-complete-roster.md](169-world-ai-complete-roster.md) — Полный состав общего боя ИИ | 110 | — |
| `170` | [170-new-combat-verification.md](170-new-combat-verification.md) — Проверка нового вооружения и общего боя | 172 | — |
| `171` | [171-section-admission-capacity.md](171-section-admission-capacity.md) — Ёмкость обломков при отделении секций | 164 | — |
| `172` | [172-fair-battle-wave-admission.md](172-fair-battle-wave-admission.md) — P-76: обслуживание конкурирующих волн, ADR-578 | 106 | — |
| `173` | [173-free-range-and-wake-admission.md](173-free-range-and-wake-admission.md) — Свободный полигон и проверка пробуждения обломков | 124 | — |
| `174` | [174-resumable-kinetic-contacts.md](174-resumable-kinetic-contacts.md) — Продолжение бронебойного попадания под давлением пула | 145 | — |
| `175` | [175-resumable-machine-gun-contacts.md](175-resumable-machine-gun-contacts.md) — Продолжение пулемётного попадания, 05.10.2026 | 118 | — |
| `176` | [176-t2-five-tank-defense.md](176-t2-five-tank-defense.md) — T2 против пяти танков, 05.10.2026 | 104 | — |
| `177` | [177-spider-reactor-qualification.md](177-spider-reactor-qualification.md) — Неподвижный паук: реактор и ответный огонь, 05.10.2026 | 108 | — |
| `178` | [178-spider-laser-ground-sweep.md](178-spider-laser-ground-sweep.md) — P-83: проход осадного лазера от поверхности к цели (ADR-584) | 107 | — |
| `179` | [179-laser-firing-positions.md](179-laser-firing-positions.md) — P-76: полезная позиция осадного лазера и классы контактов (ADR-585) | 113 | — |
| `180` | [180-heavy-cluster-artillery.md](180-heavy-cluster-artillery.md) — Тяжёлая артиллерия T2 и навесной сплэш — ADR-586 | 149 | — |
| `181` | [181-spider-continuous-siege-laser.md](181-spider-continuous-siege-laser.md) — Непрерывное прожигание и медленный перенос лазера паука — ADR-588 | 146 | — |
| `182` | [182-stock-template-integrity.md](182-stock-template-integrity.md) — Целостность и заполнение штатных моделей — ADR-589 | 124 | — |
| `183` | [183-steep-contact-recovery.md](183-steep-contact-recovery.md) — ADR-590 — выход повреждённого танка и сохранение обхода | 107 | — |
| `184` | [184-crowded-wave-budgets.md](184-crowded-wave-budgets.md) — ADR-591 — очередь волн не теряет малый бюджет | 85 | — |
| `185` | [185-burst-admission-diagnostics.md](185-burst-admission-diagnostics.md) — ADR-592 — причины ожидания огня и допуск полного залпа | 134 | — |
| `186` | [186-wave-phase-admission.md](186-wave-phase-admission.md) — ADR-593 — один пересчёт вместимости на фазу волн | 138 | — |
| `187` | [187-ground-resume-geometry.md](187-ground-resume-geometry.md) — ADR-594 — повтор грунта без подготовки всех юнитов | 148 | — |
| `188` | [188-ground-melt-admission.md](188-ground-melt-admission.md) — ADR-595 — вместимость плавления грунта | 138 | — |
| `189` | [189-local-terrain-sweeps.md](189-local-terrain-sweeps.md) — ADR-596 — параллельный рельеф локального поиска | 181 | — |
| `190` | [190-rubble-support-scopes.md](190-rubble-support-scopes.md) — ADR-597 — скрытые этапы карты обломков | 107 | — |
| `191` | [191-rubble-query-reach.md](191-rubble-query-reach.md) — ADR-598 — индекс только для фактических запросов опоры | 116 | — |
| `192` | [192-parallel-camera-strips.md](192-parallel-camera-strips.md) — ADR-599 — параллельные входящие полосы камеры | 101 | — |
| `193` | [193-camera-publication-cache.md](193-camera-publication-cache.md) — ADR-600 — диагностика камеры и сохранение actor cache | 117 | — |
| `194` | [194-moving-model-interface.md](194-moving-model-interface.md) — Прорези при повороте башни — ADR-601 | 90 | — |
| `195` | [195-battle-contact-continuations.md](195-battle-contact-continuations.md) — ADR-602: продолжения урона внутри боевой волны | 119 | — |
| `196` | [196-siege-laser-admission.md](196-siege-laser-admission.md) — ADR-603: расплавление лазера в перегруженном бою | 131 | — |
| `197` | [197-artillery-elevation.md](197-artillery-elevation.md) — Артиллерия: наклон оружия и начальная скорость | 101 | — |
| `198` | [198-artillery-interception.md](198-artillery-interception.md) — Артиллерийское упреждение движущейся цели | 84 | — |
| `199` | [199-engine-performance-audit.md](199-engine-performance-audit.md) — Производительность игры и общая архитектура движка | 402 | — |

### 200–299: Планы производительности, миграция экономики и пакетные доказательства опор (97)

| № | Документ и заголовок | Строк | Вложения |
|---:|---|---:|---|
| `200` | [200-engine-performance-plan.md](200-engine-performance-plan.md) — План общего движка: производительность, устойчивость и сценарии как данные | 1434 | — |
| `201` | [201-engine-performance-first-implementation.md](201-engine-performance-first-implementation.md) — Первое внедрение плана производительности движка | 80 | — |
| `202` | [202-engine-wave-lazy-geometry.md](202-engine-wave-lazy-geometry.md) — Второй пакет производительности: подготовка геометрии волн по фактическим контактам | 57 | — |
| `203` | [203-engine-ground-continuations.md](203-engine-ground-continuations.md) — Грунтовые продолжения волн без повторной подготовки корпусов | 58 | — |
| `204` | [204-engine-rubble-rectangle-index.md](204-engine-rubble-rectangle-index.md) — Точные запросы навигации по карте обломков | 65 | — |
| `205` | [205-engine-debris-hull-index.md](205-engine-debris-hull-index.md) — Поиск корпуса для толчка и пробуждения обломков | 74 | — |
| `206` | [206-engine-roof-support-queries.md](206-engine-roof-support-queries.md) — Поиск опоры на корпусах: отклонённый прототип | 82 | — |
| `207` | [207-engine-compact-wake-actions.md](207-engine-compact-wake-actions.md) — Компактный список действий пробуждения обломков | 64 | — |
| `208` | [208-engine-translation-experiments.md](208-engine-translation-experiments.md) — Проверка хранения и сбора результатов движения обломков | 71 | — |
| `209` | [209-engine-shared-order-handler.md](209-engine-shared-order-handler.md) — Общая валидация и применение боевых приказов | 66 | — |
| `210` | [210-engine-command-receipts.md](210-engine-command-receipts.md) — Общий вход приказов и ограниченная запись их исполнения | 78 | — |
| `211` | [211-engine-command-runtime.md](211-engine-command-runtime.md) — Ограниченная доставка внешних боевых приказов | 63 | — |
| `212` | [212-engine-ai-plan-delivery.md](212-engine-ai-plan-delivery.md) — Доставка целого плана ИИ и подтверждение исполнения | 73 | — |
| `213` | [213-engine-command-checkpoint.md](213-engine-command-checkpoint.md) — Переносимый checkpoint общего владельца команд | 73 | — |
| `214` | [214-engine-ai-decision-replay.md](214-engine-ai-decision-replay.md) — фазовые решения ИИ и воспроизведение без policy | 176 | — |
| `215` | [215-engine-performance-review.md](215-engine-performance-review.md) — Повторный анализ производительности игры и общего движка | 486 | — |
| `216` | [216-engine-hud-read-model.md](216-engine-hud-read-model.md) — общий снимок состояния для HUD и миникарты | 153 | — |
| `217` | [217-engine-panel-read-model.md](217-engine-panel-read-model.md) — панель на модели чтения и диагностика по запросу | 150 | — |
| `218` | [218-engine-rubble-flank-queries.md](218-engine-rubble-flank-queries.md) — Пространственный отбор корпусов при построении завалов | 102 | — |
| `219` | [219-engine-fragment-geometry-table.md](219-engine-fragment-geometry-table.md) — Предвычисленная геометрия малых фрагментов: отклонённый прототип | 79 | — |
| `220` | [220-engine-fragment-identity-transforms.md](220-engine-fragment-identity-transforms.md) — Пропуск тождественных преобразований границ фрагмента | 137 | — |
| `221` | [221-engine-settings-read-model.md](221-engine-settings-read-model.md) — Настройки через модель чтения общего движка | 177 | — |
| `222` | [222-engine-motion-commands.md](222-engine-motion-commands.md) — Изменение ходовой через общий командный вход | 164 | — |
| `223` | [223-engine-debris-commands.md](223-engine-debris-commands.md) — Параметры обломков через общий командный вход | 173 | — |
| `224` | [224-engine-material-commands.md](224-engine-material-commands.md) — Прочность и плавление материалов через общий движок | 158 | — |
| `225` | [225-engine-density-commands.md](225-engine-density-commands.md) — Плотность материалов и сохранение уже учтённой материи | 149 | — |
| `226` | [226-engine-weapon-commands.md](226-engine-weapon-commands.md) — Настройки оружия через общий движок и восстановление боя | 175 | — |
| `227` | [227-engine-battle-lifecycle-commands.md](227-engine-battle-lifecycle-commands.md) — Подготовленный бой через общий командный вход | 151 | — |
| `228` | [228-engine-ai-configuration-commands.md](228-engine-ai-configuration-commands.md) — Настройки ИИ и отмена планов через общий движок | 155 | — |
| `229` | [229-engine-manual-gun-commands.md](229-engine-manual-gun-commands.md) — Ручное орудие через общий командный вход | 177 | — |
| `230` | [230-engine-world-reset-lifecycle.md](230-engine-world-reset-lifecycle.md) — Согласованный сброс мира, поколения и очереди команд | 199 | — |
| `231` | [231-engine-owned-unit-geometry.md](231-engine-owned-unit-geometry.md) — Собственные снимки геометрии юнитов для сборки повреждённых моделей | 262 | — |
| `232` | [232-engine-owned-terrain-rows.md](232-engine-owned-terrain-rows.md) — Собственные ограниченные строки рельефа для подгрузки окна | 277 | — |
| `233` | [233-artillery-terrain-energy.md](233-artillery-terrain-energy.md) — Артиллерия разрушает грунт при попадании в машину | 151 | — |
| `234` | [234-artillery-terrain-admission.md](234-artillery-terrain-admission.md) — Воронки артиллерии при насыщении физических очередей | 239 | — |
| `235` | [235-artillery-surface-blast.md](235-artillery-surface-blast.md) — Поверхностный взрыв артиллерии не должен исчезать в прочной стене | 132 | — |
| `236` | [236-rubble-column-sorting.md](236-rubble-column-sorting.md) — Оптимизация сортировки карты обломков — 09.10.2026 | 138 | — |
| `237` | [237-explosion-batch-latency.md](237-explosion-batch-latency.md) — Почему разрушение после взрыва растягивается — 09.10.2026 | 218 | — |
| `238` | [238-plans-status-and-next-steps.md](238-plans-status-and-next-steps.md) — Что осталось по всем планам — ревизия 238, 09.10.2026 | 212 | — |
| `239` | [239-mega-review-october.md](239-mega-review-october.md) — Мега-ревью игры, 09.10.2026 (анализ 239): два ядра, физика, баланс, играбельность | 603 | — |
| `240` | [240-improvement-plan.md](240-improvement-plan.md) — Итоговый план улучшений после ревью 239 и сводки 238 — актуализация 15.10.2026 | 944 | — |
| `241` | [241-parallelism-and-gpu.md](241-parallelism-and-gpu.md) — 241. Параллелизм и видеокарта для тика боя: разбор | 139 | — |
| `242` | [242-plans-status-after-main-update.md](242-plans-status-after-main-update.md) — Остатки всех планов после обновления main — 10.10.2026, ревизия 242 | 162 | — |
| `243` | [243-canister-debris-stability.md](243-canister-debris-stability.md) — Картечь: зависающие обломки и цена изображения — 10.10.2026 | 204 | — |
| `244` | [244-main-performance-review.md](244-main-performance-review.md) — Ревью изменений main: корректность и задержки — 10.10.2026 | 648 | — |
| `245` | [245-economy-port-plan.md](245-economy-port-plan.md) — перенос экономики копки в `BlastRange` (этап H3) | 278 | — |
| `246` | [246-main-update-review.md](246-main-update-review.md) — Повторное ревью main после обновления — 11.10.2026 | 305 | — |
| `247` | [247-main-economy-pressure-review.md](247-main-economy-pressure-review.md) — Повторная проверка main и предельных случаев экономики — 11.10.2026 | 248 | — |
| `248` | [248-main-production-placement-review.md](248-main-production-placement-review.md) — Повторная проверка main: геометрия выпуска — 11.10.2026 | 242 | — |
| `249` | [249-main-mining-bitrows-review.md](249-main-mining-bitrows-review.md) — Повторная проверка main: пустой забой и общая копка — 11.10.2026 | 216 | — |
| `250` | [250-coarse-continuation.md](250-coarse-continuation.md) — продолжение дальнего поиска по тикам (EP-08, ADR-680) | 160 | — |
| `251` | [251-instant-blasts.md](251-instant-blasts.md) — Мгновенный взрыв: куда уходило время залпа — 11.10.2026 | 214 | — |
| `252` | [252-main-navigation-blasts-review.md](252-main-navigation-blasts-review.md) — Повторное ревью main: навигация, взрывы и копка — 11.10.2026 | 617 | — |
| `253` | [253-main-contact-prefix-review.md](253-main-contact-prefix-review.md) — Повторная проверка main: подготовка контактов взрывов | 257 | — |
| `254` | [254-main-felling-and-coarse-review.md](254-main-felling-and-coarse-review.md) — Повторная проверка main: потеря валки в бою и подготовка навигации | 257 | — |
| `255` | [255-all-unit-tree-review.md](255-all-unit-tree-review.md) — повторная проверка разрушения деревьев всеми юнитами | 138 | — |
| `256` | [256-felling-contact-frontier.md](256-felling-contact-frontier.md) — компактная очередь контактной валки | 252 | — |
| `260` | [260-salvo-peaks.md](260-salvo-peaks.md) — пиковые тики залпа: точные ускорения волны, обвала и дренажа | 175 | — |
| `261` | [261-fine-start-and-hand-over.md](261-fine-start-and-hand-over.md) — начала детального поиска, передача от дальнего и Spider 22 (ADR-691) | 170 | — |
| `262` | [262-soil-destruction-and-fracture-cost.md](262-soil-destruction-and-fracture-cost.md) — Земля под огнём: объём разрушения и цена обработки | 309 | — |
| `263` | [263-whole-engine-performance-audit.md](263-whole-engine-performance-audit.md) — Общий аудит производительности: стоимость тика, кадра и отдельных операций | 584 | [263-performance-ranking.csv](263-performance-ranking.csv) |
| `264` | [264-motion-navigation-column-batches.md](264-motion-navigation-column-batches.md) — Движение и навигация: пакетное чтение столбцов | 191 | [264-motion-navigation-timings.csv](264-motion-navigation-timings.csv) |
| `265` | [265-walker-columns-and-support-proofs.md](265-walker-columns-and-support-proofs.md) — Движение: столбцы под стопами и доказательство ровной опоры | 162 | [265-motion-navigation-timings.csv](265-motion-navigation-timings.csv) |
| `266` | [266-navigation-row-proofs.md](266-navigation-row-proofs.md) — Навигация: точные проверки строк под корпусом | 159 | [266-navigation-row-timings.csv](266-navigation-row-timings.csv) |
| `267` | [267-rubble-row-maxima.md](267-rubble-row-maxima.md) — Карта завалов: точные максимумы без сортировки всех повторов | 178 | [267-rubble-row-timings.csv](267-rubble-row-timings.csv) |
| `268` | [268-blast-latency-and-row-batching.md](268-blast-latency-and-row-batching.md) — Скорость воронок и пакетная обработка волн | 209 | — |
| `269` | [269-laser-frames-and-fire-gains.md](269-laser-frames-and-fire-gains.md) — Нагрузка после быстрых воронок: лазерный ореол и огонь | 193 | — |
| `270` | [270-common-fragment-geometry.md](270-common-fragment-geometry.md) — Общая геометрия обломков: малые маски и слоистые кучи | 213 | — |
| `271` | [271-blast-contact-geometry-and-frame-peaks.md](271-blast-contact-geometry-and-frame-peaks.md) — Геометрия контактов взрыва и критический путь длинных кадров | 141 | — |
| `272` | [272-ground-claim-connectivity.md](272-ground-claim-connectivity.md) — Разрушение грунта: локальное изменение связности вместо полного пересчёта | 165 | — |
| `273` | [273-maximized-window-performance.md](273-maximized-window-performance.md) — Развёрнутое окно как основной режим приёмки — 13.10.2026 | 109 | — |
| `274` | [274-engine-profile-coverage.md](274-engine-profile-coverage.md) — Аудит времени движка и покрытия профилировщиком — 13.10.2026 | 333 | — |
| `275` | [275-terrain-lighting-addressing.md](275-terrain-lighting-addressing.md) — Ускорение освещения и грунта точной адресацией вокселей — 13.10.2026 | 187 | — |
| `276` | [276-parallelism-audit.md](276-parallelism-audit.md) — Где движку не хватает параллелизма — 13.10.2026 | 370 | — |
| `277` | [277-controlled-approximations.md](277-controlled-approximations.md) — Приближённые алгоритмы: где сократить работу движка — 13.10.2026 | 375 | — |
| `278` | [278-bounded-impact-light.md](278-bounded-impact-light.md) — Слабый отсвет удара: ограниченное приближение — 13.10.2026 | 161 | — |
| `279` | [279-engine-hotspots-and-bugs-recheck.md](279-engine-hotspots-and-bugs-recheck.md) — Повторная проверка тяжёлых подсистем и остаточных дефектов — 13.10.2026 | 332 | [279-headless-ranking.csv](279-headless-ranking.csv) |
| `280` | [280-optimization-by-weight.md](280-optimization-by-weight.md) — Что оптимизировать дальше: разбор по весу — 14.10.2026 | 1000 | — |
| `281` | [281-optimization-proposals-review.md](281-optimization-proposals-review.md) — Ревью предложений оптимизации 280 — 14.10.2026 | 391 | [281-support-reproducer.patch](281-support-reproducer.patch) |
| `282` | [282-collapse-frontier-reuse.md](282-collapse-frontier-reuse.md) — Повторные обходы фронтира обрушения — 15.10.2026 | 194 | — |
| `283` | [283-settled-support-and-query-coalescing.md](283-settled-support-and-query-coalescing.md) — Опоры обломков, расписание и проверка областей поиска — 15.10.2026 | 314 | — |
| `284` | [284-rubble-print-delta.md](284-rubble-print-delta.md) — Дельта отпечатков завалов — 15.10.2026 | 188 | — |
| `285` | [285-settled-zero-word-keys.md](285-settled-zero-word-keys.md) — Компактные ключи маски запросов к обломкам — 15.10.2026 | 178 | — |
| `286` | [286-felling-relative-seeds.md](286-felling-relative-seeds.md) — Уплотнение исходных точек очереди валки — 15.10.2026 | 191 | — |
| `287` | [287-settled-vertical-words.md](287-settled-vertical-words.md) — Поиск клеток опор целыми вертикальными словами — 15.10.2026 | 140 | — |
| `288` | [288-rubble-support-scratch.md](288-rubble-support-scratch.md) — Переиспользование пустых буферов опор карты завалов — 15.10.2026 | 155 | — |
| `289` | [289-rubble-candidate-membership.md](289-rubble-candidate-membership.md) — Членство запросов опор и параллельные строки завалов — 15.10.2026 | 240 | — |
| `290` | [290-paged-settled-queries.md](290-paged-settled-queries.md) — Страничная маска запросов к обломкам — 15.10.2026 | 365 | — |
| `291` | [291-native-tick-recovery.md](291-native-tick-recovery.md) — Догоняющие шаги живого окна — 15.10.2026 | 209 | — |
| `292` | [292-settled-contact-arena.md](292-settled-contact-arena.md) — Расчёты SIM: списки контактов осевших обломков — 15.10.2026 | 209 | — |
| `293` | [293-unit-tree-felling-fix.md](293-unit-tree-felling-fix.md) — Деревья после контакта с юнитами — 15.10.2026 | 136 | — |
| `294` | [294-spider-laser-stability.md](294-spider-laser-stability.md) — Стабильное конечное наведение лазера паука — 15.10.2026 | 133 | — |
| `295` | [295-late-ai-stalls.md](295-late-ai-stalls.md) — Поздние паузы боя с ИИ — 15.10.2026 | 145 | — |
| `296` | [296-emplacement-foundations.md](296-emplacement-foundations.md) — Заглублённые основания стационарных построек — 15.10.2026 | 124 | — |
| `297` | [297-stationary-siege-artillery.md](297-stationary-siege-artillery.md) — Стационарная осадная артиллерия T3 — 15.10.2026 | 158 | — |
| `298` | [298-varied-proving-ground.md](298-varied-proving-ground.md) — Разнообразный километровый полигон — 15.10.2026 | 143 | — |
| `299` | [299-group-movement.md](299-group-movement.md) — Групповое движение и соседние машины — 15–16.10.2026 | 217 | — |

### 300–399: Единый план 316, консолидация 321/389, ядерная воронка и Т2/Т3 броня (98)

| № | Документ и заголовок | Строк | Вложения |
|---:|---|---:|---|
| `300` | [300-strider-speed.md](300-strider-speed.md) — Скорость шагохода — 16.10.2026 | 66 | — |
| `301` | [301-attack-ranges.md](301-attack-ranges.md) — Общая дальность атаки — 16.10.2026 | 141 | — |
| `302` | [302-performance-priorities.md](302-performance-priorities.md) — Повторный аудит производительности и очередь работ — 16.10.2026 | 333 | [302-performance-ranking.csv](302-performance-ranking.csv) |
| `303` | [303-collapse-admission-merge.md](303-collapse-admission-merge.md) — Подготовка обрушения: исследование и точная оптимизация — 16.10.2026 | 287 | — |
| `304` | [304-settled-contact-links.md](304-settled-contact-links.md) — Компактные связи контактов осевших обломков — 16.10.2026 | 156 | — |
| `305` | [305-settled-word-intersections.md](305-settled-word-intersections.md) — Точное пересечение одного слова маски опор — 16.10.2026 | 123 | — |
| `306` | [306-tactical-unit-missions.md](306-tactical-unit-missions.md) — Тактические операции для юнитов — 16.10.2026 | 113 | — |
| `307` | [307-tactical-missions-playthrough-audit.md](307-tactical-missions-playthrough-audit.md) — Проверка прохождения тактических операций — 16.10.2026 | 155 | — |
| `308` | [308-mission-clarity-and-critical-guns.md](308-mission-clarity-and-critical-guns.md) — Повторная проверка и улучшение операций — 16.10.2026 | 105 | — |
| `309` | [309-mission-navigation-and-alternative-tactics.md](309-mission-navigation-and-alternative-tactics.md) — Повторная проверка сценариев: управление задачей — 16.10.2026 | 127 | — |
| `310` | [310-all-scenarios-performance-and-rubble-scratch.md](310-all-scenarios-performance-and-rubble-scratch.md) — Производительность всех сценариев и общая оптимизация завалов — 16.10.2026 | 257 | — |
| `311` | [311-bounded-hull-support-probes.md](311-bounded-hull-support-probes.md) — Ограничение высоты поиска опор корпуса — 16.10.2026 | 185 | — |
| `312` | [312-selection-outline-gpu-regression.md](312-selection-outline-gpu-regression.md) — Зависшая рамка выбора: GPU-регрессия — 16.10.2026 | 73 | — |
| `313` | [313-siege-range-union-and-manual-control.md](313-siege-range-union-and-manual-control.md) — T3, общий контур дальностей и ручное управление — 16.10.2026 | 220 | — |
| `314` | [314-global-performance-audit.md](314-global-performance-audit.md) — Производительность текущего движка: полный повторный аудит — 16.10.2026 | 534 | — |
| `315` | [315-performance-architecture.md](315-performance-architecture.md) — Архитектура производительности: несколько углов анализа — 16.10.2026 | 496 | — |
| `316` | [316-optimization-delivery-plan.md](316-optimization-delivery-plan.md) — Единый план производительности движка | 992 | — |
| `317` | [317-rubble-cache-lifetime.md](317-rubble-cache-lifetime.md) — Сохранение навигационного кэша равных завалов — 16.10.2026 | 179 | — |
| `318` | [318-bounded-ground-read-ahead.md](318-bounded-ground-read-ahead.md) — Ограничение лишнего чтения грунта при больших взрывах | 179 | — |
| `319` | [319-coarse-ground-column-reads.md](319-coarse-ground-column-reads.md) — Точные колонки для чтения грунта крупных взрывов | 181 | — |
| `320` | [320-coarse-resistance-capture.md](320-coarse-resistance-capture.md) — Точный пакетный захват сопротивления взрывов | 183 | — |
| `321` | [321-engine-performance-review.md](321-engine-performance-review.md) — Сводный аудит производительности и архитектуры | 421 | [321-document-map.csv](321-document-map.csv), [321-performance-ranking.csv](321-performance-ranking.csv) |
| `322` | [322-rubble-column-spans.md](322-rubble-column-spans.md) — Компактные диапазоны опорной карты завалов | 210 | — |
| `323` | [323-rubble-support-queries.md](323-rubble-support-queries.md) — 323. Независимые запросы опор к замороженному индексу | 167 | — |
| `324` | [324-hull-support-candidates.md](324-hull-support-candidates.md) — 324. Отвергнутый индекс кандидатов корпусов для опор | 111 | — |
| `325` | [325-settled-column-heads.md](325-settled-column-heads.md) — 325. Отвергнутые колонки голов списков контактов обломков | 92 | — |
| `326` | [326-hull-roof-levels.md](326-hull-roof-levels.md) — 326. Отвергнутый отбор корпусов по достижимой высоте крыши | 95 | — |
| `327` | [327-exact-rubble-row-reuse.md](327-exact-rubble-row-reuse.md) — 327. Точное повторное использование строк карты завалов | 228 | — |
| `328` | [328-compact-fragment-landings.md](328-compact-fragment-landings.md) — 328. Компактные результаты посадки обломков | 79 | — |
| `329` | [329-compact-settled-endpoints.md](329-compact-settled-endpoints.md) — 329. Компактные endpoints таблицы контактов завалов | 77 | — |
| `330` | [330-complete-hull-skip-mask.md](330-complete-hull-skip-mask.md) — 330. Ранний выход при полном исключении корпусов | 57 | — |
| `331` | [331-rigid-fragment-contact-geometry.md](331-rigid-fragment-contact-geometry.md) — 331. Геометрия составляющих клеток внутри одного движения обломка | 68 | — |
| `332` | [332-pile-grid-integer-division.md](332-pile-grid-integer-division.md) — 332. Точный расчёт ключей слияния куч без runtime делений | 174 | — |
| `333` | [333-equal-settled-request-runs.md](333-equal-settled-request-runs.md) — 333. Отклонённая группировка одинаковых запросов ячеек опор | 46 | — |
| `334` | [334-settled-head-only-lists.md](334-settled-head-only-lists.md) — 334. Индекс опор с одним head вместо head/tail | 156 | — |
| `335` | [335-packed-world-box-contacts.md](335-packed-world-box-contacts.md) — 335. Точный объёмный запрос битовой занятости для обломков | 178 | — |
| `336` | [336-lazy-rubble-rectangle-index.md](336-lazy-rubble-rectangle-index.md) — 336. Дерево прямоугольных запросов завалов по первому чтению | 218 | — |
| `337` | [337-correct-crater-supports.md](337-correct-crater-supports.md) — 337. Ложные опоры танков над воронками | 205 | — |
| `338` | [338-strider-speed.md](338-strider-speed.md) — Скорость шагохода Strider — 19.10.2026 | 62 | — |
| `339` | [339-metal-fragments.md](339-metal-fragments.md) — Металл: связные панели вместо россыпи осколков | 247 | — |
| `340` | [340-unit-destruction-review.md](340-unit-destruction-review.md) — Повторная проверка разрушения юнитов | 119 | — |
| `342` | [342-unit-shadows.md](342-unit-shadows.md) — Исчезавшие тени юнитов | 154 | — |
| `343` | [343-missing-ai-explosions.md](343-missing-ai-explosions.md) — Пропадавшие взрывы снарядов в бою с ИИ | 127 | — |
| `344` | [344-nuclear-silo.md](344-nuclear-silo.md) — Ядерная шахта: ручной запуск и общий конечный бюджет | 130 | — |
| `345` | [345-exact-unpaid-blast-contacts.md](345-exact-unpaid-blast-contacts.md) — Точные неоплачиваемые контакты крупных взрывов | 156 | — |
| `346` | [346-adaptive-body-components.md](346-adaptive-body-components.md) — Точная адаптивная связность металлических обломков | 167 | — |
| `347` | [347-exact-procedural-column-runs.md](347-exact-procedural-column-runs.md) — Точные интервалы процедурных колонок | 127 | — |
| `348` | [348-compact-settled-requests.md](348-compact-settled-requests.md) — 348. Компактные задания индекса опор | 159 | — |
| `349` | [349-deep-soil-contact-proof.md](349-deep-soil-contact-proof.md) — Однородная толща грунта: чтение контактов | 38 | — |
| `350` | [350-confined-soil-read-ahead.md](350-confined-soil-read-ahead.md) — Доказательство отсутствия работы в удержанном грунте | 48 | — |
| `351` | [351-irregular-rubble-piles.md](351-irregular-rubble-piles.md) — Неровные кучи после ядерного взрыва | 51 | — |
| `352` | [352-nuclear-contact-material-bounds.md](352-nuclear-contact-material-bounds.md) — Пики ядерной волны: точные границы материалов | 138 | — |
| `353` | [353-connected-cubic-mushroom.md](353-connected-cubic-mushroom.md) — Цельный кубический ядерный гриб | 66 | — |
| `354` | [354-nuclear-unit-distance.md](354-nuclear-unit-distance.md) — Дальность разрушения юнитов ядерным ударом | 89 | — |
| `355` | [355-nuclear-buildings-and-forest.md](355-nuclear-buildings-and-forest.md) — Ядерное разрушение построек и леса | 80 | — |
| `356` | [356-distant-height-overflow.md](356-distant-height-overflow.md) — Пропавший рельеф после углубления грунта | 67 | — |
| `357` | [357-effects-convection-and-cooling.md](357-effects-convection-and-cooling.md) — Конвекция и охлаждение кубических эффектов | 76 | — |
| `358` | [358-packed-effect-boundaries.md](358-packed-effect-boundaries.md) — Упакованные границы кубических эффектов | 97 | — |
| `359` | [359-explosion-flash-and-sparks.md](359-explosion-flash-and-sparks.md) — Вспышки и искры обычных взрывов | 80 | — |
| `360` | [360-bulk-explosion-geometry.md](360-bulk-explosion-geometry.md) — Построение и публикация геометрии взрывов | 96 | — |
| `361` | [361-nuclear-thermal-front.md](361-nuclear-thermal-front.md) — Тепловой фронт и жар ядерного гриба | 78 | — |
| `362` | [362-nuclear-layer-scheduling.md](362-nuclear-layer-scheduling.md) — Планирование построения ядерного взрыва | 105 | — |
| `363` | [363-route-corridor-reads.md](363-route-corridor-reads.md) — Чтения плиток дальнего маршрута (ADR-779) | 100 | — |
| `364` | [364-moving-corners.md](364-moving-corners.md) — Дуги вместо остановки на каждом углу (ADR-780) | 102 | — |
| `365` | [365-motion-support-scratch.md](365-motion-support-scratch.md) — Временные опоры и геометрия шага (ADR-781) | 85 | — |
| `366` | [366-nuclear-destruction-regions.md](366-nuclear-destruction-regions.md) — Области ядерного разрушения вместо повторного повоксельного обхода | 109 | — |
| `367` | [367-nuclear-cloud-stages.md](367-nuclear-cloud-stages.md) — Поэтапное формирование прозрачного ядерного гриба | 76 | — |
| `368` | [368-observed-nuclear-shock.md](368-observed-nuclear-shock.md) — Наблюдаемый фронт ядерного удара | 121 | — |
| `369` | [369-first-person-units.md](369-first-person-units.md) — Управление юнитами от первого лица | 41 | — |
| `370` | [370-bulk-collapse-transfers.md](370-bulk-collapse-transfers.md) — Пакетные передачи после ядерного обрушения | 76 | — |
| `371` | [371-nuclear-boundary-proof.md](371-nuclear-boundary-proof.md) — Точное доказательство грунта у границы мира | 128 | — |
| `372` | [372-first-person-fire.md](372-first-person-fire.md) — Спуск и дальняя точка прицела от первого лица | 30 | — |
| `373` | [373-nuclear-material-balance.md](373-nuclear-material-balance.md) — Ядерное поражение материалов и дальних корпусов | 102 | — |
| `374` | [374-nuclear-forest-felling.md](374-nuclear-forest-felling.md) — Осыпание леса после ядерной волны | 94 | — |
| `375` | [375-camera-map-edges.md](375-camera-map-edges.md) — Доступные края карты при приближении | 53 | — |
| `376` | [376-fixed-clock-and-work-reduction.md](376-fixed-clock-and-work-reduction.md) — Оптимизации 1–7, 10 и 11 | 149 | — |
| `377` | [377-navigation-query-storage.md](377-navigation-query-storage.md) — служебные выделения навигации | 96 | — |
| `378` | [378-coarse-terrain-rows.md](378-coarse-terrain-rows.md) — строки плиток дальнего маршрута | 95 | — |
| `379` | [379-nuclear-crater-and-front.md](379-nuclear-crater-and-front.md) — Ядерная воронка и распространение разрушений | 115 | — |
| `380` | [380-nuclear-convection-and-light.md](380-nuclear-convection-and-light.md) — Конвекция, свет и стоимость ядерного эффекта | 110 | — |
| `381` | [381-ai-battle-corridor-grades.md](381-ai-battle-corridor-grades.md) — Проверка уклонов в бою ИИ против ИИ | 104 | — |
| `382` | [382-wave-body-selection-and-fps.md](382-wave-body-selection-and-fps.md) — Отбор корпусов для взрывной волны и измерение FPS | 86 | — |
| `383` | [383-conservative-gas-bounds.md](383-conservative-gas-bounds.md) — Отсечение пустых лучей газа | 88 | — |
| `384` | [384-larger-connected-fragments.md](384-larger-connected-fragments.md) — Крупные связные обломки и локальный свет пожаров | 122 | — |
| `385` | [385-bounded-mesh-impact-light.md](385-bounded-mesh-impact-light.md) — Ограничение незначительного света попаданий на мешах | 112 | — |
| `386` | [386-wide-material-union.md](386-wide-material-union.md) — Объединение материалов больших областей | 117 | — |
| `387` | [387-battle-profiling.md](387-battle-profiling.md) — Повторное профилирование боя: причины просадок | 249 | — |
| `388` | [388-destruction-hot-paths.md](388-destruction-hot-paths.md) — Точные сокращения работы разрушений и публикации рельефа | 225 | — |
| `389` | [389-optimization-history-audit.md](389-optimization-history-audit.md) — Повторная проверка истории оптимизаций | 284 | [389-change-register.csv](389-change-register.csv) |
| `390` | [390-terrain-publication.md](390-terrain-publication.md) — Публикация разрушений без повторной работы | 140 | — |
| `391` | [391-grouped-ground-confirmation.md](391-grouped-ground-confirmation.md) — Групповое подтверждение грунтовых разрушений | 141 | — |
| `392` | [392-wave-cell-ownership.md](392-wave-cell-ownership.md) — Точное определение ячейки волны без деления на каждый кубик | 154 | — |
| `393` | [393-packed-material-reads.md](393-packed-material-reads.md) — Точное чтение упакованных рядов и границы дорог | 163 | — |
| `394` | [394-offline-tracing-and-logs.md](394-offline-tracing-and-logs.md) — Офлайн таймлайн и журнал тяжёлых кадров | 137 | — |
| `396` | [396-nonblocking-status-and-frame-cap.md](396-nonblocking-status-and-frame-cap.md) — Вывод статуса без задержки тика и потолок200 FPS | 139 | — |
| `397` | [397-coarse-lattice-arithmetic.md](397-coarse-lattice-arithmetic.md) — Точная арифметика дальнего поиска | 131 | — |
| `398` | [398-progressive-unit-navigation.md](398-progressive-unit-navigation.md) — Движение по проверенному началу маршрута | 188 | — |
| `399` | [399-wide-cubic-nuclear-crater.md](399-wide-cubic-nuclear-crater.md) — Широкая кубическая ядерная воронка | 167 | — |

### 400–499: Воксельный арт-пайплайн, лаборатория и серия оптимизаций завалов (`Settled` / `Join`) (98)

| № | Документ и заголовок | Строк | Вложения |
|---:|---|---:|---|
| `400` | [400-tiered-unit-armour.md](400-tiered-unit-armour.md) — Прочность T2/T3 и тяжёлого паука | 157 | — |
| `401` | [401-art-tool-pipeline.md](401-art-tool-pipeline.md) — 401. Blender и воксельные редакторы: практическая проверка | 258 | — |
| `402` | [402-art-effects-followup.md](402-art-effects-followup.md) — 402. Допроверка редакторов и инструментов эффектов | 213 | — |
| `403` | [403-desktop-art-editors.md](403-desktop-art-editors.md) — 403. Практическая проверка настольных редакторов | 191 | — |
| `404` | [404-material-laboratory.md](404-material-laboratory.md) — Лаборатория: библиотека, конструктор и испытания | 121 | — |
| `405` | [405-laboratory-physics-coverage.md](405-laboratory-physics-coverage.md) — Общий движок лаборатории и физические опыты | 122 | — |
| `406` | [406-laboratory-editor-ui.md](406-laboratory-editor-ui.md) — Интерфейс редактора лаборатории | 108 | — |
| `407` | [407-laboratory-ui-polish.md](407-laboratory-ui-polish.md) — Проверка и доработка интерфейса лаборатории | 83 | — |
| `408` | [408-laboratory-weapon-sources.md](408-laboratory-weapon-sources.md) — Независимые источники оружия и числовые параметры лаборатории | 90 | — |
| `409` | [409-laboratory-interface-finish.md](409-laboratory-interface-finish.md) — Доводка интерфейса лаборатории | 107 | — |
| `410` | [410-compact-landed-wrecks.md](410-compact-landed-wrecks.md) — Компактная запись приземлившихся обломков | 100 | — |
| `411` | [411-causal-material-flow.md](411-causal-material-flow.md) — Цепочки материалов: осыпание, оползень, камень и песок | 99 | — |
| `412` | [412-physical-laboratory.md](412-physical-laboratory.md) — Физическая лаборатория: аудит и расширение, 25.10.2026 | 117 | — |
| `413` | [413-capillary-materials.md](413-capillary-materials.md) — Повторная сверка физической лаборатории, 25.10.2026 | 111 | — |
| `414` | [414-hydraulic-erosion.md](414-hydraulic-erosion.md) — Размывание мокрого грунта потоком, 25.10.2026 | 121 | — |
| `415` | [415-laboratory-material-targets.md](415-laboratory-material-targets.md) — Материал выбранного объекта в лаборатории, 25.10.2026 | 79 | — |
| `416` | [416-granular-acceleration.md](416-granular-acceleration.md) — Ускорение осыпания песка и свободного грунта | 76 | — |
| `417` | [417-granular-columns.md](417-granular-columns.md) — Камень обгоняет падающие песчаные столбы | 70 | — |
| `418` | [418-minimum-voxel-inspector.md](418-minimum-voxel-inspector.md) — Пипетка минимального куба мира | 94 | — |
| `419` | [419-part-voxel-editor.md](419-part-voxel-editor.md) — Редактирование детали по кубикам 10 см | 68 | — |
| `420` | [420-join-scale.md](420-join-scale.md) — Единая шкала при слиянии геометрии обломков | 75 | — |
| `421` | [421-active-translate-rejected.md](421-active-translate-rejected.md) — Active-list для `debris_translate`: отклонено | 35 | — |
| `422` | [422-changed-join-groups.md](422-changed-join-groups.md) — Слияние только изменившихся куч обломков | 80 | — |
| `423` | [423-hull-carries-index-rejected.md](423-hull-carries-index-rejected.md) — BVH для `Settled::carries`: отклонено | 33 | — |
| `424` | [424-incremental-settled-rejected.md](424-incremental-settled-rejected.md) — Incremental `Settled`: отклонено по корректности и цене | 48 | — |
| `425` | [425-settled-due-mask-rejected.md](425-settled-due-mask-rejected.md) — Битовая маска `support_due`: отклонено | 35 | — |
| `426` | [426-motion-others-capacity.md](426-motion-others-capacity.md) — Точная ёмкость списков соседей движения | 48 | — |
| `427` | [427-engine-performance-review.md](427-engine-performance-review.md) — Сквозной аудит производительности и приоритеты развития | 288 | — |
| `428` | [428-singleton-join-filter-rejected.md](428-singleton-join-filter-rejected.md) — Фильтр одиночных changed-куч: отклонено | 29 | — |
| `429` | [429-geometry-scale-cache-rejected.md](429-geometry-scale-cache-rejected.md) — Кэширование шкалы `Geometry`: отклонено | 32 | — |
| `430` | [430-sorted-changed-keys.md](430-sorted-changed-keys.md) — Изменившиеся кучи через merge join по ID | 52 | — |
| `431` | [431-moving-hull-queries.md](431-moving-hull-queries.md) — Moving-only запросы корпусов в wake | 52 | — |
| `432` | [432-selected-buffer-rejected.md](432-selected-buffer-rejected.md) — Переиспользование `selected` в `Settled`: отклонено | 30 | — |
| `433` | [433-sorted-changed-vec-rejected.md](433-sorted-changed-vec-rejected.md) — Отсортированный `Vec` изменённых ключей: отклонено | 41 | — |
| `434` | [434-retained-state-research.md](434-retained-state-research.md) — Retained debris: повторный разбор и внешнее исследование | 275 | — |
| `435` | [435-retained-work-counters.md](435-retained-work-counters.md) — Фактическая работа `Settled` и join в ИИ-бою | 106 | — |
| `436` | [436-global-resting-world.md](436-global-resting-world.md) — Глобальная архитектура: Active World + Resting World | 211 | — |
| `437` | [437-merge-aware-join-memo.md](437-merge-aware-join-memo.md) — Merge-aware memo после переносов обломков | 82 | — |
| `438` | [438-persistent-settled-boxes-rejected.md](438-persistent-settled-boxes-rejected.md) — Persistent world-boxes `Settled`: отклонено | 51 | — |
| `439` | [439-streaming-join-diff-rejected.md](439-streaming-join-diff-rejected.md) — Однопроходный sorted diff join: отклонено | 43 | — |
| `440` | [440-dirty-join-membership-rejected.md](440-dirty-join-membership-rejected.md) — Dirty membership для join current: отклонено | 48 | — |
| `441` | [441-fused-settled-selection-rejected.md](441-fused-settled-selection-rejected.md) — Слияние selected и cell partition `Settled`: отклонено | 42 | — |
| `442` | [442-parallel-join-current-rejected.md](442-parallel-join-current-rejected.md) — Параллельное построение join current: отклонено | 38 | — |
| `443` | [443-material-run-summaries-rejected.md](443-material-run-summaries-rejected.md) — Run-length summaries материалов: отклонено | 48 | — |
| `444` | [444-cumulative-825-measurement.md](444-cumulative-825-measurement.md) — Суммарный замер ADR-825 против baseline до ADR-819 | 84 | — |
| `445` | [445-settled-shape-identity-rejected.md](445-settled-shape-identity-rejected.md) — Identity fast path `SettledShape`: отклонено | 36 | — |
| `446` | [446-fused-fragment-pool-snapshot.md](446-fused-fragment-pool-snapshot.md) — Pool snapshot в существующем обходе фрагментов | 55 | — |
| `447` | [447-inline-batch-change-detection-rejected.md](447-inline-batch-change-detection-rejected.md) — Changed-флаг в stamp-обходе batches: отклонено | 39 | — |
| `448` | [448-resting-world-foundation.md](448-resting-world-foundation.md) — Resting World: stable-ID фундамент и oracle | 19 | — |
| `449` | [449-persistent-resting-world-rejected.md](449-persistent-resting-world-rejected.md) — Persistent Resting World: точность достигнута, ускорения нет | 84 | — |
| `450` | [450-transition-batch-join-rejected.md](450-transition-batch-join-rejected.md) — Transition-only batch join: точность есть, общий выигрыш отсутствует | 56 | — |
| `451` | [451-moving-hull-wake-index-rejected.md](451-moving-hull-wake-index-rejected.md) — Moving-hull wake index: отклонено по общей стоимости | 45 | — |
| `452` | [452-rubble-support-proofs-rejected.md](452-rubble-support-proofs-rejected.md) — Rubble support proofs: профиль и отклонение | 48 | — |
| `453` | [453-reused-subcell-offsets.md](453-reused-subcell-offsets.md) — Переиспользование subcell offsets | 77 | — |
| `454` | [454-cumulative-827-measurement.md](454-cumulative-827-measurement.md) — Суммарный замер исходный baseline → ADR-827 | 50 | — |
| `455` | [455-compact-fragment-basis-rejected.md](455-compact-fragment-basis-rejected.md) — Compact `Fragment::basis`: меньше record, но медленнее бой | 39 | — |
| `456` | [456-reused-hit-frames-rejected.md](456-reused-hit-frames-rejected.md) — Reuse `HitFrames` на жизнь Explosion: отклонено | 40 | — |
| `457` | [457-native-827-measurement.md](457-native-827-measurement.md) — Native после ADR-827 | 41 | — |
| `458` | [458-reused-read-order-rejected.md](458-reused-read-order-rejected.md) — Reuse read-order capacity: отклонено | 40 | — |
| `459` | [459-current-3000-profile.md](459-current-3000-profile.md) — Профиль ADR-827 на 3000 тиков | 35 | — |
| `460` | [460-capture-unit-boxes-rejected.md](460-capture-unit-boxes-rejected.md) — `unit_boxes` в capture: смешанный эффект, не принято | 39 | — |
| `461` | [461-reused-dented-buffer-rejected.md](461-reused-dented-buffer-rejected.md) — Reuse capture `dented` buffer: отклонено | 34 | — |
| `462` | [462-shared-soil-grid-rejected.md](462-shared-soil-grid-rejected.md) — Shared `soil_columns` grid: отклонено по расхождению gameplay | 37 | — |
| `463` | [463-lazy-persistent-settled-rejected.md](463-lazy-persistent-settled-rejected.md) — Persistent Settled с lazy rider: отклонён по позднему бою | 57 | — |
| `464` | [464-active-translation-rejected.md](464-active-translation-rejected.md) — Ordered active-list translation: отклонён по полному тику | 45 | — |
| `465` | [465-query-driven-rubble-rejected.md](465-query-driven-rubble-rejected.md) — Query-driven rubble Support builder: отклонён | 43 | — |
| `466` | [466-paid-pressure-cache-rejected.md](466-paid-pressure-cache-rejected.md) — Cached nuclear paid pressure: отклонён по суммарной цене | 46 | — |
| `467` | [467-parallel-settled-clear.md](467-parallel-settled-clear.md) — Параллельная очистка Settled stripes | 52 | — |
| `468` | [468-parallel-rubble-clear-rejected.md](468-parallel-rubble-clear-rejected.md) — Параллельная очистка rubble support scratch: отклонено | 32 | — |
| `469` | [469-rider-grid-rejected.md](469-rider-grid-rejected.md) — Плоская rider-grid для Settled candidates: отклонено | 31 | — |
| `470` | [470-cumulative-828-measurement.md](470-cumulative-828-measurement.md) — Суммарный замер исходный baseline → ADR-828 | 50 | — |
| `471` | [471-parallel-settled-shapes-rejected.md](471-parallel-settled-shapes-rejected.md) — Параллельное вычисление SettledShape: отклонено | 31 | — |
| `472` | [472-tick-publication-rejected.md](472-tick-publication-rejected.md) — Пропуск повторной публикации неизменного tick: отклонено по FPS | 45 | — |
| `473` | [473-parallel-fragment-history-rejected.md](473-parallel-fragment-history-rejected.md) — Параллельная fragment render history: отклонено по FPS | 34 | — |
| `474` | [474-default-physics-workers.md](474-default-physics-workers.md) — Восемь physics workers по умолчанию | 62 | — |
| `475` | [475-cumulative-829-measurement.md](475-cumulative-829-measurement.md) — Суммарный замер исходный baseline → ADR-829 | 48 | — |
| `476` | [476-rayon-workers-rejected.md](476-rayon-workers-rejected.md) — Восемь глобальных Rayon workers: отклонено | 28 | — |
| `478` | [478-overlap-shapes-cells.md](478-overlap-shapes-cells.md) — Overlap Settled shapes и cell construction | 65 | — |
| `479` | [479-cumulative-830-measurement.md](479-cumulative-830-measurement.md) — Суммарный замер исходный baseline → ADR-830 | 44 | — |
| `480` | [480-preclear-overlap-rejected.md](480-preclear-overlap-rejected.md) — Overlap pool snapshot и Settled preclear: отклонено | 31 | — |
| `481` | [481-soa-rider-boxes-rejected.md](481-soa-rider-boxes-rejected.md) — SoA rider boxes: отклонено | 31 | — |
| `482` | [482-merge-prune-overlap.md](482-merge-prune-overlap.md) — Overlap merge keys и wake wreck prune | 41 | — |
| `483` | [483-hash-changed-keys.md](483-hash-changed-keys.md) — Hash-таблица changed keys | 40 | — |
| `484` | [484-default-compute-workers.md](484-default-compute-workers.md) — Восемь compute workers по умолчанию | 40 | — |
| `485` | [485-cumulative-832-measurement.md](485-cumulative-832-measurement.md) — Суммарный замер исходный baseline → ADR-832 | 43 | — |
| `486` | [486-reused-merge-shards.md](486-reused-merge-shards.md) — Переиспользование merge shard buffers | 40 | — |
| `487` | [487-reused-merge-group-scratch-rejected.md](487-reused-merge-group-scratch-rejected.md) — Переиспользование merge group scratch: отклонено | 29 | — |
| `488` | [488-reused-input-geometry-rejected.md](488-reused-input-geometry-rejected.md) — Geometry из Memo::Input в merge groups: отклонено | 29 | — |
| `489` | [489-physics6-rejected.md](489-physics6-rejected.md) — Шесть physics workers: отклонено | 26 | — |
| `490` | [490-overlap-fragment-publication.md](490-overlap-fragment-publication.md) — Overlap fragment publication и slot alignment | 42 | — |
| `492` | [492-fat-lto.md](492-fat-lto.md) — Fat LTO для release | 56 | — |
| `493` | [493-pgo.md](493-pgo.md) — PGO: headless-выигрыш, native отклонён | 76 | — |
| `494` | [494-current-3000-profile.md](494-current-3000-profile.md) — Профиль ADR-836 на 3000 тиков | 34 | — |
| `495` | [495-sorted-settled-cells.md](495-sorted-settled-cells.md) — Sorted contiguous Settled cells | 53 | — |
| `496` | [496-rubble-3000-profile.md](496-rubble-3000-profile.md) — Детальный профиль rubble на 3000 тиков | 36 | — |
| `497` | [497-vertical-mask-settled-cells.md](497-vertical-mask-settled-cells.md) — Settled cells с вертикальными масками | 49 | — |
| `498` | [498-tracked-sorted-memo.md](498-tracked-sorted-memo.md) — Tracked sortedness в join memo | 55 | — |
| `499` | [499-cumulative-837-measurement.md](499-cumulative-837-measurement.md) — Суммарный замер исходный baseline → ADR-837 | 43 | — |

### 500–599: Кумулятивные замеры, экономика/стройка, трафик, руки и живые якоря шага (98)

| № | Документ и заголовок | Строк | Вложения |
|---:|---|---:|---|
| `500` | [500-fused-rubble-classify.md](500-fused-rubble-classify.md) — Слияние rubble classify и Settled boxes/ranges | 43 | — |
| `501` | [501-x86-64-v3.md](501-x86-64-v3.md) — x86-64-v3 для целевой AVX2-машины | 53 | — |
| `504` | [504-in-place-render-batches.md](504-in-place-render-batches.md) — In-place reconciliation render batches | 43 | — |
| `505` | [505-source-stable-batch-members.md](505-source-stable-batch-members.md) — Source-stable members в render batches | 33 | — |
| `506` | [506-dirty-tile-batches.md](506-dirty-tile-batches.md) — Dirty-tile reconciliation render batches | 48 | — |
| `507` | [507-hash-dirty-set.md](507-hash-dirty-set.md) — HashSet для dirty-tile reconciliation | 28 | — |
| `508` | [508-cumulative-838-measurement.md](508-cumulative-838-measurement.md) — Суммарный baseline → ADR-838 | 29 | — |
| `509` | [509-gas-occupancy-skipping.md](509-gas-occupancy-skipping.md) — Gas display occupancy и empty-space skipping | 41 | — |
| `510` | [510-compact-settled-selection.md](510-compact-settled-selection.md) — Compact Settled selection | 33 | — |
| `511` | [511-overlap-terrain-occupancy.md](511-overlap-terrain-occupancy.md) — Overlap terrain publication и occupancy preparation | 56 | — |
| `512` | [512-fused-motion-routes-ground.md](512-fused-motion-routes-ground.md) — Fused motion routes и ground preparation | 63 | — |
| `513` | [513-parallel-batches-scan.md](513-parallel-batches-scan.md) — Parallel Batches stamp scan | 44 | — |
| `514` | [514-main-review-20261104.md](514-main-review-20261104.md) — Ревью main после последнего пуша | 282 | — |
| `515` | [515-review-followup-20261104.md](515-review-followup-20261104.md) — Продолжение ревью main — 4 ноября 2026 | 103 | — |
| `516` | [516-contact-review-20261104.md](516-contact-review-20261104.md) — Ревью контактов и движения — 4 ноября 2026 | 100 | — |
| `517` | [517-new-scenarios-20261104.md](517-new-scenarios-20261104.md) — Новые сценарии: запуск, волкер и разлом — 4 ноября 2026 | 134 | — |
| `518` | [518-erosion-fragment-review-20261104.md](518-erosion-fragment-review-20261104.md) — Размыв, пулемёт Т2 и восстановление обломков — 4 ноября 2026 | 101 | — |
| `519` | [519-walker-motion-review-20261104.md](519-walker-motion-review-20261104.md) — Стабилизация и падение шагоходов — 4 ноября 2026 | 106 | — |
| `520` | [520-start-menu-20261104.md](520-start-menu-20261104.md) — Стартовое меню — 4 ноября 2026 | 66 | — |
| `521` | [521-build-catalog-20261104.md](521-build-catalog-20261104.md) — Каталог размещения, стройки и производства — 4 ноября 2026 | 103 | — |
| `522` | [522-construction-menu-review-20261104.md](522-construction-menu-review-20261104.md) — Ревью меню строительства во всех сценариях | 154 | — |
| `523` | [523-main-menu-startup-crash-20261105.md](523-main-menu-startup-crash-20261105.md) — Вылет до появления главного меню | 69 | — |
| `524` | [524-commander-integration.md](524-commander-integration.md) — Командир: требования к интеграции | 78 | — |
| `525` | [525-economy-production-baseline.md](525-economy-production-baseline.md) — Баланс стоимости техники и построек | 50 | — |
| `526` | [526-economy-balance-simulation.md](526-economy-balance-simulation.md) — Экономика: измеренная модель, расчёты и целевой баланс | 1085 | — |
| `527` | [527-implementation-status-20261108.md](527-implementation-status-20261108.md) — Состояние реализации и оставшаяся работа — 08.11.2026 | 176 | — |
| `528` | [528-walker-independent-bearings-20261109.md](528-walker-independent-bearings-20261109.md) — Walker 04: четыре независимых блока рук — 09.11.2026 | 94 | — |
| `529` | [529-commander-right-click-20261109.md](529-commander-right-click-20261109.md) — Обычный ПКМ командира ошибочно включал добычу — 09.11.2026 | 35 | — |
| `530` | [530-commander-battle-damage-20261109.md](530-commander-battle-damage-20261109.md) — Проверка урона в бою с командирами — 09.11.2026 | 53 | — |
| `531` | [531-responsive-unit-navigation-20261109.md](531-responsive-unit-navigation-20261109.md) — Отзывчивое движение командира и обход объектов — 09.11.2026 | 76 | — |
| `532` | [532-moving-neighbours-and-walking-groups-20261109.md](532-moving-neighbours-and-walking-groups-20261109.md) — Движущиеся соседи и группа командиров — 09.11.2026 | 54 | — |
| `533` | [533-repeated-move-and-waypoint-flow-20261109.md](533-repeated-move-and-waypoint-flow-20261109.md) — Повтор приказа и торможение на промежуточных точках — 09.11.2026 | 61 | — |
| `534` | [534-short-reverse-near-walls-20261109.md](534-short-reverse-near-walls-20261109.md) — Короткий отъезд от стены без разворота — 09.11.2026 | 62 | — |
| `535` | [535-elevated-obstacles-and-crawler-docking-20261109.md](535-elevated-obstacles-and-crawler-docking-20261109.md) — Высота препятствий и застревание у гребня — 09.11.2026 | 66 | — |
| `536` | [536-economy-review-implementation-20261109.md](536-economy-review-implementation-20261109.md) — ревью 526 и перенос экономики, 09.11.2026 | 182 | — |
| `537` | [537-economy-logistics-and-ai-20261109.md](537-economy-logistics-and-ai-20261109.md) — комплектование гребня, локальное снабжение и экономический ИИ | 103 | — |
| `538` | [538-crawler-destroyed-wreck-reclaim-20261109.md](538-crawler-destroyed-wreck-reclaim-20261109.md) — краулер не собирал реально уничтоженный корпус | 85 | — |
| `539` | [539-construction-blueprints-and-order-plans-20261110.md](539-construction-blueprints-and-order-plans-20261110.md) — границы стройплощадок и очередь приказов, 09–10.11.2026 | 108 | — |
| `540` | [540-contact-manoeuvres-20261110.md](540-contact-manoeuvres-20261110.md) — Продвижение у края препятствия — 10.11.2026 | 93 | — |
| `541` | [541-walker-elbows-20261110.md](541-walker-elbows-20261110.md) — Сгибание локтей Walker 04 — 10.11.2026 | 83 | — |
| `542` | [542-greben-construction-headroom-20261110.md](542-greben-construction-headroom-20261110.md) — Гребень не помещался по высоте — 10.11.2026 | 76 | — |
| `543` | [543-economy-pacing-20261110.md](543-economy-pacing-20261110.md) — темп развития и экономика каталога, 10.11.2026 | 195 | — |
| `544` | [544-idle-turret-travel-20261110.md](544-idle-turret-travel-20261110.md) — походное направление башен, 10.11.2026 | 85 | — |
| `545` | [545-commander-arm-mechanics-20261110.md](545-commander-arm-mechanics-20261110.md) — механизм рук командира, 10.11.2026 | 81 | — |
| `546` | [546-prepush-review-20261110.md](546-prepush-review-20261110.md) — повторное ревью перед отправкой в main, 10.11.2026 | 64 | — |
| `547` | [547-requirements-acceptance-20261110.md](547-requirements-acceptance-20261110.md) — сверка с требованиями пользователя, 10.11.2026 | 141 | — |
| `548` | [548-optical-main-menu-20261110.md](548-optical-main-menu-20261110.md) — главное меню по оптическому мудборду | 48 | — |
| `549` | [549-optical-menu-second-review-20261110.md](549-optical-menu-second-review-20261110.md) — повторное визуальное ревью главного меню | 37 | — |
| `550` | [550-world-anchored-controls-20261111.md](550-world-anchored-controls-20261111.md) — панели управления у объектов мира | 66 | — |
| `551` | [551-rts-motion-steering-20261111.md](551-rts-motion-steering-20261111.md) — Движение RTS: исследование и исправления, 11.11.2026 | 194 | — |
| `552` | [552-moving-queues-and-gates-20261111.md](552-moving-queues-and-gates-20261111.md) — движущиеся очереди и узкие проходы, 11.11.2026 | 140 | — |
| `553` | [553-local-neighbors-and-route-admission-20261111.md](553-local-neighbors-and-route-admission-20261111.md) — соседи, коллизии и допуск маршрутов, 11.11.2026 | 149 | — |
| `554` | [554-shared-terrain-capabilities-20261111.md](554-shared-terrain-capabilities-20261111.md) — Общая карта требований к проходимости | 200 | — |
| `555` | [555-yard-clusters-and-mixed-junction-20261111.md](555-yard-clusters-and-mixed-junction-20261111.md) — Объезд скоплений и смешанный перекрёсток | 174 | — |
| `556` | [556-group-movement-around-buildings-20261111.md](556-group-movement-around-buildings-20261111.md) — движение группой у зданий и исправление коридора | 162 | — |
| `557` | [557-universal-locomotion-review-20261111.md](557-universal-locomotion-review-20261111.md) — Аудит и ревью единой ходовой, препятствий, маршрутов и коллизий | 906 | — |
| `558` | [558-industry-review-terrain-and-contact-motion-20261111.md](558-industry-review-terrain-and-contact-motion-20261111.md) — повторное ревью движения: индустрия, рельеф и встречные контакты | 184 | — |
| `559` | [559-dynamic-terrain-and-rubble-review-20261111.md](559-dynamic-terrain-and-rubble-review-20261111.md) — динамический ландшафт: кратеры, завалы, мелкие обломки, маршруты и коллизии | 714 | — |
| `560` | [560-current-motion-engine-review-20261111.md](560-current-motion-engine-review-20261111.md) — Как сейчас работает общий движок движения: ревью кода, документов и следующих решений | 428 | — |
| `561` | [561-motion-contact-planning-optimization-20261111.md](561-motion-contact-planning-optimization-20261111.md) — Оптимизация движения, контактов и планирования: измеренные узкие места и порядок ускорения | 436 | — |
| `562` | [562-biped-locomotion-review-20261111.md](562-biped-locomotion-review-20261111.md) — Двуногие шагоходы: реалистичность контактов, цена IK и оптимизация без полной физики ног | 510 | — |
| `563` | [563-cross-system-locomotion-review-20261112.md](563-cross-system-locomotion-review-20261112.md) — Сквозное ревью движения, планирования, контактов и двуногих | 391 | — |
| `564` | [564-locomotion-acceptance-and-evidence-20261112.md](564-locomotion-acceptance-and-evidence-20261112.md) — Программа приёмки движения, контактов и двуногих | 332 | — |
| `565` | [565-live-hull-neighbors-20261112.md](565-live-hull-neighbors-20261112.md) — живой индекс корпусов в серийной фазе движения | 232 | — |
| `566` | [566-foot-swing-transitions-20261112.md](566-foot-swing-transitions-20261112.md) — начало, завершение и опора шага | 136 | — |
| `567` | [567-unit-specific-arm-transitions-20261112.md](567-unit-specific-arm-transitions-20261112.md) — движения рук командира и волкера | 168 | — |
| `568` | [568-walking-body-inertia-20261112.md](568-walking-body-inertia-20261112.md) — остаточная инерция всего тела шагающих машин | 96 | — |
| `569` | [569-leg-placement-clearance-20261112.md](569-leg-placement-clearance-20261112.md) — постановка ног без наложений соседних конечностей | 121 | — |
| `570` | [570-biped-gait-implementation-review-20261112.md](570-biped-gait-implementation-review-20261112.md) — Ревью новой походки Codex: перенос, коридоры стоп и инерция | 342 | — |
| `571` | [571-gait-support-coordination-20261112.md](571-gait-support-coordination-20261112.md) — Координация опоры шагающих машин: Walk, Run и Recovery | 287 | — |
| `572` | [572-ai-architecture-and-optimization-review-20261112.md](572-ai-architecture-and-optimization-review-20261112.md) — ИИ RTS: сквозное ревью, отраслевой ресерч и оптимизированная архитектура развития | 609 | — |
| `573` | [573-walking-terrain-and-support-review-20261112.md](573-walking-terrain-and-support-review-20261112.md) — Рельеф шагоходов, поддержка корпуса и связь с маршрутом | 396 | — |
| `574` | [574-walking-locomotion-directions-20261112.md](574-walking-locomotion-directions-20261112.md) — Шагающие юниты: adaptive footholds или профильная проходимость | 1293 | — |
| `575` | [575-contact-validity-and-disabled-support-20261112.md](575-contact-validity-and-disabled-support-20261112.md) — Действительность опоры, динамический грунт и disabled-корпус | 393 | — |
| `576` | [576-forest-belly-gradient-review-20261112.md](576-forest-belly-gradient-review-20261112.md) — `belly_gradient`, лесной задний ход и миллиметровые блокировки | 318 | — |
| `577` | [577-walking-locomotion-final-report-20261112.md](577-walking-locomotion-final-report-20261112.md) — Шагающие юниты: итоговый выбор архитектуры, проходимости и инструментов | 536 | — |
| `578` | [578-walking-terrain-and-forest-fix-20261113.md](578-walking-terrain-and-forest-fix-20261113.md) — Ход шагающих по рельефу и устранение остановок в лесу | 111 | — |
| `579` | [579-tracked-speed-balance-20261113.md](579-tracked-speed-balance-20261113.md) — Темп гусеничных, разгон и относительные скорости | 131 | — |
| `580` | [580-kimi-review-and-fast-testing-20261113.md](580-kimi-review-and-fast-testing-20261113.md) — Ревью пакета Kimi и быстрый цикл проверки SIM | 206 | [580-kimi-reading-manifest.json](580-kimi-reading-manifest.json) |
| `581` | [581-biped-support-coordination-20261113.md](581-biped-support-coordination-20261113.md) — Commander и Walker04: ходьба с опорной ногой | 123 | — |
| `582` | [582-uneven-ground-foot-placement-20261113.md](582-uneven-ground-foot-placement-20261113.md) — Неровная местность: подъём стопы и реальная опора | 155 | — |
| `583` | [583-walking-craters-and-debris-20261113.md](583-walking-craters-and-debris-20261113.md) — Шагающие, кратеры и мелкие обломки | 179 | — |
| `584` | [584-locomotion-evidence-and-next-steps-20261113.md](584-locomotion-evidence-and-next-steps-20261113.md) — Независимая проверка ходьбы, опорной сетки и инструментов | 521 | — |
| `585` | [585-fast-mechanics-validation-20261113.md](585-fast-mechanics-validation-20261113.md) — Быстрый цикл проверки механики | 87 | — |
| `586` | [586-validation-cycle-review-20261113.md](586-validation-cycle-review-20261113.md) — Повторное ревью скорости и достоверности проверок | 66 | — |
| `587` | [587-locomotion-validation-review-20261113.md](587-locomotion-validation-review-20261113.md) — Сверка новых инструментов и границ доказательства походки | 456 | — |
| `588` | [588-live-walker-support-20261113.md](588-live-walker-support-20261113.md) — Живая опора ног после копки и реклейма | 113 | — |
| `589` | [589-spider-barriers-and-step-deadlines-20261113.md](589-spider-barriers-and-step-deadlines-20261113.md) — Паук: низкие барьеры и очередь постановки ног | 107 | — |
| `590` | [590-step-deadlines-and-contact-review-20261113.md](590-step-deadlines-and-contact-review-20261113.md) — Очередь шагов, контакт и границы текущего улучшения | 279 | — |
| `591` | [591-multi-crater-and-dynamic-locomotion-20261113.md](591-multi-crater-and-dynamic-locomotion-20261113.md) — Многократные кратеры и граница между разрушением и ходьбой | 321 | — |
| `592` | [592-multiple-craters-validation-20261113.md](592-multiple-craters-validation-20261113.md) — Проверка повторных и перекрывающихся взрывов | 111 | — |
| `593` | [593-planted-anchor-and-motion-window-review-20261113.md](593-planted-anchor-and-motion-window-review-20261113.md) — Мировой planted, lane-fit и окно допуска движения | 370 | — |
| `594` | [594-moving-support-and-debris-contact-review-20261113.md](594-moving-support-and-debris-contact-review-20261113.md) — Живой носитель опоры и движущиеся обломки | 276 | — |
| `595` | [595-support-readiness-and-acceptance-review-20261113.md](595-support-readiness-and-acceptance-review-20261113.md) — Посадка и готовность опоры принять вес | 283 | — |
| `596` | [596-optical-ui-reference-integration-20261114.md](596-optical-ui-reference-integration-20261114.md) — оптический интерфейс: полный набор референсов | 83 | — |
| `597` | [597-strider-support-window-and-height-20261114.md](597-strider-support-window-and-height-20261114.md) — Шагоход: допуск движения по опорам и скачки корпуса (2026-11-14) | 108 | — |
| `598` | [598-forest-and-pebbles-resistance-20261114.md](598-forest-and-pebbles-resistance-20261114.md) — Мягкое сопротивление леса и мелких камней (2026-11-14) | 133 | — |
| `599` | [599-multiped-world-anchors-20261114.md](599-multiped-world-anchors-20261114.md) — Multiped world anchors (2026-11-14) | 125 | — |

### 600–757: Походка у кратеров, Optical/Pixel UI, ревью Opus 5.5, сводный журнал QA, перенумерованные ветки, интеграция R&D, плавная ходьба, стенд локомоции, континуум-физика, INT8 ML-системы и рендеринг ландшафта (156)

| № | Документ и заголовок | Строк | Вложения |
|---:|---|---:|---|
| `600` | [600-biped-world-anchors-and-shared-preview-20261114.md](600-biped-world-anchors-and-shared-preview-20261114.md) — Biped world anchors and shared motion preview | 131 | — |
| `601` | [601-continuous-takeoff-and-swing-20261114.md](601-continuous-takeoff-and-swing-20261114.md) — Continuous take-off and the departing leg | 153 | — |
| `602` | [602-ui596-final-verification-20261114.md](602-ui596-final-verification-20261114.md) — Завершение UI-итерации 596 — повторная квалификация 602 | 91 | — |
| `603` | [603-narrow-gate-terrain-replan-20261114.md](603-narrow-gate-terrain-replan-20261114.md) — Узкие ворота: сохранение доступности глобального перепоиска — 603 | 97 | — |
| `604` | [604-independent-contact-window-review-20261114.md](604-independent-contact-window-review-20261114.md) — Окно опоры, посадка и границы текущего пакета | 394 | — |
| `605` | [605-planted-contact-window-acceptance-20261114.md](605-planted-contact-window-acceptance-20261114.md) — Неподвижные planted-контакты и окно до публикации корпуса | 164 | — |
| `606` | [606-terrain-contact-alternatives-20261114.md](606-terrain-contact-alternatives-20261114.md) — Снег, грязь, опора и альтернативные архитектуры контакта | 841 | — |
| `607` | [607-live-support-source-readiness-20261114.md](607-live-support-source-readiness-20261114.md) — Источник живой опоры и готовность после посадки | 179 | — |
| `608` | [608-walking-during-overlapping-blasts-20261114.md](608-walking-during-overlapping-blasts-20261114.md) — Ходьба во время перекрывающихся взрывов | 137 | — |
| `609` | [609-active-battle-fps-ab-20261115.md](609-active-battle-fps-ab-20261115.md) — Active battle FPS A/B, 2026-11-15 | 214 | — |
| `610` | [610-walking-support-recovery-20261115.md](610-walking-support-recovery-20261115.md) — Walking support recovery and combat qualification, 2026-11-15 | 162 | — |
| `611` | [611-laser-and-body-melt-20261115.md](611-laser-and-body-melt-20261115.md) — Лазер и физический расплав корпусов, 2026-11-15 | 169 | — |
| `612` | [612-global-metrics-and-full-vessel-settlement-20261115.md](612-global-metrics-and-full-vessel-settlement-20261115.md) — Общий охват метрик и полный замер сосудов, 2026-11-15 | 176 | — |
| `613` | [613-t3-artillery-independent-trunnion-20261115.md](613-t3-artillery-independent-trunnion-20261115.md) — Т3-артиллерия: отдельный шарнир ствола | 143 | — |
| `614` | [614-historical-screenshot-fixes-acceptance-20261115.md](614-historical-screenshot-fixes-acceptance-20261115.md) — приёмка старых скриншотных правок | 192 | — |
| `615` | [615-full-underground-and-nuclear-acceptance-20261115.md](615-full-underground-and-nuclear-acceptance-20261115.md) — Полные подземные и ядерные сценарии — приёмка615 | 243 | — |
| `616` | [616-optical-pixel-ui-system-20261115.md](616-optical-pixel-ui-system-20261115.md) — Единая система optical + pixel retro — итерация616 | 129 | — |
| `617` | [617-spatial-ui-hierarchy-and-production-islands-20261115.md](617-spatial-ui-hierarchy-and-production-islands-20261115.md) — Пространственная иерархия UI и глобальные очереди —617 | 107 | — |
| `618` | [618-volumetric-hologram-projector-20261115.md](618-volumetric-hologram-projector-20261115.md) — Пространственный проектор —618 | 95 | — |
| `619` | [619-native-optical-pixel-materials-20261116.md](619-native-optical-pixel-materials-20261116.md) — procedural native optical/pixel materials | 65 | — |
| `620` | [620-coordinated-ui-motion-20261116.md](620-coordinated-ui-motion-20261116.md) — 620 — native materials and coordinated UI motion | 191 | — |
| `621` | [621-optical-pixel-usability-20261116.md](621-optical-pixel-usability-20261116.md) — отдельная приёмка удобства optical/pixel UI, 2026-11-16 | 98 | — |
| `622` | [622-walking610-current-combat-reacceptance-20261116.md](622-walking610-current-combat-reacceptance-20261116.md) — закрытие остатка610 на текущем коде, 2026-11-16 | 57 | — |
| `623` | [623-spider-original-fold-reproduction-20261116.md](623-spider-original-fold-reproduction-20261116.md) — исходная вывернутая поза ног паука: отдельная проверка, 2026-11-16 | 67 | — |
| `624` | [624-transition-proof-and-nonhealthy-support-20261116.md](624-transition-proof-and-nonhealthy-support-20261116.md) — TransitionProof и нездоровые состояния опоры, 2026-11-16 | 62 | — |
| `625` | [625-scale-performance-acceptance-plan-20261116.md](625-scale-performance-acceptance-plan-20261116.md) — План масштабной производительной приёмки, 2026-11-16 | 181 | — |
| `626` | [626-consolidated-17-27-acceptance-20261116.md](626-consolidated-17-27-acceptance-20261116.md) — итоговая приёмка заданий17–27 | 77 | — |
| `627` | [627-final-single-source-integration-20261116.md](627-final-single-source-integration-20261116.md) — финальная интеграция на одном исходнике | 404 | — |
| `628` | [628-walker-forest-yielding-debris-performance-20261117.md](628-walker-forest-yielding-debris-performance-20261117.md) — Walker04: FPS и подвисания от физической массы листвы | 126 | — |
| `629` | [629-forest-baseline-replay-restore-and-walker-fire-20261117.md](629-forest-baseline-replay-restore-and-walker-fire-20261117.md) — forest baseline: replay/restore и штатный выстрел | 182 | — |
| `630` | [630-commander-repair-cadence-and-turn-support-20261117.md](630-commander-repair-cadence-and-turn-support-20261117.md) — дополнительные Commander regressions при приёмке627 | 84 | — |
| `631` | [631-reference-cadence-scope-and-canonical-review-20261117.md](631-reference-cadence-scope-and-canonical-review-20261117.md) — проверка неизменности эталона после630 | 43 | — |
| `632` | [632-compact-hud-world-visibility-20261117.md](632-compact-hud-world-visibility-20261117.md) — компактный HUD: найденный дефект приёмки627 | 59 | — |
| `633` | [633-idle-ui-invalidation-and-combat-gate-20261117.md](633-idle-ui-invalidation-and-combat-gate-20261117.md) — не менять спокойный UI без изменения результата | 156 | — |
| `634` | [634-ui-stroke-transform-and-effects-cost-20261117.md](634-ui-stroke-transform-and-effects-cost-20261117.md) — движение UI без повторного layout и один uniform-блок | 133 | — |
| `635` | [635-ui-animation-contract-20261117.md](635-ui-animation-contract-20261117.md) — проверка контракта UI animation | 74 | — |
| `636` | [636-kimi-walker-commander-patch-review-20261117.md](636-kimi-walker-commander-patch-review-20261117.md) — review пакета Kimi Walker/Commander на текущем main | 66 | — |
| `638` | [638-kimi-forest-dust-current-rebase-20261117.md](638-kimi-forest-dust-current-rebase-20261117.md) — review и перенос forest/foliage-dust на текущий main | 96 | — |
| `639` | [639-kimi-test-fast-skip-review-20261117.md](639-kimi-test-fast-skip-review-20261117.md) — review test-only пакета Kimi | 72 | — |
| `640` | [640-construction-timed-upgrades-current-review-20261117.md](640-construction-timed-upgrades-current-review-20261117.md) — construction: штатные timed upgrades вместо fixture override | 76 | — |
| `641` | [641-ui-motion-kimi-time-test-review-20261117.md](641-ui-motion-kimi-time-test-review-20261117.md) — review двух ui_motion test-only cases Kimi | 49 | — |
| `642` | [642-native-context-controls-cold-hud-islands-20261117.md](642-native-context-controls-cold-hud-islands-20261117.md) — реальные context controls, холодный HUD и раздельные острова | 192 | — |
| `643` | [643-antigravity-handoff-current-reconciliation-20261117.md](643-antigravity-handoff-current-reconciliation-20261117.md) — сверка Antigravity review с текущими handoff-переносами | 56 | — |
| `644` | [644-antigravity-layout-motion-current-20261117.md](644-antigravity-layout-motion-current-20261117.md) — Antigravity UI/layout/motion на актуальном коде | 174 | — |
| `645` | [645-antigravity-walking-current-20261117.md](645-antigravity-walking-current-20261117.md) — walking patch04 на текущем исходнике | 178 | — |
| `646` | [646-physical-forest-and-snapshot-optimization-20261118.md](646-physical-forest-and-snapshot-optimization-20261118.md) — физическая листва, Walker04 и snapshot после 645 | 211 | — |
| `647` | [647-ui-post644-context-and-compact-queue-20261118.md](647-ui-post644-context-and-compact-queue-20261118.md) — контекст каталога и компактная очередь после646 | 165 | — |
| `648` | [648-antigravity-round2-walking-memo-and-continuation-20261118.md](648-antigravity-round2-walking-memo-and-continuation-20261118.md) — Antigravity Round 2: walking memo, Spider continuation и empty-skip | 159 | — |
| `649` | [649-antigravity-nav-route-fastpaths-20261118.md](649-antigravity-nav-route-fastpaths-20261118.md) — Round 3: route/corridor/pose fast paths на текущем648 | 145 | — |
| `650` | [650-antigravity-wave-capture-and-abyss-goal-20261118.md](650-antigravity-wave-capture-and-abyss-goal-20261118.md) — Round4: wave capture tail и Spider abyss goal | 150 | — |
| `651` | [651-antigravity-felling-cursor-and-ui-idle-20261118.md](651-antigravity-felling-cursor-and-ui-idle-20261118.md) — потоковый фронт валки и idle Layout UI: приёмка Round 5 | 180 | — |
| `652` | [652-antigravity-wave-frontier-and-orders-20261118.md](652-antigravity-wave-frontier-and-orders-20261118.md) — Round6: точные оптимизации wave frontier и battle orders | 177 | — |
| `653` | [653-patch17-review-and-responsiveness-regression-20261118.md](653-patch17-review-and-responsiveness-regression-20261118.md) — review Round7/Patch17: допуск отклонён из-за управления | 129 | — |
| `654` | [654-antigravity-cut-feet-motor-and-resting-debris-20261118.md](654-antigravity-cut-feet-motor-and-resting-debris-20261118.md) — review Patch18: cut_feet, motor и покоящиеся обломки | 147 | — |
| `655` | [655-antigravity-verified-felling-and-release-origin-20261118.md](655-antigravity-verified-felling-and-release-origin-20261118.md) — verified pristine runs, deferred memo и происхождение release | 148 | — |
| `656` | [656-antigravity-indexed-gait-memo-and-nav-crush-belt-20261118.md](656-antigravity-indexed-gait-memo-and-nav-crush-belt-20261118.md) — review Patch20: indexed alternative memo и nav crush/belt | 137 | — |
| `657` | [657-antigravity-wall-step-and-retracted-swing-20261118.md](657-antigravity-wall-step-and-retracted-swing-20261118.md) — Patch21: непреодолимая стена и постановка шагающей стопы | 147 | — |
| `658` | [658-antigravity-wave-ceiling-and-crater-planes-20261118.md](658-antigravity-wave-ceiling-and-crater-planes-20261118.md) — Patch22: ceiling memo и crater planes с независимыми оракулами | 155 | — |
| `659` | [659-laser-fragment-heatmap-presentation-20261118.md](659-laser-fragment-heatmap-presentation-20261118.md) — Тепловые карты отделившихся секций: цвет не зависит от очереди mesh | 106 | — |
| `660` | [660-ui-production-hierarchy-and-optical-chips-20261118.md](660-ui-production-hierarchy-and-optical-chips-20261118.md) — Иерархия production HUD, лёгкие optical recipes и янтарные pixel filters | 133 | — |
| `661` | [661-ui-upcoming-orders-and-real-production-exit-20261118.md](661-ui-upcoming-orders-and-real-production-exit-20261118.md) — Следующие заказы, сборка/оплата и настоящее завершение производства | 112 | — |
| `662` | [662-combat-core-bore-aim-and-motion-scratch-20261118.md](662-combat-core-bore-aim-and-motion-scratch-20261118.md) — Сквозной пробой ядра, прицеливание по живой части ядра и MotorScratch в motion_commit | 54 | — |
| `663` | [663-gait-sole-climbable-and-wall-retraction-20261119.md](663-gait-sole-climbable-and-wall-retraction-20261119.md) — Полная проверка проб подошвы у отвесной стены (`step_sole_climbable`) и укорачивание коридора без 2-тиковой осцилляции | 49 | — |
| `664` | [664-granular-tileset-and-parallel-support-sources-20261119.md](664-granular-tileset-and-parallel-support-sources-20261119.md) — Побитово идентичное ускорение `material_flow` (`TileQueueSet`) и параллельной публикации `support_sources` | 52 | — |
| `665` | [665-ui-spatial-catalog-alloc-and-zero-warnings-20261119.md](665-ui-spatial-catalog-alloc-and-zero-warnings-20261119.md) — Устранение покадровых аллокаций в `spatial_ui` / `construction` и чистота сборки `sim-core` + `render` (`0` предупреждений) | 49 | — |
| `666` | [666-walker04-hilly-forest-and-slope-leveling-20261119.md](666-walker04-hilly-forest-and-slope-leveling-20261119.md) — Walker04 на холмистом лесу: устранение ~1с фризов, ускорение дебриса и стабилизация крена на склонах | 32 | — |
| `668` | [668-motion-forest-tank-craters-avoidance-audit-and-fixes-20261119.md](668-motion-forest-tank-craters-avoidance-audit-and-fixes-20261119.md) — Round 668: Motion, Forest Tank, Craters & Avoidance Audit and Fixes (2026-11-19) | 32 | — |
| `669` | [669-walking-review-and-improvements-20261120.md](669-walking-review-and-improvements-20261120.md) — Round 669: Full Walking System Review & Improvements (2026-11-20) | 49 | — |
| `670` | [670-delivery-and-ui-qa-journal-20261120.md](670-delivery-and-ui-qa-journal-20261120.md) — Единый журнал приёмки UI и поставок раундов 596–670 | 1946 | — |
| `671` | [671-walking-support-validation-history-20261115.md](671-walking-support-validation-history-20261115.md) — История промежуточных проверок живых опор и сквозной ходьбы (раунды 604–608) | 152 | — |
| `672` | [672-building-damage-and-repair.md](672-building-damage-and-repair.md) — Частичное разрушение зданий, функции и автоматический ремонт | 202 | — |
| `673` | [673-ui-reference-mismatch-review-20261117.md](673-ui-reference-mismatch-review-20261117.md) — Ревью UI против референсов: цвет, композиция и контекстные проекции | 292 | — |
| `674` | [674-terrain-routes-local-hulls.md](674-terrain-routes-local-hulls.md) — ADR-484: маршрут по рельефу, корпуса — при контакте | 31 | — |
| `675` | [675-flat-route-poses.md](675-flat-route-poses.md) — ADR-485: точная поза на доказанно ровной плитке | 31 | — |
| `676` | [676-laboratory-events-and-structural-tests.md](676-laboratory-events-and-structural-tests.md) — Воздействия и физические сценарии в конструкторе | 139 | — |
| `677` | [677-live-laboratory-tools.md](677-live-laboratory-tools.md) — Живые инструменты во время симуляции | 109 | — |
| `678` | [678-fragment-landing-continuity.md](678-fragment-landing-continuity.md) — Осколки не меняют форму при приземлении | 93 | — |
| `679` | [679-resting-fragment-render-batches.md](679-resting-fragment-render-batches.md) — Постоянные осколки: точные пакеты отрисовки и повторный расчёт | 175 | — |
| `680` | [680-fragment-material-inspection.md](680-fragment-material-inspection.md) — Пипетка: материал обломка вместо грунта под ним | 74 | — |
| `681` | [681-inspector-surface-glow.md](681-inspector-surface-glow.md) — Пипетка: светящаяся поверхность выбранного кубика | 83 | — |
| `682` | [682-material-flow-repeatability.md](682-material-flow-repeatability.md) — Повторяемость и стоимость расчёта песка и воды | 123 | — |
| `683` | [683-simulation-surround.md](683-simulation-surround.md) — Цифровой стенд и лабораторная ёмкость | 122 | — |
| `684` | [684-live-first-person-tools.md](684-live-first-person-tools.md) — Живые инструменты от первого лица | 138 | — |
| `685` | [685-model-orbit-controls.md](685-model-orbit-controls.md) — Осмотр детали вокруг центра | 51 | — |
| `686` | [686-crawler-salvage.md](686-crawler-salvage.md) — Краулер-сборщик и опыт после взрыва | 115 | — |
| `687` | [687-dune-rockfall.md](687-dune-rockfall.md) — Дюна и падение камней | 108 | — |
| `688` | [688-water-gravity-and-fixed-sources.md](688-water-gravity-and-fixed-sources.md) — Физическое падение воды и стабильная подача инструментами | 108 | — |
| `689` | [689-live-weapon-input.md](689-live-weapon-input.md) — Живое оружие: подача, прицел и общие снаряды | 102 | — |
| `690` | [690-editable-lab-scenarios.md](690-editable-lab-scenarios.md) — Редактируемые сценарии лаборатории | 22 | — |
| `691` | [691-hot-materials.md](691-hot-materials.md) — Горячие материалы и будущий расплав | 40 | — |
| `692` | [692-crawler-unit.md](692-crawler-unit.md) — Краулер как юнит и база | 24 | — |
| `693` | [693-rock-roll-and-sand.md](693-rock-roll-and-sand.md) — Вращение камней и песчаный след | 21 | — |
| `694` | [694-direct-heat-capacity.md](694-direct-heat-capacity.md) — Прямое попадание при заполненном поле нагрева | 24 | — |
| `695` | [695-water-thermal.md](695-water-thermal.md) — Heat and water | 27 | — |
| `696` | [696-water-spread.md](696-water-spread.md) — Faster water spreading | 23 | — |
| `697` | [697-section-metrics.md](697-section-metrics.md) — Laboratory section metrics: first stage | 48 | — |
| `698` | [698-laboratory-replay.md](698-laboratory-replay.md) — Laboratory experiment recording | 46 | — |
| `699` | [699-he-fragment-support.md](699-he-fragment-support.md) — Fragment support after a live high-explosive shot | 35 | — |
| `700` | [700-molten-flat-drift.md](700-molten-flat-drift.md) — Molten material drifting across flat ground | 24 | — |
| `701` | [701-global-terrain-metrics.md](701-global-terrain-metrics.md) — Continuous terrain metric display | 36 | — |
| `702` | [702-recent-systems-review.md](702-recent-systems-review.md) — Recent laboratory systems review | 25 | — |
| `703` | [703-custom-physics-alternatives-20261115.md](703-custom-physics-alternatives-20261115.md) — Кастомная физика: от capsule и грязи до SDF и MPM | 427 | — |
| `704` | [704-opus-ui-ux-review-and-fixes-20261121.md](704-opus-ui-ux-review-and-fixes-20261121.md) — Ревью UI/UX Opus против референсов, приёмка dev-v1/dev-v2 и финальный релиз (2026-11-21) | 900 | — |
| `705` | [705-chlorophyll-glassengine-splat-integration-20261121.md](705-chlorophyll-glassengine-splat-integration-20261121.md) — Интеграция R&D-пакетов Chlorophyll Engine, GlassEngine/HŌRU и Blender 5.3 3DGS (2026-11-21) | 120 | — |
| `706` | [706-all-terrain-smooth-walking-20261121.md](706-all-terrain-smooth-walking-20261121.md) — Плавная всепроходная ходьба всех классов шагоходов по лесу, склонам и живым кратерам (2026-11-21) | 128 | — |
| `707` | [707-all-12-surfaces-walker-polish-20261121.md](707-all-12-surfaces-walker-polish-20261121.md) — Полная доводка всепроходной ходьбы всех 4 классов шагоходов по всем 12 поверхностям движка (2026-11-21) | 169 | — |
| `708` | [708-biomechanical-locomotion-and-hermite-ik-20261121.md](708-biomechanical-locomotion-and-hermite-ik-20261121.md) — Биомеханическая локомоция, мягкая `C^1` инверсная кинематика, мировые фазовые кэши и кубическая интерполяция Эрмита `200 FPS` (2026-11-21) | 214 | — |
| `709` | [709-walking-verification-and-dev-toolkit-20261122.md](709-walking-verification-and-dev-toolkit-20261122.md) — Единый инструментарий верификации, A/B-шлюза, zero-recompile подбора `.ron` и биомеханической инспекции `200 FPS` шагающих машин (2026-11-22) | 160 | — |
| `710` | [710-walking-toolkit-v2-scenarios-grid-sweep-and-ghost-inspector-20261122.md](710-walking-toolkit-v2-scenarios-grid-sweep-and-ghost-inspector-20261122.md) — Инструментарий локомоции v2: двукратное ускорение цикла, все 6 `.ron`-целей, декартовы `--batch`-сетки Pareto, сценарии `squad`/`crossing`/`retarget` и `200 FPS` Ghost A/B инспектор (2026-11-22) | 157 | — |
| `711` | [711-universal-int8-ml-walking-and-hybrid-modes-20261122.md](711-universal-int8-ml-walking-and-hybrid-modes-20261122.md) — Универсальный целочисленный `INT8` ML-контроллер походки и трёхрежимная архитектура `Classical` / `Hybrid` / `Ml` (`ADR-892`) | 49 | — |
| `712` | [712-opus-review-biped-antitwitch-and-torture-suite-20261122.md](712-opus-review-biped-antitwitch-and-torture-suite-20261122.md) — Устранение рывков ног двуногих, расширенная torture-матрица и `200 FPS` паритет интерполяции стопы (`ADR-893`) | 49 | — |
| `713` | [713-locomotion-and-animation-smoothness-overhaul-20261122.md](713-locomotion-and-animation-smoothness-overhaul-20261122.md) — Плавность походки и субтиковых анимаций `200 FPS` без потери качества ходьбы (`ADR-894`) | 44 | — |
| `714` | [714-intuitive-anti-hesitation-and-multiwalker-traffic-20261122.md](714-intuitive-anti-hesitation-and-multiwalker-traffic-20261122.md) — Отзывчивость приказа, манёвренность, групповой разъезд и 3D-развязка ног всех шагоходов (`ADR-895`) | 64 | — |
| `715` | [715-continuum-integration-quench-steam-and-brick-optimizations-20261123.md](715-continuum-integration-quench-steam-and-brick-optimizations-20261123.md) — Сведение континуум-физики (`continuum-fixes`), закалка конечностей и расплава в воде, объёмный пар и 3D-оптимизации (`ADR-896`) | 37 | — |
| `716` | [716-ml-v5-tactical-battle-ai-and-gpu-batch-integration-20261123.md](716-ml-v5-tactical-battle-ai-and-gpu-batch-integration-20261123.md) — Интеграция и доводка локомоции `v5` (`NavHead`), тактического боевого ИИ (`battle_ai_ml`) и сверяемого пакетного GPU-ядра `INT8 SCReLU` (`ADR-897`) | 78 | — |
| `717` | [717-main-week-review-20261124.md](717-main-week-review-20261124.md) — Ревью main за семь суток, 17–24 ноября 2026, с разбором локомоции, ML и континуум-физики | 461 | — |
| `718` | [718-ui-style-review-20261125.md](718-ui-style-review-20261125.md) — Ревью UI по референсам и реализация визуальной доводки 25 ноября | 266 | — |
| `719` | [719-ui-complete-20261125.md](719-ui-complete-20261125.md) — Согласование боевого HUD, меню, справки, настроек и лаборатории с оптическими референсами | 74 | — |
| `720` | [720-reference-detail-ui-20261125.md](720-reference-detail-ui-20261125.md) — Подробный разбор 42 деталей последнего референса и перенос в нативный UI | 96 | — |
| `721` | [721-production-instruments-ui-20261125.md](721-production-instruments-ui-20261125.md) — Приборная иерархия производства и облегчение HUD | 44 | — |
| `722` | [722-tooltip-cards-commands-ui-20261125.md](722-tooltip-cards-commands-ui-20261125.md) — Читаемые длинные названия, лёгкие карточки и командный блок | 38 | — |
| `723` | [723-reference-production-queue-20261125.md](723-reference-production-queue-20261125.md) — Непрерывный приборный ряд производства по последнему референсу | 34 | — |
| `724` | [724-resource-history-graphs-20261125.md](724-resource-history-graphs-20261125.md) — Тонкие графики реальной истории материала и энергии по референсу | 32 | — |
| `725` | [725-mega-performance-audit-20261125.md](725-mega-performance-audit-20261125.md) — 725 — Mega Performance Audit & Bottleneck Prioritization (2026-11-25) | 160 | — |
| `726` | [726-ui-reference-audit-20261126.md](726-ui-reference-audit-20261126.md) — Визуальное ревью UI «Периметра» · 26 ноября 2026 | 84 | — |
| `727` | [727-ui-full-pass-20261126.md](727-ui-full-pass-20261126.md) — Боевой интерфейс, лаборатория и меню — 26 ноября 2026 | 44 | — |
| `728` | [728-fragment-rendering-deep-research-20261126.md](728-fragment-rendering-deep-research-20261126.md) — 728 — Deep Research: Rendering & Smooth Motion of 3D Debris Fragments (2026-11-26) | 143 | — |
| `729` | [729-ui-usability-review-20261126.md](729-ui-usability-review-20261126.md) — Читаемость и согласованность UI — 26 ноября 2026 | 60 | — |
| `730` | [730-debris-and-rubble-physics-deep-research-20261126.md](730-debris-and-rubble-physics-deep-research-20261126.md) — Баллистика обломков, кучи завалов и их стоимость под колёсами | 196 | — |
| `731` | [731-walker-motion-and-locomotion-deep-research-20261127.md](731-walker-motion-and-locomotion-deep-research-20261127.md) — Походка, навигация и связанная нагрузка движения | 218 | — |
| `732` | [732-mega-code-review-20261128.md](732-mega-code-review-20261128.md) — Сквозное ревью движка, SIM/replay, ресурсов, рендера и проверяемости | 544 | — |
| `733` | [733-documentation-audit-20261128.md](733-documentation-audit-20261128.md) — Сквозной аудит документации, актуализация канона и проверка архива | 483 | — |
| `734` | [734-motion-systems-deep-review-20261129.md](734-motion-systems-deep-review-20261129.md) — Сквозное глубокое ревью движения, опор, столкновений и ML | 398 | — |
| `735` | [735-full-code-review-20261129.md](735-full-code-review-20261129.md) — Сквозное кодовое ревью всех слоёв, новые repro и сверка с документацией | 315 | — |
| `736` | [736-motion-evolution-and-documentation-diff-review-20261130.md](736-motion-evolution-and-documentation-diff-review-20261130.md) — Эволюция движения, diff документации и повторная проверка | 380 | — |
| `737` | [737-adversarial-state-and-validation-review-20261130.md](737-adversarial-state-and-validation-review-20261130.md) — Недоверенные снимки, кэши и проверка продолжений | 187 | — |
| `738` | [738-gpu-meshing-and-combat-contract-review-20261130.md](738-gpu-meshing-and-combat-contract-review-20261130.md) — GPU, meshing, боевые очереди и доказательства World | 164 | — |
| `739` | [739-molten-combustion-and-prepass-review-20261130.md](739-molten-combustion-and-prepass-review-20261130.md) — Расплав, горение и боевые prepass-контракты | 163 | — |
| `740` | [740-kimi-review-verification-20261130.md](740-kimi-review-verification-20261130.md) — Повторная проверка аудитов 732–739 | 145 | — |
| `741` | [741-documentation-reconciliation-20261201.md](741-documentation-reconciliation-20261201.md) — Сверка канона, рабочих сборок и архива | 80 | — |
| `742` | [742-dirt-town-physics-and-post-voxel-architecture-20261210.md](742-dirt-town-physics-and-post-voxel-architecture-20261210.md) — Dirt Town, замена вокселей и переносимые физические/рендерные идеи | 768 | — |
| `743` | [743-main-documentation-reconciliation-20261210.md](743-main-documentation-reconciliation-20261210.md) — Полная сверка документации с `main@b780234a` | 110 | — |
| `744` | [744-skirmish-economy-and-doctrines-20261225.md](744-skirmish-economy-and-doctrines-20261225.md) — Ускорение экономики схватки, калибровка T1–T4 и пять стратегических доктрин ИИ (2026-12-25) | 50 | — |
| `745` | [745-integration-visual-review-20261226.md](745-integration-visual-review-20261226.md) — Слияние графики, экономики, геологии и проверка освещения Полигона | 677 | — |
| `746` | [746-realism-methods-20261226.md](746-realism-methods-20261226.md) — Игры, генераторы, прежние исследования и проверяемые решения для карты | 262 | — |
| `747` | [747-independent-reviews-20261226.md](747-independent-reviews-20261226.md) — Проверки Neon и Carbon, рельеф, свет, следы и генерация | 137 | — |
| `748` | [748-terrain-light-scale-20261227.md](748-terrain-light-scale-20261227.md) — Игровая камера, рельеф, свет и лес после выпуска V09 | 517 | — |
| `749` | [749-light-and-destruction-20261227.md](749-light-and-destruction-20261227.md) — Бой и Полигон с игровой камеры, погода и разрушения | 668 | — |
| `750` | [750-rtx-water-and-lighting-20261228.md](750-rtx-water-and-lighting-20261228.md) — Аппаратные лучи, отражения воды и освещение | 326 | — |
| `751` | [751-global-visual-review-20261228.md](751-global-visual-review-20261228.md) — Визуальное ревью карты, независимые проверки, скалы и геометрия света | 551 | — |
| `752` | [752-path-lighting-20261228.md](752-path-lighting-20261228.md) — Короткие пути света, пространственный и временной фильтры | 246 | — |
| `753` | [753-amber-route-and-restore-20261228.md](753-amber-route-and-restore-20261228.md) — Экспедиция за янтарём, погрузка, возврат и восстановление | 175 | — |
| `754` | [754-studio-library-20261229.md](754-studio-library-20261229.md) — Формат переиспользуемых объектов и проверка библиотеки Voxel Studio | 31 | — |
| `755` | [755-astra33-mountains-20261230.md](755-astra33-mountains-20261230.md) — Форма гор, фотографии, ориентиры из игр и проверка силуэтов | 48 | — |
| `756` | [756-forest-light-20261230.md](756-forest-light-20261230.md) — Свет на хвое, дальние деревья и стоимость трассировки | 56 | — |
| `757` | [757-external-3d-ai-and-graphics-tech-review-20261231.md](757-external-3d-ai-and-graphics-tech-review-20261231.md) — Разбор пяти внешних 3D/AI/графических технологий и применимость к конвейеру rts-vox (2026-12-31) | 128 | — |
