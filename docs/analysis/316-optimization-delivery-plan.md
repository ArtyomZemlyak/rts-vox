# Единый план производительности движка

16.11: [625 — масштабная приёмка после функциональных исправлений](625-scale-performance-acceptance-plan-20261116.md).
План128/1000/5000 × workers1/2/4/8, release/headless и native1080p/4K,
общий tick-window, реальные edits/debris/orders/fire, debt и completed orders.
Это протокол будущей приёмки; не новый performance-pass, не запуск в фоне и
не изменение порядка существующей очереди. Результат609 на64–73 объектах не
засчитывается как достижение5000; предел real-time будет указан по факту.


13.11: [580 — полное ревью пакета Kimi и быстрый цикл проверок](580-kimi-review-and-fast-testing-20261113.md).
Внедряются sim-test, inventory/zero-test guards, headless motion-lab и анализ
записанной походки без повторного запуска. Это ускорение разработки, не новый
замер FPS. Общие SupportValidity/переходы/5000 остаются следующими этапами.

Проба513 [parallel Batches scan](513-parallel-batches-scan.md) отклонена:
pooled FPS+0,24% при разных знаках пар, `fragments`+2,38%, p99 кадра+1,11%.
Serial/parallel oracle и lifecycle прошли, но ordered copy/сборка results не окупились.
Parallel code и test полностью откачены; ADR-842 восстановлен.

Срез512 / ADR-842 [fused motion routes+ground](512-fused-motion-routes-ground.md):
две1600-пары дали mean−1,48%, позднее окно−1,70%, motion−3,23%; все35 CSV-полей
и hashes совпали, replay1/4/8 прошёл. Две native пары дали +3,37% pooled FPS,
`simulation_core`−1,47%, но p99 кадра+0,87% в обеих парах. Один pool barrier удалён;
per-actor routes→ground и ordered commit прежние.

Срез511 / ADR-841 [overlap terrain publication и occupancy preparation](511-overlap-terrain-occupancy.md):
две native пары дали +1,12% pooled FPS, occupancy−63,53%, terrain/publication−8,66%;
p99 +0,23% при разных знаках пар, улучшение хвоста не заявляется. Split-vs-sequential
oracle и lifecycle прошли, state hash на1150 тиках совпал. Устранён независимый
render-барьер; полный owned SIM publication и retained-history остаются открытыми.

Проба510 [compact Settled selection](510-compact-settled-selection.md) отклонена:
общий variant mean+0,68%, support-only mean+0,28%, rubble+3,12%. Shape union
`selected || asks` исправлен, все36 полей совпали, но полного выигрыша нет.
Исходный Option-builder восстановлен.

Проба509 [gas display occupancy](509-gas-occupancy-skipping.md) отклонена:
FPS−0,23%, p99 кадра+0,14%, `fragments`+0,84%; обе пары по FPS отрицательные.
Clear/build occupancy и DDA-проверки не окупились. ADR-840 восстановлен.

Срез508 [суммарный baseline→838](508-cumulative-838-measurement.md): mean−27,14%,
позднее окно−31,06%, debris−47,86%, rubble−24,68%, motion−2,01%; все36 полей
совпали. Скорость тика ×1,372, позднего ×1,451. Это новая matched оценка вместо499,
не суммарный native FPS-замер; ADR-839/840/841/842 измеряются отдельно.

Проба507 [HashSet для dirty-tile reconciliation](507-hash-dirty-set.md) отклонена:
FPS−1,34%, `fragments`+2,42%, `simulation_core`+1,39%, realtime ratio−0,43%.
`BTreeSet` и ADR-840 восстановлены.

Срез506 / ADR-840 [dirty-tile reconciliation](506-dirty-tile-batches.md): две native
пары дали +3,87% FPS, p99 кадра−3,95%, `fragments`−1,64%, realtime ratio+3,15%.
Lifecycle пройден после явного full rebuild при `!enabled` и пустом scratch.
Unaffected tiles не пересобираются; scene generation и source order прежние.

Проба505 [source-stable batch members](505-source-stable-batch-members.md) отклонена:
FPS−0,11%, `fragments`+3,32%, `simulation_core`+1,26%; знаки пар разошлись,
стабильного выигрыша нет. ADR-839 восстановлен.

Срез504 / ADR-839 [in-place reconciliation render batches](504-in-place-render-batches.md).
Lifecycle-тест прошёл; две native пары дали +0,56% FPS и p99 кадра−0,60%,
`simulation_core`−0,16%. `fragments` p50 не изменился. `groups` больше не
пересоздаётся целиком при каждом изменении; source order и progressive publication прежние.

Срез501 / ADR-838 [x86-64-v3](501-x86-64-v3.md): две ordinary1600-пары дали
mean−0,37%, позднее окно−0,90%, debris−2,16%; все36 полей и replay1/4/8 совпали.
Две native пары дали +2,85% FPS, p99 кадра−3,03%, `fragments`−6,45%,
`simulation_core`−1,57%, realtime ratio+1,52%. `.cargo/config.toml` задаёт v3
только для Windows MSVC в пределах ADR-093; `native` и AVX-512 не используются.

Проба500 [слияние rubble classify и Settled boxes/ranges](500-fused-rubble-classify.md)
отклонена: mean+0,41%, позднее окно+0,51%, debris+1,37%, несмотря на rubble−1,81%.
Все36 полей совпали; исходный builder восстановлен. Локальное улучшение одной фазы
не принимается при регрессии полного тика.

Срез499 [суммарный baseline→837](499-cumulative-837-measurement.md): две строгие
1600-пары дали mean−26,71%, позднее окно−30,76%, debris−47,21%, rubble−23,78%,
motion−2,32%; все36 полей совпали. Относительная скорость тика ×1,365, позднего ×1,444.
Same-physics8 контроль: mean−13,45%, позднее окно−16,91%. Это новая matched оценка
вместо485, не пересчёт процентов разных серий и не суммарный native FPS-замер.

Срез498 / ADR-837 [tracked sortedness в join memo](498-tracked-sorted-memo.md): две
ordinary1600-пары дали mean−2,11%, позднее окно−2,70%, debris−3,73%,
rubble−3,11%; все36 полей и replay1/4/8 совпали. Две native пары дали +0,35% FPS,
p99 кадра−1,01%, `simulation_core`−0,38%, realtime ratio+0,21%. Два повторных O(N)
windows-all прохода заменены tracked flags; diff/fallback прежние.

Проба497 [Settled cells с вертикальными масками](497-vertical-mask-settled-cells.md)
отклонена: две ordinary1600-пары дали mean+0,77%, позднее окно+0,91%,
debris+1,71%, rubble+2,84%; все36 полей совпали. Экономия nodes не окупила
фильтрацию при контактах. Исходные per-Y linked nodes восстановлены.
[Профиль496](496-rubble-3000-profile.md) подтвердил6,022мс второго Settled в
rubble; следующий срез не должен повторять sorting/vertical mask/persistent indexes.

Проба495 [sorted contiguous Settled cells](495-sorted-settled-cells.md) отклонена:
две ordinary1600-пары дали mean+6,24%, позднее окно+7,26%, debris+16,65%,
rubble+5,00%; все36 полей совпали. Сортировка entries дороже сэкономленных hash
entries. Исходный linked builder восстановлен; ADR и native-замер не нужны.
Свежий [профиль494](494-current-3000-profile.md) остаётся основой следующего среза.

Проба493 [PGO по полному ИИ-бою](493-pgo.md) отклонена: две ordinary1600-пары дали
mean−1,61%, позднее окно−1,28%, motion−4,51%, route−5,36%, все36 полей и replay1/4/8
совпали; однако две native пары дали FPS−0,64%, p99 кадра+0,61%,
`simulation_core`+1,25% и realtime ratio−0,39%. Headless-выигрыш не переносится в
игру. Новый ADR и обязательный `.profdata` не вводятся; ADR-836 fat LTO сохранён.
Следующий срез снова выбирается по retained-history профилю, не по build flags.

Срез492 / ADR-836: [fat LTO](492-fat-lto.md). Две ordinary1600-пары дали mean−0,63%,
позднее окно−1,08%, debris−1,84%; все36 полей и replay1/4/8 совпали. Две native
пары дали +1,59% FPS, p99 кадра−1,01%, `fragments` p50−6,14% и
`simulation_core` p50−0,93%; все capture валидны,20Гц не достигнуто. Это изменение
release profile без изменения исходной логики и не решение retained-history lifecycle.

