# Local agent protocol v1

Run `cargo run -p axiom-cli -- serve` or the built executable with `serve`. The process owns one engine and retains state until stdin closes. This is a small JSON Lines protocol, not MCP or JSON-RPC.

Each non-blank UTF-8 input line is a JSON object with an `id` (use a string or integer for correlation) and a `method`. The process flushes one JSON response per line. A malformed request returns an error and does not close the session. A malformed JSON line has a null response ID. Output goes to stdout, fatal I/O errors to stderr.

## Discover

```json
{"id":1,"method":"inspect"}
```

The result contains protocol_version, plugin names and command descriptors with input/output schemas.

## Execute and observe

```json
{"id":2,"method":"call","command":"world.components","input":{}}
{"id":3,"method":"call","command":"world.spawn","input":{"name":"ship","position":[0,0],"velocity":[60,0]}}
{"id":4,"method":"call","command":"world.set_component","input":{"id":1,"component":"velocity","value":[30,0]}}
{"id":5,"method":"call","command":"world.step","input":{"steps":60}}
{"id":6,"method":"call","command":"world.get","input":{"id":1}}
{"id":7,"method":"call","command":"world.list","input":{"offset":0,"limit":100}}
{"id":8,"method":"call","command":"world.despawn","input":{"id":1}}
```

A successful response has `{"id":3,"result":{"id":1}}`; a failure has `{"id":8,"error":{"message":"..."}}`. IDs for entities are positive u32 values and never reused within a session. The world starts empty, so this example assumes a new session. Position and velocity are 2D numeric arrays. The built-in fields are name, position and velocity. Step accepts 1–120 ticks of 1/60 second, and list accepts pages of 1–1000 entities. The list is in dense storage order, not ID order; avoid concurrent mutations during pagination.

This is a trusted local development interface. It does not expose a shell or arbitrary memory and does not implement authentication, authorization, frame-time guarantees, automatic schema validation or a sandbox. An agent should use inspect and the published schemas; the runtime independently validates the supported inputs.

## Extend and restore the world

The following example assumes a new session:

```json
{"id":1,"method":"call","command":"world.register_component","input":{"name":"health","kind":"i64"}}
{"id":2,"method":"call","command":"world.spawn","input":{"name":"Player"}}
{"id":3,"method":"call","command":"world.set_component","input":{"id":1,"component":"health","value":100}}
{"id":4,"method":"call","command":"world.checkpoint","input":{}}
{"id":5,"method":"call","command":"world.set_component","input":{"id":1,"component":"health","value":25}}
{"id":6,"method":"call","command":"world.rollback","input":{"id":1}}
{"id":7,"method":"call","command":"world.get_component","input":{"id":1,"component":"health"}}
{"id":8,"method":"call","command":"world.query","input":{"all":["health"],"offset":0,"limit":100}}
```

Request 7 returns 100 and request 8 returns one matching ID. Checkpoint IDs have their own namespace. Read custom values through get_component. Discover all registered definitions through world.components. A declaration accepts kind bool, i64, f64, string or vec2 and starts empty. Setting a custom component attaches or replaces it. world.remove_component detaches it; world.query matches all requested fields. world.systems lists the native execution order. world.drop_checkpoint releases a snapshot. All definitions and snapshots are session-local. Rollback restores the world and component registry, not external services, and does not recycle IDs allocated after a checkpoint. Only trusted native Rust code can register executable systems.

## Reflection and observation

Every command descriptor includes plugin and access (read/write). inspect adds plugin_details with name, dependencies and sorted command names. describe returns one descriptor. observe invokes only registered read handlers and rejects write commands before dispatch. An ordinary call can invoke either. Example:

```json
{"id":1,"method":"describe","command":"world.spawn"}
{"id":2,"method":"observe","command":"world.status","input":{}}
{"id":3,"method":"observe","command":"world.spawn","input":{"name":"denied"}}
```

Request 3 returns an error without spawning. Native Engine::describe and Engine::observe provide the same operations. PluginContext::read_command takes a closure over &Services; command retains &mut Services and is conservatively classified write. Read commands cannot call get_mut through their service argument. Trusted Rust plugins can still use interior mutability, captured state, or external I/O, so this is not a security sandbox or an automatic purity proof. Host allowlists still apply. The running editor is another host: `axiom-editor --control-stdio` speaks the same protocol on its own engine.

```sh
cargo run -p axiom-cli --all-features -- describe physics.raycast
cargo run -p axiom-cli --all-features -- observe world.status '{}'
```

## Drive the running editor

`axiom-editor --control-stdio` speaks this protocol on the editor's own engine; the commands are listed in the wiki page Editor-Commands. Three of them belong to the window and are refused elsewhere (WASM plugins, the built-in agent):

```json
{"id":1,"method":"call","command":"project_session.new_project","input":{"path":"D:/Games/Demo"}}
{"id":2,"method":"call","command":"project_session.play","input":{}}
{"id":3,"method":"observe","command":"project_session.console","input":{}}
{"id":4,"method":"call","command":"project_session.stop","input":{}}
```

`request_open` replies `{opened: true, scene}` once the scene is open. When the open scene has unsaved changes the window asks its user, and the reply is `{opened: false, waiting}`: save first, or pass `discard_changes: true`.

`new_project` takes an absolute path to a missing or empty folder and fails while the open scene has unsaved changes, unless `discard_changes` is true. `play` opens the scene the editor was started with or `request_open` asked for first, and replies once the game started, or with the error that prevented it; what scripts print and their errors are then in `console`.
