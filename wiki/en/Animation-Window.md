[[Русский|Окно-Анимация]] · **English**

# The Animation window: editing clips

Here you pose a model with the mouse right in the scene and save that to a clip, `.aanim`: the grip of a weapon, a palm on the handguard, the way of a bolt. The game need not run.

## Opening a clip

- The button **✎** of a clip in the Animator section of the Inspector.
- Or **Window → Animation**: select an object with an Animator (or a bone under it) and press Open at the clip.

The scene shows the model on the chosen frame. The bones are drawn; a click on the point of a bone selects it. Blue circles mark hands and feet. **Close** brings the usual view of the scene back.

## The time line

| Action | What it does |
|---|---|
| Click or drag on the ruler at the top | go to a frame |
| `\|◀` and `▶\|` | to the key before and the next one |
| Click on a key, a frame around keys | pick them; with Ctrl, add to those picked |
| Drag picked keys | move them; keys in the new place are replaced |
| Delete | delete the picked ones |
| Copy here | copies of the picked keys begin at the current frame |
| Add a key | a key of the current pose for the selected bones, or, with none selected, for all |
| Ctrl + wheel, wheel | zoom, scroll |

The row All keys has the keys of all bones together: moving a key there moves the whole frame. Below are the rows of the selected bones, or, with **All bones** on, of every one. **Length** changes the duration; keys after the end are deleted.

**Loop** says whether the clip plays round and round: Yes for walking, No for a death or a blow, As the Animator for what the Animator or the layer is set to, which all older clips do. `looping` in `play_animation` goes before it. Importing the model again keeps this.

## Events

**Event on the frame** puts a mark where the time line stands. Below the line every event has its time, name and value, and on the line there is a row of its own, **Events**: marks are picked, moved, copied and deleted like keys. What a script does with them is in [[Animation in Scripts|Animation-in-Scripts]]. Importing the model again keeps the events.

## Colour, light, faces

Select an object under the Animator in the scene (or the Animator's own) and press **Add a value**. The list has what the object has: whether it is on, its colour, its glow, the brightness of its lamp, how solid it is in the interface, the shapes of its face. A key with what the scene has appears on the frame.

Then go to another frame and change the number or the colour in the row of the value: there is another key now. **Remove key** takes the key of this frame away, **×** all of them: the clip does not change this any more. On the time line the keys of values are in the row of their object, and are moved and copied with the keys of bones.

The colour is multiplied with that of the material, its fourth number is how opaque it is. The glow replaces that of the material. The scene shows all of it but the interface: how solid that is shows only in the game.

## Changing the pose

1. Turn **Record** on. Without it bones under the clip do not move, so that a pose does not get into the scene or the prefab by chance.
2. Go to a frame.
3. Move or turn a bone with the arrows in the scene or by numbers in the Inspector.

Nested objects such as a magazine or a bolt are edited the same way.

A switch decides where the change goes:

- **Key on the frame**: a key is made on this frame.
- **Shift the whole clip**: the change is added to every frame. The movement from frame to frame stays as it was. This is how a grip is corrected.

In the second mode there is a list **In these clips too**: tick idle, fire and reload, and they get the same change.

Ctrl+Z and Ctrl+Y work as usual; one drag is one step.

## Hands and feet

With **IK** on, a hand or a foot is pulled by its arrow, and the elbow, shoulder, knee and hip follow. The bones come from the [[avatar|Avatar]] of the model.

A hand can be held at a thing:

1. Put the hand in place, for example on the handguard.
2. Select the thing in the scene or the Hierarchy.
3. Press **Hold at “…”** at that hand below the time line.

Now, when the weapon or the other arm is moved, the hand stays on the thing. **Hold in the whole clip** puts it there on every frame. **Let go** ends it; holding itself lasts while the window has the model open, what the clip gets are turns of bones. When the thing is farther than the arm is long, the arm stretches out towards it.

## New clips and copies

- **New clip** makes an empty clip of one second in the folder `Animations`. An object without an Animator gets one.
- **Save** writes all changed clips (marked `*`). Saving the scene does the same.
- **More → Save a copy in place of this clip**: the new file takes its place in the Animator under the same name, scripts need no change.
- **More → Save a copy beside it**: a new clip named like its file; the old one stays.
- **More → Back to what the file has**: give unsaved changes up.

A clip in the folder of a model (`anim-0.aanim`) was made by the import, and importing again overwrites it. The window warns about that; press **Make a copy** and edit the copy.

A clip of another skeleton is copied first too: the copy is written for the bones of this model, with 30 keys a second.

## While the game runs

The scene shows the game then, so bones are not recorded with the mouse. But changes of keys and of the length, and undo, are seen in the running game at once, without a restart.
