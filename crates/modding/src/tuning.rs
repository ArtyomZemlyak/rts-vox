//! Числа тика — в данных, а не в исходнике.
//!
//! `CLAUDE.md`: «любое игровое число (стоимость, HP, урон, скорость,
//! прочность материала, тайминг) живёт в `data/*.ron`, а не в
//! исходнике». Урон от падения, период перевыбора цели, потолки работы
//! за тик и рост юнита — всё это тайминг и баланс, и до ADR-140 они
//! лежали литералами в `World::new` и в аргументах `Ground::new`.
//!
//! Файл здесь **один на партию**, а не на пак: это не контент, который
//! мод добавляет, а правила, по которым идёт тик. Мод, меняющий их,
//! меняет игру для всех участников lockstep, и решаться это будет
//! отдельно.

use serde::Deserialize;

/// Вид ходовой. Перечисление в коде, числа — в данных: ровно так же
/// устроено оружие, где `WeaponKind` задаёт, **как** приходит урон,
/// а скорость и перезарядка лежат в файле (ADR-169, ADR-220).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChassisKind {
    /// Гусеничная: разгоняется охотно, доворачивает тяжело,
    /// на подъёме вязнет.
    Tracked,
    /// Шагающая: разгоняется хуже, зато крутится на месте
    /// и лезет в гору.
    Walking,
}

impl ChassisKind {
    /// Номер для хеша. Вид переживает тик, значит входит в него
    /// (ADR-116).
    pub fn code(self) -> u8 {
        match self {
            ChassisKind::Tracked => 0,
            ChassisKind::Walking => 1,
        }
    }

    /// Обратно из номера. Нужно сохранению партии (ADR-229): вид
    /// ходовой пишется **номером**, а не местом в перечислении, ровно
    /// по той же причине, по которой номером пишется материал
    /// (ADR-028).
    ///
    /// Неизвестный номер — не `Tracked` по умолчанию, а `None`:
    /// молчаливая подмена ходовой это другая игра, а не другая
    /// картинка.
    pub fn from_code(c: u8) -> Option<ChassisKind> {
        match c {
            0 => Some(ChassisKind::Tracked),
            1 => Some(ChassisKind::Walking),
            _ => None,
        }
    }
}

/// Походка шагающей ходовой (ADR-234). У гусеничной её нет.
///
/// Фаза шага — состояние симуляции: от неё зависит, какая опора
/// поднята, а значит и наклон корпуса. Подъём ступни — только вид,
/// подвеска его не читает.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct Gait {
    /// Residual drive inertia after active leg balancing, percent.
    /// Legacy rigs retain their fully stabilised body.
    #[serde(default)]
    pub body_sway_pct: u8,
    /// Maximum stance share when neighbouring feet require a shorter stride.
    #[serde(default)]
    pub lane_duty_pct: u8,
    /// Путь корпуса за полный цикл шага, сантиметры.
    pub stride_cm: i32,
    /// Доля цикла, которую ступня стоит на земле, проценты.
    pub duty_pct: i32,
    /// Высота переноса ступни, сантиметры.
    pub lift_cm: i32,
    /// Сдвиг фазы по опорам подвески, проценты цикла — в порядке
    /// опор: нос по `+Z`, нос по `−Z`, корма по `+Z`, корма по `−Z`.
    pub offset_pct: [i32; 4],
}