Срез490 / ADR-835: [overlap fragment publication и slot alignment](490-overlap-fragment-publication.md).
Две native пары дали +6,1% FPS, около−13% `fragments` p50 и−5,4% p99 кадра;
lifecycle-тест прошёл. Это устранение render-барьера, а не изменение SIM lifecycle.

Срез486 / ADR-834: [переиспользование merge shard buffers](486-reused-merge-shards.md).
Две ordinary1600-пары дали mean−0,22%, позднее окно−0,43%; все36 полей и replay1/4/8
совпали. Изменено только время жизни существующих vectors, а не join membership.

Срез485 [суммарный baseline→832](485-cumulative-832-measurement.md): две строгие
1600-пары дали mean−26,31%, позднее окно−29,75%, debris−46,54%, rubble−22,17%;
все36 полей совпали. Относительная скорость тика ×1,357, позднего ×1,423. Это новая
matched оценка вместо479, не пересчёт процентов разных серий и не native FPS-замер.

Срез484 / ADR-833: [восемь render compute workers](484-default-compute-workers.md).
Две native пары дали +2,84% FPS и около−11% `simulation_core` p50; все capture
валидны, 20 Гц не достигнуто. Изменён только compute pool, глобальный Rayon4 и SIM
сохранены.

Срез483 / ADR-832: [hash-таблица changed keys](483-hash-changed-keys.md).
Две ordinary1600-пары дали mean−0,87%, позднее окно−1,41%, debris−3,14%; merge keys
примерно−14%. Все36 полей и replay1/4/8 совпали. Изменён только membership-контейнер,
а не join lifecycle.

Срез482 / ADR-831: [overlap merge keys и wake wreck prune](482-merge-prune-overlap.md).
Две ordinary1600-пары дали mean−0,59%, позднее окно−0,65%, при смешанных парах и
debris+0,34%. Все36 полей и replay1/4/8 совпали. Это небольшое устранение ожидания,
а не изменение join membership или решение retained-history lifecycle.

Срез479 [суммарный baseline→830](479-cumulative-830-measurement.md): две строгие
1600-пары дали mean−23,70%, позднее окно−27,24%, debris−43,49%, rubble−18,24%;
все36 полей совпали. Относительная скорость тика ×1,311, позднего ×1,374. Это новая
matched оценка вместо475, не пересчёт процентов разных серий и не native FPS-замер.

Срез478 / ADR-830: [overlap Settled shapes и cell construction](478-overlap-shapes-cells.md).
Две ordinary1600-пары дали mean−4,01%, позднее окно−5,05%, debris−9,63%; SettledCells
примерно−39%. Все36 полей и replay1/4/8 совпали. Это устранение барьера независимых
стадий без новых buffers, а не решение retained-history lifecycle.

Срез475 [суммарный baseline→829](475-cumulative-829-measurement.md): две строгие
1600-пары дали mean−23,50%, позднее окно−26,15%, debris−41,10%, rubble−19,70%;
все36 полей совпали. Относительная скорость тика ×1,307, позднего ×1,354. Это новая
matched оценка вместо470, не пересчёт процентов разных серий и не native FPS-замер.

Срез474 / ADR-829: [восемь physics workers по умолчанию](474-default-physics-workers.md).
World headless mean−14,94%, позднее окно−16,74%, debris−26,38%; Canister−14,77%;
native +5,76% FPS и−6,85% p99. Все36 полей и replay совпали. 20 Гц не достигнуто;
retained-history работа и owned publication остаются открытыми.

Срез470 [суммарный baseline→828](470-cumulative-828-measurement.md): две строгие
1600-пары дали mean−9,81%, позднее окно−12,15%, debris−20,69%; все36 полей совпали.
Это новая matched оценка вместо454, не native FPS-замер и не сложение процентов разных
серий. Следующий глобальный вопрос остаётся P0-B exact compact cold piles.

Срез467 / ADR-828: [параллельная очистка Settled stripes](467-parallel-settled-clear.md).
Две ordinary1600-пары дали mean−0,76%, позднее окно−0,64%, debris−0,92%; все36 полей
и replay1/4/8 совпали. Это завершённый срез OPT316-04a без нового persistent state;
основная retained-history работа и полная FPS-приёмка остаются открытыми.

Срез457 [native после ADR-827](457-native-827-measurement.md): 26,50 FPS,
p99 110,856 мс,1% low8,30,987 тиков,debt19,realtime ratio0,8202. Это новое
фактическое состояние, не matched FPS A/B;20Гц не достигнуто. Следующий этап —
owned SIM publication/owner, без подмены retained-history оптимизации SIM.

Срез454 [суммарный baseline→827](454-cumulative-827-measurement.md): две строгие
1600-пары дали mean−10,82%, позднее окно−14,17%, debris−21,53%, motion−0,90%,
rubble−2,31%; все35 полей и hash совпали. Это заменяет прежнюю cumulative оценку,
но не является новым native FPS-замером. Следующий глобальный вопрос — P0-B exact
compact cold piles после rejected persistent indexes.

Срез453 / ADR-827: [переиспользование subcell offsets](453-reused-subcell-offsets.md).
Один derived массив на `Explosion` вместо нового Vec на каждый read/contact/ground-only
вызов. Ordinary ABBA: mean−0,79%, позднее окно−0,76%, все35 полей и replay1/4/8
совпали. Nuclear: все181 hash совпали, `read_ground`−50,41%. Это завершённый точный
срез OPT316-02b, а не закрытие capture/paid claims или общей FPS-приёмки.

Срез448 [Resting World stable-ID foundation](448-resting-world-foundation.md):
dense id→record/slot, persistent membership, exact want gate, full/incremental
oracle совпали. Это не микрокэш и ещё не runtime speedup. Следом ordered mutation
journal и замена полного Settled с ABBA/replay/drain.

Проба447 [inline changed в batches](447-inline-batch-change-detection-rejected.md)
отклонена: две native пары FPS−1,87%, fragments+5,85%, p99+1,55%. Lifecycle и
контекст валидны, realtime20Гц нет. `batches.rs` возвращён без diff; встроенное
Vec comparison эффективнее changed-логики.

Срез446 / ADR-826: [pool snapshot в keep_on_map](446-fused-fragment-pool-snapshot.md).
Повторный полный проход удалён. Две1600-пары: mean−0,27%, позднее окно−0,84%,
debris−0,84%. Все36 полей и replay1/4/8 совпали. Retained history остаётся P0-A.

Проба445 [identity radius `SettledShape`](445-settled-shape-identity-rejected.md)
отклонена: mean+0,99%, позднее окно+1,48%, cells+8,40%. Все36 полей и shape
тесты совпали; исходная формула восстановлена.

Проба443 [run-length material summaries](443-material-run-summaries-rejected.md)
отклонена: nuclear max−5,73%, read_ground−7,00%, pack−83,72%, но две обычные
серии mean+0,77%, позднее окно+0,94%, debris+1,61%. Все543 nuclear хеша и36
полей ordinary совпали; runtime полностью возвращён к baseline.

Срез444 [суммарный замер ADR-819→825](444-cumulative-825-measurement.md):
две строгие1600-пары mean−7,53%, позднее окно−11,62%, debris−17,53%; все36
полей совпали. Текущий native60:29,81FPS,p99 104,386мс,1% low8,96,1026 тиков,
долг19. Исторический427 даёт ориентир+15,95% FPS, не matched A/B. Реального
20Гц нет; прежняя оценка18–21% заменена строгими значениями.

Проба442 [parallel join current](442-parallel-join-current-rejected.md) отклонена:
mean+3,45%, позднее окно+3,79%, merge_keys+51,91%. Все36 полей совпали; runtime
возвращён к ADR-825. Indexed collect/Rayon дороже линейного прохода.

Проба441 [слияние selected/cell partition](441-fused-settled-selection-rejected.md)
отклонена: mean+3,17%, позднее окно+4,54%, candidates+cells+26,40%. Порядок
cell lists,36 полей и restore совпали; runtime возвращён к ADR-825. Не увеличивать
requests ради удаления selected; учитывать сумму phases.

Проба440 [dirty join membership](440-dirty-join-membership-rejected.md) отклонена:
mean+17,80%, позднее окно+19,11%, merge_keys+290,3%. Все36 полей совпали;
runtime возвращён к ADR-825. Binary updates и ordered dirty set дороже линейного
current. Следующий Settled — слияние candidates/shape/cell partition без selected.

Проба439 [streaming sorted diff](439-streaming-join-diff-rejected.md) отклонена:
две пары дали mean−0,72%, позднее окно−0,44%, но merge_keys+1,54%; вторая пара
почти устранила общий эффект. Все36 полей совпали, runtime возвращён к ADR-825.
Следующий кандидат — dirty membership/current, не перестановка полных проходов.

