**Русский** · [[English|ctx-Reference]]

Всё, что скрипт может прочитать (**Ч**) и поменять (**М**). Если у объекта нет нужного компонента, поле равно `()`.

Поля и функции из разделов **«Любой объект»** есть и у `ctx`, и у номера другого объекта: `ctx.position`, `enemy.position`. Остальные — только у `ctx`.

## Любой объект: место

| Поле | | Что это |
| --- | --- | --- |
| `ctx.x`, `ctx.y`, `ctx.z`, `ctx.position` | ЧМ | положение в мире, до 100 000 в каждую сторону |
| `ctx.yaw` | ЧМ | поворот вокруг Y в градусах от того, что стоит в сцене |
| `ctx.rotation`, `ctx.orientation` | ЧМ | углы в градусах; кватернион |
| `ctx.scale` | ЧМ | размер, `vec3` или число; коллайдер растёт вместе с объектом |
| `ctx.local_position`, `ctx.local_rotation`, `ctx.local_scale` | ЧМ | то же относительно родителя |
| `ctx.forward` | ЧМ | куда смотрит |
| `ctx.right`, `ctx.up` | Ч | вправо и вверх от него |

| Функция | Что делает |
| --- | --- |
| `translate(v)`, `translate_local(v)` | сдвинуть по осям мира; по своим |
| `rotate(углы)`, `rotate_around(точка, ось, градусы)` | повернуть |
| `teleport(точка)` | оказаться в другом месте сразу, без сглаживания пути |
| `look_at(кто или точка)` | повернуться к |
| `distance_to(кто или точка)`, `direction_to(…)` | расстояние и направление |
| `to_world(точка)`, `to_local(точка)`, `direction_to_world(v)`, `direction_to_local(v)` | перевод координат |

## Любой объект: кто он

| Поле | | Что это |
| --- | --- | --- |
| `ctx.id` | Ч | номер |
| `ctx.name`, `ctx.tag` | ЧМ | имя и тег |
| `ctx.smooth` | ЧМ | показывать ли объект в пути между тактами; сначала `true` |
| `ctx.active` | ЧМ | включён ли сам |
| `ctx.in_game` | Ч | в игре ли сейчас: включён сам и все родители |
| `ctx.parent` | ЧМ | номер родителя или `-1` |
| `ctx.root`, `ctx.children` | Ч | самый верхний родитель; список детей |

| Функция | Что делает |
| --- | --- |
| `child("Имя")`, `is_child_of(id)` | ребёнок на любой глубине или `-1`; внутри ли |
| `set_active(true)` | включить или выключить прямо сейчас |
| `destroy()`, `destroy(секунды)` | уничтожить |
| `component("Скрипт")`, `has_script("Скрипт")` | данные скрипта или `()`; есть ли он |
| `invoke("функция", значение)` | вызвать сейчас и получить ответ |
| `send("функция", значение)` | послать сообщение |

## Любой объект: вид, звук, частицы

| Поле | | Что это |
| --- | --- | --- |
| `ctx.visible` | ЧМ | рисуется ли сам объект: меш, спрайт, плитки, текст в мире, частицы, линии и другие эффекты. Детей, коллайдера и света не касается; всё сразу прячет `active` |
| `ctx.in_front` | ЧМ | рисовать объект и всё, что под ним, поверх мира: руки и оружие не уходят в стены |
| `ctx.color` | ЧМ | цвет поверх материала |
| `ctx.emission` | ЧМ | свечение вместо свечения материала, `color(r, g, b)`, части до 16; `()` — как у материала |
| `ctx.mesh` | ЧМ | меш из `ctx.create_mesh`; `()` — меш объекта в сцене |
| `ctx.collider_mesh` | ЧМ | меш, с которым объект сталкивается; `()` — ни с чем |
| `ctx.collider_ready` | Ч | коллайдер уже такой, как меш сейчас |
| `ctx.light_on`, `ctx.light_color`, `ctx.light_intensity`, `ctx.light_range`, `ctx.light_angle` | ЧМ | свет |
| `ctx.fov`, `ctx.background` | ЧМ | камера: угол обзора, 1…179 градусов (что за ними, станет ближним из них); цвет фона, `()` — небо |
| `ctx.front_fov` | ЧМ | камера: угол обзора для того, что рисуется поверх мира; `()` — такой же, как у мира |
| `ctx.model`, `ctx.material` | ЧМ | модель и материал вместо своих; `()` — свои |
| `ctx.clip` | ЧМ | звуковой файл источника вместо своего |
| `ctx.volume`, `ctx.pitch` | ЧМ | источник звука: громкость 0…1, высота 0.1…3 |
| `ctx.sound_group` | ЧМ | группа источника звука: `"sounds"`, `"music"`, `"voice"` или своя |

