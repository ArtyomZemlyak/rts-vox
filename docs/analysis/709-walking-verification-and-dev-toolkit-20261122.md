# 709 — Единый инструментарий верификации, A/B-шлюза, zero-recompile подбора `.ron` и биомеханической инспекции `200 FPS` шагающих машин (2026-11-22)

Сводный архитектурный, аналитический и приёмочный отчёт по созданию сквозного инженерного контура разработки и верификации локомоции (`sim_core::blast::walking_arenas`, бинарный стенд `walking_lab`, оркестратор `scripts/walking-lab.py`, интерактивный инспектор `20 Гц + 200 FPS`, ярусные наборы `scripts/test-fast.py` и расширение `scripts/gait_report.py`) для всех `4` классов шагоходов (`Strider`, `Spider`, `Walker04`, `Commander`) на всех `12` аутентичных поверхностях движка (`48` трасс).

Связанные нормативные документы: [../02-architecture.md](../02-architecture.md), [../03-determinism.md](../03-determinism.md), [../05-units.md](../05-units.md), [../06-navigation.md](../06-navigation.md), [../17-testing.md](../17-testing.md), а также предшествующие отчёты серии локомоции [706-all-terrain-smooth-walking-20261121.md](706-all-terrain-smooth-walking-20261121.md), [707-all-12-surfaces-walker-polish-20261121.md](707-all-12-surfaces-walker-polish-20261121.md) и [708-biomechanical-locomotion-and-hermite-ik-20261121.md](708-biomechanical-locomotion-and-hermite-ik-20261121.md).

---

## 1. Диагноз прежних узких мест цикла разработки и верификации походки

После завершения биомеханической модернизации раундов `706–708` (`48/48` прохождений, `0` простоев, `C^1` Soft-IK и субтиковая интерполяция Эрмита `200 FPS`) главным ограничителем скорости и надёжности итераций стала инфраструктура проверки:

1. **Полная перекомпиляция Rust при любой правке баланса в `data/*.ron`:**
   - Конфиги `data/walking-terrain.ron`, `data/walking-ml.ron` и `data/range-navigation.ron` вшиты в бинарник через `include_str!` для самодостаточности релизной поставки и детерминизма по умолчанию.
   - Без рантайм-перекрытий изменение одного числа (например, `multiped.step_pct` или `sole_ready_pct`) инвалидировало `crates/sim-core` и линковало тестовый исполняемый файл заново (`~12–45 с` на одну точку и `~60–140 с` на серию из трёх значений).
2. **Фрагментация по `9` разрозненным `bench_*.rs` и дублирование арен (`1 149` строк):**
   - Диагностика была разнесена между `bench_gait.rs`, `bench_spider_steps.rs`, `bench_craters.rs`, `bench_battle.rs`, набором мелких стендов и `#[ignore]`-тестом `diagnose_component_kinematics_and_stalls`.
   - Генерация `12` поверхностей полигона жила внутри приватного тестового модуля [range_all_surfaces_walking_tests.rs](../../crates/sim-core/src/range_all_surfaces_walking_tests.rs) (`1 149` строк процедурной геометрии), недоступного ни внешним CLI-стендам, ни автономным снимкам `.bin`.
3. **Монолитный последовательный цикл на `48` прогонов:**
   - Отладка одного отказа (например, `Spider` на `MoltenScorched` или `Strider` на `ConcreteSteelStairs`) через штатный libtest-прогон `all_walkers_traverse_all_12_surfaces_smoothly` требовала прогона всей матрицы либо ручного написания временных фильтров; не существовало встроенного параллельного (`--jobs 4`) запуска пар `(surface, walker)`, сохранённого эталона `baseline.json` и автоматического A/B-диффа с кодом возврата для регрессионного шлюза.
4. **Слепая зона 2D-прокси `root → ankle` на субтике `200 FPS`:**
   - Исторический CSV-формат `bench_gait` + [gait_report.py](../../scripts/gait_report.py) соединял корень корпуса с голеностопом прямой линией на частоте `20 Гц`. Он не показывал реальный двухзвенный сустав `Hip → Knee → Ankle` (`Soft-IK`), выпуклый многоугольник готовых опор `Ready` с запасом проекции центра масс `com_margin_mm`, нормали подошвы `sole_up` и траекторию монотонными сплайнами Эрмита между тиками (`alpha = 0.00..1.00`, шаг `5 мс`).

