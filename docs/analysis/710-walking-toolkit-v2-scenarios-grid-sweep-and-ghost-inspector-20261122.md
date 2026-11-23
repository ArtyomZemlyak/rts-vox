# 710 — Инструментарий локомоции v2: двукратное ускорение цикла, все 6 `.ron`-целей, декартовы `--batch`-сетки Pareto, сценарии `squad`/`crossing`/`retarget` и `200 FPS` Ghost A/B инспектор (2026-11-22)

Сводный архитектурный, аналитический и приёмочный отчёт по второму поколению единого инженерного контура разработки, подбора параметров и верификации шагающих машин (`sim_core::blast::walking_arenas`, `Motion::apply_chassis_overrides`, `BlastRange::apply_full_walking_overrides`, однопроцессный пакетный вычислитель `walking_lab --batch`, оркестратор `scripts/walking-lab.py` и интерактивный `200 FPS` Ghost A/B инспектор).

Связанные нормативные документы: [../02-architecture.md](../02-architecture.md), [../03-determinism.md](../03-determinism.md), [../05-units.md](../05-units.md), [../06-navigation.md](../06-navigation.md), [../17-testing.md](../17-testing.md), а также предшествующие отчёты серии [706-all-terrain-smooth-walking-20261121.md](706-all-terrain-smooth-walking-20261121.md), [707-all-12-surfaces-walker-polish-20261121.md](707-all-12-surfaces-walker-polish-20261121.md), [708-biomechanical-locomotion-and-hermite-ik-20261121.md](708-biomechanical-locomotion-and-hermite-ik-20261121.md) и [709-walking-verification-and-dev-toolkit-20261122.md](709-walking-verification-and-dev-toolkit-20261122.md).

---

## 1. Пять узких мест первой версии инструментария (`709`), устранённых в раунде `710`

Инструментарий раунда `709` замкнул базовый цикл одиночной отладки и A/B-приёмки по `48` трассам, но профилирование реальных инженерных и ML-итераций выявило пять структурных ограничений:

1. **Двухъядерный потолок маски CPU (`0x5`), накладные расходы `stat/sha256` (`~450 мс`) и лишняя работа на тике в `walking_lab`:**
   - Вызов `fast.background_environment()` принудительно выставлял на Windows маску привязки процесса `0x5` (`0b0101` — всего `2` логических ядра), из-за чего `walking_lab.exe --jobs 4` делил два ядра между четырьмя потоками симуляции.
   - Пересчёт `walking_compile_fingerprints` при каждом вызове `--no-build` заново открывал и хешировал все исходники `.rs`/`.toml`/`.ron` (`~450 мс` чистого Python-оверхеда на каждый короткий запуск).
   - Внутри [walking_lab.rs](../../crates/sim-core/src/bin/walking_lab.rs) функция `materialize_arena_for_snapshot` вызывалась безусловно на тике `0` даже в пакетных прогонах без снимков, проверка `decode_recovery_state(m)` сериализовала весь `Motion` через `m.save(&mut blob)` по `420` раз за прогон, а режим `--snapshot-dir` копил потиковый вектор полных снимков мира (`~52 МБ` аллокаций на одну трассу).
2. **Неполный охват `.ron`-конфигов локомоции (`3` из `6`) и глубина мутатора:**
   - Рантайм-перекрытия поддерживали только `walking-terrain.ron`, `walking-ml.ron` и `range-navigation.ron`. Ключевые параметры подвески, клиренса, длины шага и высоты подъёма стопы в `data/sim.ron` (`walking.clearance_cm`, `walking.gait.lift_cm`), `data/spider.ron` (`speed`, `step`, `chassis.gait.*`) и `data/walker-rig.ron` (`stride_cm`, `lift_cm`, `turn_deg_s`) по-прежнему требовали перекомпиляции `sim-core`.
   - Лексерный мутатор `mutate_ron_text` разбирал только пути глубины `1–2` вида `секция: ( поле: ... )` и не спускался в опциональные кортежи `gait: Some(( ... ))` глубины `3`.
3. **Одномерный последовательный `--sweep` без пакетного процесса, оценки чекпоинтов и автоматического ранжирования:**
   - Нельзя было задать несколько ключей `--sweep` для построения 2D/N-D декартовой сетки параметров (в том числе одновременно по разным `.ron`-файлам) или передать каталог готовых чекпоинтов обучения (`--eval-candidates`). Каждая точка сетки порождала отдельный процесс `walking_lab.exe` и заново парсила базовые конфиги, а выбор лучшей комбинации без простоев требовал ручного чтения таблицы.