/// Пределы хода одной ходовой (ADR-220, ADR-234).
///
/// Всё — целые, потому что в данных живут целые: перевод в шаг за тик
/// делает тот, кто считает, а не тот, кто хранит (ADR-173).
///
/// **Тяга и масса вместо разгона.** Разгон и торможение выводятся
/// из тяги, тормозной силы и массы **машины**, а не задаются числом
/// на вид ходовой: крупная машина того же вида разгоняется
/// и поворачивает медленнее. Массу задаёт тело — объём на плотность;
/// без тела — номинал вида.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct Chassis {
    /// Номинальная масса машины вида, тонны: та, что у ванильного
    /// тела. Юнит без тела получает её.
    pub mass: i32,
    /// Средняя плотность машины, килограммов на кубометр: масса
    /// юнита — объём его тела на эту плотность.
    pub density: i32,
    /// Тяга, килоньютоны. Разгон — тяга на массу.
    pub thrust: i32,
    /// Тормозная сила, килоньютоны. Отдельно от тяги: машина
    /// останавливается быстрее, чем трогается.
    pub brake: i32,
    /// Предельная угловая скорость, градусов в секунду. Разгон к ней —
    /// из тяги на плече борта и момента инерции, отдельного числа нет.
    pub turn: i32,
    /// За каким углом до цели машина **сначала разворачивается**,
    /// а уже потом едет, в градусах. Больше прямого угла нарочно:
    /// поле направлений четырёхстороннее, и на диагонали курс
    /// отстаёт от него на полпрямого постоянно. Порог ровно в
    /// девяносто превратил бы диагональ в череду остановок.
    pub pivot: i32,
    /// Доля предельной скорости в развороте за порогом, процентов.
    /// Ноль — разворот на месте; больше нуля — машина идёт дугой.
    pub pivot_speed: i32,
    /// Доля предельной скорости на подъёме, процентов.
    pub climb: i32,
    /// Доля предельной скорости на спуске, процентов. Больше ста —
    /// под гору катится быстрее, чем по ровному.
    pub descend: i32,

    // --- подвеска (ADR-225)
    //
    // Корпус — твёрдое тело на пружинах в точках опоры, и наклон
    // машины выходит из сил, а не из нормали клетки. Размеры здесь
    // в **сантиметрах**: это размеры машины, а машина меряется
    // в метрах, не в вокселях.
    /// Жёсткость подвески, отнесённая к массе: ускорение на мировую
    /// единицу сжатия.
    pub stiffness: i32,
    /// Демпфирование, отнесённое к массе.
    pub damping: i32,
    /// Ход подвески, сантиметры.
    pub travel_cm: i32,
    /// Клиренс: насколько центр корпуса выше опоры в покое, сантиметры.
    pub clearance_cm: i32,
    /// Момент инерции, отнесённый к массе, — квадрат радиуса инерции
    /// в мировых единицах. Больше — корпус ленивее качается.
    pub inertia: i32,
    /// Угловое трение. Без него корпус качается вечно: подвеска гасит
    /// подъём, но не вращение вокруг центра масс.
    pub ang_damp: i32,
    /// Опора от центра к носу и к корме, сантиметры.
    pub support_x_cm: i32,
    /// Опора от центра к борту, сантиметры.
    pub support_z_cm: i32,
    /// Предел завала: наименьшее `up.y` в процентах. Сто — корпус
    /// всегда горизонтален, восемьдесят семь — около тридцати
    /// градусов.
    pub max_tilt_pct: i32,
    /// Длина контакта опоры вдоль курса в обе стороны, сантиметры
    /// (ADR-272). Гусеница перекрывает ров короче этой длины; ноль —
    /// точечная опора.
    pub contact_cm: i32,
    /// Угол наезда: подъём, который опора видит на расстоянии, считается
    /// меньше на эту долю расстояния, в процентах. Корпус поднимается на
    /// уступ за разбег, а не скачком, и так же сходит с него.
    pub approach_pct: i32,
    /// Доля хода подвески, на которую опирающийся корпус может догнать
    /// ушедший вверх пол за один тик, в процентах (ADR-272). Мягкая
    /// пружина за полом не успевает, и без предела подъём шёл рывками
    /// до полного хода.
    pub settle_pct: i32,
    /// Доля этой поправки, которая идёт в наклон над просевшей
    /// стороной, а не в подъём целиком, в процентах (ADR-295). Ноль —
    /// перенос целиком.
    pub settle_tilt_pct: i32,
    /// Доля оставшегося провала, которую поправка берёт за тик, в
    /// процентах (ADR-307). Сто — прежний предел без хвоста.
    pub settle_catch_pct: i32,
    /// Предел скорости, которую взрыв придаёт корпусу за один толчок,
    /// метров в секунду (ADR-304): луч в упор давит на все ячейки тела
    /// разом, и без предела лёгкий шагоход улетал со скоростью снаряда.
    pub push_max_mps: i32,
    /// Предел угловой скорости корпуса после толчка, градусов в секунду
    /// (ADR-304): подвеска, гася вращение опорой, иначе подбрасывает
    /// корпус на десятки метров.
    pub spin_max_deg_s: i32,
    /// Походка: есть у шагающей, нет у гусеничной (ADR-234).
    pub gait: Option<Gait>,
}

/// Section-on-chip momentum transfer balance and per-tick caps.
/// Embedded in [`Blast`] with `#[serde(default)]` so existing `data/*.ron`
/// files remain valid and byte-compatible.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SectionPush {
    /// Minimum mass of a flying section eligible to push resting chips, kg.
    pub min_mass_kg: u32,
    /// Mover mass must be at least `mass_ratio` times chip mass.
    pub mass_ratio: u32,
    /// Maximum fraction of mover mass that can be woken in one tick, percent.
    pub max_woken_mass_pct: u32,
    /// Energy charged against the mover per unit of chip KE, percent (>= 100).
    pub energy_cost_pct: u32,
    /// Minimum mover speed to push chips, in 1/1024 world units per tick (32 = 1/32).
    pub min_speed_1024: u32,
    /// Radial scatter speed factor, permille (250 = 1/4).
    pub scatter_permille: u32,
    /// Horizontal splash speed factor for descending movers, permille (500 = 1/2).
    pub splash_permille: u32,
    /// Forward carry speed factor for non-descending movers, permille (1125 = 9/8).
    pub carry_permille: u32,
    /// Minimum upward lift speed factor, permille (125 = 1/8).
    pub lift_permille: u32,
    /// Maximum chip launch speed relative to mover speed, permille (1500 = 3/2).
    pub speed_cap_permille: u32,
    /// Maximum flying sections evaluated per tick.
    pub max_movers: u32,
    /// Maximum deterministic chip candidates retained per mover.
    pub max_candidates: u32,
    /// Maximum chips woken by one mover in one tick.
    pub max_wakes_per_mover: u32,
    /// Maximum chips woken by all movers combined in one tick.
    pub max_wakes_per_tick: u32,
    /// Divisor of `max_flying` kept free as flight reserve (`max_flying / div`).
    pub flight_reserve_div: u32,
    /// Upper cap on flight reserve slots.
    pub flight_reserve_max: u32,
}

