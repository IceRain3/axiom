# Agent Harness

Axiom's optional `axiom-harness` crate is a model-independent orchestration layer. The engine core and runtime do not depend on it. It is not used by the game frame loop.

## Composition

- `Config`: host-owned task, exact command allowlist, maximum turns and independent verification checks.
- `Model`: replaceable decision provider. A model sees a serializable context, not an engine reference.
- `Session`: bounded decision loop, filtered discovery, command dispatch, structured observations and event log.
- `Check`: host-defined command, input, JSON Pointer and expected JSON value. Checks execute when the model asks to finish.
- `ChatCompletions`: optional HTTP adapter for compatible chat-completions endpoints. Other providers can implement the same Model trait.

The host owns the engine and must only call the harness at safe boundaries. This initial implementation runs synchronously on a headless engine; never run it on a live frame thread. Later transport and scheduling work will decouple model requests from interactive simulation.

## Reproducible offline demonstration

From the repository root, on PowerShell:

```powershell
Get-Content examples/agent/move-ship.jsonl | cargo run -p axiom-cli -- agent serve examples/agent/move-ship.json
```

On a POSIX shell:

```sh
cargo run -p axiom-cli -- agent serve examples/agent/move-ship.json < examples/agent/move-ship.jsonl
```

The example is a scripted agent, not a live LLM. The last line should contain a report with status verified, four turns and two passing checks.

## External agents

Start `axiom agent serve <config.json>` as a child process. On stdout, the harness emits one JSON line with type context. Its context contains the task, filtered tool descriptors, remaining turns, verification requirements, up to eight recent events and the count of earlier omitted events. Send a decision to stdin as one JSON line:

```json
{"action":"call","command":"world.status","input":{}}
{"action":"finish","summary":"Verified result."}
```

After a call, another context is emitted. A denied or failed call consumes a turn and is reported to the model. A failed finish check also consumes a turn and allows repair if budget remains. At termination stdout contains type report and the complete session event log. EOF while running aborts the session.

## Live model adapter

Enable the optional HTTP feature of the CLI. Configure the full Chat Completions endpoint, model name and optional API key via environment variables. Do not commit credentials. For example, with a locally running OpenAI-compatible model server on port 11434:

```powershell
$env:AXIOM_MODEL_ENDPOINT = "http://127.0.0.1:11434/v1/chat/completions"
$env:AXIOM_MODEL = "<installed-model-name>"
cargo run -p axiom-cli --features http -- agent run examples/agent/move-ship.json
```

For a remote provider, set its HTTPS endpoint, model and AXIOM_API_KEY using your local secret-management workflow. The endpoint must be explicitly configured by the host. The adapter sends the task, command schemas, checks and recent observations to the selected provider; use only data you are authorized to share. It requests one plain JSON decision in the assistant message content. It does not depend on provider-specific native function calling, so models that cannot reliably emit this format may fail. Native non-compatible APIs need another adapter.

The HTTP client uses a 60-second timeout, rejects redirects, disables system proxies, requires HTTPS except for loopback HTTP, and limits response reads to 1 MiB. The key is used only in the authorization header and is not included in the context or report. No API requests are performed by the tests.

## Trust and limits

- Default-deny exact command allowlist. It is host policy, not a model instruction.
- 1–128 decision turns, up to 128 allowed commands and eight verification checks per finish.
- Decisions are limited to 16 KiB when encoded; oversized observations are marked omitted rather than truncated. The event log is held in memory; trusted native plugin schemas and command execution are not globally memory/time bounded.
- The verifier uses JSON Pointer and exact JSON equality. The host must choose read-only, deterministic check commands. It is independent of model claims but not a proof of arbitrary correctness.
- A task without checks can end completed_unverified, never verified. A failed check can be retried. Other terminal states: budget_exhausted, model_error, aborted.
- The raw `axiom serve` and `axiom call` modes remain trusted local developer interfaces, not sandboxed agent interfaces. Do not expose them to untrusted clients. The harness limits only its own command dispatch; native plugins remain trusted.
- The stdio input uses line buffering and is intended for a trusted local transport, not network ingress. No OS sandbox, asynchronous scheduler, token accounting, durable session storage, dynamic plugin compilation or automatic rollback is implemented. Failed commands may have side effects. HTTP errors terminate the task without automatic retry.

See [protocol.md](protocol.md) for engine-level commands.

## v0.29 verification

Finish checks must refer to an allowed command registered through PluginContext::read_command. Session construction rejects write checks even when allowed for ordinary model calls. Checks execute via Engine::observe with shared service access. Existing external plugins must explicitly migrate observation handlers; legacy command registration defaults to write. This protects the ordinary service mutation path, not arbitrary trusted native plugin side effects.