4. **Отсутствие многоюнитового трафика и живых перенацеливаний приказа движения (`solo`-only):**
   - Все `48` трасс проверяли изолированного юнита на пустой полосе с единственным приказом `Order::Move` на тике `0`. Межкорпусное толкание в плотной колонне (`squad`), встречное расхождение `2×2` в узком проходе (`crossing`) и резкая смена целевой точки игроком на полном ходу (`retarget`) не охватывались автоматическим стендом.
5. **Слепые зоны визуальной A/B-сверки и последовательный рендер превью:**
   - В сагиттальном виде `S/Y` биомеханического инспектора отсутствовал реальный ступенчатый профиль несущего воксельного пола под стопами (`ground_y_mm`, `foot_floor_mm`, истинный 3D-зазор ориентированной подошвы `foot_gap_mm`), не было пофазового наложения `Ghost A/B` двух трасс на одном субтике `(tick, alpha)` и кнопок мгновенного прыжка к кадрам пиковых аномалий, а `--capture-previews` запускал `4` процесса `blast.exe` строго последовательно (`29.53 с`) без сводной HTML-витрины.

---

## 2. Архитектура модернизации `Walking Toolkit v2`

### 2.1. Адаптивная 4-ядерная привязка, `7.7 мс` кэш отпечатков и устранение аллокаций в `walking_lab`

- **Масштабируемая привязка физических ядер (`bounded_lab_environment(jobs)` в [walking-lab.py](../../scripts/walking-lab.py)):** на Windows процесс переводится в приоритет `BelowNormal` (`0x4000`) с сохранением `CARGO_BUILD_JOBS=2`, `RAYON_NUM_THREADS=1`, `RUST_TEST_THREADS=1`, но чётная маска ядер `compute_even_affinity_mask` масштабируется по числу заданий `max(2, min(4, jobs))`: `0x5` (`2` ядра), `0x15` (`3` ядра) и `0x55` (`4` физических ядра `{0, 2, 4, 6}`), безопасно пересекаясь с системной маской `GetProcessAffinityMask`.
- **Кэш отпечатков исходников (`target/walking-lab-filecache.json`):** `walking_compile_fingerprints` сохраняет `rel_posix -> [mtime_ns, size, sha256, include_rel_list]` с обходом через `os.scandir` и перечитывает файл только при изменении `(st_mtime_ns, st_size)` (хеш исполняемого бинарника `fast.digest(binary)` всегда считается напрямую). Время проверки штампа упало с `~450 мс` до **`7.70 мс`** (`~58×` быстрее).
- **Ленивые чанки коридора и нулевые аллокации диагностики ([walking_lab.rs](../../crates/sim-core/src/bin/walking_lab.rs)):**
  - На тике `0` `materialize_arena_for_snapshot` вызывается только при `args.replay_check || args.snapshot_dir.is_some()`. Весь цикл симуляции и все пакетные прогоны `--batch` строят только реально посещённые чанки коридора; для одиночных CLI-прогонов (`solo` вне `--batch`) нетронутые чанки материализуются один раз после завершения цикла перед расчётом `state_hash_with_scratch`, что сохраняет `100%` побитовое совпадение хешей с эталоном `baseline-r709.json`.
  - Сериализация `decode_recovery_state` заменена прямыми вызовами `m.recovery_state()` и `m.recovering()` (`0` кучевых аллокаций за тик).
  - Потиковый массив снимков заменён `4` ограниченными слотами (`start` на тике `5`/`1`, скользящие кандидаты `mid` на `tick_budget / 6, / 3, / 2`, `peak_tilt` с порогом `+0.05°` и финальный `end` после цикла).

### 2.2. Все `6` рантайм-целей `.ron`, мутатор `Some((...))`, пакетный `--batch` и Pareto-ранкер

