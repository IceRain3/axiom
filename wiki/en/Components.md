<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты]] · **English**

A component gives an object one ability: to be drawn, to collide, to sound. They are added with the **Add Component** button at the bottom of the Inspector. Each one here is a plugin of its own in the `plugins/` folder.

An object can have several components of one kind (two colliders, three sounds), except those that describe the whole object: Rigidbody, Camera, Animator, Canvas, Button and the like. A script works with the first one.

Different components go together in any way: a camera, a light, a sound and a Rigidbody fit on one cube. When two of them move the same thing, the order is this:

- A Character Controller moves the object itself. A Rigidbody beside it neither falls nor is thrown, and its own colliders go with the character and are not in its way.
- An Animator goes before an Animation: a bone that the Animator's clip moves is the Animator's. The other bones, and the time when the Animator plays nothing, are the Animation's.
- A NavMesh Agent does not go around its own obstacle; other agents do.
- A Mesh Collider and a Cloth without a mesh do nothing, and the Inspector says «No mesh».
- A Terrain beside another mesh is kept on a hidden node of the object; both are drawn.

These do not go together: a Character Controller and an Articulation Body; two layout groups, two graphics or two controls of the interface on one object; a second Event System in a scene.

### [[Audio|Components-Audio]]

- Audio Chorus Filter
- Audio Distortion Filter
- Audio Echo Filter
- Audio High Pass Filter
- Audio Listener
- Audio Low Pass Filter
- Audio Reverb Filter
- Audio Reverb Zone
- Audio Source

### [[Effects|Components-Effects]]

- Halo
- Lens Flare
- Line Renderer
- Particle System
- Projector
- Trail Renderer
- Visual Effect

### [[Events|Components-Events]]

- Event System
- Event Trigger
- Graphic Raycaster
- Physics Raycaster
- Standalone Input Module

### [[Input|Components-Input]]

- Player Input
- Player Input Manager

### [[Layout|Components-Layout]]

- Aspect Ratio Fitter
- Canvas
- Canvas Group
- Canvas Scaler
- Content Size Fitter
- Grid Layout Group
- Horizontal Layout Group
- Layout Element
- Rect Transform
- Vertical Layout Group

### [[Mesh|Components-Mesh]]

- Mesh Filter
- Mesh Renderer
- Skinned Mesh Renderer

### [[Miscellaneous|Components-Miscellaneous]]

- Aim Constraint
- Animation
- Animator
- Billboard Renderer
- Grid
- Look At Constraint
- Parent Constraint
- Particle System Force Field
- Position Constraint
- Rotation Constraint
- Scale Constraint
- Sprite Mask
- Sprite Shape Renderer
- Terrain
- Volume
- Wind Zone

### [[Navigation|Components-Navigation]]

- NavMesh Agent
- NavMesh Obstacle
- Off Mesh Link

### [[Physics|Components-Physics]]

- Articulation Body
- Box Collider
- Capsule Collider
- Character Controller
- Character Joint
- Cloth
- Configurable Joint
- Constant Force
- Fixed Joint
- Hinge Joint
- Mesh Collider
- Rigidbody
- Sphere Collider
- Spring Joint
- Terrain Collider
- Wheel Collider

### [[Rendering|Components-Rendering]]

- Camera
- Canvas Renderer
- Flare Layer
- LOD Group
- Lens Flare
- Light
- Light Anchor
- Light Probe Group
- Light Probe Proxy Volume
- Occlusion Area
- Occlusion Portal
- Reflection Probe
- Skybox
- Sorting Group
- Sprite Renderer
- Streaming Controller
- Text Mesh
- URP Decal Projector

### [[Tilemap|Components-Tilemap]]

- Tilemap
- Tilemap Renderer

### [[Timeline|Components-Timeline]]

- Playable Director

### [[UI|Components-UI]]

- Button
- Dropdown
- Image
- Input Field
- Mask
- Outline
- Position As UV1
- Raw Image
- Rect Mask 2D
- Scroll Rect
- Scrollbar
- Selectable
- Shadow
- Slider
- Text
- Toggle
- Toggle Group

### [[UI Toolkit|Components-UI-Toolkit]]

- UI Document

### [[Video|Components-Video]]

- Video Player