Просьбы можно писать функцией `other.play_sound()` или полем `ctx.play_sound = true`:

| Просьба | Что делает |
| --- | --- |
| `ctx.play_sound`, `ctx.stop_sound` | источник звука |
| `play_one_shot()`, `play_one_shot(громкость)` | тот же звук ещё раз, поверх играющего |
| `ctx.play_particles`, `ctx.stop_particles`, `ctx.emit_particles` | частицы; последней — сколько, до 2000 |
| `ctx.play_animation`, `ctx.stop_animation` | клип аниматора: `play_animation("Run")`; плавно, за 0.2 секунды: `play_animation("Run", 0.2)` |
| `play_animation("Reload", 0.1, #{ layer: "Upper" })` | клип с настройками: `layer`, `speed`, `looping`, `time`, `restart`, `hold`. `true`, если клип заиграл; `false`, если такого нет или он ещё читается. Подробно: [[Анимация в скриптах|Анимация-в-скриптах]] |
| `stop_animation("Upper")`, `stop_animation("Upper", 0.2)` | остановить слой, плавно за 0.2 секунды |
| `set_animation_layer("Upper", #{ bones: ["Spine"] })` | создать слой или изменить: `bones`, `weight`, `additive`, `looping` |
| `animation_layer("Upper")` | что играет слой: `clip`, `state`, `time`, `duration`, `playing`, `weight`, `share`; `()` — слоя нет |
| `add_animation("Weapons/Reload.aanim")` | добавить аниматору клип из файла. Читается в фоне; `true`, когда клип есть |
| `set_animation("speed", 2.0)`, `animation_value("speed")` | задать и прочитать параметр [[графа состояний\|Граф-состояний]] |
| `ctx.animation` | что играет аниматор: `clip`, `state` (состояние графа или `()`), `time`, `duration`, `playing`, `fading` (идёт переход); `()` — аниматора нет |
| `set_ik("left_hand", #{ target: grip })` | держать кисть или ступню в точке, голову — взглядом на неё: `position` или `target`, `rotation`, `weight` 0…1; `()` — отпустить. Части: `left_hand`, `right_hand`, `left_foot`, `right_foot`, `head` |
| `set_shape("Smile", 0.8)`, `shape("Smile")` | задать и прочитать форму меша (мимику): 1 — вся форма, допускается −10…10; `()` — такой формы нет |
| `on_animation_event(ctx, event)` | функция скрипта: клип дошёл до события. `event`: `name`, `value`, `clip`, `time`, `layer`, `object` |
| `ctx.animation_speed` | скорость аниматора со всеми слоями, −10…10; читается и меняется |
| `ctx.play_video`, `ctx.pause_video`, `ctx.stop_video` | видеоплеер. Видео на плоскости камеры видно от запуска до `stop_video`, на паузе и в конце стоит последний кадр; у выключенного объекта его нет |
| `ctx.play_timeline`, `ctx.pause_timeline`, `ctx.stop_timeline` | таймлайн |

Только читаются: `ctx.video_time`, `ctx.video_length`, `ctx.video_playing`, `ctx.timeline_time`, `ctx.timeline_length`, `ctx.timeline_playing`. Метка на дорожке «Сигнал» вызывает `on_signal(ctx, name)`.

## Любой объект: физика