- **Полное рантайм-перекрытие шасси и ригов ([range_motion.rs](../../crates/sim-core/src/range_motion.rs), [blast.rs](../../crates/sim-core/src/blast.rs)):** добавлены несериализуемые поля `spider_step_override` и `walker_turn_step_override`, методы `Motion::apply_chassis_overrides`, `Motion::rehydrate_active_searches` и `BlastRange::apply_full_walking_overrides(wt, ml, nav, sim, spider, walker_rig)`. Перекрытие пересобирает `chassis` и `gait` для всех `4` шагоходов (включая наложение `walker-rig.ron` для `Walker04` и штатный коридорный ограничитель `lane_stride` / `lane_duty_pct`), пересчитывает `speed`, `drive_scale`, `surface_loss` и переустанавливает начальную позу покоя `Chassis::resting` на тике `0`, не нарушая детерминизма снимков `replay` на тике `45`.
- **Мутатор глубины `1..3` и `Some((...))` ([walking-lab.py](../../scripts/walking-lab.py)):** `parse_sweep_spec` и `mutate_ron_text` прозрачно спускаются как в `секция: ( ... )`, так и в `секция: Some(( ... ))` (`sim:walking.gait.lift_cm`, `spider:chassis.gait.duty_pct`, `walker-rig:stride_cm`), сохраняя кириллические/латинские комментарии и строго отвергая `None`-блоки (`sim:tracked.gait.*`), несуществующие поля и несовпадения типов `bool`/`int`/`float`.
- **Однопроцессный вычислитель `--batch`, `--eval-candidates`, Pareto-оценка и `--write-best`:**
  - Повторяемый ключ `--sweep` строит N-мерное декартово произведение по одной или нескольким целям `.ron`; `--eval-candidates <target>:<dir_or_comma_paths>` собирает готовые `.ron`-кандидаты.
  - Все комбинации передаются одним вызовом `walking_lab.exe --batch <batch.json> --batch-out <batch-results.json>`. Встроенный рекурсивный JSON-парсер и `OverrideCache` в `walking_lab.rs` разбирают каждый уникальный `.ron` ровно один раз и исполняют всю матрицу `(point_idx, task_idx)` в едином пуле `std::thread::scope`.
  - Ранкер `score_summary` отделяет допустимые конфигурации (`reached == cases`, `stalls == 0`, `escapes == 0`, `matter_balanced`, `replay_passed`) штрафом `-10 000` за недопустимость и ранжирует решения по составному `quality_score` (скорость, плавность таза `PelvDy`, шаг крена `Tilt°`, угловая скорость колена `Herm°/s`, ожидание ступени `RWait`), помечая победителя `★ BEST` и сохраняя лучшие `.ron`-файлы по ключу `--write-best`.

### 2.3. Сценарии трафика `squad`, `crossing`, `retarget` и 3D-клиренс подошвы

- **Групповые арены и живой переклик ([walking_arenas.rs](../../crates/sim-core/src/walking_arenas.rs), [walking_lab.rs](../../crates/sim-core/src/bin/walking_lab.rs)):**
  - `setup_multi_surface_case_unissued` формирует взвод из `4` шагоходов в одном направлении (`squad`) либо встречное расхождение `2×2` (`crossing`) с 4-проходным кольцевым поиском `pick_safe_spot` (`ring <= 42`), гарантирующим отсутствие стартового пересечения габаритов даже для крупного корпуса `Walker04` вблизи стен каньона.
  - Сценарий `retarget` запускает детерминированный `RetargetController`, каждые `45` тиков подающий живой `Order::Move` со знакопеременным боковым смещением `±26` мировых единиц по нормали к курсу перед фиксацией финальной цели `goal`, замеряя минимальную скорость в 8-тиковом окне после переклика (`min_retarget_spd_pct`) и зеркалируя те же приказы в потоке `--replay-check`.
- **Истинный 3D-зазор подошвы над несущим полом:** функция `non_yielding_floor` находит потолок несущей колонки рельефа с пропуском нависающей листвы, стволов деревьев и капель шлака, а цикл проб `rig.sole.probes()` вычисляет минимальный ориентированный 3D-зазор стопы (`foot_floor_mm`, `foot_gap_mm`, `min_foot_gap_mm`, `max_swing_clearance_mm`) и высоту пола под тазом `ground_y_mm`.

### 2.4. `200 FPS` Ghost A/B инспектор (`--compare-trace`) и параллельная витрина превью