Проба438 [persistent boxes `Settled`](438-persistent-settled-boxes-rejected.md)
отклонена: mean+1,56%, позднее окно+2,94%, settled_boxes+14,70%. Все36 полей
и lab restore совпали после запрета reuse во внешнем rubble-path. Runtime не
переносился. Нужен dirty journal/устранение полных проходов, не signature-cache.

Срез437 / ADR-825: [merge-aware memo](437-merge-aware-join-memo.md).
Memo остаётся действительным после transfers: donors/heads инвалидируют свои keys
на следующем тике. Две пары1600: mean−7,67%, позднее окно−9,60%, debris−16,99%,
grouped inputs−93,42%. Все36 полей и replay1/4/8 совпали. Полный current, Settled,
wake и rubble остаются; следующий шаг — persistent exact `Settled`/current.

Стратегия436 [Active World + Resting World](436-global-resting-world.md):
глобальная цель — CPU plateau без смены геймплея. Логический обломок не должен
быть вечно обслуживаемым телом: cold pages, stable-ID/order, persistent indexes,
due schedule и единый ordered mutation journal для Settled/join/wake/rubble/
publication. Внедрение поэтапное с oracle, не большой rewrite. Sparse/compound
piles — отдельный ADR только для оставшегося роста памяти/числа объектов.

Диагностика435 [фактической работы retained state](435-retained-work-counters.md):
в позднем бою selected `Settled`≈94% истории, cell links424317/тик. Join memo
недействительно1576/1600 тиков из-за transfers; grouped136036 из current136382
при39,55 transfers. Первый узкий эксперимент — merge-aware memo с точной
инвалидацией donor/head keys, затем persistent полный `Settled` с exact `want`
gate. Обычный transfer не должен означать полный rebuild. Все36 полей совпали.

Исследование434 [retained debris и внешние архитектуры](434-retained-state-research.md)
уточняет P0-A: persistent exact `Settled` с `want` gate на каждую ячейку,
stable-ID membership, dirty fallback и active/cold layout. Затем persistent join
membership вместо полного `current`, dependency wake/rubble и только потом
compound piles отдельным ADR. Box2D/Jolt/PhysX подтверждают направление; culling
NVIDIA Blast и потеря точности неприменимы. Первый шаг — counters и узкий A1.

Проба433 [sorted Vec changed-ключей](433-sorted-changed-vec-rejected.md)
отклонена: mean+1,66%, debris+2,02%, merge keys позднего окна+1,70%. Все36
полей совпали; runtime не переносился. Дерево заменено только в изолированном
прототипе; устойчивого ускорения полного тика нет.

Проба432 [переиспользования `selected`](432-selected-buffer-rejected.md)
отклонена: candidates−8%, но mean+0,17%, debris+0,82%. Все36 полей совпали;
runtime не переносился. Локального ускорения недостаточно для принятия.

Срез431 / ADR-824: [moving-only запросы корпусов](431-moving-hull-queries.md).
Wake проверяет push только среди корпусов с ненулевой скоростью, BVH-узлы
получают moving flag. Две пары дают mean−1,31%, позднее окно−1,27%; все36
полей и replay совпали. Отдельный стабильный процент wake не заявляется.

Срез430 / ADR-823: [merge join по ID](430-sorted-changed-keys.md).
`Memo::changed` больше не строит большую hash-таблицу для сортированных ID.
Две пары: merge_keys−3,7/−3,0%, mean−0,27%; все36 полей, холодный oracle и
replay совпали. Несортированный hash fallback прежний. P0-A продолжается.

Проба429 [кэширования шкалы `Geometry`](429-geometry-scale-cache-rejected.md)
отклонена: merge_groups+5,1%, поздний тик+6,52% при совпадающих36 полях.
Origin-кэш заранее удалён из-за изменяемой позиции; runtime не переносился.

Проба428 [фильтра singleton changed-куч](428-singleton-join-filter-rejected.md)
отклонена: merge_keys+8,8%, поздний тик+2,79% при совпадающих36 полях.
Runtime не переносился. Подсчёт всех ключей дороже пропускаемой работы.

Срез426 / ADR-822: [точная ёмкость `others`](426-motion-others-capacity.md).
Две пары1600: mean35,173→34,943мс (−0,65%), motion−0,68%, позднее окно−0,67%.
Все36 полей и replay совпали. Это завершённая P2-оптимизация, не смена P0-A.

Актуализация: [сквозной аудит427](427-engine-performance-review.md). Свежий
headless mean91,271мс, последнее окно161,110мс;945938 фрагментов. Native60:
25,71FPS,p99кадра115,677мс,968 тиков за60с. Главный приоритет — retained
history и его потребители: dirty/active Settled/wake/merge/rubble, затем агрегация
осевших обломков отдельным ADR. Пики волн, owned SIM owner, gas и масштабная
навигация остаются самостоятельными направлениями. Полный drain1610/1800 не
считается завершённым; свежих GPU passes нет.

Проба425 [битовой маски `support_due`](425-settled-due-mask-rejected.md) отклонена:
после исправления mapping все36 полей совпали, но mean+9,24%, Settled+4,99%.
Runtime не переносился; повторный support_due дешевле маски и её объединения.

Проба424 [incremental `Settled`](424-incremental-settled-rejected.md) отклонена:
полный y-superset изменил контакты hull-wake вне исходного want, найдено31560
расхождений; mean+38%. Runtime не переносился. Следующий индекс обязан сохранять
точную want.column-семантику.

Проба423 [BVH для `Settled::carries`](423-hull-carries-index-rejected.md)
отклонена: candidates+19,1%, поздний тик+1,44% при62 корпусах. Scalar-oracle
и все36 игровых полей совпали; runtime не переносился. Persistent membership
Settled остаётся основным кандидатом04a.

Срез422 / ADR-821: [слияние только изменившихся куч](422-changed-join-groups.md).
Стабильные ID, ключи и геометрия инвалидируют только затронутые кучи; полный
fallback и следующий тик после переноса прежние. Три пары1501–1600 дали
−4,88/−0,37/−3,38%; все36 полей, холодный oracle и replay совпали. Полные обходы
Settled/wake и сборка current остаются в05a.

Проба421 [active-list для `debris_translate`](421-active-translate-rejected.md)
отклонена: пачки256 дали mean+6,32% при локальном выигрыше `translate`,
пачки4096 — поздний тик+4,50%. Все36 игровых полей совпали; runtime в рабочее
дерево не переносился. Более крупные полные обходы05a остаются открытыми.

Срез420 / ADR-820: [общая шкала слияния обломков](420-join-scale.md).
`Geometry::join` больше не выполняет три одинаковых fixed-point деления шкалы.
В двух1600-парах `merge_groups` дешевле в обеих, поздний тик53,727→52,221мс
(−2,80%); полный mean+0,14%, то есть на уровне шума. Все36 полей, replay и
тесты геометрии сохранены. Memo-вариант411 отклонён; active/dirty обходы открыты.

Срез410 / ADR-819: [компактная запись приземлений](410-compact-landed-wrecks.md).
`debris_translate` собирает только фактические приземления вместо `Vec<Option<Wreck>>`
на всю историю. В годной 1600-паре mean38,610→35,424мс, позднее окно
57,161→51,530мс, целевая фаза−35,16%; первая3000-пара дала mean−1,38%.
Все36 игровых полей каждого тика, replay и хеши1/4/8 сохранены. Повторные серии
содержали внешние паузы; стабильный общий FPS не заявляется. Active/dirty IDs,
persistent membership и остальные полные обходы05a/04a остаются открытыми.

Срез399 / ADR-814: [широкая кубическая ядерная воронка](399-wide-cubic-nuclear-crater.md).
Ширина14→83,1м при глубине центра6,5м; новые уступы задаются данными,
сохраняются с зарядом и читаются занятыми рядами над полом. Размер куба,
воздушный радиус и квоты прежние. В одной CPU-паре mean4,106→5,334мс,
max38,306→30,153мс; полное окончание основной волны5,9→10,5с при
12-кратном снятом грунте. Это разные объёмы, не matched-work speedup.
Все800 состояний physics1/4 совпали, активное сохранение восстановлено,
обычный golden600 b4e5b85ea89590c1 сохраняется. Предельная пауза рендера
и обычный игровой FPS этим CPU-замером не доказаны.