---

## 2. Единая архитектура инструментария раунда `709`

### 2.1. Единый детерминированный модуль арен (`walking_arenas.rs`) и материализация снимков

В крейте `sim-core` выделен публичный модуль `sim_core::blast::walking_arenas` ([walking_arenas.rs](../../crates/sim-core/src/walking_arenas.rs)), соблюдающий все инварианты `sim_closure` (`0` `f32`/`f64`, только `Fx` и целочисленная арифметика, `0` `HashMap`/`HashSet`, `0` `std::time` и ввода-вывода):

- Экспортирует перечисление `EngineSurface` (`ALL` из `12` поверхностей, пресеты `QUICK_PRESET` и `HARD_PRESET`, короткие слаги `soil..canyon`, регистронезависимый `from_token`, бюджет тиков `default_ticks`, координаты старта/цели `endpoints`), список `WALKERS`, генератор `SurfaceArena` (`voxel::Generator`), конструкторы `setup_surface_case` / `setup_surface_case_unissued` и детерминированный триггер динамических событий середины трассы `fire_surface_mid_event` (взрыв воронки на `CratersDynamic`, сброс обломков на `DebrisRubbleHeaps`, осыпание дюны на `SandDunesFlow`, капли расплава на `MoltenScorched`).
- Тестовый модуль [range_all_surfaces_walking_tests.rs](../../crates/sim-core/src/range_all_surfaces_walking_tests.rs) переведён на прямое переиспользование `walking_arenas`, что устранило **`1 149` дублирующихся строк** и гарантировало побитовое тождество сцен между `cargo test` и `walking_lab`.
- Функция `materialize_arena_for_snapshot` материализует процедурные чанки `SurfaceArena` перед снятием снимка (включая полное покрытие `0..nx, 0..nz` и `cy = 0..2` на кромках карты под габарит `Walker04` `[200, 200, 397]`, а также `interior_max_cy = 2` для высоких арен и взрывных волн `CratersDynamic`), а `setup_surface_case_unissued` синхронизирует `config.unit_ablation_resistance = layout.unit_resistance` (`180`) с `BlastRange::with_saved_layout`. Благодаря этому автономный `BlastRange::restore` (в `--replay-check` и в `blast.exe --load <snap>.bin`) сохраняет `100%` кастомного рельефа и побитовое совпадение хешей без изменения бинарного формата снимков.

### 2.2. Несериализуемые рантайм-перекрытия `.ron` без нарушения детерминизма

В [range_motion.rs](../../crates/sim-core/src/range_motion.rs), [blast.rs](../../crates/sim-core/src/blast.rs) и [gait.rs](../../crates/sim-core/src/gait.rs) добавлены чистые точки инъекции конфигурации для лабораторных прогонов:

- Поле `terrain_override: Option<Arc<modding::walking_terrain::Tuning>>` на `Motion` (не входит в бинарный `save`/`load`), методы `active_walking_terrain`, `set_walking_terrain_override`, `set_navigation_override` и пакетный `BlastRange::apply_walking_overrides(wt, ml, nav)`.
- В штатной игре и тестах без флагов перекрытия поля равны `None`, а исполнение идёт по вшитым статическим таблицам с нулевыми накладными расходами и неизменными golden-хешами.
- В [gait.rs](../../crates/sim-core/src/gait.rs) добавлен чистый геттер `Foot::swing_progress_raw`, отдающий точную фазу переноса в `Fx` для субтикового анализатора `walking_lab`.

### 2.3. Высокоскоростной стенд `walking_lab.rs` и оркестратор `scripts/walking-lab.py`

Связка Rust-бинарника [walking_lab.rs](../../crates/sim-core/src/bin/walking_lab.rs) и беззависимостного Python-оркестратора [walking-lab.py](../../scripts/walking-lab.py) объединяет все режимы инженерной проверки в один CLI:

1. **Умный штамп сборки (`target/walking-lab-stamp.json`):** раздельно хеширует исходники крейтов (`crates_sha256`) и карту файлов `data/*.ron` (`ron_hashes`) вместе с `binary_sha256` и окружением компилятора. При неизменном Rust-коде (включая случай, когда изменены только `.ron`, переданные через рантайм-перекрытие или `--sweep`) Cargo не вызывается вовсе (`0.00 с`).
2. **Параллельный прогон и потоковая сверка `replay` (`--jobs 1..4`, `--replay-check`):** пары `(surface, walker)` исполняются пулом `std::thread::scope`; при `--replay-check` на тике `45` снимается снимок, поднимается второй поток с `BlastRange::restore` на `2` воркерах навигации и физики, повторно применяются активные рантайм-перекрытия и потиково сверяются `state_hash_with_scratch` вплоть до финиша параллельно с основным прогоном.
3. **Автоматический A/B-дифф и CI-шлюз (`--save-baseline`, `--diff-baseline`, `--gate`):** формирует `diff.json` по всем совпавшим парам (`Δstalls`, `Δarrival`, `Δmean_spd_pct`, `Δmotor_p99_us`, `Δmax_pelvis_dy_u`, `Δmax_tilt_step_deg`, `Δriser_wait_ticks`, `Δmax_knee_at_90pct_deg`, `Δhermite_200fps_knee_dps`, `hash_same`) и завершает процесс кодом `2` при любом нарушении баланса материи, расхождении `replay`, появлении аварийных откатов или превышении допусков (`--stall-tol`, `--pelvis-tol`, `--tilt-tol`).
4. **Лексерный мутатор `.ron` (`--sweep`):** токенизатор в `walking-lab.py` пропускает строчные и блочные комментарии `//` и `/* */`, проверяет существование секции, поля и совместимость скалярного типа *до* захвата `target/validation.lock`, записывает изолированные `.ron` в `<out>/sweeps/` и агрегирует таблицу сравнения в `sweep.json`.
5. **Боевая инъекция отказов (`--sever-legs`, `--shove`, `--fault-tick`):** моделирует отрыв боевых конечностей (`legs_lost`) и одновременный боковой удар взрывной волны (`shove`) на заданном тике.
6. **Ярусные наборы в [test-fast.py](../../scripts/test-fast.py):** добавлены быстрый рендер-набор `walking-render` (`20` тестов интерполяции Эрмита и дуги переноса), матричный набор `walking-surfaces` (`2` интеграционных теста на `16` и `48` трасс) и сводный дедуплицированный шлюз `walking-gate` (`137` тестов по `6` пакетам/целям).

### 2.4. Интерактивный биомеханический инспектор `20 Гц + 200 FPS` и лента превью

Режимы `--html <dir>` и офлайн `--from-trace <trace.json> --html <dir>` генерируют полностью автономные `index.html` и `biomechanics.svg` (тёмная тема `#0b131a`, XSS-безопасная сериализация `< → \u003c`, валидный XML):

- На каждом субтике `alpha = 0.00..1.00` (шаг `0.10` = `5 мс`, `200 FPS`) воспроизводятся монотонная кубическая интерполяция Эрмита Фритча–Карлсона корпуса `root_mm`, квинтическая дуга переноса стопы и аналитический двухзвенный `Soft-IK` (`Hip → Knee → Ankle`) с переключателем `Hermite C¹` ↔ `Linear Lerp` и замедлением `0.25x`.
- **Вид сверху (`World X/Z`):** строит 2D выпуклую оболочку готовых опор `support_poly_xz_mm`, вектор скорости, проекцию центра масс и цветовую индикацию запаса устойчивости `com_margin_mm`.
- **Сагиттальный вид сбоку (`Heading S/Y`):** отображает наклон таза, оба звена каждой ноги (`l1_mm`, `l2_mm`), вектор нормали подошвы `sole_up` и клиренс переноса над рельефом.
- **Диаграмма поступи Хильдебранда и фазы CPU:** кликабельная временная шкала фаз всех конечностей (`Ready`, `Planted-Pending`, `Swing`, `Severed`) с жёлтыми маркерами событий `AnchorTrace` и синхронными спарклайнами высоты/крена таза, скорости, запаса ЦМ и стека микросекунд CPU (`route`, `motor`, `feet`, `world`). Дополнительно обратная совместимая полоса Хильдебранда встроена в [gait_report.py](../../scripts/gait_report.py) для архивных CSV `bench_gait`.
- **Лента превью снимков (`--capture-previews`):** выгружает `.bin`-снимки `start`, `mid`, `peak_tilt`, `end`, рендерит каждый в неподвижном кадре `blast.exe --load <snap.bin> --paused --capture <stage_dir> --profile-background --compute-workers 4 --fps-limit 200` и сжимает через `scripts/image-preview.py` в лёгкие `*.preview.jpg`.