- В [walking-lab.py](../../scripts/walking-lab.py) ключ `--compare-trace <base.json>` встраивает эталонную трассу (`COMPARE_TRACE`) в автономный `index.html` с переключателем `Ghost A/B` (клавиша `G`), накладывая полупрозрачный голубой/фиолетовый двухзвенный скелет `Hip → Knee → Ankle`, траекторию таза и пунктирные спарклайны на том же субтике `(tick, alpha)` (`5 мс`).
- Сагиттальный вид `S/Y` отрисовывает ступенчатый силуэт воксельного рельефа по `ground_y_mm` / `foot_floor_mm` и выводит живой индикатор `foot_gap_mm`; добавлены панель мгновенного перехода к пиковым кадрам (`[Peak Tilt]`, `[Min CoM]`, `[Max ΔPelvis]`, `[Max Knee °/s]`, `[Peak CPU]`, `[Next Event]`, `[Copy blast --load]`) и горячие клавиши (`Space`, `←/→`, `Shift+←/→`, `G`).
- Захват превью снимков распараллелен через `ThreadPoolExecutor(max_workers=2)` и дополнен генерацией автономной тёмной витрины `previews/contact-sheet.html`.

### 2.5. Краевые стыковки, пойманные и закрытые при сквозной верификации

Живая сквозная проверка перед обновлением канона выявила три тонких межмодульных края, исправленных в `walking_lab.rs` и `walking_arenas.rs` до финального замера:

1. **Совместимость `state_hash` ленивых одиночных прогонов с эталоном `baseline-r709.json`:** при полном отказе от `materialize_arena_for_snapshot` в режиме без `--replay-check` все `48` кинематических дельт были нулевыми (`0.0000`), но финальный `state_hash_with_scratch` отличался из-за меньшего числа материализованных чанков в `World`. Поскольку `World::chunks` индексируется номером чанка `ci`, а `touched_indices` хранится в отсортированном `BTreeSet<u32>`, однократная материализация нетронутых чанков *после* цикла симуляции (только вне `--batch`) сохранила ленивость тиков и вернула **`48 / 48` (`100%`)** совпадений `all_hashes_same == true`.
2. **Мёртвая зона `dist <= 75.0` в `RetargetController::maybe_issue`:** боковой увод `cand_a` отстоял от финальной цели на `26.0` ед. (на `2.0` ед. снаружи радиуса прибытия `24.0` ед.). Быстрый `Strider` на `TerracedHills` доходил до `cand_a` к тику `115`, попадал внутрь `dist <= 75.0` и не получал возвратный приказ `Some(self.goal)`. Сужение порога раннего выхода до `dist <= 24.0` довело проходимость `retarget` до **`8 / 8` (`100%`)**.
3. **Многоступенчатый fallback `pick_safe_spot` возле стен `SCanyonCauseway`:** при размещении `4` разнородных корпусов (`squad`) у отвесных стен каньона `+24` вокселя добавлен 4-проходный поиск до `ring <= 42` с сохранением жёсткого запрета пересечения торсов, благодаря чему `Walker04` чисто стартует и проходит каньон (`t = 498`).

---

## 3. Измеренное ускорение `Round 709 → Round 710` и результаты живых прогонов

### 3.1. Сводная таблица ускорения инженерного цикла (HEAD)

| Операция рабочего цикла | `Round 709` (wall-clock) | `Round 710` (wall-clock) | Ускорение / качественный выигрыш |
|---|---:|---:|---|
| Полный набор Python-тестов (`unittest discover`, `225` тестов) | `9.74 с` (`216` тестов) | **`4.16 с`** (`225/225 OK`) | **`2.34×` быстрее** (`filecache.json` `7.70 мс` против `~450 мс`) |
| Тёплый одиночный цикл `--no-build` (`Spider` на `MoltenScorched`) | `1.12 с` (`1.03 с` manifest) | **`0.60 с`** (`0.51 с` manifest; `0.36 с` чистый ленивый) | **`1.86× – 2.86×` быстрее** (`0.47 с` sim + `state_hash` = `r709`) |
| Полный A/B-дифф и шлюз `48` трасс (`--preset all --jobs 4 --gate`) | `27.18 с` (`26.59 с` sim) | **`14.38 с`** (`14.26 с` sim) | **`1.89×` быстрее**, `0` дельт, **`48/48` `all_hashes_same = true`** |
| Zero-recompile подбор `.ron` (`--sweep` → однопроцессный `--batch`) | `2.66 с` за `6` прогонов (`443 мс`/прогон) | **`1.84 с`** за `12` прогонов (`153 мс`/прогон) | **`2.89×` быстрее на прогон** + 2D сетка `sim.ron × walking-terrain.ron` |
| Подбор `spider.ron` (`3` точки × `2` арены = `6` прогонов) | Требовало `3` пересборок Rust (`~60–135 с`) | **`0.93 с`** (`933 мс`, `0.00 с` Cargo) | **`65× – 145×` быстрее**, полный охват всех `6` `.ron` |
| Рендер `4` ключевых `.bin` → `.preview.jpg` + `contact-sheet.html` | `29.53 с` (последовательно, без HTML) | **`14.19 с`** (`14.09 с` manifest, `2` воркера) | **`2.08×` быстрее** + интерактивная витрина `contact-sheet.html` |

