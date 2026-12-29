# rts-vox

RTS в полностью разрушаемом воксельном мире. Мир, постройки и юниты состоят из
материальных вокселей; ресурсы добываются копкой и реклеймом. Основной движок —
`BlastRange` с целочисленной детерминированной симуляцией, CPU-физикой и
GPU-рендером. Целевой масштаб — **5000+ материальных юнитов**, а не уже
подтверждённый результат текущего боя.

Стадия — рабочий прототип. Игровые механики, производительность, моддинг и
приёмочный контур ещё развиваются. Актуальные ограничения не скрываются под
наличием отдельных работающих сцен.

## Текущий статус

[План и статус проверок](docs/11-roadmap.md#актуальный-срез) указывает, к какой
сборке относятся результаты, и перечисляет открытые приёмки. Масштаб 5000
материальных юнитов остаётся целью. Ходовую, сохранения и производительность
проверяют отдельные стенды. [Ведомость повторной проверки ревью 732–739](docs/analysis/740-kimi-review-verification-20261130.md).

Для Полигона v2 доступны [обход с игровой высоты](docs/analysis/751-global-visual-review-20261228.md),
[сравнение методов рендера](docs/analysis/746-realism-methods-20261226.md) и
[проверка попаданий и разрушений](docs/analysis/749-light-and-destruction-20261227.md).

## Игровые модели и импорт GLB

[31 модель в основной игре](docs/voxel-studio/fleet.md) · [Снимки всего каталога](docs/voxel-studio/fleet/roster.jpg) · [Своя модель Studio](docs/voxel-studio/glb.md) · [Масштаб и форма ячеек](docs/voxel-studio/adaptive-grid.md) · [Разрушение по деталям](docs/voxel-studio/parts-physics.md)

В свободной расстановке откройте «Новые». В схватке три новых шасси производит
завод «Киль» соответствующего уровня. F3 меняет представление модели,
F4 показывает границы физических ячеек. В обычной игре импортёр и Python не требуются.

## Запуск в Windows

`rust-toolchain.toml` выбирает стабильный канал Rust, а workspace задаёт
минимум 1.95. Скрипт `cargo-local.ps1` использует локальный MSVC и зависимости,
записанные в манифестах проекта.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\cargo-local.ps1 build --release -p render --bin blast
.\scripts\play-range.cmd
```

Обычный запуск открывает главное меню **«ПЕРИМЕТР»**. Меню ведёт в комнату боя,
свободные сцены полигона и лабораторию. `F10` возвращает меню и приостанавливает
сессию. При возврате восстанавливается исходное состояние паузы. Лаунчер сам
собирает release через `cargo-local.ps1`, если бинарник отсутствует. `-Build`
запрашивает сборку явно.

Полезные варианты лаунчера:

```powershell
.\scripts\play-range.cmd -Battle
.\scripts\play-range.cmd -Laboratory
.\scripts\play-range.cmd -Settings
.\scripts\play-range.cmd -LayoutPath data/range-slab.ron

# Янтарь · прорваться, удержать скважину пять минут и вернуть пробу
.\scripts\play-range.cmd -Expedition

# Железная дорога · укладка пути у депо или бой на готовой линии
.\scripts\play-range.cmd -Rail
.\scripts\play-range.cmd -Rail -Battle -Zone 2

# Колония · рост к десяти жилам, затем контакт с бронёй на другой карте
.\scripts\play-range.cmd -Mycelium -Veins 10
.\scripts\play-range.cmd -Mycelium -Zone 2

# Карьер с трассировкой, можно запустить двойным щелчком
.\scripts\play-rt.cmd

# Полигон v2 · южная база и затопленный карьер
.\scripts\play-range.cmd -ProvingGround -Zone 5
.\scripts\play-range.cmd -ProvingGround -Zone 7 -PathTracing

# Кальдера · 1 × 1 км · сразу начать бой против ИИ
.\scripts\play-range.cmd -Caldera
```

Двойной щелчок по [play-amber.cmd](scripts/play-amber.cmd) открывает миссию,
а [play-rail.cmd](scripts/play-rail.cmd) ведёт к железнодорожному депо.
У [миссии «Янтарь»](docs/amber-expedition.md) есть собственный набор команд.
В [железнодорожном режиме](docs/16-ui.md#железная-дорога-и-разметка-добычи)
клавиша **J** включает укладку пути. В [первой поездке](docs/rail-first-ride.md)
показано, как подтвердить заказ и отправить состав.

В режиме [роста колонии](docs/colony.md) нажмите **Alt+1** для общего вида,
**Alt+2** для осмотра развилок и **Alt+3** для перехода к руде.
Для [разреза грунта](docs/16-ui.md#железная-дорога-и-разметка-добычи)
выберите в меню «Колония и испытания → Геосканер». Нажмите **H**,
поставьте маяк левой кнопкой и дождитесь волны. Щелчок по плану выбирает
пробу. На разрезе меняйте глубину мышью или клавишами **PgUp** и **PgDn**.

Добавьте `-ShowCommand` к любой команде лаунчера, чтобы увидеть аргументы
без сборки и запуска. Для «Янтаря», железной дороги, колонии, Полигона,
сгенерированных карт и режима с лучами лаунчер задаёт
предел 60 кадров в секунду и по одному рабочему потоку для вычислений,
физики и навигации. Эти профили используют `target/release/blast.exe`,
даже если в папке осталась более свежая временная сборка.

На Полигоне без `-Zone` открывается броневой щит (зона 1). Для [экспериментальной
трассировки путей](docs/analysis/750-rtx-water-and-lighting-20261228.md)
добавьте `-PathTracing` к команде лаунчера. Он запросит аппаратные лучи Vulkan
и ограничит частоту кадров до 60. [Быстрый запуск](scripts/play-rt.cmd) открывает
карьер в зоне 7 с этими параметрами.

Чтобы сопоставить режимы на одной сборке с одинаковыми ограничениями, запустите
`scripts\play-range.cmd -ProvingGround -Zone 7 -PathControl`, закройте игру
и повторите с `-PathTracing` вместо `-PathControl`. Первый вариант отключает
запрос PT, в том числе заданный через `RTS_VOX_PT=1`. Отдельная настройка
лучей воды сохраняется в обоих запусках. Параметр `-ShowCommand` показывает
выбранный файл. Фактическую работу лучей подтверждает отметка `PT` рядом
с FPS в заголовке окна или запись `PT_LIGHT` в журнале запуска.

Для [сгенерированного варианта Полигона](docs/voxel-studio/playable-map.md#варианты-полигона-с-теми-же-игровыми-связями)
укажите папку с подготовленными сценой и поверхностью, например
`.\scripts\play-range.cmd -WorldFolder out/granite-431 -Zone 7 -PathTracing`.
Добавьте `-ShowCommand`, чтобы проверить команду запуска без открытия игры.

В заголовке игрового окна рядом с FPS виден режим последнего кадра.
`PT вкл. · с PBR` означает, что рендер рассчитал трассировку и передал освещение
материалам моделей. При `PT вкл. · частично` этот дополнительный проход
недоступен. Во время запуска дождитесь компиляции. При `PT выкл.` игра освещает
сцену обычным способом, а рядом указана причина. Это гибридная трассировка,
часть света и теней рассчитывается другими проходами.

В журнале последнего запуска в `out/launch-logs`
ищите `PT_LIGHT pass=path_trace+temporal+spatial`. При отказе проверьте
последующие сообщения `fallback` или `disabled`. Игра сохраняет базовое
освещение на неподдерживаемом устройстве. Параметр передаётся только этому запуску.

На [«Кальдере»](docs/caldera.jpg) у каждой стороны по 20 юнитов, включая базу. Вы начинаете
на западе. В [центре](docs/caldera-battle.jpg) можно обойти разрушенную печь с двух сторон. Северная
дорога ведёт к шлюзам, южная — к уступам карьера. Кольцо вокруг печи
соединяет оба фланга. Для старта с видом на шлюзы или карьер добавьте
`-Zone 2` или `-Zone 3`.

Карта хранится в `data/range-caldera.ron`. Команда `python scripts/caldera.py`
перезаписывает её из генератора, а `python scripts/caldera.py --check` сверяет
файл без записи.

Прямые запуски уже собранного бинарника:

```powershell
# Полигон v2 · зона 1, гибридное освещение с трассировкой
.\target\release\blast.exe --scene data/range-proving-ground-v2.ron --zone 1 --skip-menu --drive --path-tracing --fps-limit 60

# Расстановка обычного боя
.\target\release\blast.exe --range data/range-km.ron --battle --realtime

# Бой двух армий на всей карте
.\target\release\blast.exe --range data/range-km.ron --world-battle --realtime

# Тот же бой с автономными сторонами
.\target\release\blast.exe --range data/range-km.ron --world-battle --ai-vs-ai --realtime

# «Каньонный рубеж»: 1×1 км, два моста и естественная перемычка через каньон
.\target\release\blast.exe --range data/range-quarries.ron --start-battle --skip-menu --realtime

# «Горный перевал»: 1×1 км, два закрытых карьера, мосты и открытая долина
.\target\release\blast.exe --range data/range-alpine-pass.ron --start-battle --skip-menu --realtime

# «Рудничный узел»: новая карта 1×1 км, город, две выработки и горные обходы
.\target\release\blast.exe --range data/range-ore-junction.ron --start-battle --skip-menu --realtime

# «Ветреный хребет»: 1×1 км, длинные горные гряды, город и два моста
.\target\release\blast.exe --range data/range-wind-ridge.ron --start-battle --skip-menu --realtime

# «Базальтовый разлом», 1 × 1 км, две базы и три переправы
.\target\release\blast.exe --range data/range-basalt-rift.ron --start-battle --realtime --view map

# Map Studio: новая равнина или карта с двумя базами
.\target\release\blast.exe --map-studio --skip-menu --realtime
.\target\release\blast.exe --map-studio-bases --skip-menu --realtime

# Лаборатория без лаунчера
.\target\release\blast.exe --laboratory
```

Составы и позиции находятся в `data/range-*.ron`, `data/skirmish-*.ron` и
`data/battle-world.ron`. Полный пользовательский контракт сценариев и управления —
[14 — Сцены, полигон и лаборатория](docs/14-demo-scenes.md) и
[16 — Интерфейс](docs/16-ui.md). Эти документы являются источником для клавиш и
возможностей редакторов; README не поддерживает вторую сокращённую их копию.

[18 — Обучение ML в лаборатории](docs/18-ml-training-lab.md) описывает отдельный
рабочий срез с панелью `F9`, запуском тренеров и общим журналом для UI и CLI.

### Старая карта `play`

`scripts/play-battlefield.ps1` и `render --bin play` используют старый
`sim_core::World`. Этот путь сохранён до завершения переноса, но его тесты и
масштабные стенды не доказывают поведение `BlastRange`. Граница двух ядер и план
переноса описаны в [архитектуре](docs/02-architecture.md).

## Проверки без окна

Основной вход — `scripts/test-fast.py`. Он использует настоящие тестовые
бинарники, профиль `sim-test`, явный inventory и общую блокировку рабочего дерева.
Таймаут, ноль тестов и неизменный бинарник после смены исходников не принимаются
за успех.

```powershell
# Базовый набор: механика, architecture и docs
python scripts/test-fast.py --suite smoke

# Изменения ходовой
python scripts/test-fast.py --suite movement-quick

# Поддержка/terrain и настоящие взрывы при соответствующих правках
python scripts/test-fast.py --suite supports
python scripts/test-fast.py --suite walking-blasts

# Документация и границы архитектуры
python scripts/test-fast.py --suite architecture --suite docs

# UI-контракты без GPU
python scripts/test-fast.py --suite ui-animation

# Самопроверка Python-инструментов
python -m unittest discover -s scripts -p 'test_*.py'
```

Полный перечень наборов, фильтров, snapshot/replay и специализированных стендов
собран в [17 — Быстрые проверки](docs/17-testing.md).

Пример прямого headless-запуска текущего `sim-cli`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\cargo-local.ps1 run --profile sim-test -p sim-cli -- --ticks 600 --threads 1 --dump-hash --stats
```

Поддерживаемые `sim-cli` аргументы ограничены его собственным `--help`; старые
примеры с `--seed`, `--bots`, `--replay` и `--dump-ascii` не относятся к текущему
парсеру и не должны использоваться как рабочие команды.

## Измерения и доказательства

- Итоговые FPS измеряются в свежем `release`, в активном бою и с указанием машины,
  числа физических тиков, workers и условий окна. Паузные кадры не являются FPS.
- `test-fast` и `sim-test` не подменяют итоговый release-замер.
- `scripts/profile-range.ps1` и `scripts/capture-range.ps1` являются входами для
  профилирования и записи полигона. Их фактические ограничения и счётчики описаны
  в [17](docs/17-testing.md) и связанных отчётах.
- Диагностические схемы render timeline не дублируются здесь: исходные контракты
  сохранены в отчётах [135](docs/analysis/135-render-source-frame-timeline.md),
  [136](docs/analysis/136-render-worker-calls-and-workload.md),
  [137](docs/analysis/137-lagging-terrain-journal.md),
  [138](docs/analysis/138-render-trace-duration-budget.md),
  [139](docs/analysis/139-render-prepare-system-calls.md) и
  [140](docs/analysis/140-parallel-unit-poses-and-compute-pool.md).
- При просмотре изображений сначала запускается
  `python scripts/image-preview.py <image...>` и осматриваются `*.preview.jpg`.

## Данные, моды и инструменты ассетов

Игровые параметры находятся в `data/*.ron`; пользовательские элементы и оружие
лаборатории — в `mods/laboratory/`. Действующие RON/VOX-схемы и граница между
реализованным загрузчиком и целевыми Luau/WASM-уровнями описаны в
[09 — Мод-контракт](docs/09-modding.md). Не следует считать будущий script-host
уже работающим.

[Voxel Studio](docs/19-asset-studio.md) собирает из рецепта Codex карту, корпуса
юнитов и зданий и разрушаемые объекты в сценарий для `blast --range`.

Экспериментальные конвейеры Blender, VOX и внешних редакторов сохранены в отчётах
[401](docs/analysis/401-art-tool-pipeline.md),
[402](docs/analysis/402-art-effects-followup.md) и
[403](docs/analysis/403-desktop-art-editors.md). Это отдельные инструменты ассетов,
а не заявление, что весь основной roster уже загружается из внешних модов.

## Документация

Единый вход — [docs/README.md](docs/README.md). Он ведёт к канону `01–18`,
оперативной UI-памятке, полному архиву аналитики и реестру ADR.

- **Канон** описывает действующие правила и явно обозначенные цели.
- **`docs/analysis/`** хранит исторические решения, замеры, альтернативы и приёмку;
  старые результаты не отменяют текущий код.
- [733 — аудит документации](docs/analysis/733-documentation-audit-20261128.md)
  сохраняет результаты первоначальной сверки и основания для исторических поправок.
- [CLAUDE.md](CLAUDE.md) содержит обязательные инженерные инварианты.

Главный риск проекта — сочетание разрушаемого мира, масштаба и детерминизма.
Продуктовые не-цели, риски и критерий жизнеспособности собраны в
[01 — Концепт](docs/01-concept.md) и не дублируются здесь второй версией.
