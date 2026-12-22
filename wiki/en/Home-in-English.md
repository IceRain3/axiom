[[Русский|Home]] · **English**

# AXIOM

AXIOM is a game engine in Rust with an editor that resembles Unity. Here you will find how it works inside and how to make games with it.

- Start the editor: [[Install and Run|Install-and-Run]]
- Make a first scene with a script: [[First Scene|First-Scene]]
- Understand how the engine's code works: [[How the Engine Works|How-the-Engine-Works]]
- Write scripts: [[Script Basics|Script-Basics]]
- Create, find and change objects: [[Objects from Scripts|Objects-from-Scripts]]
- Look up a property or function: [[ctx Reference|ctx-Reference]]
- Take a ready piece of a game: [[Recipes]]
- Learn what a component does: [[All components|Components]]
- Add something of your own to the editor: [[Your Own Plugin|Your-Own-Plugin]]
- See what the engine cannot do yet: [[Limitations]]

## If you know Unity

| Unity | AXIOM |
| --- | --- |
| MonoBehaviour in C# | a `.rhai` script |
| a `public` field | `fn fields()` |
| `transform.position`, `.rotation`, `.localScale` | `ctx.position`, `ctx.orientation`, `ctx.local_scale` |
| `transform.forward`, `.LookAt`, `.Rotate` | `ctx.forward`, `ctx.look_at(…)`, `ctx.rotate(…)` |
| `transform.parent`, `.Find("Hand")` | `ctx.parent`, `ctx.child("Hand")` |
| `Instantiate(prefab, pos, rot)` | `ctx.instantiate(prefab, pos, rot)` |
| `Destroy(obj, 2f)`, `SetActive(false)` | `obj.destroy(2.0)`, `obj.active = false` |
| `GameObject.Find`, `FindWithTag` | `ctx.find("Name")`, `ctx.find_tag("enemy")` |
| `GetComponent<Health>().hp` | `obj.component("Health")`, then `.hp` |
| `health.TakeDamage(5)` | `obj.invoke("take_damage", 5)` |
| `SendMessage` | `obj.send("on_hit", 5)` |
| `Time.deltaTime`, `Time.timeScale` | `ctx.dt`, `ctx.time_scale` |
| `Input.GetButtonDown("Jump")`, `GetKey(KeyCode.W)` | `ctx.pressed.jump`, `ctx.key("W")` |
| `Input.mousePosition`, `Cursor.lockState` | `ctx.mouse`, `ctx.cursor_locked` |
| `rigidbody.velocity`, `AddForce(f, Impulse)` | `ctx.velocity`, `ctx.add_impulse(f)` |
| `Physics.Raycast`, `OverlapSphere` | `ctx.raycast(…)`, `ctx.overlap_sphere(…)` |
| `Invoke`, `InvokeRepeating`, a coroutine | `ctx.after`, `ctx.every`, `ctx.run` |
| `Mathf.Lerp`, `Random.Range`, `Quaternion.Slerp` | `lerp`, `random`, `slerp` |
| `SceneManager.LoadScene` | `ctx.load_scene("Scenes/Level2")` |
| `PlayerPrefs` | `ctx.save`, `ctx.load` |
| `material.color`, `light.intensity`, `camera.fieldOfView` | `ctx.color`, `ctx.light_intensity`, `ctx.fov` |
| ScriptableObject | a data asset, `.adata` |
| Package | a WASM plugin in `plugins/` |

## Can these pages be trusted

Automatic checks run every script example from here in the real engine. The pages of components and commands are made from the code itself. If the code changes and a page does not, a check shows an error.

Pages are edited in the project's `wiki/` folder, not on the site: after every update of `main` the site is replaced by what is there. The Russian ones are in `wiki/ru`, the English ones in `wiki/en`.
