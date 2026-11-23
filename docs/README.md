# Навигация по документации (`docs/`)

Документация проекта строго разделена на **два слоя** (`CLAUDE.md`):

1. **Канон (`docs/01–17`)** — нормативное описание действующей системы и контрактов в изъявительном наклонении («система устроена так»). Все файлы имеют сквозную нумерацию `01`–`17` и единый формат заголовка `# NN — Название`. Открытые вопросы живут прямо по месту возникновения в тексте канона в формате `[QUESTION Q-NN ...]` (`grep -rn '\[QUESTION' docs/`).
2. **Анализ и архив доказательств ([`docs/analysis/`](analysis/README.md), номера `01`–`703`)** — почему выбрано именно такое решение: альтернативы, первичные расчёты, протоколы замеров, отклонённые пробы (`*-rejected.md`) и история приёмки. Предложения, прогнозы и исторические golden-хеши внутри `analysis/` не заменяют действующий канон и тесты текущего кода.

Реестр принятых решений ([`12-decisions.md`](12-decisions.md)) и их развёрнутые обоснования ([`analysis/10-decisions-full.md`](analysis/10-decisions-full.md)) синхронизированы автоматически тестом `crates/harness/tests/docs.rs`.

---

## Полная карта канона (`01`–`17`)

Минимальный маршрут погружения в архитектуру и ограничения: `01` → `02` → `03` → `10` → `11` → `12` → `17`.

| № | Документ | Зона ответственности |
|---:|---|---|
| `01` | [01 — Концепт](01-concept.md) | Суть игры, масштаб 5000+, роль игрока, не-цели и корневые риски жанра |
| `02` | [02 — Архитектура](02-architecture.md) | Граф 13 крейтов, граница `sim-core ↔ render`, канал приказов и фазы тика |
| `03` | [03 — Детерминизм](03-determinism.md) | Арифметика `Fx` (`Q32.32`), параллельные редукции, снимки состояния и типы тестов |
| `04` | [04 — Воксельный мир и разрушаемость](04-world.md) | Чанки `32³`, палитра, копка, очередь правок, обвалы, завалы, сыпучие породы и вода |
| `05` | [05 — Юниты и бой](05-units.md) | Воксельные корпуса (COW), ядро, секции, оружие, кинематика рук и шагающая ходовая |
| `06` | [06 — Навигация и видимость](06-navigation.md) | Многоуровневый поиск пути, локальный трафик, поверхность для гусениц/шагоходов и туман |
| `07` | [07 — Экономика](07-economy.md) | Контейнеры и стоки материи, энергия, командир, копка, склады, реклейм и заводы |
| `08` | [08 — Процедурная генерация](08-worldgen.md) | Детерминированный шум на `Fx`, биомы, водоёмы, WFC и критерии честного старта |
| `09` | [09 — Мод-контракт](09-modding.md) | Слои данных RON / Luau, `synced`/`unsynced`, явные `MaterialId` и схемы полигона/лаборатории |
| `10` | [10 — Бюджеты](10-budgets.md) | Целевая машина, пороги времени тика/кадра, потолки очередей, память и правила профилирования |
| `11` | [11 — План](11-roadmap.md) | Актуальные ориентиры продукта, этапы `0–6+` и гейты готовности |
| `12` | [12 — Реестр решений](12-decisions.md) | Тематический указатель всех принятых `ADR-001`…`ADR-891` по 11 доменам |
| `13` | [13 — Слой видеокарты](13-gpu.md) | Рендерный против сверяемого режима GPU, портируемое подмножество WGSL и бюджеты отправки |
| `14` | [14 — Сцены, полигон и лаборатория](14-demo-scenes.md) | Главное меню, инспектор, сцены `D-1..D-10`, фикстуры `sim-cli` и конструктор опытов |
| `15` | [15 — Взрывы и локальные физические поля](15-explosions-and-fields.md) | CPU-волна разрушения, GPU-газ/дым, тепло, щиты, поточное оружие и ядерные кратеры |
| `16` | [16 — Интерфейс и визуальная система](16-ui.md) | Палитра `Pixel`/`Optical`/`Service`, сетка, экранные острова, 2×-иконки техники и анимация |
| `17` | [17 — Быстрые проверки и стенды](17-testing.md) | Наборы `scripts/test-fast.py`, профиль `sim-test`, `motion-lab.py` и регрессии без GPU |

Оперативная памятка текущего состояния UI для агентных сессий (`AGENTS.md`): [ui-optical-work.md](ui-optical-work.md).

---

## Быстрый вход по рабочим задачам

