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