impl Default for SectionPush {
    fn default() -> Self {
        Self {
            min_mass_kg: 100,
            mass_ratio: 16,
            max_woken_mass_pct: 25,
            energy_cost_pct: 125,
            min_speed_1024: 32,
            scatter_permille: 250,
            splash_permille: 500,
            carry_permille: 1125,
            lift_permille: 125,
            speed_cap_permille: 1500,
            max_movers: 8,
            max_candidates: 64,
            max_wakes_per_mover: 12,
            max_wakes_per_tick: 24,
            flight_reserve_div: 16,
            flight_reserve_max: 16,
        }
    }
}

/// Bounded gameplay blast field; envelope strength is distinct from joules.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct Blast {
    pub cell: u32,
    pub samples_per_tick: u32,
    pub wave_pops_per_tick: u32,
    pub edits_per_tick: u32,
    pub max_pending: u32,
    pub max_claims: u32,
    pub max_fragments: u32,
    pub max_flying: u32,
    /// Separate bounded storage for ordinary, motionless settled pieces.
    /// Zero preserves the legacy single-pool policy for existing data/mods.
    #[serde(default)]
    pub max_resting_fragments: u32,
    pub pile_cell: u32,
    /// Cells per side of the box a burst's debris pieces are grouped in,
    /// `1..=4` (ADR-284): the batch's weapons. A range weapon names its own.
    pub fragment_box: u32,
    pub resistance_per_strength: u32,
    pub fracture_kj_m3_per_strength: u32,
    pub density_kg_m3_per_density: u32,
    pub motion_pct: u32,
    pub body_energy_pct: u32,
    pub body_resistance_ppm: u32,
    pub lift_pct: u32,
    /// Direction jitter relative to the radial vector, percent.
    pub scatter_pct: u32,
    /// Minimum retained launch speed; the rest dissipates, percent.
    pub speed_min_pct: u32,
    /// Chance a fracture box is split into smaller boxes, percent.
    pub small_piece_pct: u32,
    pub max_speed_mm_s: u32,
    pub drag_pct: u32,
    pub bounce_pct: u32,
    pub friction_pct: u32,
    pub sleep_mm_s: u32,
    /// Раз в столько тиков осевший кусок проверяет опору под собой и,
    /// если её сняли, падает снова (ADR-291). Очередь разнесена по
    /// номерам кусков; ожидание в тиках, одинаковое у всех клиентов.
    pub rest_check_ticks: u32,
    /// Движущийся корпус выталкивает кусок, на который наехал (ADR-294):
    /// кусок получает смещение корпуса за тик, умноженное на эту долю в
    /// процентах; ноль — корпус кусков не толкает.
    pub push_pct: u32,
    /// Подъём выталкиваемого куска: доля длины толчка, в процентах.
    pub push_up_pct: u32,
    /// Как быстро кувыркается летящий кусок, градусов в секунду на
    /// единицу скорости в тик (ADR-309). Ось выбирается по номеру куска,
    /// осевший больше не крутится. Ноль — куски летят не поворачиваясь.
    pub spin_deg_s: u32,
    /// Доля энергии, которую теряют два сошедшихся корпуса, уходящая на
    /// разрушение металла там, где они коснулись, в процентах (ADR-455);
    /// остальное уходит в тепло, подвеску и грунт. Ноль — удар не ломает.
    pub contact_deform_pct: u32,
    /// Скорость сближения корпусов, ниже которой удар ничего не ломает,
    /// мм/с (ADR-455): машина, упёршаяся в соседнюю, толкает её, а не
    /// крошит.
    pub contact_min_mm_s: u32,
    /// Section-on-chip momentum transfer balance and per-tick caps.
    #[serde(default)]
    pub section_push: SectionPush,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct Impact {
    pub detach_work_per_tick: u32,
    pub detach_jobs_per_tick: u32,
    /// Armour, core, engine, weapon, sensor. Work density in kJ/m³.
    pub work_kj_m3: [u32; 5],
    pub motion_pct: u32,
    pub cells_per_tick: u32,
    pub jobs_per_tick: u32,
    pub max_pending: u32,
}