| Задача / Вопрос | Основной документ |
|---|---|
| Полный каталог всех `690+` аналитических отчётов (`01`–`703`) | [analysis/README.md](analysis/README.md) |
| Очередь оптимизации движка, принятые срезы и отклонённые пробы | [Единый план 316](analysis/316-optimization-delivery-plan.md) |
| Сквозной разбор измеренных узких мест и приоритетов | [Общий аудит 427](analysis/427-engine-performance-review.md) |
| Протокол масштабной приёмки `128 / 1000 / 5000` юнитов | [Протокол 625](analysis/625-scale-performance-acceptance-plan-20261116.md) |
| Быстрый прогон тестов механики, походки и UI без GPU | [17 — Быстрые проверки и стенды](17-testing.md) (разбор внедрения — [580](analysis/580-kimi-review-and-fast-testing-20261113.md)) |
| Актуальный контракт UI и полный журнал визуальной приёмки | [16 — Интерфейс](16-ui.md), [ui-optical-work.md](ui-optical-work.md), [Журнал 670](analysis/670-delivery-and-ui-qa-journal-20261120.md) |
| Управление лабораторией, форматы элементов и физическое покрытие | [14 — Лаборатория](14-demo-scenes.md#лаборатория-и-конструктор), [09 — Форматы](09-modding.md#файлы-конструктора-лаборатории), [404](analysis/404-material-laboratory.md), [405](analysis/405-laboratory-physics-coverage.md) |
| Развитие концепта, лора, двух экономик и саморепликации гребня | [analysis/concept-and-lore/README.md](analysis/concept-and-lore/README.md) |
| Архивный реестр первичной консолидации 333 документов | [analysis/321-document-map.csv](analysis/321-document-map.csv), [389-change-register.csv](analysis/389-change-register.csv) |

---

## Тематическая сводка ключевых срезов и границ измерений

### 1. Движение, навигация и шагающая ходовая
- **Актуальные ревизии ходьбы и объезда (ноябрь 2026):** [669 — полное ревью и доработка ходьбы](analysis/669-walking-review-and-improvements-20261120.md), [668 — аудит танков в лесу, кратеров и объезда](analysis/668-motion-forest-tank-craters-avoidance-audit-and-fixes-20261119.md), [666 — Walker04 на холмах и стабилизация крена](analysis/666-walker04-hilly-forest-and-slope-leveling-20261119.md), [663 — пробы подошвы у отвесной стены](analysis/663-gait-sole-climbable-and-wall-retraction-20261119.md).
- **Мировые якоря стоп, перенос и живая опора (`581–610`):**
  - Двуногие и многоногие опоры: [581 — координация двуногих](analysis/581-biped-support-coordination-20261113.md), [582 — неровный грунт](analysis/582-uneven-ground-foot-placement-20261113.md), [583 — кратеры и редкие пробы](analysis/583-walking-craters-and-debris-20261113.md), [588 — восстановление стоп после копки](analysis/588-live-walker-support-20261113.md), [589 — барьеры паука](analysis/589-spider-barriers-and-step-deadlines-20261113.md), [597 — окно опоры Strider](analysis/597-strider-support-window-and-height-20261114.md), [598 — сопротивление леса и мелких камней](analysis/598-forest-and-pebbles-resistance-20261114.md), [599 — мировые якоря многоногих](analysis/599-multiped-world-anchors-20261114.md), [600 — мировые якоря двуногих и общий прогноз](analysis/600-biped-world-anchors-and-shared-preview-20261114.md), [601 — непрерывный отрыв и фактическая подошва](analysis/601-continuous-takeoff-and-swing-20261114.md).
  - Живые носители, кратеры и архитектурные альтернативы контакта: [590–595](analysis/README.md), [603 — узкие ворота и перепоиск](analysis/603-narrow-gate-terrain-replan-20261114.md), [604–607 — приёмка окна и источника живой опоры](analysis/607-live-support-source-readiness-20261114.md), [608 — ходьба при перекрывающихся взрывах](analysis/608-walking-during-overlapping-blasts-20261114.md), [610 — восстановление у края кратера](analysis/610-walking-support-recovery-20261115.md), [703 — альтернативы кастомной физики от capsule до SDF/MPM](analysis/703-custom-physics-alternatives-20261115.md).
  - Инструменты быстрой проверки походки: [584–587](analysis/585-fast-mechanics-validation-20261113.md), история промежуточных коммитов — [671](analysis/671-walking-support-validation-history-20261115.md).
- **Маршруты, манёвры у зданий и шарниры рук (`528–545`, `397–398`):** [531–535 — отзывчивость приказов, группы, короткий реверс и стыковка краулера](analysis/535-elevated-obstacles-and-crawler-docking-20261109.md), [540 — контактные манёвры вдоль стен](analysis/540-contact-manoeuvres-20261110.md), [528 / 541 — крепления и локти Walker 04](analysis/541-walker-elbows-20261110.md), [544 — возврат башен по курсу](analysis/544-idle-turret-travel-20261110.md), [545 — кинематика рук командира](analysis/545-commander-arm-mechanics-20261110.md), [397 — точная арифметика дальнего поиска](analysis/397-coarse-lattice-arithmetic.md), [398 — раннее движение по маршруту](analysis/398-progressive-unit-navigation.md).

### 2. Интерфейс (`Optical` / `Pixel` UI)
- Актуальная референсная система без плавающих голограмм зафиксирована в каноне [16 — Интерфейс и визуальная система](16-ui.md) и сводном журнале [670](analysis/670-delivery-and-ui-qa-journal-20261120.md).
- Исторические этапы эволюции UI: [616 — optical/pixel система](analysis/616-optical-pixel-ui-system-20261115.md), [617 — пространственная иерархия и глобальная очередь](analysis/617-spatial-ui-hierarchy-and-production-islands-20261115.md), [618 — архивный цикл проектора](analysis/618-volumetric-hologram-projector-20261115.md), [660–661 — иерархия очереди и выход юнита](analysis/661-ui-upcoming-orders-and-real-production-exit-20261118.md), [665 — устранение покадровых аллокаций](analysis/665-ui-spatial-catalog-alloc-and-zero-warnings-20261119.md), [673 — сверка несоответствий с референсами](analysis/673-ui-reference-mismatch-review-20261117.md). Ранние ревью [522](analysis/522-construction-menu-review-20261104.md) и [523](analysis/523-main-menu-startup-crash-20261105.md) относятся к прежней ревизии меню.

### 3. Экономика, строительство и боевой баланс
- **Продуктовый срез и перенос механик:** [527 — статус реализации](analysis/527-implementation-status-20261108.md) и [245 — план переноса экономики](analysis/245-economy-port-plan.md) (проверка производительности — в `OPT316-10`).
- **Баланс, логистика и стройка (`525–546`):** [525 — исходная таблица](analysis/525-economy-production-baseline.md), [526 — расчётная симуляция баланса](analysis/526-economy-balance-simulation.md) (расчётный кандидат, не автоматическая замена действующих цен), [536 — перенос в потиковую экономику](analysis/536-economy-review-implementation-20261109.md), [537 — оплачиваемая команда гребня, ремонт и ИИ](analysis/537-economy-logistics-and-ai-20261109.md), [538 — реклейм уничтоженных корпусов краулером](analysis/538-crawler-destroyed-wreck-reclaim-20261109.md), [539 — чертежи строек и очереди приказов](analysis/539-construction-blueprints-and-order-plans-20261110.md), [542 — высотный запас под «Гребень»](analysis/542-greben-construction-headroom-20261110.md), [543 — темп экономики и электростанции](analysis/543-economy-pacing-20261110.md), [529–530 — ПКМ командира и урон энергопушки](analysis/530-commander-battle-damage-20261109.md), [546 — предрелизное ревью пакета](analysis/546-prepush-review-20261110.md).
- **Вооружение и броня:** [399 — широкая кубическая ядерная воронка](analysis/399-wide-cubic-nuclear-crater.md), [400 — сорта брони T2/T3 и прочность паука](analysis/400-tiered-unit-armour.md), [662 — сквозной пробой ядра и `MotorScratch`](analysis/662-combat-core-bore-aim-and-motion-scratch-20261118.md).

### 4. Источники измерений и дисциплина производительности
- Статус оптимизаций поддерживается в [316](analysis/316-optimization-delivery-plan.md); каждый новый замер обязан указывать дату, графический бэкенд, конфигурацию воркеров и единицы измерения.
- [609 — активный боевой FPS release/4К](analysis/609-active-battle-fps-ab-20261115.md), [664 — `TileQueueSet` в `material_flow` и параллельный `support_sources`](analysis/664-granular-tileset-and-parallel-support-sources-20261119.md), [508 — кумулятивное сравнение headless-тика до ADR-838](analysis/508-cumulative-838-measurement.md) (характеризует CPU-тик среза 04.11, а не текущий нативный FPS; последующие пробы `509–513` имеют отдельные статусы принятия/отката в `316`, например [513](analysis/513-parallel-batches-scan.md) отклонён).
- Трассировка и потолок кадров: [394 — офлайн-трассировка и журналы кадров](analysis/394-offline-tracing-and-logs.md), [396 — неблокирующий статус и потолок 200 FPS](analysis/396-nonblocking-status-and-frame-cap.md).
- Архивные сводки и планы: ревизии [389](analysis/389-optimization-history-audit.md), [321](analysis/321-engine-performance-review.md), матрица [314](analysis/314-global-performance-audit.md), архитектура [315](analysis/315-performance-architecture.md) и точечные доказательства `317–320` сохраняют срез своих дат; прежние планы `118 / 200 / 240 / 280 / 281` перенаправлены таблицей в [316](analysis/316-optimization-delivery-plan.md).
