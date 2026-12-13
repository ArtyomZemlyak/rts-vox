# Из рисунка в воксельную сцену

[Новая версия с сеткой для ImageGen](grid.md)

[Сравнить до и после](compare.html#smooth) · [Общий план в игре](overview-in-game.jpg) · [Открыть разрезы в браузере](inspect.html) · [Сцена](demo.ron) · [Рецепт](demo.json) · [Инструкция](../../../docs/19-asset-studio.md)

Встроенный ImageGen сделал семь исходных PNG для основной сцены.
В рецепте указаны размеры, границы отсеков и место на карте. Положение перегородок,
оборудования, рисунок поверхностей и очертания корпусов получены из изображений.
Скрипт достраивает объём по этим видам. В игре шаг каждой модели равен 10 см.

| Этап | Вездеход «Веер» | Станция |
|---|---|---|
| Силуэт | [Три вида](veer-shape.png) | [Три вида](relay-shape.png) |
| Отделка | [Кабина, верх и борт](veer-detail.png) | [Фасад, крыша и борт](relay-detail.png) |
| Обратные виды | [Корма, второй борт и днище](veer-reverse.png) | [Задняя стена, второй фасад и основание](relay-reverse.png) |
| Планы | [Верхняя пара панелей](decks.png) | [Нижняя пара панелей](decks.png) |
| Первая итерация | [Простой корпус](veer-simple.jpg) | [Простая станция](relay-simple.jpg) |
| До сглаживания | [Вездеход](veer-before-smoothing.jpg) | [Станция](relay-before-smoothing.jpg) |
| Финальная модель | [Спереди](veer-in-game.jpg) и [сзади](veer-rear.jpg) | [Станция](relay-in-game.jpg) |
| Разрез | [Кабина](veer-cabin.jpg) и [нижний отсек](veer-drive.jpg) | [Верхний этаж](relay-deck.jpg) |

Листы машины имеют размер 2172×724, станции около 2170×725. Квадратный атлас планов
имеет размер 1254×1254. В основной сцене вездеход занимает 99 156 вокселей, станция
81 227. Сравнение с теми же корпусами без планов показало 23 701 и 50 103 новых пустых
ячеек соответственно. Геометрия и отделка вне границ отсеков при этом совпали.
После движения от [194, 268] до [150, 268] симулятор проверил сохранение и загрузку.

Для кадров разрезов в копиях рецепта использованы `raster.cut` 24 и 16 у машины,
32 у станции. На кадре с кормой оба объекта повёрнуты на пол-оборота.
Планы строят физические стенки, пол, мебель и приборы. Кресла, пульты и стойки
служат деталями модели, без поведения экипажа. Срез в HTML работает на байтах
полного корпуса и позволяет рассмотреть элементы, которые скрывает крыша.

## Где теряются детали

В [сравнении](compare.html#smooth) ползунок открывает два игровых кадра с одинаковой камерой.
Для обеих версий использованы одни и те же исходные PNG. Раньше каждый ряд на скосе
кабины получал отдельную фаску. Иногда тени на стекле превращались в прорези.
Теперь импортёр сохраняет тёмные скосы, а клиент сглаживает общие вершины соседних
граней. На острых углах сохраняется отдельная отделка соседней панели, когда это
позволяет доступная запись на грани. У машины 9 459 граней с дополнительной отделкой,
у станции 9 047. При шаге 10 см это даёт четыре участка примерно по 5 см.

В [просмотрщике](inspect.html) под разрезом можно выбрать один из шести видов.
Слева виден разобранный лист, в центре проекция итоговых вокселей, справа различия.
Цифры ниже показывают совпадение силуэта и через косую черту совпадение кодов
покрытия в общей области. Оба показателя вычислены до сглаживания и освещения.

| Проекция | Веер | Станция |
|---|---|---|
| Спереди | 100,0% / 60,7% | 100,0% / 78,4% |
| Сбоку | 100,0% / 80,1% | 100,0% / 94,7% |
| Сверху | 100,0% / 84,9% | 100,0% / 72,0% |
| Сзади | 91,7% / 88,4% | 96,0% / 95,9% |
| Другой борт | 96,8% / 73,4% | 97,7% / 92,3% |
| Снизу | 97,4% / 97,7% | 99,2% / 98,3% |

Прямые виды задают объём, поэтому для них совпадение силуэтов ожидаемо.
Верх корпуса на лобовом виде расходится сильнее всего. Там рисунок крыши
и изображение спереди по-разному задают отделку одной и той же ячейки.
На наклонной панели импортёр выбирает один опорный вид, чтобы соседние грани
не чередовали два разных материала. За тёмным стеклом на исходнике видны кресла,
игра показывает непрозрачное покрытие. Обстановку можно рассмотреть на разрезе.

## Повторить локально

[play.cmd](play.cmd) открывает [сцену с объёмными деталями](depth.md). Для этой версии используйте команды ниже.
Команды ниже выполняются из корня репозитория, где уже загружены зависимости Cargo.
Для чтения листов используется FFmpeg либо Windows PowerShell.
Сборка клиента нужна только при первом запуске или после изменения движка.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-local.ps1 build --offline --profile sim-test -j 2 -p sim-cli --bin asset-studio-check
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-local.ps1 build --offline --release -j 2 -p render --bin blast
python scripts/asset-studio.py build data/asset-studio/raster-bodies/demo.json --out out/asset-studio/demo.ron --inspect out/asset-studio/inspect.html
target/release/blast.exe --range out/asset-studio/demo.ron --skip-menu --realtime --view exposed --zoom 1.08 --fps-limit 200
```

[Ранний тест маски](paint-example.json) использует отдельный [лист правки](veer-paint.png).
[Сетка](veer-simple-grid.png), [кадр до](veer-before-paint.jpg) и [кадр после](veer-simple.jpg)
показывают первую итерацию. С текущим импортёром меняется 1 047 ячеек в простом примере.
При пробном наложении той же маски и листа на детальную сцену меняется 1 536 ячеек
и 1 153 записи мелкой отделки.
В обоих случаях роли и геометрия прежние, за маской нет ни одного изменённого байта.
Эта пробная правка хранится отдельно от основной сцены.

## Запросы к ImageGen

Для формы использованы новые генерации. Для детализации входом служил лист формы,
для обратных видов — детальный лист. Планы созданы с обоими детальными листами
как референсами. Повторное построение из сохранённых PNG воспроизводит тот же RON.
Новые генерации по тем же словам могут отличаться.


## «Веер», геометрия

Use case: stylized-concept. A machine-readable orthographic sprite sheet for voxel reconstruction, EXACTLY THREE equal-width panels side by side, a single row. Each silhouette must be centered strictly within its own third with clear magenta gaps and padding, fully shown with no clipping. Background is perfectly solid pure chroma magenta RGB 255,0,255. Three flat color technical projections of the SAME original squat wide and heavy tracked rover for a voxel strategy game, about 9 metres long 6 metres wide 4 metres tall, twin dark rectangular crawler tracks and a continuous low bridging hull, raised ivory wedge cabin, a stepped tall offset teal survey equipment pod. The camera must see that this is a single connected vehicle in each view. Ground clearance between the tracks in head-on view, distinct ivory compact top. It is an unarmed industrial search rover, with no guns, antennas or detached pieces. Panel 1 (left third): straight FRONT, facing directly at the nose. Panel 2 (middle third): exact LEFT SIDE profile with nose facing RIGHT. Panel 3 (right third): direct TOP looking straight vertically down, with nose pointing RIGHT. Flat limited palette only: graphite charcoal mechanical parts, strong cream ivory armor, tiny teal accent plates. Hard clean silhouette edges. Shapes must align conceptually across all 3 views. Flat diagram quality, filled silhouettes with large stepped rectilinear forms and clear internal color regions, crisp reading when each tile is reduced to 48 pixels. Absolutely no perspective, three-quarter angle, shadows, ground, frames, captions, letters, guide lines, symbols, outlines, markings or extra objects. Use a wide landscape canvas, fill all 3 thirds approximately equally.

## Ретранслятор, геометрия

Use case: stylized-concept. A machine-readable orthographic sprite sheet for voxel reconstruction, EXACTLY THREE equal-width panels side by side, a single row. Each silhouette must be centered strictly within its own third with clear magenta gaps and padding, fully shown with no clipping. Background is perfectly solid pure chroma magenta RGB 255,0,255. Three flat color technical projections of the SAME original squat but tall industrial voxel strategy game building for a rocky outpost, roughly 8 metres long 7 metres wide and 7 metres tall, solid dark footprint plinth, chamfered ivory main walls, stepped twin-height block roof and one wide off-center squared chimney capped in dark steel, teal broad front windows as solid teal regions. It should have visibly different front and side shapes, with a large connected solid base. The direct top view shows the footprints and the higher chimney. Clean rectilinear industrial design, no cables or detached structures. Panel 1 (left third): straight FRONT, facing directly at the nose. Panel 2 (middle third): exact LEFT SIDE profile with nose facing RIGHT. Panel 3 (right third): direct TOP looking straight vertically down, with nose pointing RIGHT. Flat limited palette only: graphite charcoal mechanical parts, strong cream ivory armor, tiny teal accent plates. Hard clean silhouette edges. Shapes must align conceptually across all 3 views. Flat diagram quality, filled silhouettes with large stepped rectilinear forms and clear internal color regions, crisp reading when each tile is reduced to 48 pixels. Absolutely no perspective, three-quarter angle, shadows, ground, frames, captions, letters, guide lines, symbols, outlines, markings or extra objects. Use a wide landscape canvas, fill all 3 thirds approximately equally.

## «Веер», проба локальной перекраски

Use case: precise-object-edit. This is a registered machine-readable sheet of three orthographic views for a voxel game. Input image is the edit target. Keep the exact wide 3:1 canvas, three panel positions, object silhouettes, outer magenta chroma background and all geometry pixel-aligned. Change ONLY materials of the tall teal rear survey module. It is the large teal L-shaped element in the upper left of the front and side panels, and the large teal stepped element at the left of the right-hand top panel. Turn the body of this module warm light ivory, with two broad parallel graphite rectangular vent slots inset into it and a thin teal identifying band; use crisp flat palette boundaries, visible at a 40-pixel reduction. Every existing window, track, fender, lower teal badge, and edge outside that module stays exactly in place and keeps its color. Do not recenter, rotate, re-render or crop the sheet. No lettering, no extra outlines, no new geometry, no shadow.

## «Веер», детальный лист

Use case: precise-object-edit. Make a production sprite sheet edit for an original high end voxel RTS. EXACT SAME three registered silhouettes as reference. Wide 3:1 magenta sheet. Front elevation, true side elevation pointing RIGHT, then true top view nose right. Preserve magenta background perfectly, the margin on all four sides of EACH sprite, no lighting cast on magenta, no labels. Replace every plain surface WITHIN the shapes with exquisite structured detailed hand-pixelled industrial sci-fi artwork. Hard edge material ID map meets intricate premium Japanese pixel art. Strong read at 90 pixels, design on a 90 pixel grid, no blur. Rich restrained palette: warm ivory painted ceramic panels with mid-grey joints between, titanium silver borders, cool dark gunmetal recessed cavities, near black rubber seals, bold construction orange enamel accent stripes, brass/copper pipes, dark petrol blue glass, very sparse luminous sky cyan fine running lights. Clean intricate functional details, mechanical layers, graphite panel seams 1/70 of body width, bright small specular edge pixels. No text. Heavy arctic survey rover. Replace featureless tracks with clearly legible deep black treads around four large titanium metal spoked bogie wheels with orange hubs in side view, repeated tread blocks and hinges in top view. Cockpit with blue smoked segmented glazing and ivory mullions. Roof shows a detailed circular hatch, an orange rectangular equipment pod with distinct silver radiator fins, a dark inset intake and tiny hazard stripe corners. Front visible tow hooks and headlights, orange bumper corners, deep grille. Keep the same silhouette of raised pod, integrate it.

## Станция, детальный лист

Use case: precise-object-edit. Make a production sprite sheet edit for an original high end voxel RTS. EXACT SAME three registered silhouettes as reference. Wide 3:1 magenta sheet. Front elevation, true side elevation pointing RIGHT, then true top view nose right. Preserve magenta background perfectly, the margin on all four sides of EACH sprite, no lighting cast on magenta, no labels. Replace every plain surface WITHIN the shapes with exquisite structured detailed hand-pixelled industrial sci-fi artwork. Hard edge material ID map meets intricate premium Japanese pixel art. Strong read at 90 pixels, design on a 90 pixel grid, no blur. Rich restrained palette: warm ivory painted ceramic panels with mid-grey joints between, titanium silver borders, cool dark gunmetal recessed cavities, near black rubber seals, bold construction orange enamel accent stripes, brass/copper pipes, dark petrol blue glass, very sparse luminous sky cyan fine running lights. Clean intricate functional details, mechanical layers, graphite panel seams 1/70 of body width, bright small specular edge pixels. No text. Arctic industrial geothermal relay station. Preserve exact chimney and roof shape. Roof in top view has a pair of gorgeous large circular radiator fans with distinct silver blades over dark wells, orange brackets, staggered banks of cooling slats, grouped thick visible orange coolant lines with clamps. Side facade has recessed panels, orange columns, glazed slits, utility access doors, vent banks; front has a central recessed workshop gate flanked by mullioned blue glass with small cyan strips, copper conduit and orange piping climbs chimney with a dark louvered cap.

## «Веер», обратные виды

Design a COMPLEMENTARY REVERSE SIDE texture atlas for this original fictional sci-fi game asset, matching the reference front, side and roof sheet. New image is REAR, OPPOSITE SIDE, UNDERSIDE. Keep same 3:1 wide layout on bright pure magenta #ff00ff, same exact scales and centered silhouettes, all three panels clearly separated with magenta padding in each independent third of the width. Same hard industrial pixel art details, warm ivory ceramic panels, silver metal fittings, restrained orange enamel, dark graphite rubber, petrol blue glass, sparse cyan indicator lighting. No lettering, numbers, lines or captions, no shadow. Three orthogonal projections, no perspective ever. LEFT PANEL now shows a straight REAR view of the tracked survey rover: the tall cooler now on RIGHT, two heavy tracks, vented boxy rear with slatted radiator, low dark ribbed service hatch between tracks, two short orange tail lights and brass pipe elbow, no windscreen. MIDDLE PANEL: opposite side profile with nose pointing LEFT, same slope and wheels, mast on right, orange equipment locker and radiator vent behind the cabin instead of exposed orange tubing. RIGHT PANEL: straight BOTTOM view with nose RIGHT. Two long rubber tracks separated by central recessed dark undercarriage steel skid plates, heavy transverse chassis beams and inset copper transmission, no roof or cockpit.

## Станция, обратные виды

Design a COMPLEMENTARY REVERSE SIDE texture atlas for this original fictional sci-fi game asset, matching the reference front, side and roof sheet. New image is REAR, OPPOSITE SIDE, UNDERSIDE. Keep same 3:1 wide layout on bright pure magenta #ff00ff, same exact scales and centered silhouettes, all three panels clearly separated with magenta padding in each independent third of the width. Same hard industrial pixel art details, warm ivory ceramic panels, silver metal fittings, restrained orange enamel, dark graphite rubber, petrol blue glass, sparse cyan indicator lighting. No lettering, numbers, lines or captions, no shadow. Three orthogonal projections, no perspective ever. LEFT PANEL shows a straight REAR view of the industrial relay building, tower now on the RIGHT. The rear elevation should be a service entrance, one small recessed personnel door on one side, bank of dark exhaust louvers, two orange vertical conduits, no large glass door. MIDDLE PANEL is opposite side profile looking the other direction, tower on RIGHT, lower block now on LEFT. Replace orange pillars with paired copper pipes and a row of blue lit windows, asymmetric service panel. RIGHT PANEL shows straight BOTTOM view of the building with same plan outline with narrower front end at RIGHT. Heavy charcoal and graphite steel foundation grid with concrete pads, dark service pipe access slots, no roof, chimney or fans.

## Планы четырёх отсеков

Generate a new image. A single square sprite atlas with FOUR flat color-coded floor plans in a precise 2 by 2 square grid. Horizontal cross sections of an original sci-fi polar research rover and a relay building for a voxel game. References only for design context, DO NOT draw the exteriors. All panels same size, flat 2D overhead technical pixel art, front of vehicle and building toward RIGHT. Each plan is a wide rectangular footprint about 4:3 in its own quadrant, occupying 85 percent of quadrant width, centered surrounded by solid magenta #ff00ff padding on every edge. CRUCIAL: black #000000 empty spaces making up 60 percent of each floor, sizeable negative space, WHITE solid slim outer walls and structural partitions with open door gaps; ORANGE solid grouped industrial machinery blocks; cyan solid slim instrument consoles; cobalt blue seats; solid SILVER GREY storage racks. No other colors, absolutely no shadows or gradients, NO outlines around furniture, no text, legends, people, schematic symbols, perspective, borders, arrows, stairs symbols or grid lines. Bold and beautiful simple functional shapes that read at 64x48 pixels. TOP LEFT plan: rover drive deck, transmission in left third with substantial orange engine block, blue batteries, matched shafts and conduits to right, corridor of black. TOP RIGHT plan: rover upper crew cabin, front on right, two distinct chunky blue pilot seats with cyan wraparound dashboard to right, white partition to rear lab, orange modules on left and a pair of gray racks, thick black aisles. BOTTOM LEFT: ground floor of station with wide open black workshop floor, chunky orange machinery on left, an L shaped white partition with door, several grey storage shelving rows, and workbenches. BOTTOM RIGHT: upper operations floor, separated control room to right with U-shaped cyan control table and blue seats, two rows of server racks to left, integrated orange cooling block, a central aisle. Every panel a fully enclosed horizontal floorplan.
