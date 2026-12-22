<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Таймлайн]] · **English**

Components from **Add Component › Timeline**. The values in the tables are those a component has when it is added.

## Playable Director

A timeline: tracks with clips in time. “Activation”: the object is seen only during its clips; “Animation”: the object's animator plays the chosen clip; “Sound”: the object's audio source plays during the clip; “Signal”: at the marker this object's scripts get on_signal(ctx, name). At the end: “Hold” keeps the last frame, “Loop” starts over, “Stop” stops. In scripts: ctx.play_timeline, ctx.pause_timeline, ctx.stop_timeline, ctx.timeline_time.

| Field | What it is | At first |
| --- | --- | --- |
| Length | shown | 0.00 s |
| On start | checkbox | on |
| At the end | choice: Hold, Loop, Stop | Stop |
| Start, s | number | 0 |