| Поле | | Что это |
| --- | --- | --- |
| `ctx.has_body`, `ctx.dynamic` | Ч | есть ли коллайдер; есть ли «Физическое тело» |
| `ctx.vx`, `ctx.vy`, `ctx.vz`, `ctx.velocity` | ЧМ | скорость, м/с. Кинематическое тело она не двигает: Консоль предупредит один раз |
| `ctx.angular_velocity` | ЧМ | вращение, градусов в секунду |
| `ctx.kinematic`, `ctx.trigger`, `ctx.freeze_rotation` | ЧМ | двигает скрипт, а не физика («Кинематик»); триггер; не вращается |
| `ctx.mass`, `ctx.gravity_scale`, `ctx.damping`, `ctx.angular_damping` | ЧМ | масса, гравитация, торможение |
| `ctx.friction`, `ctx.bounciness` | ЧМ | трение и упругость, 0…1 |
| `ctx.layers` | ЧМ | слои коллайдера, число-маска |
| `ctx.is_grounded`, `ctx.controller_velocity` | Ч | контроллер персонажа |
| `ctx.controller_height`, `ctx.controller_center` | ЧМ | рост и центр контроллера персонажа; с новым ростом ноги остаются на месте |
| `ctx.controller_snap` | ЧМ | высота прижима контроллера: на сколько метров он сам опускается за землёй, когда идёт вниз; 0 — не опускается |
| `ctx.controller_fits(рост)` | | хватит ли места встать с таким ростом |
| `ctx.motor_torque`, `ctx.brake_torque`, `ctx.steer_angle` | ЧМ | машина: мотор, тормоз, руль |
| `ctx.rpm`, `ctx.wheel_grounded` | Ч | колесо |

Функции: `add_force(v)`, `add_force(v, режим)`, `add_impulse(v)`, `add_impulse_at(v, точка)`, `add_torque(v)`, `add_explosion(сила, центр, радиус)`, `move_by(v)` — сдвинуть контроллер персонажа. Подробно: [[Физика в скриптах|Физика-в-скриптах]].

## Любой объект: поиск пути

| Поле | | Что это |
| --- | --- | --- |
| `ctx.destination` | ЧМ | куда идти: точка, номер объекта или `()` |
| `ctx.remaining_distance`, `ctx.has_path` | Ч | сколько осталось; идёт ли (пока путь ищется — по прямой и да). Если до цели не дойти, агент идёт как можно ближе, и там `has_path` станет `false` |
| `ctx.on_navmesh`, `ctx.on_link`, `ctx.agent_speed` | Ч | на полу ли; на переходе ли; скорость |

Функции: `go_to(куда)`, `stop()`.

## Любой объект: интерфейс

| Поле | | Что это |
| --- | --- | --- |
| `ctx.text` | ЧМ | текст компонента «Текст» или «Текст в мире» |
| `ctx.value` | ЧМ | значение флажка, ползунка, полосы прокрутки, выпадающего списка, поля ввода |
| `ctx.alpha`, `ctx.shader_values` | ЧМ | у меша: насколько непрозрачен, 0…1; до четырёх чисел для [[своего шейдера|Материалы-и-шейдеры]] |
| `ctx.typing` | ЧМ | поле ввода: набирают ли в нём сейчас; `true` начинает ввод без щелчка, `false` заканчивает |
| `ctx.color`, `ctx.alpha` | ЧМ | цвет картинки или текста; непрозрачность 0…1: своя, а у «Группы холста» — всех, кто внутри |
| `ctx.picture`, `ctx.fill` | ЧМ | файл картинки; какая её часть видна, 0…1 (вид «Заполненная») |
| `ctx.interactable` | ЧМ | можно ли нажать элемент; у «Группы холста» — всех, кто внутри |
| `ctx.font`, `ctx.font_size` | ЧМ | файл шрифта `.ttf` или `.otf`, `""` — встроенный; размер |
| `ctx.ui_position`, `ctx.ui_size`, `ctx.ui_scale`, `ctx.ui_rotation` | ЧМ | место относительно якорей, размер, масштаб (`[x, y]`), поворот в градусах |
| `ctx.ui_anchors` | ЧМ | якоря `[слева, снизу, справа, сверху]`, 0…1 |
| `ctx.ui_text`, `ctx.ui_show`, `ctx.ui_value` | М | документ интерфейса: `#{score: "10"}`, `#{menu: false}`, `#{health: 50}` |

## Скрипт и время