### 3.2. Протокол всех живых проверок Step 1 на финальном бинарнике

| № | Проверочная команда | Код | Wall-clock | Ключевые метрики и проверенные инварианты |
|---:|---|---:|---:|---|
| 1 | `python -m unittest discover -s scripts -p "test_*.py"` | `0` | `4 158 мс` (`3.93 с`) | **`225 / 225` passed (`OK`)** |
| 2 | `python scripts/walking-lab.py --no-build --walkers spider --surfaces molten --out out/walking-lab/v2-single` | `0` | `603 мс` (`0.511 с` manifest, `0.472 с` sim) | `1/1` reached (`arr = 328`), `stalls = 0`, `min_foot_gap_mm = 0.0`, `max_swing_clearance_mm = 1199.11`, `hash = 0x3aedd171553c15f0` |
| 3 | `python scripts/walking-lab.py --no-build --preset all --jobs 4 --diff-baseline out/walking-lab/baseline-r709.json --gate --out out/walking-lab/v2-diff` | `0` | `14 384 мс` (`14.29 с` manifest) | **`48 / 48` reached**, **`0` дельт** по всем метрикам, **`48 / 48` `all_hashes_same = true`** |
| 4 | `python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs,hills --sweep sim:walking.gait.lift_cm=32,40,52 --sweep walking-terrain:multiped.step_pct=95,115 --write-best out/walking-lab/v2-best --out out/walking-lab/v2-grid-sweep` | `0` | `1 841 мс` (`batch_mode = true`) | `6` точек (`12` прогонов) в `1` процессе `--batch`; `★ BEST [5]` (`lift_cm=52, step_pct=115`, `score = 113.01`), экспорт `v2-best/{sim,walking-terrain}.ron` |
| 5a | `python scripts/walking-lab.py --no-build --walkers spider --surfaces molten,boulders --sweep spider:chassis.gait.duty_pct=70,75,80 --out out/walking-lab/v2-spider-sweep` | `0` | `933 мс` | `6` прогонов в `--batch`, `2/2` reached, `0` простоев, подтверждён антиколлизионный зажим `lane_duty_pct = 50` (`duty_actual = 56.8..57.3%`) |
| 5b | `python scripts/walking-lab.py --no-build --walkers walker04 --surfaces hills,boulders --sweep walker-rig:stride_cm=680,750,820 --out out/walking-lab/v2-walker-sweep` | `0` | `1 266 мс` | `6` прогонов в `--batch`, `★ BEST` `stride_cm = 680` (`score = 112.76`, `Spd% = 56.9%`, `PelvDy = 0.916 ед.` против штатного `750` `1.101 ед.`) |
| 5c | `python scripts/walking-lab.py --no-build --walkers strider,spider --surfaces hills,craters --eval-candidates sim:data/sim.ron,... --out out/walking-lab/v2-eval-cands` | `0` | `2 015 мс` | `3` кандидата × `4` трассы = `12` прогонов, `★ BEST` `grid-004-sim.ron` (`lift_cm = 52`, `4/4` reached, `0` простоев, `score = 108.60`) |
| 6a | `python scripts/walking-lab.py --no-build --scenario squad --surfaces forest-hills,stairs,canyon --jobs 4 --replay-check --out out/walking-lab/v2-squad` | `0` | `7 526 мс` | `7/12` reached (`3/4` на узкой дамбе `canyon`, включая `Walker04` на `t=498`), `hull_contacts = 446`, **`all_replays_passed = true`**, `matter = true` |
| 6b | `python scripts/walking-lab.py --no-build --scenario crossing --walkers strider,commander --surfaces forest,stairs,canyon --jobs 4 --replay-check --out out/walking-lab/v2-crossing` | `0` | `2 643 мс` | `8/12` reached (**`8/8` (`100%`)** встречного расхождения на `forest` и `stairs`; затор однополосной дамбы `canyon` локализован в `2-Steering`), **`replay = true`** |
| 6c | `python scripts/walking-lab.py --no-build --scenario retarget --walkers strider,spider,walker04,commander --surfaces hills,boulders --jobs 4 --replay-check --out out/walking-lab/v2-retarget` | `0` | `5 419 мс` | **`8 / 8` (`100%`) reached**, `30` живых перекликов `Order::Move`, `stalls = 3` (`7/8` без единого простоя), `min_retarget_spd = 32.0%`, **`replay = true`** |
| 7 | `python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --sim out/walking-lab/v2-best/sim.ron --compare-trace out/walking-lab/v2-trace-base.json --html out/walking-lab/v2-ghost-inspector --out out/walking-lab/v2-ghost-run` | `0` | `441 мс` (+ `443 мс` база) | `index.html` (`457 097` байт) + валидный XML `biomechanics.svg` (`37 763` байт): `COMPARE_TRACE`, `ground_y_mm`, `foot_floor_mm`, `foot_gap_mm`, `Ghost`, панель аномалий |
| 8 | `python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --snapshot-dir out/walking-lab/v2-snaps --capture-previews --out out/walking-lab/v2-previews` | `0` | `14 190 мс` (`14.09 с` manifest) | `4` `.bin`-снимка + `4` чистых кадра `*.preview.jpg` + `previews/contact-sheet.html` (`59` строк) |