Срез398 / ADR-813: [ранняя выдача маршрута и повороты в лесу](398-progressive-unit-navigation.md).
Стоящий корпус принимает проверенное начало, пока поиск продолжается;
локальный fallback ограничен горизонтом. На ровном твёрдом полу
сносимые деревья больше не заставляют отключать плавный поворот.
Скорости, сетки и общие квоты прежние. В700-тиковом бою задержка X/Z:
p5014→8, p95151→97, max501→231 тиков; один ожидающий в конце вместо6.
Бои по поведению различаются, это не парный CPU/FPS speedup. Редкие
долгие паузы остаются. Physics1/4/8 и nav1/8 согласованы, снимок
посреди боя восстановлен; новый golden600 `b4e5b85ea89590c1`.

Срез397 / ADR-812: [арифметика дальнего поиска](397-coarse-lattice-arithmetic.md).
Без новых кешей/квот: соседний индекс вычисляется на решётке, мировая
точка переиспользуется в эвристике, двоичный делитель заменён сдвигом.
Стенд строгих коридоров −9,65%; две пары1600 тиков дают motion_coarse
−3,38% и root−1,06%, без устранения тяжёлого хвоста. Все36 игровых
счётчиков каждого тика и конечный hash прежние. FPS этим не доказан.

Срез396 / ADR-811: [ограниченный вывод статуса и потолок200 FPS](396-nonblocking-status-and-frame-cap.md).
Рабочий поток больше не пишет периодический статус в stdout. Потолок
кадров отделён от SIM clock и критерия приёмки. Сравнение с прежними
uncapped captures запрещено; весь рост FPS или устранение SIM/GPU-пиков
этим изменением не заявляются. Тяжёлая серия395 прервана и не возобновляется.
Уточнение пользователя: главная помеха — фокус окна. Runner по умолчанию
использует Background без активации/нативного maximize; кадровые цифры
такого режима диагностические. Smoke5с подтвердил100 трассированных тиков,
focused=false, неизменный контекст и реальный темп. Ordinary30с в396:
80,3 FPS mean,12,8 min,20,8 low1%; без A/B и без заявления ускорения.

Повторный аудит **24.10.2026**, серия349–388:
[проверка истории389](389-optimization-history-audit.md). Ближайший порядок
работ:09 (отказы/жизненные циклы/секунды20Гц) →02b (пики волн) и08a
(публикация) →04a/05a по длинному профилю. Таблицы ниже сохраняют
исторические статусы среза348; они не означают, что новые349–388 отсутствуют.
Повторный список новых опытов не вести отдельно от этого плана.

Срез390 / ADR-806 закрывает render-падение при выпуске нового юнита
и сокращает повторную работу публикации terrain (08a/05b):
[проверки и измерения](390-terrain-publication.md). Остальные отказы389
и главный синхронный пик SIM остаются в ближайшей очереди.

Срез391 / ADR-807 сокращает повторные обходы деревьев грунтовых заявок
и пересчитывает резерв подтверждённых групп один раз на пакет (02b):
[проверки и измерения](391-grouped-ground-confirmation.md). Квоты,
геометрия, размер куба и20Гц сохраняются; every-tick gate остаётся открытым.

Срез392 / ADR-808 сокращает повторное определение владельца кубиков
корпуса в карте контактов волны (02b), сохраняя точные координаты и порядок:
[проверки и измерения](392-wave-cell-ownership.md). Чтение материалов,
capture и every-tick gate остаются в ближайшей очереди.

Срез393 / ADR-809 специализирует чтение упакованных рядов по ширине
палитры и сокращает точную геометрию принадлежности дороге при
подготовке процедурных материалов (02b):
[проверки и измерения](393-packed-material-reads.md). Локальные ускорения
не закрывают every-tick gate или отказы389.

Срез394 / ADR-810 улучшает инструменты наблюдения: офлайн таймлайн
тяжёлых кадров, JSONL журнала и независимое от порядка сравнение входов:
[проверки и команды](394-offline-tracing-and-logs.md). Игровой код и FPS
не меняются; диагностический режим сохраняет прежние eligibility gates.

Актуализация: **20.10.2026**, база `main 45ca70b`, срез348. Это **единственная рабочая
очередь оптимизации**. Номера OPT316 сохранены. Здесь находятся статусы,
зависимости и приёмка; измерения и архитектурное обоснование —
[сводный аудит321](321-engine-performance-review.md).
Исторические планы не обновляются копиями новых результатов.

## Цель и границы

Бюджеты определяет [канон10](../10-budgets.md): headless бой — ≤33 мс
**каждый** тик; 20 Гц (50 мс, ADR-792) без списания времени; 165 FPS/≤6,06 мс каждый кадр
в заданной матрице полигона. Большой World проверяется отдельно.
120 FPS/p99≤8,33 мс — промежуточная диагностика, не новый норматив.
На текущем срезе эти цели полностью **не достигнуты**.

- Общий движок обслуживает все сценарии. Сценарий задаёт расстановку, ИИ,
  задачи и команды; не выключает физику специальной веткой.
- Сохраняются сила и радиус оружия, геометрическое укрытие, броня, материя,
  same-tick collision/navigation, причинный порядок и частота SIM.
- Точная оптимизация сохраняет logical quotas, сроки, состояние и replay.
  Смена физической модели/расписания — отдельное решение с последствиями.
  Новые направления ниже пока не принятые ADR.
- Дешёвый тик с растущей очередью, запоздавшей воронкой или потерянным
  приказом не считается успехом. Скорость расчёта, обслуживания работы
  и появления её результата на экране проверяются раздельно.

## Текущее состояние и очередь

Базовый аудит321:6000 шагов, mean18,088, p9944,849, max106,125 мс.
Поздний mean20,755 мс: rubble7,143, debris5,364, motion4,720 мс;
три **непересекающиеся** фазы составляют83,0%. Это основание порядка ниже,
не прогноз ускорения. SIM всё ещё синхронно вызывается из Main Update.
Проверенный срез322 сокращает late columns примерно на30%, late rubble
на13–14%, весь mean SIM на4,5–5% в двух парных6000-контролях. Межтиковый
индекс ещё не реализован; max шага остаётся около106 мс.

Срез323 распределяет независимые запросы поддержки по существующему пулу:
late supports примерно на71% дешевле, весь mean SIM на2,6–3,1% в повторных
диагностических контролях. Ordinary пара подтверждает mean−2,5%, P99
43,492→43,037 мс; в подробном профиле P99, напротив, выше. Every-tick gate
не пройден. Late rubble теперь5,34–5,46, debris5,22–5,32, motion4,70–4,73 мс:
два первых расхода сопоставимы. Полная таблица и пределы — [323](323-rubble-support-queries.md).
Ordinary native240 среза323:3840×1949,39,7 FPS,p9956,54 мс,
6926 тиков,ratio0,96159; per-run evidence valid, FPS acceptance false.
Это одиночный after, не квалифицированный FPS A/B.

