# Standalone native game package (v0.69)

Native Arena is a small trusted Rust game compiled against the native project/runtime APIs. It has a custom fire action, projectile spawning, sampled physics contact handling, score state, optional desktop presentation and the ArenaStatus plugin. The plugin reads the same typed game state through the existing command registry. There is no editor or harness requirement. Saved projects contain data, not Rust code; this executable is responsible for selecting the native logic.

## Windows PowerShell development and package smoke

From the repository root:

```powershell
cargo build -p axiom-project --release --example native_arena
cargo run -p axiom-project --release --example native_arena -- --assets assets --write-project arena.axiom.json
cargo run -p axiom-project --release --example native_arena -- --assets assets --project arena.axiom.json
cargo build -p axiom-project --features desktop --release --example native_arena
```

The save path must not already exist. For a minimal package copy the built executable (native_arena.exe on Windows), arena.axiom.json, and these files into one directory:

- assets/demo-alt.json
- assets/models/octahedron.obj
- assets/textures/checker.ppm

From the package directory run:

```powershell
.\native_arena.exe --assets assets --project arena.axiom.json
.\native_arena.exe --assets assets --project arena.axiom.json --desktop
```

The first invocation verifies project loading, native asset preflight, projectile hit and score, saved in-flight session replay and reset without opening a device. The second requires a desktop-enabled executable, physical window/GPU and compatible OS/driver. Left click fires, R resets, Esc exits. Linux/macOS use ./native_arena. Platform system libraries and a compatible driver are still required; this is not a fully static or cross-platform universal binary.

## CI gates

CI audits resolved dependency trees for the selected game package. Headless must exclude the editor, harness, CLI, GUI/window/GPU/audio/controller backends and listed network clients. Desktop may include graphics/window libraries but excludes editor, harness, CLI and listed network clients. This verifies selected dependencies, not all conceivable transitive behavior or OS network isolation.

On each OS CI stages only the minimal assets, copies the headless release binary into a temporary directory, writes a new project there and runs it using explicit paths. It then replaces the staged executable with a separately built desktop-enabled release binary and runs the same headless smoke. The desktop package and repository MIT/Apache license files are uploaded as a CI artifact. CI builds use the pinned toolchain and committed Cargo.lock. CI does not open a real window or device. No compiler, Cargo, source checkout or network service is required by these execution paths once the package is built. No installer signing or distribution certification is implied.