| Поле | | Что это |
| --- | --- | --- |
| `ctx.fields` | ЧМ | [[поля из инспектора|Поля-в-инспекторе]] |
| `ctx.state` | ЧМ | память этого компонента |
| `ctx.globals` | ЧМ | общая память всех скриптов; `ctx.globals.status` видно в заголовке окна |
| `ctx.enabled`, `ctx.slot` | ЧМ, Ч | включён ли скрипт; который по счёту на объекте |
| `ctx.dt`, `ctx.time` | Ч | секунд за такт и с начала игры |
| `ctx.time_scale` | ЧМ | скорость игры: 0.5 вдвое медленнее, 0 пауза |
| `ctx.fog` | ЧМ | туман: `ctx.fog = #{ density: 0.02, color: color(0.6, 0.7, 0.8) }`, `ctx.fog.enabled = false`; ещё `kind`, `start`, `end`: [[Материалы и шейдеры\|Материалы-и-шейдеры]] |
| `ctx.game_values` | ЧМ | 16 чисел для всех своих шейдеров сразу: [[Материалы и шейдеры|Материалы-и-шейдеры]] |
| `ctx.real_time`, `ctx.frame` | Ч | секунды и такты, которые идут и на паузе |

| Функция | Что делает |
| --- | --- |
| `ctx.after(секунды, "функция")`, `ctx.every(секунды, "функция")` | позвать позже; звать снова и снова. Третьим можно дать значение |
| `ctx.run("функция")` | выполнять по шагам |
| `ctx.cancel("функция")`, `ctx.cancel_all()`, `ctx.is_waiting("функция")` | отменить; ждёт ли |
| `print(x)`, `warn(x)`, `error(x)`, `debug(x)` | написать в консоль |
| `ctx.draw_line(a, b)`, `ctx.draw_ray(a, v)` | линия для проверки; ещё можно дать цвет и секунды. Видна только в редакторе, стены её закрывают |

## Приложение

| Поле | | Что это |
| --- | --- | --- |
| `ctx.fullscreen` | ЧМ | игра на весь экран |
| `ctx.window_size` | ЧМ | размер окна `[ширина, высота]` в пикселях, от 320×200 |
| `ctx.vsync` | ЧМ | кадры ждут монитора, сначала `true` |
| `ctx.master_volume` | ЧМ | громкость всех звуков, 0…1 |
| `ctx.group_volume("music")`, `ctx.set_group_volume("music", 0.5)` | ЧМ | громкость группы звуков, 0…1. Громкость звука — его собственная, умноженная на группу и общую |
| `ctx.fps_limit` | ЧМ | предел кадров в секунду, 10…1000; `0` — без предела |
| `ctx.fps` | Ч | сколько кадров в секунду на самом деле, среднее за полсекунды |
| `ctx.shadow_quality` | ЧМ | тени солнца: `0` нет, `1` низкие, `2` обычные, `3` высокие |
| `ctx.antialiasing` | ЧМ | сглаживание краёв (MSAA): `0` нет, `2`, `4`, `8` точек на пиксель. Пока игрок не выбрал, как в сцене: окно **Освещение → Качество**, там сначала 4. Чего видеокарта не умеет, то заменяется меньшим |
| `ctx.texture_quality` | ЧМ | картинки материалов вдали и под углом: `0` как есть, рябят; `1` уменьшенные копии; `2` обычное, чёткие и под углом; `3` лучшее |
| `ctx.shadow_distance` | ЧМ | дальность теней 5…1000 м; `()` — как у света в сцене |
| `ctx.date` | Ч | местные дата и время: `#{year, month, day, hour, minute, second, weekday}`, понедельник — 1 |
| `ctx.unix_time` | Ч | секунд с 1970 года, целое число |

Что выбрано, сохраняется само и действует при следующем запуске. Окно меняется только в собранной игре. Подробно: [[Экран настроек|Рецепты]].

Сеть: `ctx.net`, `ctx.net_host(…)`, `ctx.net_connect(…)`, `ctx.net_disconnect(…)`, `ctx.net_send(…)`, `ctx.net_send_fast(…)`, `ctx.net_send_all(…)`, `ctx.net_send_all_fast(…)`, `ctx.net_ping(…)`; списки: `to_bytes()`, `to_ints()`, `to_floats()`, `to_text()`. Подробно: [[Сеть]].

## Другие объекты