### 3.3. Результаты 2D декартовой сетки Pareto (`sim.ron × walking-terrain.ron`)

Одновременный подбор `sim:walking.gait.lift_cm = 32, 40, 52` (внутри блока `Some((...))`) и `walking-terrain:multiped.step_pct = 95, 115` для `Strider` на `ConcreteSteelStairs` + `TerracedHills` (`12` симуляций за **`1.84 с`** в одном процессе `--batch`):

| Ранг | Точка сетки (`sim` × `walking-terrain`) | Достигли | Простои (`Stall`) | Средняя скорость (`Spd%`) | `max_pelvis_dy_u` | `max_tilt_step_deg` | `hermite_200fps_knee_dps` | Допустима | `Score` |
|---|---|---:|---:|---:|---:|---:|---:|---|---:|
| **`★ BEST`** | `lift_cm = 52, step_pct = 115` | `2 / 2` | `0` | `88.8%` | **`2.998 ед.`** | **`2.99°`** | **`79.1 °/с`** | `true` | **`113.01`** |
| `#2` | `lift_cm = 32, step_pct = 95` | `2 / 2` | `0` | `88.5%` | `3.723 ед.` | `2.99°` | `144.3 °/с` | `true` | `108.69` |
| `#3` | `lift_cm = 40, step_pct = 95` | `2 / 2` | `0` | `85.9%` | `4.040 ед.` | `2.99°` | `146.6 °/с` | `true` | `106.48` |
| `#4` | `lift_cm = 32, step_pct = 115` | `2 / 2` | `0` | `91.7%` | `4.670 ед.` | `2.99°` | `137.1 °/с` | `true` | `106.19` |
| `#5` (штатная) | `lift_cm = 40, step_pct = 115` | `2 / 2` | `0` | `88.4%` | `4.479 ед.` | `3.73°` | `128.6 °/с` | `true` | `104.84` |
| `#6` | `lift_cm = 52, step_pct = 95` | `2 / 2` | **`1`** | `82.6%` | `3.476 ед.` | `3.92°` | `127.6 °/с` | **`false`** | `-9 903.42` |

Визуальная проверка найденного победителя (`v2-best/sim.ron`, `lift_cm = 52`) через `--compare-trace` на `ConcreteSteelStairs / Strider` подтвердила физический выигрыш на субтике `200 FPS`: тик прибытия сократился со `118` до **`113`** (`Spd%` `89.4% → 93.2%`), шаг крена снизился с `2.50°` до **`1.85°`**, а пиковая угловая скорость колена упала в `3.2` раза — с `26.2 °/с` до **`8.2 °/с`**.

### 3.4. Результаты живого RTS-перенацеливания (`--scenario retarget`) и встречного трафика (`crossing` / `squad`)

Проверка живого переклика `Order::Move` каждые `45` тиков (`--scenario retarget --replay-check`, `8` трасс за `5.42 с`):