/// Настройки тика. Полями обязаны быть заполнены все: `serde` без
/// `default` не простит пропуска, и это нарочно — забытое поле
/// не должно молча стать нулём.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct Tuning {
    /// Material penetration and queue budgets for real unit volumes.
    pub impact: Impact,
    pub blast: Blast,
    /// Target span of connected metal body fragments in millimetres.
    /// Zero retains the legacy weapon-sized chips.
    pub body_fragment_mm: u32,
    /// Maximum target span for grouping shattered Studio body cells.
    pub studio_panel_mm: u32,
    /// Maximum absolute deflection of a Studio trailer at its pivot.
    pub studio_joint_deg: u16,
    /// Урона за воксель высоты падения (ADR-036). Первый воксель
    /// бесплатен — это правило, а не число, и живёт в коде (ADR-139).
    pub fall_damage_per_voxel: u16,
    /// Ускорение свободного падения, вокселей в секунду за секунду.
    ///
    /// **Мировая константа, а не свойство оружия или тела** (ADR-173):
    /// одно тяготение на юнита, обломок и снаряд. Разные числа
    /// означали бы, что юнит и кусок, отвалившиеся вместе,
    /// разъезжаются в воздухе.
    ///
    /// В ускорение за тик переводит тот, кто считает: `Fx::from_ratio`
    /// на квадрат частоты тика. Хранить сразу за тик нельзя —
    /// это дробь, а в данных живёт целое.
    pub gravity: i32,
    /// Через сколько тиков юнит пересматривает живую цель. Ноль —
    /// пересматривать каждый тик.
    ///
    /// Секунда выбрана так, чтобы потолок поисков в обычном бою
    /// **не срабатывал**: потолок, упирающийся каждый тик, — это
    /// не предохранитель, а постоянное ухудшение (ADR-116).
    pub retarget_period: u32,
    /// Потолок поисков цели за тик. Второй потолок того же рода, что
    /// у дренажа мира: работа, которой в плотном бою становится
    /// квадратично много, обязана быть ограничена (ADR-114, ADR-116).
    pub max_target_searches: usize,
    /// Потолки работы над полем направлений за тик (ADR-138): клеток
    /// на сборку графа, узлов на просмотр, годуновских обновлений
    /// на развёртку.
    ///
    /// Целиком поле D-7 считается сорок миллисекунд — вчетверо больше
    /// всего тика, — поэтому расчёт идёт порциями и продолжается
    /// со следующего тика. Потолок фиксирован, а не «сколько успеем»:
    /// разное отставание у разных клиентов это десинк (ADR-089).
    pub flow_cells_per_tick: u32,
    pub flow_scan_per_tick: u32,
    /// Секторов на пересборку графа секторов и на решение поля.
    ///
    /// Потолка на **годуновские обновления** здесь нет намеренно.
    /// Он был, не читался никем и сработать не мог: поле делает около
    /// 127 обновлений за тик при объявленных двенадцати тысячах.
    /// Работу ограничивает потолок секторов, а второй, не срабатывающий
    /// никогда, — не предохранитель, а число, которое кто-то однажды
    /// примет за действующее правило (ADR-190).
    pub flow_sectors_per_tick: u32,
    /// Потолок приказов, применяемых за тик (ADR-195).
    ///
    /// Третий потолок того же рода, что у дренажа правок и у поиска
    /// цели: упёршийся приказ откладывается на следующий тик, а не
    /// теряется и не останавливает очередь (ADR-114).
    pub max_orders_per_tick: usize,
    /// Насколько близко к точке приказа юнит считает, что дошёл,
    /// в мировых единицах.
    ///
    /// Обязан быть больше радиуса расталкивания: толпа, идущая
    /// в одну точку, не встаёт ближе, чем расходятся её соседи.
    pub order_arrive: i32,
    /// Fractions of equipped weapon range: enter / leave the firing stop.
    pub engagement_pct: [u32; 2],
    /// Радиус шара породы, снимаемого копателем за тик, в вокселях.
    pub dig_radius: i32,

    // --- экономика (ADR-230)
    //
    /// Потолок запаса стороны без единого склада, единиц материи
    /// (ADR-043). Ноль означал бы, что до первого склада выкопанное
    /// некуда положить, то есть партию нельзя начать.
    pub base_store: u64,
    /// Насколько близко юнит должен быть к складу, недострою или
    /// обломку, чтобы работать, в мировых единицах.
    ///
    /// Отдельно от `order_arrive`: постройка крупная, и подъезжать
    /// к её середине вплотную юнит не обязан.
    pub work_reach: i32,
    /// Выход переработки на складе: `refine_num / refine_den`.
    ///
    /// **Единственный сток, доступный с первого дня**
    /// (`docs/07-economy.md`), и он обязан быть включён с самого
    /// начала: сохраняющая экономика без стока не заканчивается.
    /// Числитель меньше знаменателя — иначе стока нет.
    pub refine_num: u64,
    pub refine_den: u64,
    /// Доля содержимого, теряемая при разрушении контейнера (ADR-021):
    /// `breach_loss_num / breach_loss_den`.
    pub breach_loss_num: u64,
    pub breach_loss_den: u64,
    /// Потолок поисков склада **и обломка** за тик.
    ///
    /// И там, и там копатель ищет, к чему приткнуться, и число пар
    /// «копатель × постройка» либо «копатель × обломок» в плотном
    /// случае растёт квадратично (ADR-114). Бюджет один на оба:
    /// два потолка на одну работу — это два числа, которые однажды
    /// разойдутся.
    ///
    /// Упёршийся поиск **откладывается** на следующий тик: краулер
    /// ждёт тик, а не теряет груз, и обломок никуда не денется.
    /// Очередь поисков начинается с места, которое сдвигает тик, и
    /// копатель ищет обломок, только если тот есть у забоя (ADR-441).
    pub max_dock_searches: u32,
    /// Сколько заказов держит очередь одного завода. Очередь без
    /// потолка — это способ занять память приказами.
    pub max_build_queue: usize,
    /// Рост юнита в вокселях: столько нужно свободного над полом.
    pub unit_height: u32,
    /// Сторона нав-клетки в вокселях (ADR-014).
    pub nav_cell: u32,
    /// Какой перепад юнит перешагивает; больше — обрыв, ребра нет
    /// (ADR-121).
    pub max_step: u32,
    /// Потолок правок мира за тик — `MAX_VOXEL_EDITS_PER_TICK` канона
    /// (ADR-013, ADR-045). Считает **затронутые воксели**, в любом
    /// масштабе, и столько же записей очереди разрешает просмотреть
    /// (ADR-182).
    ///
    /// Это число тика, а не мира: жило литералом `1 << 16` в сборке
    /// эталонного сценария и в каждой сцене своим, то есть было
    /// вторым источником правды рядом с соседними потолками (ADR-227).
    /// Выбирается так, чтобы на эталонном сценарии **не срабатывать**:
    /// потолок, упирающийся каждый тик, — не предохранитель,
    /// а постоянное ухудшение (ADR-114, ADR-116).
    pub max_voxel_edits_per_tick: u32,
    /// Чанков, построенных из генератора за тик (ADR-114).
    ///
    /// Второй потолок дренажа очереди правок: без него тик, в котором
    /// забой вошёл в шестнадцать нетронутых чанков разом, стоит
    /// тридцать четыре миллисекунды. Жил в исходнике `voxel`,
    /// хотя это число тика, как и соседние (ADR-191).
    pub max_materialize_per_tick: u32,
    /// Потолок на размер одного отвала в вокселях (ADR-119).
    ///
    /// Больше — не тело, а событие другого масштаба, и оно остаётся
    /// в мире. Канон называет это число (`docs/14-demo-scenes.md`),
    /// а `Tuning` его не знал (ADR-191).
    pub max_body_cells: u32,
    /// Жёсткий потолок живых динамических тел (ADR-015).
    pub max_bodies: usize,
    /// Радиус расталкивания: ближе этого юниты расходятся.
    pub separation: i32,
    /// Дальность стрельбы в мировых единицах.
    pub range: i32,
    /// Потолок на снаряды в воздухе. Работа за тик линейна по ним,
    /// и без потолка залп пяти тысяч юнитов кладёт тик.
    ///
    /// Числа **самого оружия** — скорость, урон, перезарядка, воронка —
    /// живут не здесь, а в `data/weapons.ron` (ADR-169): они у каждого
    /// вида свои, а это — общий потолок на всех.
    pub max_shots: usize,
    /// Радиус попадания, клеток: снаряд попал, если цель ближе.
    pub shot_hit_radius: i32,
    /// Пределы хода гусеничной машины (ADR-220).
    pub tracked: Chassis,
    /// Пределы хода шагающей машины.
    pub walking: Chassis,
}

