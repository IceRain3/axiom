# Built-in AI agent

**Окно → ИИ-агент** connects the editor to any model with an OpenAI-compatible Chat Completions API: a local server (LM Studio, llama.cpp `server`, Ollama at `/v1`, vLLM, …) or a remote HTTPS API. No MCP setup is needed. The model sees the open project and changes it through the same command bus the editor's panels use, so it can do what the panels can: create and edit objects, components, scripts, materials, prefabs, files, lighting and project settings.

## Setup

1. Start the model server and note its base URL, e.g. `http://127.0.0.1:1234/v1` (LM Studio), `http://127.0.0.1:8080/v1` (llama.cpp) or `http://127.0.0.1:11434/v1` (Ollama).
2. In **ИИ-агент → Настройки** enter the address and press **Обновить список моделей**; the first model is chosen when none is set. A key is only needed for remote APIs.
3. Write a message and press **Отправить**. **Стоп** ends the answer; **Новый чат** forgets the conversation.

Settings and the key are stored in the user's config folder (`%APPDATA%\axiom\agent.json`, `~/.config/axiom/agent.json`, or `AXIOM_AGENT_CONFIG`), never in the project; `agent.status` reports only whether a key is set.

## How it works

- The `agent` system plugin (native: it needs the network) owns the connection; the window is the `agent_chat` WASM plugin. Commands: `agent.status`, `send`, `stop`, `clear`, `set_settings`, `refresh_models`.
- Every request carries instructions, the list of engine commands grouped by namespace and a fresh summary of the scene (objects with their components, selection, Play or Edit mode).
- The model gets three function tools: `engine_commands {query}` (find commands), `engine_schema {command}` (description and input schema) and `engine_call {command, input}` (run it). Models that write `<tool_call>{…}</tool_call>` as text instead of native tool calls are understood too; `<think>` blocks are hidden.
- HTTP runs on a background thread (10-minute timeout, no redirects, no system proxy, 8 MiB reply limit). Replies are applied on the editor's UI frame, never inside the game loop.
- All changes of one answer form one undo step: **Ctrl+Z** reverts what the agent did.
- Up to **Шагов на ответ** tool calls per message (24 by default); at the limit the agent stops and can be told to continue. The last 60 model messages are kept; tool results are cut at 12,000 characters.

## Limits and trust

- Commands that start native programs are not offered and are refused: opening files with the OS (`open_external`, `reveal`, `request_open`), `build` and `open_build_folder`, and the agent's own commands. There is no shell access.
- Plain HTTP is accepted only for this computer and private network addresses; anything else needs HTTPS.
- The project summary and command results are sent to the configured server. Use a remote API only for projects you may share with it.
- Small local models may misuse commands; check the result and undo when needed. The agent does not need a particular model or provider.
- External agents keep using `axiom-editor --control-stdio` (see [protocol.md](protocol.md)) and `axiom agent serve` ([harness.md](harness.md)).
