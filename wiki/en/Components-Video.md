<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Видео]] · **English**

Components from **Add Component › Video**. The values in the tables are those a component has when it is added.

## Video Player

Plays video: .avi with Motion JPEG (or uncompressed) and animated .gif; convert others first, for example: ffmpeg -i in.mp4 -c:v mjpeg -q:v 3 -an out.avi. Sound inside a video is not played (add an Audio Source for sound). “On the material”: instead of the texture of the object's mesh; “Far/Near plane”: over the camera's whole frame, behind the scene or in front of it. In scripts: ctx.play_video, ctx.pause_video, ctx.stop_video, ctx.video_time.

| Field | What it is | At first |
| --- | --- | --- |
| Clip | choice from a list | — none — |
| On start | checkbox | on |
| Loop | checkbox | on |
| Speed | number | 1 |
| Output | choice: On the material, Far plane, Near plane, API only | On the material |
