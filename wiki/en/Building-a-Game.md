[[Русский|Сборка-игры]] · **English**

**File › Build Settings**: the game's name, window size, full screen, sound. Then **Build** or **Build and Run**.

The finished game appears in the engine's `builds` folder. Its folder is called by the game and the time of the build: `game-Depot 9-28.12.2026-14-35`. A second build of the same minute gets `-2` at the end; older folders stay as they are. Inside:

```
MyGame.exe          the game itself (without .exe on Linux and macOS)
project.ascene      the scene
assets/             only the files the game needs
LICENSE-…           the engine's licences
```

Send the whole folder. The other computer needs no editor, plugins or Rust.

## What happens during a build

1. The engine runs the game for one tick without a window. If a script has an error, the build stops here.
2. It gathers the list of files: what components and scripts name, prefabs, other scenes, script libraries, data assets, pictures and interface styles. Texts of licences from the same folders and the folders above go with them: `.txt`, `.md`, `.html`, `.pdf` files and files without an extension with the word OFL, LICENSE, COPYING, COPYRIGHT or NOTICE in the name. Put the licence of a font beside it, such as `Fonts/Inter-OFL.txt`.
3. It copies them and checks the game again, now from the new folder. Beside the pictures of materials it puts packed copies for the graphics card (`wall.png.colors.axpic`), when a side has at least 128 pixels and is a multiple of 4. With them a picture takes a quarter of the video memory and the game opens sooner, as there is nothing to unpack. A picture of 4096 × 4096 adds 22 MB to the game. The first build packs, the next ones take what is there. A graphics card without these formats takes the picture itself.
4. It compiles `axiom-player`, a small program that can only play.
5. It runs the finished game with the `--verify` key. Only then does the build count as done.
6. On Windows it runs the game once more with the `--prepare-shaders` key: the engine's shaders and yours are compiled and put into the folder `shaders` beside the game. The game works without it too, but compiles them itself at its first start and opens later. Without a graphics card on the computer this step is left out.

## Checking without a build

This command plays every scene without a window and prints the errors of scripts:

```
cargo run -p axiom-cli --features project --release -- project check D:/Games/MyGame --seconds 10
```

One scene can be named after the folder: `Villa`. Without `--seconds` 5 seconds of the game pass, in less time than that. Every tick waits for the work started in the background: colliders of meshes, the navigation mesh, calls of modules. So the result is the same every time. Nobody is at the controls: what happens on a button or a key is not seen by this check.

## A build that failed

The build window shows the lines with the reason first and then the end of the log. `LNK1181` or `LNK1104` on Windows mostly mean that a path is too long: move the engine and the project to a shorter folder, such as `C:\axiom`.

## A game that stutters

Start it from PowerShell in the folder of the game and say where the log goes. Take a place in your own folder: an ordinary user may not write to the root of drive C.

```
$env:AXIOM_FRAME_LOG="$HOME\frames.csv"
.\MyGame.exe
```

The file gets a line for each frame: how many ticks there were (`ticks`) and how many milliseconds went to the ticks, to waiting for the screen (`acquire`), to handing the work to the graphics card (`submit`) and to showing it (`present`). `drawn` is 0 when the screen gave no frame and the game went on without a picture.

With the same variable the game writes a line `opening` to the console: how many milliseconds after the start the window, the first colour, the scene and the first picture were there.

`WGPU_BACKEND` (`dx12`, `vulkan`, `gl`) names the graphics API. When the screen takes no frames for long, the game opens its window anew by itself, then tries another API, and says so.

## Good to know

- The computer that builds needs the engine's sources and Rust.
- The game is built for the system you work on. For Windows, build on Windows.
- The game begins with the **open** scene. Other levels get into the build by themselves if a script names them: `ctx.load_scene("Scenes/Level2")`. The name must stand whole in the code or in a field.
- Models, clips, sounds and other files a script names whole (`"Models/gun_b.json"`) get into the build by themselves. A path put together from parts (`base + "_b.json"`) means nothing to the build: the console shows a warning with the script and the line. Name the files whole, or write their folder into "Folders to include": all of it goes into the game.
- The player's saves lie apart from the game: `%APPDATA%\<game name>\saves.json` on Windows, `~/.local/share/<game name>/` on Linux, `~/Library/Application Support/<game name>/` on macOS. Big lists lie beside them, in the folder `saves.lists`.
- **Esc** closes the game unless its scripts read this key themselves.