| ID | Приоритет / статус | Следующий проверяемый результат | Зависимость |
|---|---|---|---|
| OPT316-00 | P0, базовые часы готовы; пробелы открыты | Узкие счётчики причин/стоимости и сопоставление CPU/GPU кадров | Перед своим экспериментом |
| OPT316-01 | **Выполнен**,317 / ADR-743 | Равный rubble сохраняет coarse cache | Только регрессии |
| OPT316-02a | **Выполнен**,318 / ADR-744 | Ограничена лишняя подготовка coarse cells; общий peak gate открыт | Только регрессии |
| OPT316-02b | **Частично**,319/320/345/346/347/453 / ADR-745/746/762/763/764/827 | Columns, маски, панели, процедурные интервалы и reused offsets готовы; дальше exact capture/bulk claims | Профиль capture/claims/read |
| OPT316-03 | P0, **открыт**, drain321 выполнен | Полнота контактов, причины удержания slots, меньше повторов, устойчивый progress валки |00; не блокирует точный04a |
| OPT316-04, подготовка колонок | **Выполненный срез322**, ADR-747 | Компактные footprint spans и прямые максимумы строк; повторные клетки не материализуются | Прежние проверки опор и fallback |
| OPT316-04, чтение опор | **Выполненный срез323**, ADR-748 | Независимые supports на замороженном индексе; ordered join | Полный rebuild индекса сохранён |
| OPT316-04b, точные строки | **Выполненный срез327**, ADR-749 | Переиспользование maxima при полном равенстве свежих входов; supports по-прежнему свежие | Полный oracle и fallback |
| OPT316-04, сборка списков | **Выполненный срез334**, ADR-751 | Один head вместо head/tail; обратная вставка сохраняет source order и wide links | Полный rebuild сохранён; qualification ниже |
| OPT316-04, временные задания | **Срез памяти348**, ADR-765 |8 вместо28 байт/задание; CPU-ускорение не доказано | Полный rebuild сохранён;04a открыт |
| OPT316-04, чтение грунта | **Выполненный срез335**, ADR-752 | Общий точный bit-volume box query для rubble и debris | Контактные формы/границы прежние; qualification ниже |
| OPT316-04b, rectangle Index | **Выполненный срез336**, ADR-753 | Точное дерево только при первом rectangle read; равные временные карты не строят его | Полный rebuild columns/supports сохранён; qualification ниже |
| OPT316-04a | P0, **следующий основной SIM-кандидат** | Сохраняемые bounds/membership resting fragments |00, полная invalidation |
| OPT316-04b | P1, **частично**, остальное открыто | Опоры и rubble columns по изменившимся зависимостям |04a, full oracle |
| OPT316-05a, ключи слияния | **Выполненный срез332**, ADR-750 | Точный raw-shift для power-of-two pile_cell вместо runtime divisions | Полная прежняя физика/порядок |
| OPT316-05a | P1, **открыт** | Active/dirty IDs debris вместо обслуживания всей истории |04a либо отдельный доказанный индекс |
| OPT316-05b | P1, **открыт** | Активные позы, dirty geometry, стабильные render slots/meshes | Профиль producers |
| OPT316-06 | P1, **открыт** | Terrain query reuse, локальные соседи, latency группы | Motion baseline |
| OPT316-07 | P1, **открыт**, отдельная ось полного экрана | Gas skipping/композиция, освещение и terrain | GPU attribution, визуальный эталон |
| OPT316-08a | P1, **открыт**, контракт готовить сейчас | Полная owned публикация | Inventory readers, версии, цена экспорта |
| OPT316-08b | P1, **открыт** | Единственный SIM owner вне Main Update |08a, bounded lifecycle |
| OPT316-09 | P0 при приёмке каждой серии, **открыт** | Ordinary native, очередь, память, долгий бой, все сценарии | Каждый принятый срез |
| OPT316-10 | Следующий этап масштаба, **открыт** | Общий backend, экономика, реальные100/500/1000/5000 | Roadmap, оставшиеся механики |

Порядок: **00 по месту →04a + диагностика03 →04b/05a**; пики02b и
контракты08a независимы. Затем05b/06/07 по повторному профилю,08b после
готовности границы. «+» означает независимость задач, не одновременные
benchmark. Полный rewrite опор не начинается до узкого04a. Подтверждённая
потеря игровых контактов получает приоритет над gain.

Срез327 добавляет узкое точное переиспользование строк после полной свежей
классификации. В двух подробных контролях late columns дешевле16–17%,
rubble4–5%; root во второй паре без выигрыша. Итоговый ordinary6000:mean17,266→
17,062 мс, late rubble5,598→5,318; P99 root45,816→44,692 мс,
max105,860→108,409. Ещё пять сцен дают root−4–6% при равной работе.
Это локальное ускорение, не исправление пиков или выполнение30Гц/165FPS.
Persistent membership04a и остальные зависимости04b не реализованы.
Native240:3840×1949,38,5 FPS,p9957,881 мс,6871 шаг,ratio0,95397;
evidence valid,FPS acceptance false. Свежий reverse native baseline даёт38,6 FPS
и6866 шагов. Общие tick1..6000:core19,799→19,669 мс,13 игровых полей
совпали; прирост FPS и улучшение хвостов не доказаны. Это не matched FPS A/B.
Подробности и пределы — [327](327-exact-rubble-row-reuse.md).
Отвергнуты [324](324-hull-support-candidates.md),
[325](325-settled-column-heads.md), [326](326-hull-roof-levels.md):
улучшение внутренних кандидатов не ускорило весь тик; runtime прототипы удалены.

Дополнительные пробы328–331 не приняты: [компактные посадки328](328-compact-fragment-landings.md),
[узкие endpoints329](329-compact-settled-endpoints.md),
[полный skip mask330](330-complete-hull-skip-mask.md),
[rigid contact geometry331](331-rigid-fragment-contact-geometry.md).
Одна первая пара328 имела меньший root, но targeted translation не ускорилась;
в остальных root дороже. Все варианты сохранили36 игровых полей и hash,
но этого недостаточно для performance gate. Runtime прототипы удалены;
полные/native проверки не приписываются адресным debug и probe runs.

Срез332 сокращает подготовку pile keys на20–23% в двух6000-контролях.
Средний root по двум before/after16,981→16,939 мс (−0,24%); свежая
соседняя пара17,030→16,886 (−0,85%), первая без root gain.
Это небольшая арифметическая оптимизация, не закрытие active IDs05a,
persistent membership04a, редких пиков или30Гц/165FPS.
Материя, все36 игровых полей и hash прежние. Подробности —
[332](332-pile-grid-integer-division.md).
Итоговый binary отдельно проверен6000 шагами:keys0,215 мс,36 полей/hash
совпали. Пять сцен:root−0,4–1,4%; full release1011 passed,16 ignored.
Native240:3840×1949,40 FPS,p9957,162 мс,6917 шагов,ratio0,96029;
per-run evidence valid,FPS acceptance false. Это одиночный after,
причинный FPS gain не заявляется.

Срез334 сокращает повторные записи при сборке списков опор: один head
на клетку, обратная вставка сохраняет прежний source order. Две свежие
соседние ordinary6000 пары b/c: late cells−15,1%, Settled−7,2%,
debris−4,3%, root16,97076→16,69434 мс (−1,63%). Ранняя пара a почти
не ускорила cells и ухудшила root; с ней средний root gain лишь0,51%.
Все36 игровых полей/hash совпали. Пики,30Гц/165FPS и persistent
membership04a остаются открыты. Полная приёмка и ограничения —
[334](334-settled-head-only-lists.md). Это локальное ускорение builder,
а не15% всего движка. Перед ним отклонён [333](333-equal-settled-request-runs.md):
группировка одинаковых requests удорожила cells и root; runtime удалён.
Полный release1011 passed,16 ignored; пять дополнительных парных сцен
сохраняют36 игровых полей/hash, root от−0,84% до+0,49%.
Final binary отдельно проверен6000 шагами:mean16,436,p9946,428,max107,122мс;
это qualification, не новая A/B. Native240:3840×1949,40,2FPS,
p9956,249,max125,043мс,6948steps,ratio0,96465. Per-run evidence valid,
FPS/realtime acceptance false; причинный прирост FPS не заявлен.

Срез335 ускоряет общий контакт обломков с грунтом. Две ordinary6000 пары
в прямом/обратном порядке: root16,51742→16,25274мс (−1,60%),
late rubble5,11832→4,77985 (−6,61%),translate1,26967→1,11913 (−11,86%).
Все36 игровых полей/hash совпали; это не11,9% всего движка, не persistent
membership04a и не закрытие every-tick/165FPS/редких stalls.
Подробности, qualification и пределы — [335](335-packed-world-box-contacts.md).
Full release:sim-core1012 passed/16 ignored,voxel173 passed; ещё пять
парных сцен сохраняют36 игровых полей/hash и дают root−2,89–3,36%.
Final binary отдельно проверен6000 шагами:mean16,232,p9943,840,max105,326мс;
это qualification, не новая A/B. Native240:3840×1949,40,4FPS,
p9956,117,max125,240мс,6950steps,ratio0,96486. Evidence valid,
FPS/realtime acceptance false; matched FPS gain и устранение stalls
не доказаны. Причина оставшегося frame/pacing ограничения не установлена.


## OPT316-00. Наблюдаемость по потребности

Исправление343 / ADR-760: визуальные взрывы боя больше не блокируются
головой очереди газа; вытеснение старого дыма занимает0,1с вместо3с.
Боковые попадания размещают газ со стороны прилёта. Добавлена диагностика
gas admission: peak_pending, max_wait_ms и omitted. Это исправление
представления при прежних восьми полях, не ускорение SIM и не закрытие07/09.
Доказательства и пределы — [343](343-missing-ai-explosions.md).
Native343:900 тиков,hash5f8d84211b2c4cd1,omitted0,max_wait100мс.
В одной диагностической GPU-паре FPS64,7→56,7: восстановленные объёмные
эффекты увеличивают видимую работу. Для07 следующий render-контроль
отделяет стоимость газовых областей от admission; ускорение квалифицируется
на одинаковых реально допущенных источниках, без возврата к их потере.

Существующие инструменты сохраняются. Добавляются только недостающие
наблюдения для выбранной гипотезы:

| Для задачи | Добавить / проверить | Что различать |
|---|---|---|
|03| Возраст разных записей, владельцы slots, позиции/seeds, полный captured contact против prefix | Потеря контакта, starvation, медленный drain, дорогая обработка |
|04/05| Dirty providers, candidates, hit/invalidation/fallback, poses/geometry, bytes/capacity | Вся цена индекса, не только query |
|02| Read/consumed/discarded subcells, bytes, material/claim work, join/apply | Реальная работа на прежнюю logical quota |
|05b/07/08| Moving/fragments/bodies отдельно, mesh producers, GPU source frame/tick/generation и coverage | CPU, GPU, surface wait, публикация |
|09/10| Heap owners, live GPU bytes, cold start/save/load/reset, economy/placement по числу линий | Payload, retained capacity, драйвер и масштаб |

Часы находятся в стендах/рендере и не управляют SIM. Счётчики не обходят
миллионы записей каждый кадр ради HUD. Observer overhead измеряется;
подробная трасса не выдаётся за ordinary FPS.

## OPT316-04. Главный средний расход: история опор

**Срез322:** профиль отдельно выделил columns как крупнейший parent внутри
rubble. Первая проба persistent local bounds не ускорила classify и удалена.
Внедрена подготовка опорной карты компактными footprint-диапазонами и прямыми
максимумами строк, без промежуточного списка повторных клеток. Это точный
общий алгоритм одной фазы; полный пересчёт опор остаётся. Замеры, проверки
и ограничения — [322](322-rubble-column-spans.md).04a/04b не закрыты;
следующий persistent-кандидат должен измерять bounds **и membership/queries**,
учитывая отрицательный результат простого sidecar cache.

**Срез323:** независимые `supports` читают один замороженный индекс
indexed пачками с объединением в исходном порядке. Малые наборы и один
поток сохраняют последовательный фильтр. Это отдельное ускорение чтения,
не persistent membership и не событийные ответы. Проверки и замеры —
[323](323-rubble-support-queries.md).04a/04b остаются открыты.

**04a — индекс геометрии.** Места: `burst::rubble_with_scratch`, `Settled`,
`step_fragments_kernel`, `BlastRange::refresh_rubble`. Буферы уже повторно
используются, ответы и membership пока строятся заново.

1. Derived index: stable FragmentId, bounds, geometry/pose/rest revisions.
   Авторитетный массив и порядок ID прежние.
2. Покрыть spawn/move/rest/wake/push/evict/merge/reclaim/bake/sections,
   изменения тела, материала, настроек. Load/reset строят холодный индекс.
3. Сначала переиспользовать геометрию/членство, сохранить алгоритм опоры.
4. Измерять все обновления, память и fallback; при dense dirty полный
   builder может быть дешевле. Новый индекс не обязан выигрывать везде.

**04b — ответы опор и колонки.** Версии terrain edits, old/new/swept hull
footprints, carried pieces, обратные зависимости через цепочки опор.
Граница чанка не обрывает каскад. Колонка хранит вклады: удаление максимума
должно находить следующий. Малая итоговая дельта высот не доказывает малую
работу. Снимок начала motion нельзя смешать с поздним снимком debris.

**Приёмка:** full builder и candidate равны на каждом фазовом входе:
contacts/rubble/paths/state bytes; подкоп, крыша, отъезд танка, evict за
исходный sweep, merge, тонкие плиты, restore и команды между тиками.
Late World быстрее в повторных A/B; cold/dense fallback и память проверены.
Не пропускать проверки по одному `max_flying == 0`: контрпример283.

## OPT316-03. Валка: обслуживание и полнота

Drain321 после принудительного Hold/Setup без новых выстрелов:
за1800 шагов очередь5,175→1,553 млн; физика породила ещё3,091 млн пар.
Это диагностический fixture, не обычная пауза и не завершённый drain.
Контакты от пассивной посадки корпусов этим не исключены.

- Разделить contact capture, пары `(position, seed)`, claims/reserved slots,
  lifetime flying pieces и propagation arrivals.
- Проверить полный capture траектории всех пяти подвижных chassis и обеих
  сторон: full pool, отъезд, save/load. EP-06 full capture остаётся открыт.
- Точный срез: совместная подготовка одинаковых material/claim queries
  внутри immutable фазы; seed identity, порядок и оплата visits прежние.
- Продлить drain до завершения/объяснённого plateau; измерять возраст
  классов запросов. Один head-age или уменьшающийся общий Q недостаточен.
- Если причина в fan-out/admission, отдельно проектировать connected
  vegetation/pieces или fairness с ADR, геометрией/ledger/сроками/golden.

**Приёмка:** контакты не теряются, растение падает после отъезда, материал
сохранён, цена прежнего потока меньше. Устойчивость закрывается доказанным
progress/drain; дешёвые отказы и поднятый max_flying её не доказывают.

## OPT316-02b. Крупные взрывы: объём и commit

Сделанные318–320 изменения не переделывать. На fixed tick2227 разложить
apply на material/energy, claim membership/connectivity, edits/journal
и ownership. Проверить homogeneous span/chunk summaries и bulk masks
через общий voxel API, без среднего сопротивления вместо максимального.
Каждый dent, thin armour, shell/bedrock, partial cells и неполная энергия
требуют exact fallback. Пакетировать независимое чтение/арифметику;
конфликтующие claims/slots и снятая материя принимаются в прежнем порядке.

**Уточнение321:** `range_battle` уже параллелит capture **между волнами**,
затем frontier+read **между волнами**, затем выполняет ordered apply.
Просто «параллелить волны» исключено как дубликат. Low-confidence опыт:
перекрытие capture и frontier **разных стадий** после доказательства тех
же slices/budgets и read snapshot. Память временных результатов, nested
parallelism и неудачный опыт241 требуют нового измеримого обоснования.
Это вторично после apply, не обещание ускорения.

**Приёмка:** identical contacts/snapshot/energy/ledger на1/4/8, edges1–16,
air/dense/mixed, несколько волн и full pool. Быстрее пик и root; отдельно
crater→collapse latency. Радиус и сила T3 прежние. Ещё большая клетка
в центре меняет occlusion и ground subcells: бесплатным упрощением не является.

## OPT316-05–06. Активность, представление и движение

**05a:** active/dirty IDs, локальные wake candidates и reuse допустимого
фазового индекса. Сохранить stable IDs, due/deadline, порядок capacity
awards, landing/crush/merge/hull riders и save/reclaim холодной истории.
Измерять touched/retained, а не только число flying.

**05b:** сначала разделить moving/fragments/bodies и источники mesh churn.
Dirty geometry и активные позы со стабильными slots; затем instancing
спокойных кусков с прежними picking/damage/shadows/material/retirement ID.
Picture pool уже проигрывал154: повтор без новой причины исключён.

**06:** каждый корпус сейчас собирает `others` из всего roster.
Spatial broad phase должен обновляться после каждого accepted pose,
сохраняя tie-break. Нынешний `other < id ? other : other + 1` предполагает
полный список: локальным кандидатам нужен явный stable actor ID.
Terrain query reuse по footprint/версии и общие коридоры испытывать отдельно;
один путь для разных габаритов без проверки недопустим.

**Приёмка:** replay/hash,10/16/60 юнитов вместе, встречные группы, разные
габариты, проход/кратер; command→ack→поворот→смещение, route latency в
тиках и wall, отсутствие застреваний. Историческое C5 max100 тиков для
определённого группового fixture остаётся открытым; другой состав его не закрывает.

## OPT316-07. GPU полного окна

Кандидат — экранный gas raymarch, затем terrain, не gas compute.
Числа314 исторические. Сначала conservative empty-space hierarchy/skipping
и корректная локальная композиция; потом reduced-resolution volumetrics
с depth-aware восстановлением. Световой кэш учитывает движущиеся препятствия,
свет/дым, камеру и damage; обновление через N кадров не точный кэш.

**Приёмка:** один replay, actual maximized pixels и контроль1600×900,
дистанции/покрытие дымом, overlapping regions, тонкие стены, быстрый поворот.
Ping-pong фон вне scissor, alpha/depth, ghosting и disocclusion проверяются.
Выигрывает полный GPU/frame, не лишь pass. Погрешность картинки явная;
SIM, игровая видимость и попадания прежние.

## OPT316-08. Владелец SIM и публикация

**08a:** использовать существующие CommandRuntime/receipts, HUD View,
geometry tables и terrain rows. Закончить inventory readers/writers:
moving/fragments/witness, terrain/streaming/shadows, газ, picking/inspection,
mission controller, save/reset. Перевести на immutable owned данные
ещё в синхронном адаптере и измерить полную цену экспорта.