| Поверхность / Шагоход | Достиг цели | Тик прибытия | Простои (`Stall`) | Средняя скорость (`Spd%`) | Приказов `Retarg` | Мин. скорость после клика (`RetSpd%`) | `Replay` (2-worker) |
|---|---|---:|---:|---:|---:|---:|---|
| `TerracedHills / Strider` | **OK** | `149` | `0` | `73.2%` | `3` | `45.7%` | `PASS` |
| `TerracedHills / Spider` | **OK** | `370` | `0` | `98.2%` | `4` | `84.1%` | `PASS` |
| `TerracedHills / Walker04` | **OK** | `207` | `0` | `63.3%` | `4` | `32.0%` | `PASS` |
| `TerracedHills / Commander` | **OK** | `362` | `0` | `96.6%` | `4` | `99.3%` | `PASS` |
| `RockyBoulders / Strider` | **OK** | `170` | `3` | `62.6%` | `3` | `35.0%` | `PASS` |
| `RockyBoulders / Spider` | **OK** | `338` | `0` | `94.9%` | `4` | `49.2%` | `PASS` |
| `RockyBoulders / Walker04` | **OK** | `230` | `0` | `59.2%` | `4` | `32.0%` | `PASS` |
| `RockyBoulders / Commander` | **OK** | `389` | `0` | `96.0%` | `4` | `99.5%` | `PASS` |

Во встречном сценарии `crossing` (`2×2` `Strider` + `Commander`) на широких сложных аренах `DenseForest` и `ConcreteSteelStairs` достигнуто **`8 / 8` (`100%`)** расхождений без заклинивания (`17..35` тиков обхода корпуса при `10..17` мягких контактах `hull_contacts`), тогда как узкая однополосная дамба `SCanyonCauseway` закономерно детектируется атрибутором `2-Steering` (`Sustained multi-walker crowding`), предоставляя готовый полигон для будущей настройки приоритетов пропуска в узких горловинах. В групповом сценарии `squad` на `SCanyonCauseway` детектор `5-FootAnchor` также автоматически зафиксировал свес внешней стопы `Spider` с бровки дамбы `+8` вокселей (`min_foot_gap_mm = -1784.5 мм`), подтвердив чувствительность ориентированных 3D-проб подошвы.

---

## 4. Обновлённый плейбук разработчика и контура ML-обучения

1. **Мгновенный многомерный подбор по любым из `6` конфигов локомоции с автовыбором `★ BEST`:**
   ```powershell
   python scripts/walking-lab.py --no-build --walkers strider,walker04 --surfaces stairs,hills,boulders --sweep sim:walking.gait.lift_cm=36,44,52 --sweep walking-terrain:multiped.step_pct=100,115,125 --write-best out/walking-lab/best --out out/walking-lab/grid
   ```
2. **Пакетная оценка чекпоинтов весов `walking-ml.ron` в одном процессе `--batch`:**
   ```powershell
   python scripts/walking-lab.py --no-build --preset hard --eval-candidates walking-ml:out/ml-checkpoints --write-best out/walking-lab/best-ml.ron --out out/walking-lab/ml-eval
   ```
3. **Пофазовое `200 FPS` Ghost A/B сравнение «до / после» на ступенчатом воксельном рельефе:**
   ```powershell
   python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --trace-out out/walking-lab/base-trace.json --out out/walking-lab/base
   python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --sim out/walking-lab/best/sim.ron --compare-trace out/walking-lab/base-trace.json --html out/walking-lab/ghost-ui --out out/walking-lab/cand
   ```
   В `ghost-ui/index.html` клавишей `G` переключать наложение `Ghost A/B`, кнопками `[Peak Tilt]` / `[Max Knee °/s]` / `[Next Event]` прыгать к критическим кадрам и стрелками `←/→` просматривать дугу переноса стопы с шагом `5 мс` относительно ступеней `foot_floor_mm`.
4. **Проверка группового трафика, живого переклика и финальный регрессионный шлюз (`~14.4 с`):**
   ```powershell
   python scripts/walking-lab.py --no-build --scenario retarget --surfaces hills,boulders --jobs 4 --replay-check --out out/walking-lab/retarget
   python scripts/walking-lab.py --no-build --preset all --jobs 4 --diff-baseline out/walking-lab/baseline-r709.json --gate --out out/walking-lab/gate
   python scripts/test-fast.py --suite walking-gate --timeout 300
   ```
