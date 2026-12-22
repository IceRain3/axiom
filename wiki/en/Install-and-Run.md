[[Русский|Установка-и-запуск]] · **English**

## What you need

1. [Rust](https://rustup.rs), a recent stable version.
2. WebAssembly support for plugins:

```sh
rustup target add wasm32-unknown-unknown
```

On Linux, sound and gamepads also need the `libasound2-dev` and `libudev-dev` packages.

## Starting

From the project folder:

```sh
cargo run -p axiom-cli -- plugin build-all plugins
cargo run -p axiom-editor --features desktop --release
```

The first command builds the editor's tools: the Inspector, the Hierarchy, the components. Each of them is a plugin of its own. The second builds and opens the editor itself. The first time this takes a few minutes, later it is quick.

The first start makes an empty project with a camera and a light in the `game` folder. Later the last project opens. Your own ones are made with **File › New Project…**.

After updating the code, repeat both commands. If you forget the first, the editor will have old tools or none at all.

`--release` matters: without it the editor is several times slower.

The editor starts in Russian. To change it: **Файл › Настройки › Общие › Язык**, English.

## A shortcut

**Help › Create Shortcut** adds an icon with the logo to the desktop or the applications menu.

## If something is wrong

| What you see | What to do |
| --- | --- |
| A tab names a plugin that is missing | Build the plugins with the first command |
| The plugin is built, but the editor has the old one | **File › Settings › Plugins › Reload Changed** |
| `can't find crate for std` while building plugins | Run `rustup target add wasm32-unknown-unknown` |
| A part of the game stopped working | An error in a script: the file and line are in the **Console** tab |