Контракт: generation/tick/phase, geometry versions, позы двух тиков,
durable events/deltas, ack/release, bounded buffers. Latest-only допустим
для заменяемой позы, но не смерти/terrain edits/receipt. Медленный consumer
восстанавливает версию. Execution tick назначает owner: показанный tick+1
может устареть. Не сериализовать portable snapshot/clone мира каждый кадр.

**08b:** один постоянный owner thread, существующие pools; Main не берёт
mutex на весь tick. Явные pause/reset/load/save/shutdown/cancel/recovery,
overflow ingress, stale generation. Интерполяция использует simulation
timestamps и измеренный presentation lag. Новый контракт фиксируется
отдельно до включения владельца.

**Приёмка:** одинаковые принятые команды воспроизводятся headless,
согласованы поколения, bounded bytes/reclamation/backpressure; ordinary
frame tails, 20 Гц (ADR-792), input latency/publication lag лучше/не хуже.
Отвязка кадра **не обещает ускорить сам SIM** или устранить GPU bottleneck.

## OPT316-09–10. Интеграция, память и масштаб

**09:** релевантные сцены после каждого среза, весь актуальный
`modding::laboratory::experiments::stock()` после серии (сейчас 46 сцен;
[канон14](../14-demo-scenes.md)). Stock/saved раздельно, actual maximized pixels,
1×, камера, команды, fixed pools. Native240 ordinary и отдельная диагностика;
30 минут боя, reset/load cycles, heap/VRAM plateau, редкий фриз со стеками и
frame IDs. Pool4/8 сравнивать в native: headless sweep не выбирает defaults.

**10:** [перенос экономики245](245-economy-port-plan.md) — проект механик,
не вторая performance-очередь. Continuations копки/placement, единицы
объёма, стройка, riders/fall damage и старые потребители `sim_core::World`
остаются обязательствами H3/H4. Это не удаление `voxel::World`, который
нужен `BlastRange`. Затем 100/500/1000/5000 активных материальных юнитов
с боем, добычей, повреждениями и производством. Ни ограниченный roster
(раньше ≤64, сейчас `MAX_RANGE_UNITS = 128`), ни старый 5000-unit benchmark
не квалифицируют этот масштаб.

## Единая приёмка изменения

1. Frozen baseline/source/data hashes, commands и конфигурация; один
   причинный production change. Тяжёлые проверки строго последовательно.
2. Точный SIM: independent oracle, gameplay counterexamples, per-tick
   counters/bytes, snapshot/replay, pools1/4/8. Full suite перед интеграцией
   серии, адресные проверки после малого шага.
3. Узкий stand → минимум две парные fixed-work серии, лучше три, ABBA.
   Раннее/позднее окна, p50/p95/p99/max, targeted phase **и root**,
   preparation/free/fallback. Числа разных backend не смешиваются.
4. Native ordinary и диагностика раздельно; темп/drops,frame tails,
   input/crater/tree/drain latency. Mean FPS и ratio0,99 не заменяют гейт.
5. Различие поведения точного кандидата — исправить/откатить. Регрессия
   времени/памяти за контрольный разброс — отклонить или доказать dispatch
   с полным fallback. Локальный gain называется локальным.
6. Отдельный отчёт результата; **статус обновляется только здесь**.
   Новое принятое решение — ADR и канон. Commit/push завершёнными порциями.

## Сведение прежних планов

| Старые ID/источники | Текущее место задачи |
|---|---|
| AUD314-01; ARCH315-03; EP-06; WBPERF-026 |03: capture, очередь, admission, progress |
| AUD314-02; ARCH315-01/04; EP-07 |01 выполнен;04/05 открыты |
| AUD314-03; ARCH315-02; EP-04/05 |02; collapse/claims также09 |
| AUD314-04 |04/05a: физика обломков |
| AUD314-05 |06: движение и навигация |
| AUD314-06 |05b: render CPU/mesh churn |
| AUD314-07/08; ARCH315-07 |07: GPU gas/terrain |
| AUD314-09 |08: публикация и владелец |
| AUD314-10/11 |00/09: attribution, память, native pools |
| AUD314-12 |10: масштаб текущего backend |
| ARCH315-05/06; EP-08/10 |05/06/07 |
| ARCH315-08; EP-02/03;240-B8 |08a/08b и native09 |
| EP-01; ARCH315-00/09 |00/09 |
| EP-09 | Допустимость целей исправлена; регрессии06/09, не новый rewrite AI |
| EP-11/12;240-H1–H5;245 |09/10; механики245 |
|240-C5; WBPERF-003/004/016 |06: latency групп |
| WBPERF-001/027 |00: трассы, provenance |
| WBPERF-002/006/007/008/009/020 |08: ingress/publication, UI, камера, terrain |
| WBPERF-005/011/017/028 |02/04/05: тела, admission, collapse |
| WBPERF-010/012/013/014/015/019 |02/05b/07: оружие, тепло, GPU, meshes |
| WBPERF-018/023/025 |09: память, lifecycle |
| WBPERF-021/022 | Регрессии движения/целей06/09 |
| WBPERF-024 |10: мир; render window не заменяет authoritative world |
|276/277/280/281/302/310/315| Обоснования/отвергнутые варианты сохранены; очереди заменены этой |

Вопросы продукта остаются в соответствующем каноне. Консолидация не
выбирает новый баланс/механики и не описывает будущие алгоритмы как внедрённые.


Срез336 устраняет eager rectangle Index временной карты перед проверкой
равенства. Две ordinary6000 пары:root16,33997→15,89729мс (−2,71%),late
root18,40527→17,68219 (−3,93%),rubble−16,11%;motion **+3,18%** из-за
переноса нужной холодной сборки в чтение. Все36 игровых полей каждого тика
и hash прежние. Это узкий04b, не persistent membership04a и не полное
закрытие04b. Every-tick33мс/165FPS остаются открыты. Полные проверки,
итоговая сборка и native qualification — [336](336-lazy-rubble-rectangle-index.md).

Срез336:итоговый6000 qualification mean15,825,p9942,497,max105,592мс.
Native240 развёрнутый3840×1949:42,5FPS,p9954,618мс,max122,060мс,
6993steps,ratio0,9709564,debt29,dropped178,213ticks;valid evidence,
FPS/realtime false. Это single-after, не доказанный FPS gain.
Пять deployment сцен сохраняют36 полей/hash;12/15/16 root дешевле3–7%,
короткая5 дважды дороже на0,02–0,03мс (0,9–1,5%);4 около шума.
Полные nav127/SIM1012 (16ignored)/bench7 и architecture12/docs3 прошли.
Поздний cost теперь debris5,141,motion4,899,rubble4,030мс;03/04a/05a
остаются открыты, в native felling backlog6,61млн. Новый срез не закрывает
корректность валки, редкие фризы, долги или общую FPS-матрицу.


Срез337 / ADR-754 — исправление корректности физических опор, не заявка
на ускорение. На диагонали world-axis углы контактного пятна могли читать
берег вне гусениц. Footprint для подвески/support_pose теперь поворачивается
с корпусом; прежняя Approach оценка для навигации сохранена. Широкий
вариант с изменением обоих envelopes отвергнут после convoy regression.
Nav129/SIM1014 (16ignored) проходят. В northern-turret проверке обнаружено
ожидание пути:после900 шагов ещё searching,прогресс>80 достигнут ещё через69.
Тест получил условное ограниченное окно300 шагов только для pending search;
runtime budgets прежние. Это новое подтверждение актуальности latency06,
не исправление навигационной задержки. Qualification и ограничения —
[337](337-correct-crater-supports.md). Предыдущие336 performance A/B относятся
к прежней траектории боя; их нельзя выдавать за замеры текущего исправления.

Срез337:конечная compile-time специализация сохраняет все36 полей каждого
тика6000 и hash полностью проверенной selector-версии. World1200 совпал
наphysics1/nav1 и4/8. Mean13,749,p9937,521,max86,240мс — другая траектория
боя,не performance A/B с336. Native60:3840×1949,64FPS,p9950,911мс,
1800steps,ratio0,9995753,dropped0;это ранний smoke,не долгий pacing/FPS gate.
Последний NAV release129 и три адресных SIM debug проверки зелёные;
полный SIM1014/16ignored выполнен до эквивалентной замены enum на const
specialization. Доказательства,условное изменение recovery test timeout
и ограничения перечислены в337. Цели every-tick33мс/165FPS остаются открыты.