#[derive(Debug)]
pub enum TuningError {
    Ron(String),
    Io(String),
}

impl std::fmt::Display for TuningError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TuningError::Ron(e) => write!(f, "разбор RON: {e}"),
            TuningError::Io(e) => write!(f, "чтение файла: {e}"),
        }
    }
}

impl Tuning {
    /// Разобрать из текста. Без ввода-вывода — этим пользуется и тест,
    /// и загрузчик.
    pub fn from_ron(s: &str) -> Result<Tuning, TuningError> {
        let t: Tuning = ron::from_str(s).map_err(|e| TuningError::Ron(e.to_string()))?;
        if !(1..=90).contains(&t.studio_joint_deg) {
            return Err(TuningError::Ron("invalid trailer deflection".into()));
        }
        if !(1..=u16::MAX as u32).contains(&t.studio_panel_mm) || t.body_fragment_mm > u16::MAX as u32 {
            return Err(TuningError::Ron("invalid body fragment span".into()));
        }
        if t.engagement_pct[0] == 0
            || t.engagement_pct[0] >= t.engagement_pct[1]
            || t.engagement_pct[1] > 100
        {
            return Err(TuningError::Ron("invalid engagement range band".into()));
        }
        if t.impact.cells_per_tick == 0
            || t.impact.jobs_per_tick == 0
            || t.impact.max_pending == 0
            || t.impact.detach_work_per_tick == 0
            || t.impact.detach_jobs_per_tick == 0
            || t.impact.motion_pct >= 100
            || t.impact.work_kj_m3.contains(&0)
        {
            return Err(TuningError::Ron(
                "impact work and budgets must be positive".into(),
            ));
        }
        for c in [&t.tracked, &t.walking] {
            if c.gait.is_some_and(|g| g.body_sway_pct > 100 || g.lane_duty_pct > 100) {
                return Err(TuningError::Ron("invalid walking body inertia".into()));
            }
            if !(0..=1000).contains(&c.contact_cm)
                || !(1..=300).contains(&c.approach_pct)
                || !(1..=100).contains(&c.settle_pct)
                || !(0..=100).contains(&c.settle_tilt_pct)
            {
                return Err(TuningError::Ron(
                    "contact length and approach slope out of range".into(),
                ));
            }
        }
        let b = &t.blast;
        if !(1..=4).contains(&b.cell)
            || b.samples_per_tick == 0
            || b.wave_pops_per_tick == 0
            || b.edits_per_tick == 0
            || b.max_pending == 0
            || b.max_pending > 64
            || b.max_claims == 0
            || b.max_fragments == 0
            || b.max_flying == 0
            || b.max_flying > b.max_fragments
            || b.max_fragments
                .checked_add(b.max_resting_fragments)
                .is_none()
            || b.pile_cell == 0
            || !(1..=4).contains(&b.fragment_box)
            || b.resistance_per_strength == 0
            || b.fracture_kj_m3_per_strength == 0
            || b.density_kg_m3_per_density == 0
            || b.body_energy_pct > 100
            || b.body_resistance_ppm == 0
            || b.motion_pct >= 100
            || b.scatter_pct > 100
            || b.speed_min_pct > 100
            || b.small_piece_pct > 100
            || b.lift_pct > 100
            || b.max_speed_mm_s == 0
            || b.max_speed_mm_s > 120000
            || b.drag_pct > 100
            || b.bounce_pct >= 100
            || b.friction_pct > 100
            || b.sleep_mm_s == 0
            || b.rest_check_ticks == 0
            || b.push_up_pct > 100
            || b.contact_deform_pct > 100
        {
            return Err(TuningError::Ron(
                "invalid blast domain, energy or work budgets".into(),
            ));
        }
        let sp = &b.section_push;
        if sp.min_mass_kg == 0
            || sp.mass_ratio == 0
            || !(1..=100).contains(&sp.max_woken_mass_pct)
            || !(100..=1000).contains(&sp.energy_cost_pct)
            || sp.min_speed_1024 == 0
            || sp.min_speed_1024 > 65536
            || sp.scatter_permille > 2000
            || sp.splash_permille > 2000
            || sp.carry_permille > 3000
            || sp.lift_permille > 2000
            || !(1..=4000).contains(&sp.speed_cap_permille)
            || sp.max_movers > 256
            || sp.max_candidates == 0
            || sp.max_candidates > 512
            || sp.max_wakes_per_mover > 256
            || sp.max_wakes_per_tick > 512
            || sp.flight_reserve_div == 0
            || sp.flight_reserve_max > 1024
        {
            return Err(TuningError::Ron(
                "invalid section push balance or work budgets".into(),
            ));
        }
        Ok(t)
    }