| Функция | Ответ |
| --- | --- |
| `ctx.find("Имя")`, `ctx.find_all("Имя")` | номер или `-1`; список |
| `ctx.find_tag("тег")`, `ctx.find_all_tag("тег")` | по тегу |
| `ctx.find_script("Скрипт")`, `ctx.find_all_scripts("Скрипт")` | у кого есть скрипт |
| `ctx.exists(id)` | не уничтожен ли |
| `ctx.instantiate(префаб или номер, точка, поворот, родитель)` | номер нового объекта или `-1` |
| `ctx.create_object("Имя", точка, родитель)` | пустой объект |
| `ctx.prepare_prefab(префаб, число)` | приготовить экземпляры в фоне |
| `id.add_component(имя, поля)`, `id.set_component(имя, поля)`, `id.remove_component(имя)` | добавить, изменить, убрать компонент |
| `id.component_settings(имя)`, `id.has_component(имя)` | поля компонента; есть ли он |
| `id.enable_component(имя, да/нет)`, `id.component_enabled(имя)` | включить и выключить; включён ли |
| `ctx.prefabs_left(префаб)` | сколько ещё можно создать |
| `ctx.broadcast("функция", значение)` | вызвать у всех |

Подробно: [[Объекты из скрипта|Объекты-из-скрипта]], [[Скрипты вместе|Скрипты-вместе]]. Старый способ `ctx.nodes` и `position_of(ctx.nodes, id)` тоже работает.

## Касания и лучи

| Поле | | Что это |
| --- | --- | --- |
| `ctx.touching`, `ctx.entered`, `ctx.exited` | Ч | кого касается; кого начал и перестал касаться |
| `ctx.contact` | Ч | внутри `on_…enter`: `#{id, point, normal, depth, velocity}` или `()` |
| `ctx.move`, `ctx.simple_move` | М | контроллер персонажа: сдвиг за такт; скорость |
| `ctx.add_force`, `ctx.add_torque` | М | сила на этот такт, как функции выше |

Функции: `ctx.contact_with(id)`, `ctx.raycast(…)`, `ctx.raycast_all(…)`, `ctx.sphere_cast(…)`, `ctx.overlap_sphere(…)`, `ctx.can_see(id)`.

## Ввод

| Поле | | Что это |
| --- | --- | --- |
| `ctx.input_x`, `ctx.input_z` | Ч | движение, от −1 до 1 |
| `ctx.input`, `ctx.pressed`, `ctx.released` | Ч | действия: `ctx.pressed.fire` |
| `ctx.actions`, `ctx.listening` | Ч | имена действий; ждёт ли игра клавишу |
| `ctx.typed` | Ч | буквы, набранные с прошлого такта, в раскладке игрока; пусто, пока набирают в поле ввода |
| `ctx.mouse`, `ctx.mouse_x`, `ctx.mouse_y` | Ч | мышь в пикселях от левого верхнего угла |
| `ctx.mouse_dx`, `ctx.mouse_dy`, `ctx.scroll` | Ч | движение мыши и колесо за такт |
| `ctx.cursor_visible`, `ctx.cursor_locked` | ЧМ | виден ли курсор; заперт ли в окне |
| `ctx.player`, `ctx.joined`, `ctx.device` | Ч | игрок этого объекта и его устройство |
| `ctx.join_player` | М | добавить игрока: 0 клавиатура, 1–4 геймпады |
| `ctx.hovered`, `ctx.selected` | Ч | объект под курсором; выбранный |
| `ctx.select` | М | выбрать объект; `-1` снимает выбор |
| `ctx.screen`, `ctx.rect` | Ч | размер экрана; место элемента интерфейса `[x, y, ширина, высота]` |

Функции: `ctx.key(имя)`, `ctx.key_down(имя)`, `ctx.key_up(имя)`, `ctx.mouse_button(n)`, `ctx.mouse_down(n)`, `ctx.mouse_up(n)`, `ctx.mouse_hit()`, `ctx.mouse_ray()`, `ctx.screen_ray(x, y)`, `ctx.to_screen(точка)`. Подробно: [[События и ввод|События-и-ввод]].

Клавиши действий: `ctx.bindings(действие)`, `ctx.set_bindings(действие, клавиши)`, `ctx.reset_bindings(действие)`, `ctx.key_actions(клавиша)`, `ctx.key_title(клавиша, "ru")`, `ctx.listen_key(секунды)`, `ctx.stop_listening()`. Подробно: [[Назначение клавиш|Назначение-клавиш]].

`ctx.mouse_ray()` и `ctx.screen_ray(x, y)` возвращают `()`, пока у игры нет картинки: в первом такте, в `start` и в сцене, которую считают без окна и камеры. `ctx.mouse_hit()` возвращает `()` и тогда, когда под мышью пусто. Проверяйте: `let ray = ctx.mouse_ray(); if ray != () { … }`. Проверка `project check` ставит мышь в середину кадра главной камеры, и луч там есть со второго такта.