### 2.5. Дефекты стыковки, пойманные и устранённые при сквозной интеграции

Живая сквозная приёмка между `walking-lab.py`, `walking_lab.exe` и `blast.exe` до написания канона выявила две реальные межмодульные нестыковки, оперативно исправленные в рамках раунда:

1. **Пост-тик-`45` материализация чанков и `unit_ablation_resistance` при `BlastRange::restore` (`4/48` расхождений `--replay-check` на первом прогоне):**
   - На `ForestedHills/Walker04` корпус с полуразмером `[200, 200]` у финиша `x = 656` выходил за первоначально материализованное окно `128..768`, лениво подгружая чанки из стандартного `RangeTerrain` (с деревьями) вместо `SurfaceArena`. На `CratersDynamic/{Spider,Walker04,Commander}` детонация после тика `45` затрагивала чанки `cy >= 1` (`y >= 64`) и сериализовала поле `unit_ablation_resistance` (`180` в `with_saved_layout` против дефолта в `setup_surface_case_unissued`).
   - Расширение границ `materialize_arena_for_snapshot` и выравнивание `config.unit_ablation_resistance = layout.unit_resistance` довели `--replay-check` до **`48 / 48` (`100%`)** побитовых совпадений.
2. **Директория кадров `blast.exe --capture` в `--capture-previews`:**
   - Ключ `blast.exe --capture <OUT>` интерпретирует `<OUT>` как каталог кадров (`create_dir_all`) и без `--paused` прокручивает `329` кадров симуляции. Перевод `capture_snapshot_previews` на `--paused --capture <stage_dir>` с извлечением единственного кадра `{stage_dir}/0000.png` сократил захват 4 ключевых поз до `29.5 с` с чистой конвертацией в `*.preview.jpg`.

---

## 3. Измеренная скорость итераций и сводка живой верификации (HEAD)

### 3.1. Сравнение времени инженерного цикла: прежний процесс → инструментарий `709`

| Типовая задача разработчика / агента | Прежний рабочий цикл | Новый инструментарий (`walking-lab.py`) | Измеренное время (HEAD) | Ускорение / выигрыш |
|---|---|---|---:|---|
| Одиночная отладка `1` шагохода на `1` поверхности (`Spider` / `Molten`) | Ручной фильтр `cargo test` или прогон полного теста (`~45–165 с`) | `--no-build --walkers spider --surfaces molten` | **`1.03 с`** wall (`0.53 с` sim) | **`43× – 160×` быстрее** (`< 1.1 с`) |
| Подбор `3` значений параметра в `data/walking-terrain.ron` (`2` арены) | `3` правки файла + `3` пересборки `sim-core` (`~60–135 с`) | `--no-build --sweep walking-terrain:multiped.step_pct=85,100,115` | **`2.66 с`** wall (**`0.00 с`** Cargo!) | **`25× – 50×` быстрее**, `0` пересборок |
| Полный A/B-дифф и шлюз `48` трасс (`12` поверхностей × `4` шагохода) | Последовательный `all_surfaces` без авто-диффа (`~115–170 с`) | `--no-build --preset all --jobs 4 --diff-baseline ... --gate` | **`27.18 с`** wall (`26.59 с` sim) | **`4.2× – 6.2×` быстрее** + `diff.json` |
| Полная матрица `48` трасс + `48` параллельных 2-worker `replay` с тика `45` | Не покрывалось единым прогоном для всех `12` поверхностей | `--preset all --jobs 4 --replay-check --save-baseline ...` | **`66.20 с`** wall (`0.40 с` stamp + `64.72 с` sim) | `48/48` `replay_passed = true` |
| Двухзвенный `200 FPS` инспектор (`4` трассы + микросекунды фаз CPU) | Только 2D линия `root→ankle` на `20 Гц` (`bench_gait` CSV) | `--no-build --walkers strider,spider --surfaces stairs,canyon --profile-cpu --html ...` | **`2.07 с`** wall | Реальный `Hip→Knee→Ankle` + `Hermite C¹` |
| Боевая хромота и боковой импульс (`4` трассы на холмах и кратерах) | Требовало написания отдельного Rust-теста и пересборки | `--no-build --sever-legs 0 --shove 10.0,-6.0` | **`2.33 с`** wall | Мгновенный стресс-тест из CLI |
| Сквозная лента `.bin` → `.preview.jpg` (`4` ключевые позы на ступенях) | Ручной съём снимков + ручной запуск `blast.exe` и `image-preview.py` | `--no-build --snapshot-dir ... --capture-previews` | **`29.53 с`** wall (`4` JPEG-превью) | Полная автоматизация в `1` команду |

