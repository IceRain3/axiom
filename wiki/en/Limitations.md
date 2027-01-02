[[Русский|Ограничения]] · **English**

What the engine cannot do yet. Look here before planning a game.

## Scripts

| Not possible | What to do now |
| --- | --- |
| More than 100,000 objects in the game, the stock among them | Destroy what is not needed; cut levels into scenes: `ctx.add_scene` |
| Add the listener and filters of sound from code | Keep them in the scene |
| Put the name of a file together of pieces and expect it in a build | Name the file in full somewhere in a script |

Names work as in Unity, but this is not C#: a finished Unity script has to be rewritten.

## Physics

- When the computer cannot keep up with a scene, the game runs slower, but the frame rate does not drop further because of it.
- A cloth that hangs still for half a second falls asleep and costs nothing. It wakes when its object or a collider near it moves. In a Wind Zone or with a random acceleration it does not sleep.
- Two thousand falling boxes take a good part of a tick, five thousand in one heap are slow. Physics runs on all cores of the processor, and how many there are does not change the result. Those that lie fall asleep and cost nothing, ragdolls too. A hundred ragdolls that fall at once are more than a thousand bodies.
- A body moves at most 200 m/s along each axis and turns at most 200 radians a second. A falling one reaches that speed in 20 seconds and keeps it.
- If the numbers of one body still break down, only that body stops and the game goes on. An error with the name of the object appears in the **Console**.
- A stack of twenty crates stands without moving. A chain with a load hundreds of times heavier than its links stretches by a few percent.
- Fast boxes and capsules do not pass through fixed boxes. Turn on **Continuous** for a body of any shape that meshes, terrains and moving bodies are to stop as well. Two bodies flying at each other may still miss, if both go farther than their size in a tick.
- A box and a capsule are turned with their object. Before, only the picture was turned, and “Fit to mesh” on a turned object made too big a box. If the outline of a collider in an old scene is bigger than its object, press **Fit to mesh** again.
- The Mesh Collider of a moving body is a convex hull of at most 255 faces. If details that matter had to be left out, the Console tells how large they are.
- A Mesh Collider made for a fixed object does not become a part of a body when the object is put into it while the game runs: triangles do not turn. Give it a box, a sphere or a capsule.
- A Character Controller does not push things.

## Graphics and interface

- Sprites, tilemaps, sprite shapes, billboards and Text Meshes are drawn as one list: by Sorting Group and order in layer first, and where these are equal, far ones before near ones. Shapes and billboards have order 0; a Sorting Group gives them another. Transparent meshes, particles, lines and trails stand in the same line with order 0: far ones first, then near ones. So particles behind a pane of glass are seen through it. The distance is that to the middle of a thing, and of each particle: a large pane and a long line close to each other may change places.
- A mesh is not seen from behind: closed shapes never show it. For a sheet, a curtain or leaves choose **Sides › Both** in the material. A cloth is seen from both sides at once (“Both sides” in the Cloth component).
- The shadows of the sun are seen around the camera up to the “Shadow distance” of its Light component: 80 m at first, from 5 to 1000. Point and spot lights have their own “Shadows”, off at first: without it they shine through walls. 32 shadow maps are drawn at once: a spot light needs one, a point light six. When they do not suffice, the lamps brightest for the camera keep their shadows and the **Console** warns.
- Up to 4 directional lights shine at once, the brightest ones. One of them throws shadows: the brightest of those with “Shadows” on. The **Console** warns of the others. Only the first in order used to shine, so scenes with several get lighter.
- Up to 4096 point and spot lights shine at once. It is not their number that costs but how they overlap: many lamps of a wide range in one place slow the frame down. In a shader of your own `camera.local_lights` holds only the eight brightest for the camera.
- What is wholly behind a wall is not drawn, and nothing has to be prepared for that. The engine goes by the depth of the last pictures, so when a wall is suddenly gone, things behind it appear a few frames later. They throw shadows though they are not seen. It works from 128 objects in a picture on, and not for a camera without perspective.
- At most 256 different images in a scene's sprites, tiles, decals, projectors and other effects. One image on many objects counts once. The game leaves the extra images out with a warning; building and checking the project report an error. Small pictures can be put into one image: a Tilemap takes the cell it needs from it.
- A scene has as many canvases as it needs. Signs and names in the world need none: use the **Text Mesh** component, up to 1024 of them.
- A picture has up to 16,384 pixels on a side and 256 MiB in its file. On a graphics card that takes less the game makes it smaller and says so in the **Console**.
- The graphics card moves meshes with bones, the processor only places the bones. One hero may have 20–30 thousand vertices, but every character in sight is drawn into the shadows too, so keep to 3–10 thousand for a crowd. Above 20 thousand the import warns in the **Console**. A model can be simplified in Blender (the Decimate modifier). A character of one mesh is drawn faster than one of six: every mesh is drawn by itself.
- Bold and italic are font files of their own: give the text the one it needs. At most 15 fonts of your own at once, a file up to 32 MiB. `.uxml` documents have one font, the built-in one.
- At most 256 different images in the interface of a scene.
- In an input field of a canvas that stands in the world, a click does not put the caret between letters; the arrows work.
- Video: only `.avi` (Motion JPEG) and `.gif`, without the sound inside the video.
- Sound: `.wav`, `.ogg`, `.mp3`, `.flac`; stereo becomes mono. Recordings longer than 10 seconds are read from the disk while they play and may be of any length. Short ones are loaded into memory in the background right after the start: up to 256 MiB together, about 25 minutes. A sound that is wanted before it is loaded comes a little later. A scene has up to 1024 different sounds.

## The whole game

- Games are built for Windows, Linux and macOS. There are no phones and no browser.
- Up to 100,000 objects in a scene, prepared prefab instances included. Each may have a collider and a material; only memory limits the number of different models and materials. A scene file takes up to 64 MiB. When little room is left, the editor writes a warning to the **Console** on saving.
- An object is at most 100 km from the middle of the world along each axis; farther away is an error with that number. A slight trembling shows from a few kilometres on: in a large world, shift all of it with `ctx.shift_world`.
- At once a game has up to 1024 particle systems, 1024 joints and other physics components, 1024 NavMesh Agents, 1024 audio sources, 512 Animators, 512 lines and trails each, 8192 scripts, 32 projectors, 8 sprite masks. Prepared copies of prefabs do not count. What is over the limit is not made while the game runs: `instantiate` returns `-1`, `add_component` gives an error.
- Objects that do not move cost a tick nothing, however many there are: it goes only over what changed, with its children. Moving one object in the editor takes about 0.3 s with 100,000. Build a forest or a city of large meshes, or cut it into scenes.
- A component or a material is added to at most 500 selected objects at once. Moving, turning, duplicating and deleting have no such limit.
- Objects created while the game runs do not show in the editor's Hierarchy.
- [[Networking]] only delivers messages: objects are not synchronized by themselves, and nothing is encrypted.
