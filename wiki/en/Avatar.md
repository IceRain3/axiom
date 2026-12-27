[[Русский|Аватар]] · **English**

# Avatar: the type and the rest pose of a skeleton

An avatar tells the engine what skeleton a model has: whether it is a human, how the bones stand in rest, and which bone is which part of the body. It lets a clip of one model play right on another.

It is the file `avatar.aavatar` in the folder of the model. The import makes it for models with bones or animations and names it in the Animator. The rest pose comes from how the mesh was hung on its bones, so a pose saved by chance in the model file, the scene or the prefab does not spoil clips.

## Types

| Type | How clips play |
|---|---|
| Humanoid | Its own clips as they are. Clips of a skeleton with other names or sizes are carried over: the turns of the bones by the parts of the body, the way of the hips by its height. The legs bend so that the feet are where they are in the clip, and on the floor |
| Generic | Always as they are, with every shift of every bone. For animals, machines, weapons |
| None | The same as Generic |

The import takes Humanoid when upper and lower arms and legs of both sides are found by the names of the bones, else Generic.

## Setting it up

Choose the model file or its `avatar.aavatar` in the Project window. The Inspector shows the type and the parts of the body with a bone for each.

- A bone is wrong or was not found: choose another in the list.
- `⚠` marks a needed bone that was not found. Until they all are, clips play as they are.
- **Show fingers** opens the fingers.
- **Detect again** finds the parts by the names and forgets changes by hand.

Changes are written to the file at once and cannot be undone. Importing the model again renews the rest pose and keeps the type and the bones chosen by hand.

Feet may hang beside the hips instead of on the shins, as in some packs. They work too: a clip carried over puts them at the ends of the legs.

## In the Animator

The field **Avatar** of the [[Animator|Components-Miscellaneous]] chooses the file. One of another model with the same bones will do: set one up and give it to the others. "— none —" keeps to the names of the bones and the pose in the scene.

## Older projects

Models imported before play as they did. To give such a model an avatar:

1. Choose the model file and press **Make an avatar**.
2. Choose it in the field **Avatar** of the Animators that are in scenes and prefabs already.

## The warning about clips carried over

When a clip was carried over and some of its movements were left out, the console tells it once: the clip, the reason and the bones. For example:

> the clip Walk was made for other proportions (the hips at 0.900, here at 0.837) and is carried over to the bones of this one. Left out: shifts of Foot.L, Foot.R; turns of —; sizes of —.

What to do:

- the clip was made for this very model: give the Animator its avatar;
- shifts of all bones are needed: choose the type Generic;
- a spare bone was left out, such as a weapon in the hand: the pose of the body is not affected.
