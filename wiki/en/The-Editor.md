[[Русский|Редактор]] · **English**

## Windows

| Window | Keys | What for |
| --- | --- | --- |
| Scene | Ctrl+1 | Placing objects |
| Game | Ctrl+2 | Seeing the game through the main camera |
| Inspector | Ctrl+3 | Changing the components of the selected object |
| Hierarchy | Ctrl+4 | All objects of the scene and who is inside whom |
| Project | Ctrl+5 | The project's files |
| Console | Ctrl+Shift+C | Messages and errors of scripts |

Any tab can be pulled out into a window of its own and put back.

## The scene

| Action | How |
| --- | --- |
| Hand, move, rotate, scale | **Q**, **W**, **E**, **R** |
| Fly | hold the right mouse button + **WASD**, **Q**/**E** down and up, **Shift** faster |
| Orbit | **Alt** + the left button |
| Zoom | the wheel |
| Fly to the selected object with its children | **F**, or a double click in the Hierarchy |
| Select several | **Ctrl** + click |
| Move in steps | **Snap** or hold **Ctrl** |
| World or object axes | **X** |

A new object comes where the scene's camera looks, a child in the middle of its parent. A model or a prefab from the Project window is put on the surface under the pointer: a table, a roof, a slope. With nothing there it is put at height 0.

The arrow folds a branch of the Hierarchy. Elements of the interface live on the screen, not in the scene, so a double click only selects them.

## Files from the file manager

Drag files or folders from the Explorer straight onto the editor's window. The place they will go to lights up.

- **The Project window**: files are copied into the folder under the pointer, or beside the folders into the open one.
- **The scene**: a model is copied into `Models/`, imported and put under the pointer. All models of a folder are placed, up to 32 at once.

The sources are not changed, and nothing in the project is overwritten: a name that is taken gets a number. A `.gltf` model takes its `.bin` and pictures along, an `.obj` its `.mtl` and pictures. When they are not beside the model, the Console has a warning with their names. Up to 2000 files and 16 folders within folders are copied at once.

## Import settings of a model

Select a model in the Project window. The Inspector has:

| Setting | What it does |
| --- | --- |
| Scale | how many times larger the model is, with its bones and animations |
| Normals | from the file, or computed from the faces: smooth, with an edge where faces meet at more than 60° |
| Mesh Collider | a Mesh Collider on every object of the model but for meshes with bones |
| Animations, Materials | whether they are imported |
| Clips repeat | repeat all clips of the model, play them once, or as the Animator is set; for one clip this is changed in [[the Animation window\|Animation-Window]] |

For a model that was imported already press **Reimport**. The settings are kept beside the model in the file `name.fbx.aimport`; they are renamed and deleted with it.

## Language

**File › Settings › General › Language**: Russian or English. It changes at once and is remembered, like the theme and the zoom.

In the English editor components are called as in Unity. In the Russian one the English name shows when the mouse is over a component's title, and the search in **Add Component** understands both. New objects get a name in the editor's language. Names of files and objects and words in scripts are not translated.

## Work

| Action | Keys |
| --- | --- |
| Play and stop | Ctrl+P |
| Pause, one step | Ctrl+Shift+P, Ctrl+Alt+P |
| Undo, redo | Ctrl+Z, Ctrl+Y |
| Duplicate an object | Ctrl+D |
| Copy, cut, paste | Ctrl+C, Ctrl+X, Ctrl+V |
| Rename | F2 |
| Save the scene | Ctrl+S |

The last 128 steps can be undone. One drag is one step.

Number fields can calculate: `1,7`, `2*(3+1)`.

Long lists, such as the choice of an object for a field, have a search at the top: type a part of the name or the number of the object.

When an error stands in the place of a panel or a section of the Inspector, only its plugin broke down. Press **Restart the Plugin** there. The rest works, and the scene can be saved.

## The head of an object

At the top of the Inspector: a checkbox, whether the object is in the game from the start, its name and its **tag**. An object that is switched off is not drawn and is pale in the Hierarchy. A script switches it on: `other.active = true`. Scripts find objects by tag: `ctx.find_tag("enemy")`.

## Scripts in the list of components

**Add Component › Scripts** shows the starred ones first (the star at the right), then the last five, then all of them by folder or by how often they are used.

## The project's files

| File | What it is |
| --- | --- |
| `.ascene` | a scene |
| `.aprefab` | a [[prefab\|Prefabs]]: an object with its children and components; a double click opens it |
| `.rhai` | a script |
| `.adata` | a data asset |
| `.amat` | a material |
| `.gltf`, `.glb`, `.fbx`, `.obj` | a model: drop it into the scene and the engine converts it. `.dae` and `.blend` files are not read, save them as FBX or glTF |
| `.wav`, `.ogg`, `.mp3`, `.flac` | a sound |
| `.png`, `.jpg` | a picture |
| `ProjectSettings.json` | input and build settings |

A converted model is kept in an `.obj` file. Another program may write one too. Vertices without a usable normal (none, or `0 0 0`) get one worked out from the faces, with a warning. When a file cannot be read, the error names it, the line and the reason: `House.obj: line 12: the face names vertex 90, up to here there are 84`.

## When a file is gone

A scene opens even when a file it names is gone: a script, a model, a material, a picture, a sound or a clip. The **Console** names each of them.

- The object tells that the script is gone or cannot be read. The settings of the component stay, and saving the scene keeps them.
- An object without its model can be selected but does not show. A material without its picture shows its colour.
- Put the file back and all works again, or choose another one.
- **Play** goes on without what is gone. A game cannot be built until the files are back.