### 3.2. Протокол всех 9 живых проверок Step 1 на финальном коде

| № | Проверочная команда | Код | Wall-clock | Ключевые проверенные метрики и инварианты |
|---:|---|---:|---:|---|
| 1 | `python -m unittest discover -s scripts -p "test_*.py"` | `0` | `9 743 мс` (`9.53 с`) | **`216 / 216` passed (`OK`)** — тесты `test_walking_lab.py`, `test_test_fast.py`, `test_gait_report.py` и утилит |
| 2 | `python scripts/walking-lab.py --preset all --jobs 4 --replay-check --save-baseline out/walking-lab/baseline-r709.json --out out/walking-lab/matrix` | `0` | `66 195 мс` (`0.40 с` build + `64.72 с` sim) | **`48 / 48` reached**, `total_stalls = 0`, `total_recovery_escapes = 0`, **`all_replays_passed = true`**, **`all_matter_balanced = true`** |
| 3 | `python scripts/walking-lab.py --no-build --preset all --jobs 4 --diff-baseline out/walking-lab/baseline-r709.json --gate --out out/walking-lab/diff-check` | `0` | `27 178 мс` (`0.00 с` build + `26.59 с` sim) | **`0` дельт** по всем `48` парам (`Δreached = 0`, `Δstalls = 0`, `Δpelvis_dy = 0.0000`, `Δtilt = 0.0000`), **`all_hashes_same = true` (`48/48`)** |
| 4 | `python scripts/walking-lab.py --no-build --walkers spider --surfaces molten --out out/walking-lab/single` | `0` | `1 118 мс` (`0.53 с` sim, `1.03 с` manifest) | `1/1` reached (`arrival = 328`), `stalls = 0`, `min_com_margin_mm = +1223.4`, `hermite_200fps_knee_dps = 1.65` |
| 5 | `python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs,hills --sweep walking-terrain:multiped.step_pct=85,100,115 --out out/walking-lab/sweep-demo` | `0` | `2 662 мс` (**`0.00 с` build**) | `sweep.json` записан (`3` точки × `2` поверхности = `6` прогонов), измеримый отклик скорости, крена и колена |
| 6 | `python scripts/walking-lab.py --no-build --walkers strider,spider --surfaces hills,craters --sever-legs 0 --shove 10.0,-6.0 --out out/walking-lab/fault-demo` | `0` | `2 326 мс` (`0.00 с` build) | **`4 / 4` reached** с оторванной ногой `L0` и боковым ударом `(10, -6)`, `total_stalls = 0`, `all_matter_balanced = true` |
| 7 | `python scripts/walking-lab.py --no-build --walkers strider,spider --surfaces stairs,canyon --profile-cpu --html out/walking-lab/inspector --out out/walking-lab/inspector-run` | `0` | `2 072 мс` (`0.00 с` build) | `index.html` (`2 350 732` байт) + валидный XML `biomechanics.svg` (`220 067` байт): `knee_mm`, `support_poly_xz_mm`, `Hildebrand`, `cpu_us` |
| 8 | `python scripts/walking-lab.py --no-build --walkers strider --surfaces stairs --snapshot-dir out/walking-lab/snaps-preview --capture-previews --out out/walking-lab/preview-run` | `0` | `29 528 мс` (`0.48 с` sim) | `4` `.bin`-снимка (`124 075` байт каждый) + `4` чистых кадра `*.preview.jpg` (`start`, `mid`, `peak_tilt`, `end`) с сохранённой лестницей |
| 9 | `python scripts/test-fast.py --suite walking-gate --timeout 300` | `0` | `211 044 мс` | **`137 / 137` passed (`0` failed, `0` ignored)**: `sim-core` (`82`), `nav` (`21`), `modding` (`2`), `render` lib (`18`), `blast` bin (`2`), `architecture` (`12`) |

