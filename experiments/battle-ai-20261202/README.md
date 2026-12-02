# Эксперименты с боевым ИИ, 2 декабря 2026

Стенд проверяет первые приказы отряда, распределение огня, прикрытие, обходы и перепланирование перед выстрелом. Модель ранжирует варианты, симуляция проверяет, как они исполняются. Все новые веса и настройки экспериментов передаются стенду явно. Игровые настройки и `data/battle-ai-ml.ron` сохранены.

## Результаты

| Серия во внешнем LoopLab | Что получилось |
|---|---|
| `rts-vox-opening-order-adaptive-v1` | 20 парных боёв на пяти семействах карт. Rules получил 42,5% матчевых очков, обученный поиск со статическим резервом — 75%. Разница +32,5 п.п., скорректированное p = 0,113. Адаптивный резерв дал те же исходы и увеличил CPU-время на 24,7%. [Сравнение](evidence/order-adaptive/comparison.json) |
| `rts-vox-battle-meta-self-play-v1` | 120 тренировочных и 40 проверочных боёв на конфигурацию. Самоигра дала 61,25% очков против Rules, включая 42,5% вблизи и 80% при сближении. Политика выбирает среди готовых тактик. [Сравнение](evidence/self-play/comparison.json) |
| `rts-vox-opening-terrain-routes-v1` | 20 парных боёв с усиленной выборкой боёв, где есть защищённый маршрут. Rules получил 50% очков, обученный контроль и резерв маршрутов — по 55%. Резерв сохранил все исходы, CPU-время выросло на 5,9%. [Сравнение](evidence/terrain-routes/comparison.json) |
| Прицельная проверка повтора по рейтингу модели | На открытой карте 20261700 поражение сменилось победой. Поиск полностью переиграл один запасной вариант. Среднее CPU-время двух проходов на конфигурацию — 14,77 → 10,64 с. На четырёх свежих боях в двух других расстановках исходы совпали. [Замеры](evidence/ranked-retry/opening-ranked-retry-bench-v1-20261700.txt) |
| `rts-vox-v18-opening-diagnosis-resume-v2` | В 20 диагностических боях v18 набрал 50% матчевых очков, v18 с перепланированием — 65%, короткий поиск — 70%. Выбор по уже известному исходу достигал 80% на базовом меню и 82,5% на расширенном. [Расклад по сторонам](evidence/v18-planning/diagnosis.json) |
| `rts-vox-v18-learned-reserve-holdout-v1` | На 20 других боях Rules набрал 50%, v18 — 55%, планировщик с обычным и с обученным выбором запаса — по 77,5%. Все исходы двух планировщиков совпали. На открытых картах оба набрали 50%. [Парное сравнение](evidence/v18-planning/reserve-comparison.json) |
| `rts-vox-v18-salvo-context-v1` | На 20 новых боях обе модели выбора запаса получили по 67,5% матчевых очков. Все исходы совпали. [Парное сравнение](evidence/v18-planning/salvo-context-comparison.json) |
| `rts-vox-v18-contact-teacher-v1` | После стартового отбора размечено 20 состояний контакта. Продолжение стартового плана принесло 67,5% очков, полный физический поиск на контакте — 70%. [Разметка по картам](evidence/v18-planning/contact-index.json) |
| `rts-vox-v18-contact-shortlist-v1` | На 20 новых боях все исходы сохранились при сокращении CPU-времени с 334,58 до 274,58 с. Оба планировщика получили 62,5% матчевых очков, Rules и v18 — по 50%. [Расклад по картам](evidence/v18-planning/search-budget-summary.json) |
| `rts-vox-v18-reduced-search-v1` | Сокращение стартового поиска дало экономию CPU с 2167,72 до 1345,56 с. Матчевые очки упали с 65% до 50%, три победы сменились поражениями. [Расклад по картам](evidence/v18-planning/search-budget-summary.json) |

Экспериментальный отбор на контакте использует три приоритета и расширяет поиск при оценке продолжения до −120 включительно. В офлайн-проверке на 20 состояниях он сохранил все исходы и пропустил 34 из 151 прогнозов. Веса передаются в стенд явно через `--contact-priority … 3 -120 --contact-priority-context`. [Зафиксированные веса](close-opening/v18-contact-late-scout.txt)

Победа приносит одно очко, ничья — половину. Проценты отражают очки, а не число побед. Устойчивый выигрыш во всех семействах ещё не подтверждён. Отдельная закрытая приёмка оставалась запечатанной. В прогретом замере небольшого пакетного обучения ранжирования CUDA дала 18,59 мс против 23,68 мс на CPU. Это время обучения, полный бой считается на CPU. [Замеры обучения](evidence/ranked-retry/opening-adaptive-retry-fitting-v1.json)

## Решение по интеграции

