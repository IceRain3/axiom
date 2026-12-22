**Русский** · [[English|Home-in-English]]

# AXIOM

AXIOM — игровой движок на Rust с редактором, похожим на Unity. Здесь написано, как он устроен внутри и как делать на нём игры.

- Запустить редактор: [[Установка и запуск|Установка-и-запуск]]
- Сделать первую сцену со скриптом: [[Первая сцена|Первая-сцена]]
- Понять, как работает код движка: [[Как работает движок|Как-работает-движок]]
- Писать скрипты: [[Основы скриптов|Скрипты]]
- Создавать, находить и менять объекты: [[Объекты из скрипта|Объекты-из-скрипта]]
- Найти поле или функцию скрипта: [[Справочник ctx|Справочник-ctx]]
- Взять готовый кусок игры: [[Рецепты]]
- Узнать, что делает компонент: [[Все компоненты|Компоненты]]
- Добавить в редактор своё: [[Свой плагин|Свой-плагин]]
- Узнать, чего движок пока не умеет: [[Ограничения]]

## Если вы знаете Unity

| Unity | AXIOM |
| --- | --- |
| MonoBehaviour на C# | скрипт `.rhai` |
| `public` поле | `fn fields()` |
| `transform.position`, `.rotation`, `.localScale` | `ctx.position`, `ctx.orientation`, `ctx.local_scale` |
| `transform.forward`, `.LookAt`, `.Rotate` | `ctx.forward`, `ctx.look_at(…)`, `ctx.rotate(…)` |
| `transform.parent`, `.Find("Hand")` | `ctx.parent`, `ctx.child("Hand")` |
| `Instantiate(prefab, pos, rot)` | `ctx.instantiate(prefab, pos, rot)` |
| `Destroy(obj, 2f)`, `SetActive(false)` | `obj.destroy(2.0)`, `obj.active = false` |
| `GameObject.Find`, `FindWithTag` | `ctx.find("Имя")`, `ctx.find_tag("enemy")` |
| `GetComponent<Health>().hp` | `obj.component("Health")`, затем `.hp` |
| `health.TakeDamage(5)` | `obj.invoke("take_damage", 5)` |
| `SendMessage` | `obj.send("on_hit", 5)` |
| `Time.deltaTime`, `Time.timeScale` | `ctx.dt`, `ctx.time_scale` |
| `Input.GetButtonDown("Jump")`, `GetKey(KeyCode.W)` | `ctx.pressed.jump`, `ctx.key("W")` |
| `Input.mousePosition`, `Cursor.lockState` | `ctx.mouse`, `ctx.cursor_locked` |
| `rigidbody.velocity`, `AddForce(f, Impulse)` | `ctx.velocity`, `ctx.add_impulse(f)` |
| `Physics.Raycast`, `OverlapSphere` | `ctx.raycast(…)`, `ctx.overlap_sphere(…)` |
| `Invoke`, `InvokeRepeating`, корутина | `ctx.after`, `ctx.every`, `ctx.run` |
| `Mathf.Lerp`, `Random.Range`, `Quaternion.Slerp` | `lerp`, `random`, `slerp` |
| `SceneManager.LoadScene` | `ctx.load_scene("Scenes/Level2")` |
| `PlayerPrefs` | `ctx.save`, `ctx.load` |
| `material.color`, `light.intensity`, `camera.fieldOfView` | `ctx.color`, `ctx.light_intensity`, `ctx.fov` |
| ScriptableObject | ассет данных `.adata` |
| Package | WASM-плагин в `plugins/` |

Русское и английское имя каждого компонента: [[Все компоненты|Компоненты]].

## Можно ли верить этим страницам

Каждый пример скрипта отсюда автоматические проверки запускают в настоящем движке. Страницы компонентов и команд созданы из самого кода. Если код изменится, а страница нет, проверка покажет ошибку.

Править страницы нужно в папке `wiki/` проекта, а не на сайте: после каждого обновления `main` сайт заменяется её содержимым. Русские лежат в `wiki/ru`, английские — в `wiki/en`.
