<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Меш]] · **English**

Components from **Add Component › Mesh**. The values in the tables are those a component has when it is added.

## Mesh Filter

No mesh is chosen: the object draws nothing.

Which mesh the object has: a built-in one (cube, sphere…) or a mesh of a project model. Its Mesh Renderer draws it. A mesh with a skeleton (a character) is kept by a Skinned Mesh Renderer and cannot be chosen here. Without a mesh the object is empty.

*Goes on an object without a mesh.*

| Field | What it is | At first |
| --- | --- | --- |
| Mesh | choice: — none —, Cube, Sphere, Cylinder, Capsule, Plane, Quad, Circle | — none — |

## Mesh Renderer

The object has no mesh: add a Mesh Filter and choose one.

Draws the mesh of the Mesh Filter. Switch it off and the mesh is not seen, but the object stays (collider, scripts, sound). Shadows: “None” casts none, “Shadow only” is unseen itself but casts a shadow. Receives: shadows of others are seen on it. The material is edited in the material section. In Front: the object and all under it are drawn before the rest and never go into walls: hands and weapons in first person.

*Goes on an object without a mesh.*

| Field | What it is | At first |
| --- | --- | --- |
| Material | choice from a list | — none — |
| Enabled | checkbox | on |
| Shadows | choice: None, Casts, Shadow only | Casts |
| Receives | checkbox | on |
| In Front | checkbox | off |

## Skinned Mesh Renderer

Draws a mesh bent by bones. It comes by itself when you drop a model with bones (FBX, glTF) into the scene; it cannot be added to a plain cube.