## Игра целиком

| | Что делает |
| --- | --- |
| `ctx.get_module("Modules/a.wasm")` | быстрый модуль: `run`, `start`, `restart`, `stopped`: [[Быстрый код|Быстрый-код]] |
| `ctx.shift_world(вектор)` | сдвинуть весь мир разом, без рывка: [[Основы скриптов|Скрипты]] |
| `ctx.prepare_material("Materials/Water.amat")` | загрузить материал и собрать его шейдер заранее, в фоне; `true`, когда готов: [[Материалы и шейдеры|Материалы-и-шейдеры]] |
| `ctx.memory_used`, `ctx.memory_limit` | сколько байт заняли списки и меши; сколько можно: [[Меши из кода|Меши-из-кода]] |
| `ctx.in_background(fast, "функция", [значения], "готово")` | работа в фоне; работа из `start` имеет `done`, `result`, `error`, `cancel` |
| `ctx.create_mesh(#{ vertices, indices, … })` | сделать меш: [[Меши из кода|Меши-из-кода]] |
| `ctx.build_nav_mesh()`, `ctx.build_nav_mesh(центр, размер)` | перестроить сетку навигации в фоне; последним можно дать функцию, которую вызвать; у работы есть `done`: [[Физика в скриптах|Физика-в-скриптах]] |
| `ctx.add_scene("Scenes/Cave", точка, "функция")` | загрузить сцену поверх этой; у неё есть `progress`, `ready`, `root`, `error`, `unload` |
| `ctx.load_scene("Scenes/Level2")` | перейти на другую сцену проекта; она готовится в фоне, а нынешняя идёт до самой смены |
| `ctx.loading_scene` | имя сцены, которая готовится, или `()` |
| `ctx.save("имя", значение)`, `ctx.load("имя", запасное)` | записать на диск и прочитать; списки `bytes`, `ints`, `floats` — любого размера, в фоне |
| `ctx.has_save("имя")`, `ctx.delete_save("имя")`, `ctx.delete_all_saves()` | есть ли; удалить |
| `ctx.quit()` | закончить игру |
| `ctx.destroy` | М: `true` уничтожает объект скрипта |

## Без ctx

`vec3`, `color`, `hsv`, `euler`, `angle_axis`, `look_rotation`, `lerp`, `slerp`, `inverse_lerp`, `remap`, `clamp`, `clamp01`, `move_towards`, `smooth_damp`, `smoothstep`, `delta_angle`, `lerp_angle`, `move_towards_angle`, `repeat`, `ping_pong`, `noise`, `distance`, `dot`, `cross`, `normalize`, `angle`, `reflect`, `project`, `project_on_plane`, `clamp_length`, `random`, `random_int`, `random_of`, `random_direction`, `random_in_sphere`, `random_in_circle`, `random_seed`: [[Векторы и математика|Векторы-и-математика]].

Списки чисел `floats`, `ints`, `bytes`: `fill`, `append`, `write`, `slice`, `copy`, `resize`, `clear`, `to_array`, `kind`. Меш: `set`, `update`, `update_indices`, `free`, `vertex_count`, `index_count`, `bounds_min`, `bounds_max`, `freed`: [[Меши из кода|Меши-из-кода]].

Списки: `len`, `push`, `pop`, `remove`, `contains`, `sort`, `map`, `filter`. Карты: `keys`, `values`, `contains`, `remove`. Текст: `len`, `to_upper`, `split`, `contains`, `replace`. Вектор в список: `to_array`.

## Пределы

| Что | Сколько |
| --- | --- |
| Скриптов на объекте / в сцене | 32 / 8192 |
| Размер файла скрипта | 256 КБ |
| Операций за один вызов функции | 10 000 000, меняется: **Файл › Настройки сборки › Операций за вызов** |
| Функций в одном файле | 256 |
| Записей в `ctx.state` / значений в них | 256 / 16 384 |
| Имя в `ctx.state`, `ctx.fields`, `ctx.globals` и в словарях внутри них | 64 буквы любого алфавита |
| Таймеров / сообщений в очереди | 4096 / 4096 |
| Экземпляров одного префаба | 2000 |
| Сохранённых значений / размер одного | 1024 / 64 КБ; списки `bytes`, `ints`, `floats` вместе до 512 МиБ |
