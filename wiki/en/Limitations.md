[[Русский|Ограничения]] · **English**

What the engine cannot do yet. Look here before planning a game.

## Scripts

| Not possible | What to do now |
| --- | --- |
| More than 16,384 objects in the game, the stock among them | Destroy what is not needed; cut levels into scenes: `ctx.add_scene` |
| Add the listener and filters of sound from code | Keep them in the scene |
| Put the name of a file together of pieces and expect it in a build | Name the file in full somewhere in a script |

Names work as in Unity, but this is not C#: a finished Unity script has to be rewritten.

## Physics

- When the computer cannot keep up with a scene, the game runs slower, but the frame rate does not drop further because of it.
- A cloth that hangs still for half a second falls asleep and costs nothing. It wakes when its object or a collider near it moves. In a Wind Zone or with a random acceleration it does not sleep.
- Hundreds of moving bodies are fine, thousands are slow.
- A body moves at most 200 m/s along each axis and turns at most 200 radians a second. A falling one reaches that speed in 20 seconds and keeps it.
- If the numbers of one body still break down, only that body stops and the game goes on. An error with the name of the object appears in the **Console**.
- A stack of up to ten crates stands still. Higher stacks and long chains wobble a little.
- Fast boxes and capsules do not pass through fixed boxes. A sphere needs **Continuous** for that. A fast body may pass through a mesh or a terrain: put a box under a thin mesh.
- A box and a capsule are turned with their object. Before, only the picture was turned, and “Fit to mesh” on a turned object made too big a box. If the outline of a collider in an old scene is bigger than its object, press **Fit to mesh** again.
- A Mesh Collider with a Rigidbody collides as a box around the mesh.
- A Character Controller does not push things.

## Graphics and interface

- Sprites, tilemaps, sprite shapes, billboards and Text Meshes are drawn as one list: by Sorting Group and order in layer first, and where these are equal, far ones before near ones. Shapes and billboards have order 0; a Sorting Group gives them another. Particles are drawn after all of them.
- A mesh is not seen from behind: closed shapes never show it. For a sheet, a curtain or leaves choose **Sides › Both** in the material. A cloth is seen from both sides at once (“Both sides” in the Cloth component).
- Only a directional light (the sun) casts shadows, around the camera up to the “Shadow distance” of its Light component: 80 m at first, from 5 to 1000. Point and spot lights cast none and shine through walls.
- At most 8 point and spot lights at once. With more of them, the ones whose light gets into the view come first, and of those the brightest for the camera: near and strong. The range of a lamp does not matter for the choice.
- At most 256 different images in a scene's sprites, tiles, decals, projectors and other effects. One image on many objects counts once. The game leaves the extra images out with a warning; building and checking the project report an error. Small pictures can be put into one image: a Tilemap takes the cell it needs from it.
- At most 16 canvases in a scene. One canvas holds many texts and images (up to 2048 interface objects in a scene). Signs and names in the world need no canvas: use the **Text Mesh** component, up to 1024 of them.
- The processor moves meshes with bones. 3–10 thousand vertices are enough for a character. Above 20 thousand the import warns in the **Console**: ten such characters slow the game down noticeably. A model can be simplified in Blender (the Decimate modifier).
- Bold and italic are font files of their own: give the text the one it needs. At most 15 fonts of your own at once, a file up to 32 MiB. `.uxml` documents have one font, the built-in one.
- At most 256 different images in the interface of a scene.
- In an input field of a canvas that stands in the world, a click does not put the caret between letters; the arrows work.
- Video: only `.avi` (Motion JPEG) and `.gif`, without the sound inside the video.

## The whole game

- Games are built for Windows, Linux and macOS. There are no phones and no browser.
- Up to 16,384 objects in a scene, prepared prefab instances included. Each may have a collider and a material, with up to 128 different materials. A scene file takes up to 64 MiB. When little room is left, the editor writes a warning to the **Console** on saving.
- A component or a material is added to at most 500 selected objects at once. Moving, turning, duplicating and deleting have no such limit.
- Objects created while the game runs do not show in the editor's Hierarchy.
- [[Networking]] only delivers messages: objects are not synchronized by themselves, and nothing is encrypted.