### 3.3. Результаты zero-recompile подбора `.ron` и боевой инъекции отказов

Подбор `walking-terrain:multiped.step_pct = 85, 100, 115` для `Strider` на `ConcreteSteelStairs` + `TerracedHills` (`0.00 с` компиляции Rust, `2.66 с` полного прогона `6` симуляций):

| `multiped.step_pct` | Достигли цели | Простои (`Stalls`) | Средняя скорость (`Spd%`) | `max_pelvis_dy_u` | `max_tilt_step_deg` | `max_knee_at_90pct_deg` | `hermite_200fps_knee_dps` |
|---:|---:|---:|---:|---:|---:|---:|---:|
| `85` | `2 / 2` | `0` | `85.5%` | `3.395 ед.` | `2.99°` | `49.2°` | `79.2 °/с` |
| `100` | `2 / 2` | `0` | `88.3%` | `4.036 ед.` | `3.58°` | `57.1°` | `132.9 °/с` |
| `115` (штатный) | `2 / 2` | `0` | `88.4%` | `4.479 ед.` | `3.73°` | `54.3°` | `128.6 °/с` |

Стресс-тест боевой потери конечности `L0` и бокового импульса `--sever-legs 0 --shove 10.0,-6.0` на тике `90` (`2.33 с` полного прогона):

| Поверхность / Шагоход | Достиг цели | Тик прибытия | Простои (`Stall`) | Средняя скорость (`Spd%`) | `max_pelvis_dy_u` | `max_tilt_step_deg` | `min_com_margin_mm` | Баланс материи |
|---|---|---:|---:|---:|---:|---:|---:|---|
| `CratersDynamic / Spider` | **OK** | `331` | `0` | `99.8%` | `8.137 ед.` | `3.27°` | `-11 273.7 мм` | `true` |
| `CratersDynamic / Strider` | **OK** | `128` | `0` | `79.3%` | `0.757 ед.` | `0.67°` | `-2 105.3 мм` | `true` |
| `TerracedHills / Spider` | **OK** | `363` | `0` | `99.3%` | `4.028 ед.` | `3.00°` | `-10 509.3 мм` | `true` |
| `TerracedHills / Strider` | **OK** | `124` | `0` | `87.8%` | `3.423 ед.` | `2.99°` | `-2 502.4 мм` | `true` |

---

## 4. Практический плейбук разработчика и агента

### 4.1. Быстрые рецепты под конкретную задачу

- **Отрегулировать число в `data/walking-terrain.ron`, `data/walking-ml.ron` или `data/range-navigation.ron`:**
  ```powershell
  python scripts/walking-lab.py --no-build --walkers strider,walker04 --surfaces stairs,hills,boulders --sweep walking-terrain:multiped.step_pct=90,100,110,120 --out out/walking-lab/tune
  ```
- **Разобрать рывок колена, провал таза или срыв опоры на конкретной паре:**
  ```powershell
  python scripts/walking-lab.py --no-build --walkers walker04 --surfaces boulders --profile-cpu --html out/walking-lab/debug-boulders --out out/walking-lab/debug-run
  ```
  В `out/walking-lab/debug-boulders/index.html` переключить `Hermite C¹` ↔ `Linear` и прокрутить ползунок `Sub-tick α (5ms)` вокруг жёлтых маркеров `AnchorTrace` на диаграмме Хильдебранда.
