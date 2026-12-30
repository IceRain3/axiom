[[Русский|Префабы]] · **English**

# Prefabs

A prefab is an object with its children and components in a `.aprefab` file. Put it into a scene as often as you like or create it from a script: a change of the file changes all instances.

**To make one:** select an object, **Edit → Create Prefab**. **To place it:** drag the file from the Project window into the Scene or the Hierarchy. From a script: [[Objects from Scripts|Objects-from-Scripts]].

## Open and change

- Double-click the `.aprefab` file in the Project window.
- The **Open** button in the Inspector of the file or of an instance.

The Hierarchy and the Scene then show the prefab alone, and the camera looks at it. Light and background are neutral ones of its own and do not get into the file. A model with bones stands in its rest pose, and clips of its Animator can be previewed here. An element of an interface lies on a canvas made for the time.

Everything works as in a scene: the Inspector, moving, children, components, materials. A prefab has an undo history of its own that does not reach the scene. What is new goes under the root of the prefab; the root itself cannot be deleted.

| Action | How |
| --- | --- |
| Save | **Ctrl+S** or the **Save** button over the Hierarchy |
| Write every change at once | the **Auto Save** checkbox |
| Go back to the scene | the **Back** button; with unsaved changes the editor asks |

The scene waits as it was: with its camera, selection, history and unsaved changes. Its instances are updated as soon as the prefab is saved. Other scenes are updated when they are opened in the editor, loaded by the game or built.

A change of a material file `.amat` works at once and everywhere, even when the prefab is closed without saving. The prefab also has a copy of the material, for when the file itself is gone.

## Overrides

Every instance has its own name, place, rotation and parent. The rest comes from the file until you change it on the instance: then the field is its own, and changes of the prefab leave it alone.

The Inspector of an instance lists its **Overrides**: the field, as the file has it and as the instance does.

| Button | What it does |
| --- | --- |
| **Apply** | write this one to the file: all instances change |
| **Revert** | take this one from the file |
| **Apply All**, **Revert All** | the same for the whole list |
| **Unpack** | untie it from the file: ordinary objects from then on |

Objects can be overrides too: those added to the instance and those taken from it. The scale of the root is an ordinary field. A root that is an element of an interface also has its own size and anchors.

Scenes saved earlier do not know what was changed in them. They look as before when they are opened, and all that differs from the file is in this list. Save such a scene once, and it follows its prefabs from then on.

## While the game runs

A prefab can be opened without stopping the game. Changes are saved to the file and take effect in the game when it is started again: the Console says so. Changes of material files are seen at once, also on objects that got the material from a script (`id.material = "Materials/A.amat"`).

## When something is wrong

- **A script, model or material is missing.** The prefab opens, the settings are kept, and the Console names the file.
- **Another program changed the file.** The editor asks what to keep: your changes or the file.
- **A prefab inside a prefab** is kept, but does not follow its own file: open and change it by itself.
