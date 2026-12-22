<p align="center">
  <img src="Logo.png" alt="Axiom" width="360" />
</p>

<p align="center"><b>English</b> · <a href="#по-русски">По-русски</a></p>

# Axiom

A game engine in Rust with an editor that resembles Unity. Objects, components, prefabs, an Inspector, Play in the editor, scripts and games built for Windows, Linux and macOS.

- **Scripts** in [Rhai](https://rhai.rs/book/): what `MonoBehaviour` does in Unity, without waiting for a compiler.
- **Everything is a plugin**: each editor tool and each component is a sandboxed WebAssembly module that can be replaced without rebuilding the engine.
- **Open to programs and AI**: whatever can be done with the mouse is also a command. No model is needed to make or play a game.
- **The editor speaks English and Russian.** It starts in Russian: **Файл › Настройки › Общие › Язык**.

Axiom is young. What it cannot do yet is listed in [Limitations](https://github.com/IceRain3/axiom/wiki/Limitations).

## Start

You need stable [Rust](https://rustup.rs). On Linux also `libasound2-dev` and `libudev-dev`.

```sh
rustup target add wasm32-unknown-unknown
cargo run -p axiom-cli -- plugin build-all plugins
cargo run -p axiom-editor --features desktop --release
```

The first start makes an empty project in `game/`; later the last one opens. Repeat the last two commands after an update.

## Learn

The [wiki](https://github.com/IceRain3/axiom/wiki/Home-in-English): [first scene](https://github.com/IceRain3/axiom/wiki/First-Scene), [scripts](https://github.com/IceRain3/axiom/wiki/Script-Basics), [ready recipes](https://github.com/IceRain3/axiom/wiki/Recipes), [all components](https://github.com/IceRain3/axiom/wiki/Components), [how the engine works](https://github.com/IceRain3/axiom/wiki/How-the-Engine-Works), [your own plugin](https://github.com/IceRain3/axiom/wiki/Your-Own-Plugin).

## What is where

| Folder | What it is |
| --- | --- |
| `crates/` | the engine, the editor, the player |
| `plugins/` | the editor's tools and components |
| `contracts/` | what a plugin for each role must be able to do |
| `wiki/` | the pages of the wiki, in Russian and English |
| `docs/` | contracts and formats for those who change the engine; start with [architecture](docs/architecture.md) |
| `testdata/` | files for the tests |

Changing the engine? The rules and checks are in [AGENTS.md](AGENTS.md).

---

# По-русски

Игровой движок на Rust с редактором, похожим на Unity. Объекты, компоненты, префабы, инспектор, запуск прямо в редакторе, скрипты и сборка игр для Windows, Linux и macOS.

- **Скрипты** на [Rhai](https://rhai.rs/book/): то, что в Unity делает `MonoBehaviour`, и не нужно ждать компиляции.
- **Всё есть плагин**: каждый инструмент редактора и каждый компонент — отдельный модуль WebAssembly в песочнице. Его можно заменить, не пересобирая движок.
- **Открыт для программ и ИИ**: всё, что делается мышью, доступно и командой. Чтобы сделать игру или играть в неё, модель не нужна.
- **Редактор на русском и английском**, язык меняется в настройках.

Движок молодой. Чего он пока не умеет, написано в [Ограничениях](https://github.com/IceRain3/axiom/wiki/Ограничения).

## Запуск

Нужен стабильный [Rust](https://rustup.rs). На Linux ещё `libasound2-dev` и `libudev-dev`.

```sh
rustup target add wasm32-unknown-unknown
cargo run -p axiom-cli -- plugin build-all plugins
cargo run -p axiom-editor --features desktop --release
```

При первом запуске появится пустой проект в папке `game/`, потом открывается последний. После обновления повторите две последние команды.

## Как делать игры

[Wiki](https://github.com/IceRain3/axiom/wiki): [первая сцена](https://github.com/IceRain3/axiom/wiki/Первая-сцена), [скрипты](https://github.com/IceRain3/axiom/wiki/Скрипты), [готовые рецепты](https://github.com/IceRain3/axiom/wiki/Рецепты), [все компоненты](https://github.com/IceRain3/axiom/wiki/Компоненты), [как работает движок](https://github.com/IceRain3/axiom/wiki/Как-работает-движок), [свой плагин](https://github.com/IceRain3/axiom/wiki/Свой-плагин).

## License · Лицензия

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Contributions are accepted under the same terms.