- **Принят `Salvo Hybrid v18` как штатный runtime default по ADR-912 (заменяет ADR-911):** устранены физические дефекты прежнего `stock Hybrid` (заниженная высота 3D LOS у высоких шагоходов `Strider`/`Commander`/`Spider` → `terrain_los_endpoints` от реального дула к центру корпуса, пропуск пересечения стоячих куполов щита по траектории `ADR-040` → `shot_crosses_standing_shield` + `artillery_standoff_waypoint`, рассогласование полос в вязком ближнем бою → `decide_anchored_contact_hybrid` поверх якоря `Rules`, плюс общий `UnitTacticalMeta` на обе стороны и `dot4_i8_slice`). В `146` симметричных боях против `Rules` `Hybrid v18` набрал **58,90% очков** (`79W/14D/53L`, `+89,67` utility): на том же контрольном `20262001` (`20` боёв) — **55,0%** при `>= 50%` в каждом из пяти семейств (против `27,5%` у прежнего `stock Hybrid`), `20262002` approach (`20`) — **62,5%**, авторские сцены лаборатории (`14`) — **67,86%**, а на `88` полностью новых отложенных боях (`20262101` close `40` → **53,75%**, `20262102` approach `40` → **63,75%** при `>= 50%` во всех семействах, `20262103` siege `8` → **50,0%**) — суммарно **57,95% очков** (`48W/6D/34L`). [Итоговый пакет доказательств и замеры CPU/GPU](evidence/salvo-hybrid-v18/summary.json). Прежний промежуточный обзор до починки сохранён в [stock-default-review](evidence/stock-default-review/summary.json). Walking Hybrid не меняется.
- Статический резерв планов сохранён как офлайн-эксперимент: качество выше Rules, но статистическая устойчивость не доказана, а CPU набор вырос примерно с 85 до 1172 секунд. В живой игровой тик он не переносится.
- Адаптивный резерв не выбран: исходы совпали со статическим, а CPU вырос ещё на 24,7%. Terrain routes тоже не даёт основания для promotion: +5 п.п., p после поправки 1,0 и большой расход CPU.
- Self-play оставлен исследованием для approach: там +30 п.п. и скорректированное p≈0,0001, но close хуже Rules. Архив содержит 120 тренировочных строк, а 40 проверочных исходов доступны только в агрегатах Loop Lab с `consistency=unchecked`; перед новым решением нужен повтор с сырыми проверочными CSV.
- Ранжированный retry оставлен опциональной оптимизацией стенда. Он сократил проверки в примере, но четырёх свежих контрольных боёв недостаточно для общего вывода о качестве.

## Ручной повтор

Из корня репозитория в PowerShell. Команда с последним параметром проверяет запасной план по рейтингу модели. Чтобы сравнить с обычным выбором запаса, выполните её без последнего параметра и укажите другие имена выходных файлов.

```powershell
scripts/cargo-local.ps1 build --jobs 1 --profile sim-test -p sim-core --bin train_battle_ai_ml
$weights = "experiments/battle-ai-20261202"
$env:RTS_ML_THREADS = "1"
New-Item -ItemType Directory -Force out/battle-ai-replay | Out-Null
& target/sim-test/train_battle_ai_ml.exe --benchmark-plan-search "$weights/meta-packs/targets.ron" short out/battle-ai-replay/matches.csv 20261700 1 120 close `
    --family open --mixed-armies --phase-report out/battle-ai-replay/phases.tsv `
    --opening-prefilter "$weights/close-opening/order-release-initial-reactive-v3.txt" 4 `
    --opening-pruned-retry --opening-pruned-retry-early --opening-pressure-lock --opening-salvo-screen `
    --settle-blocked 120 --settle-on-abstention --settle-fired 120 --settle-contact-compare `
    --replan 100 --replan-close-fire --contact-joint --compare-opening 160 --replan-finish 620 `
    --opening-brief --opening-pairs --opening-order-release `
    --opening-terminal-retry "$weights/close-opening/opening-response-initial-v1.txt" 2 `
    --opening-terminal-settle 240 --opening-terminal-response --opening-terminal-adaptive `
    --opening-terminal-stop-on-gain --opening-retry --opening-retry-ranked
```

Для самоигры используйте `scripts/train_battle_meta_rl.py` с паками `targets.ron`, `movement.ron` и `standoff.ron` из `meta-packs` именно в этом порядке. Внешний прогон использовал сид 20261331, три раунда, два варианта размещения и параметр исследования 250 из 1000.

## Архив LoopLab

Оценка шла через внешний Harness API на `autornd master` (`c18b38ccf412156d71ed15df497bc293434dfb9f`). Оригинальные сценарии оценки в [scoring](scoring/) фиксируют порядок экспериментов, параметры и SHA-256 исходных бинарников и весов. Для исторического повтора им нужны те же бинарники из локального архива LoopLab и отдельная рабочая папка для каждого режима `rules`, `control`, `candidate`. Сборка из текущего `main` поддерживает ручной повтор выше. Режимы и форматы описаны в [руководстве стенда](../../docs/18-ml-training-lab.md).

На момент архивации `rts-vox-opening-alternate-screen-v1` и `rts-vox-opening-ranked-retry-v1` ещё считались. Их настройки и веса сохранены вместе с завершёнными сериями.