Срез339 / ADR-756: общая модель металлических фрагментов отделена от
грунтового дробления. На одинаковых512 снятых ячейках9 тел вместо110;
пять release пар дают медиану дальнейшей физики1,357 против4,806мкс/тик,
первые120 —1,622 против10,934мкс. В World1800 обломков меньше, но debris
остаётся около2,7мс, траектории боя различаются. Это не заявка на такое
же ускорение всей партии/FPS. Контакты Chunk консервативны; временные
поячеечные доноры и консервативные резервы пока сохраняются. 04/05 и
общие every-tick/FPS gates открыты. Финальный native120с:3600 тиков,
ratio0,9997696,dropped0,FPS64,2,p9944,995мс,max110,057мс;
максимальный долг17,580тика, длительный240с gate не закрыт.
Старый/новый рендер одной SIM в первом60с:fragment draw1,174 →0,880мс,
FPS71,9 →70,3; общего выигрыша FPS не заявляем.
Подробности и квалификация —
[339](339-metal-fragments.md).

Срез340 / ADR-757: исправлен обход общей сборки металла при контактном
разрушении корпусов. Контрольный разрыв1024 ячеек даёт7 обломков;
энергия контакта и снятый объём прежние. Усилена матрица поз всех10
типов и трёх повторных попаданий. Это исправление общего механизма,
не новая очередь оптимизаций или закрытие FPS gates. Проверки —
[340](340-unit-destruction-review.md).

Срез342 / ADR-759: устранено ограничение теней видимых моделей локальным
воксельным окном; земля читает готовые карты солнца, покрытие каскадов
следует far камеры без роста их числа/разрешения. Двойной теневой путь
выявил дополнительную стоимость GPU и сохранён как промежуточный,
не как выигрыш производительности. Подробности и квалификация измерений —
[342](342-unit-shadows.md). Общие кадровые gates остаются открыты.
Итоговый diagnostic30с:GPU terrain-colour3,004мс против2,858мс у main
и3,750мс у двойного прототипа;FPS64,7 против65,9,900 тиков и одинаковый
hash. Это исправление исчезавших теней с измеренной дополнительной
ценой, а не закрытие производительности. Накопленные поздние casters
остаются отдельным предметом длительной приёмки.


## Срез344: стратегический заряд — функциональная проверка

Добавлена ручная NuclearSilo и отдельная операция, см. [344](344-nuclear-silo.md).
Это новый тяжёлый контент, не закрытие OPT316 и не доказательство ускорения
обычного ИИ-боя. Квоты, пулы, число клеток давления и SIM30Гц прежние.
Разрушение получает конечный u64-бюджет через общий Matter/Burst; сценарий
не создаёт урон и не удаляет объекты. Замеры единичного запуска и ограничения
приведены в отчёте344. В одиночном stock18 пик155,606мс:
frontier75,647мс и apply76,900мс; это дополнительный случай для открытого
OPT316-02b, норматив33мс не выполнен. Хвост после удара mean0,372мс.
Серии сильных зарядов требуют отдельной проверки
хвостов очередей; прежние открытые пункты плана сохраняются.


## Срез345: точные неоплачиваемые контакты взрывов

[345](345-exact-unpaid-blast-contacts.md), ADR-762: общая маска сохраняет
каждый контакт, но больше не считает отказы по одному кубику. Интерьер,
рамка, возобновлённый префикс и прежние счётчики проверены scalar oracle.
Точное occupancy-only чтение разрешено лишь по фактической недоступности
всех материалов; оценка исчерпания этого права не даёт. Радиус, сила,
квоты,30Гц и сроки разрушения прежние.

В трёх последовательных before/after парах ядерного эпизода181 тик:
медиана среднего2,558→2,329мс (−8,9%), максимума151,694→120,801мс (−20,4%).
Apply на tick515:72,298→41,732мс (−42,3%); read76,314→71,838мс.
Все181 потиковых хешей равны. Новое максимальное место — tick513,
первоначальный capture и оплачиваемые повреждения корпусов. Норматив33мс
**не выполнен**, ускорение FPS не заявляется. OPT316-02b и остальные
открытые пункты сохраняются; scope этого среза не закрывает платные claims,
ремешинг, движение или общую границу SIM/render.

## Срез346: точная связность металлических обломков

[346](346-adaptive-body-components.md), ADR-763: компактные области снятого
металла используют ограниченную плотную таблицу соседей; разреженные —
дерево. Общий код обслуживает World и полигон/ИИ. Профиль apply разделён
на claims, освобождение кэша и сборку панелей. Модель дробления и баланс
оружия прежние; все181 потиковых хешей совпали с исходным main.

Три последовательные пары одного nuclear save: медиана mean за181 тик
2,344→2,064мс (−11,9%), max120,829→105,482мс (−12,7%). На tick513
body_join26,458→9,130мс (−65,5%), apply53,265→36,376мс; весь tick
120,829→104,030мс. Максимум теперь tick515, read_ground около73мс.
Первоначальный capture остаётся около47мс, оплачиваемые claims около27мс.
Норматив33мс **не выполнен**. Следующий slice02b — точные сводки capture
и пакетирование оплачиваемых claims без создания лишних промежуточных
объектов; порядок и ledger требуют отдельного доказательства. OPT316-04a
остаётся главным кандидатом длительного боя; этот slice не закрывает его,
приёмку FPS или всю очередь316.

Ordinary600 на1/4/8 сохранил hash06171a5b8d703658 и весь workload.
В двух physics4 A/B mean8,877→8,885 и8,974→8,901мс: общего ускорения
обычного боя здесь не заявляется, максимумы слегка выше. Native3840×1949
прошёл короткий smoke; он не заменяет длительный AI/FPS gate.

## Срез347: точные процедурные колонки

[347](347-exact-procedural-column-runs.md), ADR-764: общий RangeTerrain
исключает природную подготовку, заменённую подготовленным участком,
и заполняет короткие списки слоёв точными интервалами. Длинный список
сохраняет finite-top/first-match reader, включая защиту384 перекрытий.
Слой committed чанков World и каждый материал прежние. Генератор
проверен независимыми point queries на всех19 операциях и частичных срезах.

Три финальные181-тиковые A/B пары: mean2,105→1,893мс (−10,0%),
max105,136→80,908мс (−23,0%). Capture51346,105→20,867мс (−54,7%),
read_ground51572,500→47,560мс (−34,4%). Все181 хешей совпали;
мощность, радиус, квоты,30Гц и сроки разрушений не изменены.
В ordinary6001/4/8 прежний hash06171a5b8d703658 и workload;
два physics4 mean−0,2%/−0,5% не доказывают общего ускорения обычного боя.
Native3840×1949 прошёл smoke, не FPS gate.

OPT316-02b частичный: read_ground≈48мс и claims≈26мс остаются тяжёлыми,
≤33мс каждый тик **не достигнуто**. Следом точные сводки/переиспользование
XZ-запросов и bulk paid claims с прежним ledger/порядком. OPT316-04a
остаётся главным кандидатом длительного SIM; остальные gates открыты.

## Срез348: временная память заданий опор

[348](348-compact-settled-requests.md), ADR-765: stripe хранит source index
и первый X, читая остальные границы из существующего immutable selected.
Запись8 вместо28 байт (−71,4% payload), логическая работа прежняя.
Это срез памяти, **не доказанное ускорение CPU**: в двух6000-парах
mean root12,867→12,741 и12,596→12,925мс. Выбор только первой пары
был бы ошибкой; каждый из36 игровых счётчиков и итоговый hash совпали.
Полный rebuild/04a/04b остаются открыты. Inline-head и два варианта
координатного ключа не дали убедительного выигрыша и удалены.

Свежий baseline World после изменений337–344: late debris4,56–4,92мс,
motion4,00–4,03, rubble1,93–2,03; settled внутри debris в последнем окне
около3,45мс. Эти числа уточняют текущую нагрузку, не заменяют исторические
A/B321 и не означают выигрыш348. Основное направление04a сохраняется:
точное переиспользование membership с полной invalidation и cold/dense fallback.
Every-tick33мс, длительная память и ordinary native/FPS gates открыты.


Баланс400 (ADR-815): сорта стали/композита T2/T3 и цена разрушения по
настоящему физическому объёму тела. Паук сохраняет двигатель/орудие
после4точечных или8распределённых попаданий на механическом стенде;
нового обхода тика/размера куба нет. Все600хешей общего боя1/4 совпадают,
новый golden 8b8ec5aeb10f421e. Это намеренный баланс, не доказательство
ускорения; методика и ограничения — [400](400-tiered-unit-armour.md).
