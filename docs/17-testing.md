# 17 — Быстрые проверки и стенды

Нормативно. Исторические срезы промежуточных прогонов по коммитам вынесены в `analysis/671-walking-support-validation-history-20261115.md`, `analysis/586-validation-cycle-review-20261113.md`, `analysis/587-locomotion-validation-review-20261113.md`, `analysis/590-step-deadlines-and-contact-review-20261113.md`, `analysis/709-walking-verification-and-dev-toolkit-20261122.md` и `analysis/710-walking-toolkit-v2-scenarios-grid-sweep-and-ghost-inspector-20261122.md`.

## Содержание

- [Принцип и наборы `test-fast.py`](#принцип-и-наборы-test-fastpy)
- [Правила запускателя, кэша и блокировок](#правила-запускателя-кэша-и-блокировок)
- [Порядок рабочего цикла и Python-тесты](#порядок-рабочего-цикла-и-python-тесты)
- [Единый стенд шагающих машин: `walking-lab.py` и `walking_lab`](#единый-стенд-шагающих-машин-walking-labpy-и-walking_lab)
- [Походка: `motion-lab.py`, `gait_report.py` и границы диагностики](#походка-motion-labpy-gait_reportpy-и-границы-диагностики)
- [Специализированные регрессии: барьеры, кратеры и взрывы](#специализированные-регрессии-барьеры-кратеры-и-взрывы)
- [Опциональная графика в `demo` и CPU-сценарий нативного боя](#опциональная-графика-в-demo-и-cpu-сценарий-нативного-боя)

## Принцип и наборы `test-fast.py`

Инструменты быстрой верификации исполняют настоящую симуляцию (`BlastRange`, `nav`, `fx`, `harness` и headless ECS для UI) без создания окна, без обращения к GPU и без изменения физики или шага тика. Тики считаются с максимальной скоростью процессора без ожидания реального времени.

| Набор (`--suite`) | Назначение |
|---|---|
| `smoke` | Базовый быстрый прогон по умолчанию при вызове без `--suite` |
| `architecture` | Механические проверки границ крейтов, пинов версий и детерминизма (`harness/tests/architecture.rs`) |
| `docs` | Реестр ADR, нумерация, локальные ссылки и якоря, открытые вопросы `Q-NN`, полнота архивного индекса и его счётчики (`harness/tests/docs.rs`) |
| `hull-impulse` | Оба каталога техники. Давление при разном размере вокселя, выстрел рядом с танком, восстановление во время скольжения, колонна, встречный удар, стена и склон воронки |
| `movement-quick` | Быстрая проверка походки, старта, лесного склона, малых ступеней, нового кратера, опорной сетки, порогов walking-lab и скольжения машины после взрыва на площадке и перед стеной |
| `movement` | Полный набор движения: удаление грунта под стопой, реклейм, неровный пол, тонкие рельсы, инерция корпуса, внешний импульс и клиренс ног |
| `supports` | Живые источники опоры (`SupportRef`/`Ready`), частичная подошва, `wake`/`reclaim`/`remove`, замена на той же высоте, `restore` и `nav`-опоры |
| `walking-blasts` | Сквозная ходьба четырёх шагающих моделей под перекрывающимися взрывами + попадание в цель переносимой стопы + `support_route_change_tests` |
| `walking-render` | Субтиковая интерполяция Эрмита `200 FPS`, `C^1` Soft-IK и дуга переноса стопы (`render` `gait::tests::` + `bin:blast` `hermite_curved_turn`, `subtick_foot_swing_arc`) |
| `walking-surfaces` | Сквозная плавная ходьба четырёх классов шагоходов по лесу/склонам/кратерам (`16` трасс) и по всем `12` поверхностям движка (`48` трасс) |
| `walking-gate` | Единый дедуплицированный приёмочный шлюз шагающих машин: `movement-quick`, `supports`, `walking-blasts`, `walking-render`, `walking-surfaces` и `architecture` |
| `craters` | Повторные и пересекающиеся воронки, ядерная геометрия, вместимость пула обломков, `drain`, баланс материи и объезд ямы |
| `ai` | Боевой и экономический ИИ, целеуказание и планирование |
| `ml` | Контроллеры походки и тактического ИИ, их Rust/данные и ограничения GPU-конфигурации |
| `scenes` | Проверка штатных сцен и фикстур |
| `ui-animation` | Изолированный контракт `ui_motion`, `optical_ui` и `production_hud` на фиксированном `Time` без GPU |
| `geo-scan` | Пробы геозонда, границы срезов, ввод и пересчёт после копки в настоящем `BlastRange` без GPU |

Для нативной проверки геозонда используйте один боевой снимок с добычей и одинаковую камеру.
Например, при наличии `out/rail-frontline/fixture.bin` эта команда снимает нижний срез Т2 с HUD.
Второй кадр можно получить с `geo_slice='all'` и отдельной выходной папкой.

```powershell
python -B -c "from pathlib import Path as P; from scripts.world_capture import capture_scene; capture_scene(P('out/rail-frontline/fixture.bin'), P('target/release/blast.exe'), P('out/geo/deep'), 'golden', {'cut':(1177,441,823,842,32,427,0,41)}, '1920,1080', load_snapshot=True, hud=True, geo_tier=2, geo_slice='deep')"
python scripts/image-preview.py out/geo/deep/cut.png
```

Для прямого запуска клиента к `--geo-beacon-demo` или `--geo-beacon-demo-t2` добавляется
`--geo-slice all|top|mid|deep`. Эти режимы фиксируют возраст зонда для повторяемости кадров.
Живую калибровку проверяйте в обычном бою через `H`, ЛКМ по земле и кнопку «Т2 томограф».
На Т1 и в зоне помех численные границы пластов в пробе скрыты. Паузный кадр не измеряет боевой FPS.

Набор `docs` проверяет обычные относительные Markdown-ссылки из корневых
руководств и `docs/`, включая заголовки и явные якоря. Локальные артефакты
из `out/` могут отсутствовать в чистой копии. Их наличие проверяется по
манифестам соответствующих прогонов.

Основные команды:

```powershell
python scripts/test-fast.py --suite smoke
python scripts/test-fast.py --suite movement-quick --reuse-passed
python scripts/test-fast.py --suite movement-quick --suite supports --reuse-passed
python scripts/test-fast.py --suite movement
python scripts/test-fast.py --suite walking-blasts --timeout 300
python scripts/test-fast.py --suite walking-render
python scripts/test-fast.py --suite walking-surfaces --timeout 300
python scripts/test-fast.py --suite walking-gate --timeout 300
python scripts/test-fast.py --suite craters --out out/craters
python scripts/test-fast.py --suite ui-animation --suite architecture --suite docs
python scripts/test-fast.py --suite ai
python scripts/test-fast.py --suite scenes

# Точечный фильтр по пакету (обязан найти хотя бы один существующий тест):
python scripts/test-fast.py --package sim-core --filter height_tests:: --filter tracked_motion_tests::

# Запуск без пересборки (строго при неизменном fingerprint исходников и SHA бинарника):
python scripts/test-fast.py --suite movement --no-build

# Просмотр точного перечня тестов без выполнения:
python scripts/test-fast.py --suite movement --list

# Точечный запуск проверки штатных порогов из movement-quick и walking-gate:
python scripts/test-fast.py --package modding --filter stock_walking_gate_parses_and_enforces_bounds
```

Доступна также обёртка `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-fast.ps1` с теми же аргументами. Ключ `--suite` можно повторять: фильтры объединяются по паре `(package, target)`, каждый бинарник собирается и перечисляется один раз, каждый выбранный тест запускается ровно один раз. Совмещать `--suite` с ручными `--package` / `--filter` запрещено. Короткий набор `movement-quick` не заменяет полный `movement` при изменении взаимодействия соседей, сроков шага, `body_inertia`, `leg_clearance` или порядка фаз тика (`Commander` и `Walker04` проверяются на неизменность принятой позиции корпуса при отложенной постановке стоп).

## Правила запускателя, кэша и блокировок

- **Профиль `sim-test`:** включает базовую оптимизацию, инкрементальную сборку и `codegen-units = 256`, полностью отключает LTO (`lto = "off"`, так как `false` в Cargo оставляет тонкий локальный LTO), сохраняя `overflow-checks` и `debug-assertions`. Сборка идёт в отдельный каталог `target/sim-test`, не затрагивая игровой `release` и не подменяя замеры FPS.
- **Строгая проверка выполнения:** запускатель читает реальный путь тестового бинарника из Cargo JSON, сверяет `inventory` (`--list`) и проверяет точные имена и статусы каждого выполненного теста. Несуществующий фильтр, ноль выполненных тестов, одни `ignored`, расхождение счётчиков, падение теста, таймаут или подмена исходников/бинарника во время прогона завершаются ошибкой без записи `pass`-кэша.
- **Переиспользование чистых прогонов (`--reuse-passed`):** обращается к Cargo и переиспользует только ранее подтверждённые чистые тесты механики SIM и `libtest` `nav`/`fx` при полном совпадении SHA бинарника, настроек сборки, версии запускателя и журнала реального прогона. Проверки документации, сценариев, внешних файлов и генерации превью всегда исполняются заново. В отчёте переиспользованные тесты пишутся отдельно в `reused_passed`; для замеров времени флаг не применяется.
- **Учёт вшитых файлов:** `source_hash` включает прямые строковые `include_str!` и `include_bytes!` (включая конфиги и `.wgsl`). Режим `--no-build` не совмещается с `--reuse-passed`.
- **Изоляция ресурсов и блокировка рабочей папки:** на Windows дочерний PowerShell вызывается с `-NoProfile -ExecutionPolicy Bypass` (выбирается `pwsh`, при его отсутствии — `powershell`), окно скрыто, приоритет `BelowNormal`, маска CPU `5` (не более двух заданий сборки, один поток `libtest`/Rayon). Таймауты по умолчанию: сборка `600 с`, тестовый процесс `480 с`. `test-fast.py`, `walking-lab.py` и `motion-lab.py` делят общую системную блокировку `target/validation.lock` и не запускают конкурирующие тяжёлые сборки или прогоны параллельно.
- **Артефакты прогона:** `out/fast-tests/latest/test-index.json` хранит список имён, счётчики `passed/failed/ignored`, времена сборки и исполнения, SHA бинарника и fingerprint `Rust/RON/Cargo`; хвост падения выводится в консоль чистым UTF-8 без искажения кириллицы в `cp1252`.

## Порядок рабочего цикла и Python-тесты

1. После локальной правки — точечная регрессия и короткий набор затронутой подсистемы (`movement-quick`, `ui-animation`, `architecture`, `docs`).
2. После изменения межмодульного контракта или порядка фаз — расширенный набор (`movement`, `supports`, `craters`, `walking-gate`), включая сверку `workers` и `snapshot/restore`.
3. Для шагающих машин — точечный прогон и подбор `.ron` в `walking-lab.py`, затем A/B-сверка базовой матрицы и финальный шлюз `--suite walking-gate`; для гусеничных и коротких плоских трасс дополнительно доступны `motion-lab.py` и офлайн-анализатор `gait_report.py`.
4. Финальный `release` собирается один раз после прохождения всех headless-проверок и визуальной итерации. Для осмотра кадров запускается `python scripts/image-preview.py <png...>` с проверкой лёгких `*.preview.jpg`.

Самопроверка всех Python-инструментов репозитория (профилировщики, отчёты походки, превью изображений, `walking-lab.py` и сам `test-fast.py`) запускается без игры одной командой:

```powershell
python -m unittest discover -s scripts -p 'test_*.py'
```

## Единый стенд шагающих машин: `walking-lab.py` и `walking_lab`

Модуль `sim_core::blast::walking_arenas` задаёт единый детерминированный источник истины для `12` поверхностей движка (`EngineSurface`: `soil` / `SoilGrass`, `forest` / `DenseForest`, `hills` / `TerracedHills`, `forest-hills` / `ForestedHills`, `craters` / `CratersDynamic`, `stairs` / `ConcreteSteelStairs`, `boulders` / `RockyBoulders`, `rubble` / `DebrisRubbleHeaps`, `sand` / `SandDunesFlow`, `water` / `WaterFordShore`, `molten` / `MoltenScorched`, `canyon` / `SCanyonCauseway`), `4` классов шагоходов (`strider`, `spider`, `walker04`, `commander`) и групповых арен (`setup_multi_surface_case_unissued`), общий для unit-тестов `sim-core` и бинарного стенда `walking_lab`. Во время обычных и пакетных прогонов чанки рельефа генерируются лениво вдоль маршрута; функция `materialize_arena_for_snapshot` материализует процедурные чанки полигона для снимков, сверки `replay` и финального хеша одиночной трассы, сохраняя рельеф кастомной арены при автономном `BlastRange::restore` и в `blast.exe --load`.

```powershell
# Справка по доступным шагоходам, поверхностям, пресетам, сценариям и целям .ron:
python scripts/walking-lab.py --list

# Полная матрица 48 трасс (12 поверхностей × 4 шагохода) со сверкой replay и сохранением эталона:
python scripts/walking-lab.py --preset all --jobs 4 --replay-check --save-baseline out/walking-lab/baseline.json --out out/walking-lab/matrix

# A/B-дифф против эталона и автоматический регрессионный шлюз без вызова Cargo:
python scripts/walking-lab.py --no-build --preset all --jobs 4 --diff-baseline out/walking-lab/baseline.json --gate --out out/walking-lab/diff-check

# Одиночный отладочный прогон конкретной пары поверхность/шагоход:
python scripts/walking-lab.py --no-build --walkers spider --surfaces molten --out out/walking-lab/single

# Многомерный декартов подбор .ron в одном процессе --batch с Pareto-ранжированием и экспортом победителя:
python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs,hills --sweep sim:walking.gait.lift_cm=32,40,52 --sweep walking-terrain:multiped.step_pct=95,115 --write-best out/walking-lab/best --out out/walking-lab/grid-sweep

# Пакетная оценка набора готовых кандидатов .ron (папка или список файлов через запятую):
python scripts/walking-lab.py --no-build --walkers strider,spider --surfaces hills,craters --eval-candidates sim:data/sim.ron,out/walking-lab/best/sim.ron --out out/walking-lab/eval-cands

# Многоюнитовый трафик (squad, crossing) и живые перенацеливания приказа движения (retarget):
python scripts/walking-lab.py --no-build --scenario squad --surfaces forest-hills,stairs,canyon --jobs 4 --replay-check --out out/walking-lab/squad
python scripts/walking-lab.py --no-build --scenario crossing --walkers strider,commander --surfaces forest,stairs,canyon --jobs 4 --replay-check --out out/walking-lab/crossing
python scripts/walking-lab.py --no-build --scenario retarget --walkers strider,spider,walker04,commander --surfaces hills,boulders --jobs 4 --replay-check --out out/walking-lab/retarget

# Инъекция боевой потери конечности и бокового импульса на заданном тике:
python scripts/walking-lab.py --no-build --walkers strider,spider --surfaces hills,craters --sever-legs 0 --shove 10.0,-6.0 --fault-tick 90 --out out/walking-lab/faults

# Ghost A/B биомеханический инспектор 20 Гц + 200 FPS со ступенчатым рельефом (вживую и офлайн):
python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --trace-out out/walking-lab/trace-base.json --out out/walking-lab/trace-base-run
python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --sim out/walking-lab/best/sim.ron --compare-trace out/walking-lab/trace-base.json --html out/walking-lab/ghost-inspector --out out/walking-lab/ghost-run
python scripts/walking-lab.py --from-trace out/walking-lab/ghost-run/trace.json --compare-trace out/walking-lab/trace-base.json --html out/walking-lab/inspector-offline

# Выгрузка 4 ключевых .bin-снимков, параллельный рендер превью и витрина contact-sheet.html:
python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --snapshot-dir out/walking-lab/snaps --capture-previews --out out/walking-lab/previews
```

- **Пресеты, сценарии и адаптивная привязка ядер CPU:** `--preset quick` запускает `4` представительные арены (`forest-hills`, `craters`, `stairs`, `canyon`), `--preset hard` — `4` тяжёлые арены контакта и манёвра (`molten`, `boulders`, `rubble`, `canyon`), `--preset all` — все `12` штатных поверхностей (`48` прогонов), `--preset torture` — расширенный набор со специальными аренами `metronome`, `split-stair` и `side-slope`. Ключ `--scenario` выбирает режим прогона (`solo`, `squad`, `crossing`, `retarget`, `metronome`, `pivot`, `strafe-aim`, `slalom`, `stop-reverse-spam`, `shove-midswing`, `bridge-2v2`), а ключ `--locomotion-mode classical|hybrid|ml` переключает режим контроллера походки поверх выбранного пакета весов. Ключ `--jobs 1..4` распараллеливает независимые задачи внутри `walking_lab`; на Windows `bounded_lab_environment(jobs)` выставляет приоритет `BelowNormal` и формирует чётную маску физических ядер под `2..4` задания (`0x5`, `0x15`, `0x55`) с безопасным пересечением системной маски `GetProcessAffinityMask`.
- **Кэш отпечатков файлов и штампа сборки (`target/walking-lab-filecache.json`, `target/walking-lab-stamp.json`):** `walking_compile_fingerprints` кэширует SHA-256 и список вложений `include_str!`/`include_bytes!` каждого файла `.rs`/`.toml`/`.ron` по паре `(mtime_ns, size)`, пересчитывая хеш исполняемого файла напрямую. Штамп сборки отслеживает `crates_sha256`, индивидуальные `ron_hashes`, `rust_source_sha256`, `binary_sha256` и переменные окружения сборки. При совпадении штампа (в том числе когда изменены только `.ron`-файлы, явно перекрытые в рантайме) `walking-lab.py` пропускает вызов Cargo; флаг `--no-build` требует валидного штампа без обращения к компилятору, `--force-build` принудительно вызывает Cargo.
- **Семь целей рантайм-перекрытий `.ron`, N-мерный `--sweep`, `--eval-candidates` и пакетный `--batch`:**
  `BlastRange::apply_full_walking_overrides` и `Motion::apply_chassis_overrides`
  принимают без перекомпиляции шесть конфигов движения: `--walking-terrain`
  (`data/walking-terrain.ron`), `--walking-ml` (`data/walking-ml.ron`),
  `--navigation` / `range-navigation` (`data/range-navigation.ron`), `--sim`
  (`data/sim.ron`), `--spider` (`data/spider.ron`) и `--walker-rig`
  (`data/walker-rig.ron`). Седьмая цель, `--walking-gate`
  (`data/walking-gate.ron`), загружается через `OverrideCache` и задаёт пороги
  `evaluate_gate_violations`, а не параметры контроллера движения.

  Повторяемый ключ `--sweep <target>:<path>=<v1,v2,...>` поддерживает пути глубины
  `1..3` (включая вложенные блоки `Some((...))`), проверяет существование секций/полей
  и тип скаляра с сохранением комментариев до захвата блокировки и формирует
  одномерную серию либо многомерную декартову сетку по одной или нескольким целям
  `.ron`. Ключ `--eval-candidates <target>:<dir_or_comma_paths>` оценивает набор
  готовых `.ron`-файлов из каталога или списка путей. Все точки сетки или кандидаты
  исполняются за один вызов процесса `walking_lab.exe --batch <batch.json> --batch-out
  <batch-results.json>` с кэшированием разобранных конфигов (`OverrideCache`) и пулом
  потоков `std::thread::scope`. Функция `score_summary` проверяет допустимость точки
  (`reached`, нулевые простои и аварийные выходы, баланс материи, `replay`), вычисляет
  `quality_score` и помечает лучшую конфигурацию `★ BEST` (`best_point_id`,
  `best_label`, `best_score`) в таблице и `sweep.json`; ключ `--write-best <path>`
  сохраняет победившие `.ron`-файлы.
- **Живой клиренс подошвы, трафик, A/B-дифф и шлюз (`--gate`):** сводка `summary.json` (`schema_version: 1`) агрегируется по `7` компонентам (`1-Route`, `2-Steering`, `3-Suspension/CoM`, `4-Gait/Foothold`, `5-FootAnchor`, `6-2BoneIK`, `7-CPU/SubTick`) с прямой привязкой аномалий к исходным модулям крейтов `nav`, `sim-core` и `render`. Расчёт высоты несущего пола `non_yielding_floor` (игнорирующий нависающую листву, стволы и капли шлака) и ориентированных 3D-проб подошвы записывает в `RunSummary` поля `scenario`, `hull_contacts`, `retarget_orders`, `min_retarget_spd_pct`, `min_foot_gap_mm` и `max_swing_clearance_mm`, а в покадровую трассу — `ground_y_mm`, `foot_floor_mm` и `foot_gap_mm` (`diagnose_summary` относит `min_foot_gap_mm < -15 мм` к `5-FootAnchor`, скученность `hull_contacts` в `squad`/`crossing` — к `2-Steering`, просадку скорости при перенацеливании в `retarget` — к `1-Route`). Ключ `--replay-check` на тике `45` снимает снимок и в отдельном потоке на `2` воркерах сверяет потиковые `state_hash_with_scratch` и баланс материи до финиша (включая зеркалирование активных перекрытий и контроллера `retarget`). Пара `--save-baseline` / `--diff-baseline` пишет `diff.json` (дельты простоев, тика прибытия, скорости, `motor_p99_us`, `max_pelvis_dy_u`, `max_tilt_step_deg`, `riser_wait_ticks`, углов колена и флаг `hash_same`); `--gate` возвращает код `2` при нарушении инвариантов или превышении допусков (`--stall-tol`, `--pelvis-tol`, `--tilt-tol`).
- **Боевая деградация (`--sever-legs`, `--shove`, `--fault-tick`):** на тике `--fault-tick` (по умолчанию `90`) отключает указанные индексы конечностей в `legs_lost` и прикладывает горизонтальный импульс `shove` для проверки хромоты и восстановления опоры без отдельного тестового бинарника.
- **Ghost A/B биомеханический инспектор `20 Гц + 200 FPS` (`--html`, `--from-trace`, `--compare-trace`):** формирует самодостаточные `index.html` и `biomechanics.svg` без сетевых зависимостей. Инспектор строит монотонную кубическую интерполяцию Эрмита Фритча–Карлсона положения корпуса `root_mm`, квинтическую дугу переноса стопы и аналитический двухзвенный `Soft-IK` (`hip_mm → knee_mm → ankle_mm`) с шагом субтика `5 мс` (`alpha = 0.00..1.00`), отображает вид сверху `X/Z` с выпуклым многоугольником готовых опор `support_poly_xz_mm` и запасом проекции центра масс `com_margin_mm`, сагиттальный вид сбоку `S/Y` со ступенчатым силуэтом воксельного рельефа (`ground_y_mm`, `foot_floor_mm`), текущим зазором подошвы `foot_gap_mm` и нормалями `sole_up`, интерактивную диаграмму поступи Хильдебранда с метками `AnchorTrace` и синхронные графики фаз CPU (`route`, `motor`, `feet`, `world`). Ключ `--compare-trace <base.json>` встраивает эталонную трассу (`COMPARE_TRACE`) с переключателем `Ghost A/B` (клавиша `G`), накладывая полупрозрачный скелет, траекторию таза и пунктирные графики в совпадающей фазе `(tick, alpha)`. Верхняя панель переходов мгновенно перематывает к пиковым аномалиям (`Peak Tilt`, `Min CoM`, `Max ΔPelvis`, `Max Knee °/s`, `Peak CPU`, `Next Event`) и копирует команду `blast.exe --load`; поддерживаются горячие клавиши (`Space`, `←/→` на `±5 мс`, `Shift+←/→` на `±1` тик, `G`).
- **Четырёхслотовые снимки и параллельная витрина превью (`--snapshot-dir`, `--capture-previews`):** во время симуляции удерживаются четыре ограниченных слота снимков (`start`, `mid`, `peak_tilt`, `end`) без потиковой сериализации мира. При `--capture-previews` рендер снимков через `blast.exe --load <snap.bin> --paused --capture <stage_dir> --profile-background --compute-workers 4 --fps-limit 200` выполняется параллельно в `2` потока, конвертируется скриптом `scripts/image-preview.py` в `*.preview.jpg` и оформляется в автономную контактную витрину `previews/contact-sheet.html` с метриками и кнопками копирования `blast.exe --load`.

Шестишаговый порядок верификации правок локомоции и подбора параметров:
1. Одиночный целевой прогон (`walking-lab.py --no-build --walkers <w> --surfaces <s>`) и визуальная сверка `Ghost A/B` трассы (`--compare-trace` + `--html` / `--from-trace`).
2. Подбор скалярных порогов по документированным целям `.ron` через `--sweep` или оценка готовых чекпоинтов через `--eval-candidates` в пакетном режиме `--batch` с экспортом `--write-best`. Перенос чисел в `data/*.ron` выполняется после отдельной проверки кандидата.
3. Проверка группового трафика (`--scenario squad`, `--scenario crossing`) и живых перенацеливаний (`--scenario retarget`) со сверкой `--replay-check`.
4. Проверка устойчивости к боевой потере конечности и боковому импульсу (`--sever-legs`, `--shove`) на рельефе и кратерах.
5. Полная матрица `48` прогонов (`--preset all --jobs 4 --replay-check --diff-baseline <base.json> --gate`). Проверяются применимые пороги простоев, прибытие, баланс материи и replay. Сравнение хешей разных конфигураций имеет смысл только при совпадающем контракте входов.
6. Единый приёмочный прогон `python scripts/test-fast.py --suite walking-gate --timeout 300` перед сборкой `release`.

Последняя исполненная сверка рабочего среза `e92269ec…` подтвердила 92 прошедших
и два упавших теста `sim-core`. Commander не завершил маршрут на
`DebrisRubbleHeaps` и превысил порог простоев на `CratersDynamic`. Раннер
остановился после первого пакета. Исторические 48/48 относятся к своему срезу.
[SURF-01 и повторный прогон](analysis/740-kimi-review-verification-20261130.md#734-и-736--движение-и-обучение).

## Походка: `motion-lab.py`, `gait_report.py` и границы диагностики

```powershell
python scripts/motion-lab.py --scenario flat --out out/motion-lab/flat
python scripts/motion-lab.py --scenario terrain --out out/motion-lab/terrain
python scripts/motion-lab.py --scenario terrain --kind commander --out out/motion-lab/commander
python scripts/motion-lab.py --scenario tracks --out out/motion-lab/tracks
python scripts/motion-lab.py --scenario flat --kind spider --reason-trace --hard-turns --out out/spider-reasons

# Пересборка визуального отчёта или сравнение двух трасс без повторной симуляции:
python scripts/gait_report.py --input out/motion-lab/flat/gait.csv --out out/gait-view
python scripts/gait_report.py --input out/after.csv --baseline out/before.csv --out out/gait-diff

# Узкое профилирование фаз уже собранного стенда походки:
target/sim-test/bench_gait.exe --terrain --kind commander --profile --out out/commander-profile
```

- `motion-lab.py` собирает `bench_gait` в профиле `sim-test` и прогоняет реальный `BlastRange` по `300` тиков на модель со снимком после тика `45` и потиковой сверкой хешей между `1` и `2` воркерами (`tracks` — шесть гусеничных классов; `flat`/`terrain` — четыре шагающих; `--kind` сужает прогон до одной модели).
- Каждый запуск изолирует сырые CSV и снимки в `runs/<uuid>` и выставляет `manifest.success = true` только после завершения анализа и проверки неизменности бинарника; рядом формируются интерактивный `index.html`, лист ключевых поз `poses.svg` и сводка `metrics.json`. Ключ `--binary` для замороженного бинарника помечает отчёт как `archival`.
- `--hard-turns` меняет курс каждые `6` тиков в окне `200–260`; `--reason-trace` пишет события переходов (`Reset`, `LaneFit`, `Reproject`, `LandingBlocked`, `LandingRejected`, `SupportRecovery`) и сводки отказов. `gait_report.py` разделяет смещение контакта при отрыве (`max_liftoff_displacement_mm`) и геометрическую недостижимость звеньев (`max_liftoff_ik_error_mm`), а также включает в `poses.svg` и `index.html` интерактивную полосу поступи Хильдебранда (`ready` / `planted-pending` / перенос) с перемоткой тика по клику.
- **Границы CSV-трассы `bench_gait`:** флаг `planted` в CSV отражает сохранённое состояние контакта, а не физическую несущую реакцию; линия `root→ankle` схематична, `lift_mm` отсчитывается от исходного уровня пола (для двухзвенной кинематики `hip→knee→ankle`, многоугольника опоры и субтика `200 FPS` используется трасса `walking-lab.py --html`). Для полной приёмки живой опоры на меняющемся грунте и обломках обязательно дополнять трассу набором `--suite supports` (разбор — `analysis/593..595` и `analysis/607`). Время `bench_gait --profile` с включёнными наблюдателями фаз не сравнивается напрямую с чистым прогоном и не является FPS.

## Специализированные регрессии: барьеры, кратеры и взрывы

```powershell
# Тонкие барьеры паука (0 / 0,8 / 2 / 2,8 м в обе стороны, входит в --suite movement):
python scripts/test-fast.py --package sim-core --filter spider_crosses_thin_rails_both_ways_without_stalling_or_losing_all_supports --out out/spider-rail

# Детальная распечатка IK голеностопа паука на ступенях 0/8/14/20/28/44 вокселя (без авто-assert):
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-local.ps1 run --profile sim-test --offline -p sim-core --bin bench_spider_steps

# Снимки барьера 2,8 м для последующего просмотра в нативном рендере:
target/sim-test/bench_gait.exe --barriers --kind spider --out out/spider-barrier

# Повторные и пересекающиеся кратеры:
python scripts/test-fast.py --package sim-core --filter multi_crater_tests:: --out out/multi-craters
python scripts/test-fast.py --suite craters --out out/craters

# Сквозная ходьба через серии взрывов и проверка высоты/восстановления стоп:
python scripts/test-fast.py --package sim-core --filter walking_blast_tests:: --filter crater_route_detours_a_new --filter strider_keeps_two_real --filter strider_crosses_a_hill_without --timeout 300
python scripts/test-fast.py --suite walking-blasts --timeout 300
```

- В `bench_spider_steps` метрика `foot_delta_mm` измеряет шаг фактически решённого IK голеностопа, а `stance_delta_mm` — сдвиг между двумя последовательными `planted`-состояниями.
- Набор `craters` проверяет повторные попадания в дно воронки, пересекающиеся террасы, серии боевых волн, подземный подъём грунта, потиковый `replay` на `1/2` воркерах, `drain` при `edits_per_tick = 65536` и `1024`, резерв `max_flying = hull_piece_reserve + 16` и баланс материи (методика — `analysis/591`).
- Переменная окружения `RTS_WALKING_BLAST_CAPTURE_DIR` включает в `walking_blast_tests` сохранение полных снимков состояния и `underfoot-geometry.csv` (ошибка реального IK `Ready`-стоп, сдвиг `planted`-контактов и максимальный вертикальный шаг корпуса; см. `analysis/608..610`).

## Опциональная графика в `demo` и CPU-сценарий нативного боя

Обычные тесты и сцены крейта `demo` отвязаны от `render` / `Bevy` / `wgpu`; графические инструменты подключаются только явным флагом `--features render-tools`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-local.ps1 run --release -p demo --features render-tools --bin bench_cull_world
```

Для безграфического профилирования CPU-тика на той же стартовой карте, что и нативный `world-battle` (со слоем `subsoil`, высотой расстановки, строительным двором, живой экономикой и штатным оружием), используется режим `--playable-world`:

```powershell
target/sim-test/bench_battle.exe --playable-world --ai-vs-ai --ticks 299 --workers 2 --physics-workers 2 --tick-csv out/playable-cpu.csv
```

При сборке через `sim-test` для тяжёлых полноразмерных карт допускается `--config profile.sim-test.debug-assertions=false` с обязательным сохранением `overflow-checks`. Число воркеров Rayon, физики и навигации задаётся явно; начальные входы и финальный авторитетный хеш совпадают с нативным сценарием на том же числе тиков. Интервалы тиков этого режима характеризуют только CPU-тик симуляции; боевой FPS измеряется отдельно в активном `release`-окне.

## Conformance-векторы и наличие GPU

Эталонные `tests/golden/eikonal-v1.txt` и `tests/golden/ml-batch-v1.txt` читаются
тестами `gpu`. Обычный прогон завершается ошибкой, если вектор нельзя прочитать.
Запись вектора выполняется при явном `REGEN_GOLDEN`. Процессорные эталоны
можно проверить отдельно:

```powershell
python scripts/test-fast.py --package gpu --target test:conformance --filter cpu_reference_reproduces_the_vector --out out/conformance-eikonal-cpu
python scripts/test-fast.py --package gpu --target test:ml_conformance --filter cpu_reference --out out/conformance-ml-cpu
```

Для GPU-приёмки нужны Vulkan-адаптер и исполненное сравнение с CPU. В обеих
целях (`conformance` и `ml_conformance`) `RTS_REQUIRE_GPU=1` превращает
отсутствие адаптера в явный отказ. Для аппаратного доказательства сохраните
вывод с `--nocapture`: он содержит имя, бэкенд и тип адаптера. Отдельно
укажите, какие GPU-сравнения исполнялись.