    /// Пределы хода по виду ходовой.
    pub fn chassis(&self, k: ChassisKind) -> &Chassis {
        match k {
            ChassisKind::Tracked => &self.tracked,
            ChassisKind::Walking => &self.walking,
        }
    }
}

/// Прочитать файл настроек тика.
pub fn load_tuning(path: &std::path::Path) -> Result<Tuning, TuningError> {
    let s = std::fs::read_to_string(path).map_err(|e| TuningError::Io(e.to_string()))?;
    Tuning::from_ron(&s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_inertia_loads_stock_preserves_legacy_and_rejects_invalid_share() {
        let stock = include_str!("../../../data/sim.ron");
        assert_eq!(Tuning::from_ron(stock).unwrap().walking.gait.unwrap().lane_duty_pct,50);
        assert_eq!(Tuning::from_ron(&stock.replace("            lane_duty_pct: 50,", "")).unwrap().walking.gait.unwrap().lane_duty_pct,0);
        assert!(Tuning::from_ron(&stock.replace("lane_duty_pct: 50","lane_duty_pct: 101")).is_err());
        assert_eq!(Tuning::from_ron(stock).unwrap().walking.gait.unwrap().body_sway_pct,18);
        let legacy = stock.replace("            body_sway_pct: 18,", "");
        assert_ne!(legacy,stock);
        assert_eq!(Tuning::from_ron(&legacy).unwrap().walking.gait.unwrap().body_sway_pct,0);
        for invalid in ["body_sway_pct: 101", "body_sway_pct: -1", "body_sway_pct: 256"] {
            assert!(Tuning::from_ron(&stock.replace("body_sway_pct: 18",invalid)).is_err());
        }
        let spider = include_str!("../../../data/spider.ron");
        assert_eq!(crate::spider::Tuning::from_ron(spider).unwrap().chassis.gait.unwrap().body_sway_pct,15);
        assert!(crate::spider::Tuning::from_ron(&spider.replace("body_sway_pct: 15","body_sway_pct: 101")).is_err());
    }

    /// **Пропущенное поле — ошибка, а не ноль.** Значение по умолчанию
    /// у числа тика означало бы, что оно всё-таки живёт в коде.
    #[test]
    fn a_missing_field_is_an_error() {
        let full = include_str!("../../../data/sim.ron");
        assert!(Tuning::from_ron(full).is_ok(), "полный файл не разобрался");
        let cut = full.replace("max_step:", "// max_step:");
        assert!(
            cut != full,
            "в файле нет поля max_step — тест ничего не режет"
        );
        assert!(
            Tuning::from_ron(&cut).is_err(),
            "файл без max_step разобрался: у поля есть умолчание"
        );
    }

    /// Файл в репозитории — тот, по которому идёт игра, и он обязан
    /// быть осмысленным. Ноль высоты юнита или нулевая клетка означают
    /// деление на ноль в первом же тике.
    #[test]
    fn the_shipped_file_is_sane() {
        let t = Tuning::from_ron(include_str!("../../../data/sim.ron")).expect("data/sim.ron");
        assert!(t.unit_height > 0 && t.nav_cell > 0);
        assert!(t.max_bodies > 0 && t.max_target_searches > 0);
        assert!(t.retarget_period > 0);
        assert!(t.separation > 0 && t.range > 0);
        assert!(t.max_shots > 0 && t.shot_hit_radius > 0);
        assert!(t.gravity > 0, "без тяготения ничто не падает");
        assert!(t.flow_cells_per_tick > 0 && t.flow_scan_per_tick > 0);
        assert!(t.flow_sectors_per_tick > 0);
        assert!(t.max_materialize_per_tick > 0);
        assert!(t.max_body_cells > 0);
        assert!(
            t.max_orders_per_tick > 0,
            "нулевой потолок приказов — приказы не применяются"
        );
        assert!(
            t.order_arrive > t.separation,
            "радиус прихода не больше расталкивания: дошедших не будет"
        );
        assert!(t.dig_radius > 0, "нулевой забой ничего не снимает");
    }

    /// **Числа экономики осмысленны, и главный сток включён.**
    ///
    /// `docs/07-economy.md`: «выход переработки меньше единицы... обязан
    /// быть включён с самого начала, иначе бот-против-бота на 10 000
    /// тиков будет мерить вырожденный режим и показывать зелёное».
    /// Единичный выход — это ровно отсутствие стока, и поймать его
    /// обязан тест, а не наблюдение.
    #[test]
    fn the_economy_numbers_are_sane_and_the_day_one_sink_is_on() {
        let t = Tuning::from_ron(include_str!("../../../data/sim.ron")).expect("data/sim.ron");
        assert!(
            t.base_store > 0,
            "без начального потолка выкопанное некуда класть"
        );
        assert!(
            t.work_reach > t.order_arrive,
            "до склада надо подъехать ближе, чем юнит вообще умеет подходить"
        );
        assert!(t.refine_den > 0 && t.refine_num > 0);
        assert!(
            t.refine_num < t.refine_den,
            "выход переработки {}/{} не меньше единицы — стока нет, партия не кончится",
            t.refine_num,
            t.refine_den
        );
        assert!(t.breach_loss_den > 0);
        assert!(
            t.breach_loss_num < t.breach_loss_den,
            "при разрушении теряется всё содержимое — реклеймить нечего"
        );
        assert!(
            t.max_dock_searches > 0,
            "нулевой потолок поисков — краулер не найдёт склад"
        );
        assert!(
            t.max_build_queue > 0,
            "нулевая очередь завода — заказать нечего"
        );
    }

    /// **Числа хода осмысленны, и виды ходовой различаются.**
    ///
    /// Два одинаковых набора означали бы, что «пределы по видам»
    /// объявлены и не сделаны: ветка второго вида никогда не даёт
    /// другого результата, и хеш этого не замечает (ADR-169, ADR-220).
    #[test]
    fn both_chassis_are_sane_and_actually_differ() {
        let t = Tuning::from_ron(include_str!("../../../data/sim.ron")).expect("data/sim.ron");
        for (name, c) in [("гусеничная", t.tracked), ("шагающая", t.walking)] {
            assert!(c.mass > 0, "{name}: машина без массы");
            assert!(
                c.density > 0,
                "{name}: плотность ноль — тело ничего не весит"
            );
            assert!(c.thrust > 0, "{name}: без тяги машина не трогается");
            assert!(c.brake > 0, "{name}: без торможения машина не встаёт");
            assert!(
                c.turn > 0 && c.turn <= 3600,
                "{name}: угловая скорость {}",
                c.turn
            );
            assert!(
                c.pivot > 90 && c.pivot < 180,
                "{name}: порог разворота {} — при девяноста и меньше диагональ поля \
                 превращается в череду остановок",
                c.pivot
            );
            assert!(
                (0..=100).contains(&c.pivot_speed),
                "{name}: ход в развороте {}%",
                c.pivot_speed
            );
            assert!(c.climb > 0 && c.climb <= 100, "{name}: подъём {}", c.climb);
            assert!(c.descend >= 100, "{name}: под гору не медленнее ровного");
            assert!(
                c.inertia > 0 && c.support_z_cm > 0,
                "{name}: доворот без плеча"
            );
            if let Some(g) = c.gait {
                assert!(g.stride_cm > 0, "{name}: шаг нулевой длины");
                assert!(
                    g.duty_pct > 0 && g.duty_pct <= 100,
                    "{name}: доля опоры {}",
                    g.duty_pct
                );
                assert!(g.lift_cm >= 0);
                assert!(
                    g.offset_pct.iter().all(|o| (0..100).contains(o)),
                    "{name}: сдвиг фазы вне цикла: {:?}",
                    g.offset_pct
                );
            }
        }
        assert_ne!(
            t.tracked, t.walking,
            "виды ходовой заданы одинаково — разницы по видам нет"
        );
        // Гусеничная идёт дугой, шагающая крутится на месте — и только
        // у шагающей есть походка. Это разница видов, а не оформление.
        assert!(
            t.tracked.pivot_speed > 0,
            "гусеничная разворачивается на месте"
        );
        assert_eq!(t.walking.pivot_speed, 0, "шагающая не крутится на месте");
        assert!(
            t.tracked.gait.is_none() && t.walking.gait.is_some(),
            "походка не у той ходовой"
        );
    }
}

#[cfg(test)]
mod resting_pool_compatibility {
    #[test]
    fn omitted_resting_budget_preserves_legacy_data_policy() {
        let data = include_str!("../../../data/sim.ron");
        let stock = super::Tuning::from_ron(data).unwrap();
        assert!(stock.blast.max_resting_fragments > 0);
        let legacy = data.replace(", max_resting_fragments: 131072", "");
        assert_eq!(
            super::Tuning::from_ron(&legacy)
                .unwrap()
                .blast
                .max_resting_fragments,
            0
        );
    }
}

#[cfg(test)]
mod resting_pool_bounds {
    #[test]
    fn combined_storage_budget_must_fit_the_fragment_index() {
        let data = include_str!("../../../data/sim.ron");
        let invalid = data.replace(
            "max_resting_fragments: 131072",
            "max_resting_fragments: 4294967295",
        );
        assert!(super::Tuning::from_ron(&invalid).is_err());
    }
}

#[cfg(test)]
mod section_push_tuning_tests {
    use super::{SectionPush, Tuning};

    #[test]
    fn section_push_defaults_override_and_bounds_validate() {
        let stock_ron = include_str!("../../../data/sim.ron");
        let stock = Tuning::from_ron(stock_ron).unwrap();
        assert_eq!(stock.blast.section_push, SectionPush::default());

        let with_override = stock_ron.replace(
            "contact_min_mm_s: 1500,",
            "contact_min_mm_s: 1500, section_push: (min_mass_kg: 150, energy_cost_pct: 150),",
        );
        assert_ne!(with_override, stock_ron);
        let custom = Tuning::from_ron(&with_override).unwrap();
        assert_eq!(custom.blast.section_push.min_mass_kg, 150);
        assert_eq!(custom.blast.section_push.energy_cost_pct, 150);
        assert_eq!(
            custom.blast.section_push.mass_ratio,
            SectionPush::default().mass_ratio
        );

        for bad in [
            "min_mass_kg: 0",
            "mass_ratio: 0",
            "max_woken_mass_pct: 0",
            "max_woken_mass_pct: 101",
            "energy_cost_pct: 99",
            "energy_cost_pct: 1001",
            "min_speed_1024: 0",
            "min_speed_1024: 65537",
            "scatter_permille: 2001",
            "splash_permille: 2001",
            "carry_permille: 3001",
            "lift_permille: 2001",
            "speed_cap_permille: 0",
            "speed_cap_permille: 4001",
            "max_movers: 257",
            "max_candidates: 0",
            "max_candidates: 513",
            "max_wakes_per_mover: 257",
            "max_wakes_per_tick: 513",
            "flight_reserve_div: 0",
            "flight_reserve_max: 1025",
        ] {
            let ron = stock_ron.replace(
                "contact_min_mm_s: 1500,",
                &format!("contact_min_mm_s: 1500, section_push: ({bad}),"),
            );
            assert!(Tuning::from_ron(&ron).is_err(), "expected err for {bad}");
        }
    }
}