- **Проверить правку Rust-кода походки перед коммитом (от быстрой локальной проверки до полного шлюза):**
  ```powershell
  # 1. Быстрый прогон представительных 4 поверхностей (16 трасс) с авто-пересборкой walking_lab:
  python scripts/walking-lab.py --preset quick --jobs 4 --profile-cpu --replay-check --out out/walking-lab/quick
  # 2. Полный A/B-шлюз 48 трасс против эталона:
  python scripts/walking-lab.py --no-build --preset all --jobs 4 --diff-baseline out/walking-lab/baseline-r709.json --gate --out out/walking-lab/ab-gate
  # 3. Единый тестовый шлюз (137 тестов механики, живых опор, взрывов, рендера 200 FPS и архитектуры):
  python scripts/test-fast.py --suite walking-gate --timeout 300
  ```

### 4.2. Матрица автоматической 7-компонентной атрибуции сбоев (`diagnose_summary`)

| Компонент | Триггерная метрика в `walking-lab.py` | Ответственные модули и данные | Целевая диагностика и панель инспектора |
|---|---|---|---|
| `1-Route` | `reached == false` или `recovery_escapes > 0` | `crates/nav/src/vehicle/` + `data/range-navigation.ron` | Проверить боковой зазор коридора `lateral_clearance_penalty`, крутизну склона и перепоиск `replans` на виде сверху `World X/Z` |
| `2-Steering` | `stall_ticks > 0` или `start_delay > 8` | [range_steering.rs](../../crates/sim-core/src/range_steering.rs) + [range_motion.rs](../../crates/sim-core/src/range_motion.rs) | Разложить словарь `stall_causes` (`turn_align`, `window_hold`, `replan_gap`), проверить `regulated_turn_speed` и спарклайн `Speed%` |
| `3-Suspension/CoM` | `min_com_margin_mm < 0`, `max_pelvis_dy_u > 0.45` или `max_tilt_step_deg > 8°` | [range_motion.rs](../../crates/sim-core/src/range_motion.rs) (`blend_lookahead_floors`, `apply_slope_crouch`, `max_up_step`) | Осмотреть проекцию ЦМ внутри `support_poly_xz_mm` на виде сверху и спарклайн `Hull Y & Tilt°` |
| `4-Gait/Foothold` | `riser_wait_ticks > 0` или `zero_ready_ticks > 0` | [gait.rs](../../crates/sim-core/src/gait.rs) + `data/walking-terrain.ron` | Осмотреть жёлтые булавки `LandingBlocked` / `LandingRejected` на диаграмме Хильдебранда; подобрать `step_pct` / `sole_ready_pct` через `--sweep` |
| `5-FootAnchor` | `max_planted_slide_mm > 25` или `max_contact_error_mm > 80` | [gait.rs](../../crates/sim-core/src/gait.rs) (`SupportRef`, якоря мира) | Сверить скольжение `planted`-стоп в сагиттальном виде `S/Y` и прогнать `test-fast.py --suite supports` |
| `6-2BoneIK` | `max_ext_pct >= 98%` или `max_knee_delta_deg > 45°` | [gait.rs](../../crates/sim-core/src/gait.rs) + [crates/render/src/gait.rs](../../crates/render/src/gait.rs) (`soft_knee_dist`) | Прокрутить `Sub-tick α (5ms)` на кадрах с розовой подсветкой `IK Extension ≥ 95%` в сагиттальном виде `S/Y` |
| `7-CPU/SubTick` | `motor_p99_us > 500`, `hermite_hull_vel_kink_u_s > 0.05` или `hermite_200fps_knee_dps > 720` | [range_motion.rs](../../crates/sim-core/src/range_motion.rs) (`RimTable`) + [crates/render/src/gait.rs](../../crates/render/src/gait.rs) (`lerp_hermite`) | Включить `--profile-cpu` и локализовать пик на стековом графике `Stacked CPU (µs: route/motor/feet/world)` |
| `Determinism/Matter` | `replay_passed == false` или `matter_balanced == false` | [blast.rs](../../crates/sim-core/src/blast.rs) + [walking_arenas.rs](../../crates/sim-core/src/walking_arenas.rs) | Запустить одиночный `--replay-check` на сбойной паре и проверить полноту сериализации состояния после тика `45` |
