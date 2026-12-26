<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Аудио]] · **English**

Components from **Add Component › Audio**. The values in the tables are those a component has when it is added.

## Audio Chorus Filter

The filter works on an object with an Audio Source (its sound) or an Audio Listener (all sound).

| Field | What it is | At first |
| --- | --- | --- |
| Dry signal | number from 0 to 1 | 0.5 |
| Chorus | number from 0 to 1 | 0.5 |
| Delay, ms | number | 40 |
| Frequency, Hz | number | 0.8 |
| Depth | number from 0 to 1 | 0.03 |

## Audio Distortion Filter

The filter works on an object with an Audio Source (its sound) or an Audio Listener (all sound).

| Field | What it is | At first |
| --- | --- | --- |
| Distortion | number from 0 to 1 | 0.5 |

## Audio Echo Filter

The filter works on an object with an Audio Source (its sound) or an Audio Listener (all sound).

| Field | What it is | At first |
| --- | --- | --- |
| Delay, ms | number | 500 |
| Drag | number from 0 to 1 | 0.5 |
| Dry signal | number from 0 to 1 | 1 |
| Echo | number from 0 to 1 | 1 |

## Audio High Pass Filter

The filter works on an object with an Audio Source (its sound) or an Audio Listener (all sound).

| Field | What it is | At first |
| --- | --- | --- |
| Cutoff, Hz | number | 5000 |
| Resonance (Q) | number | 1 |

## Audio Listener

The scene is heard from here, not from the camera. Filters on this object change all sound.

It has no settings.

## Audio Low Pass Filter

The filter works on an object with an Audio Source (its sound) or an Audio Listener (all sound).

| Field | What it is | At first |
| --- | --- | --- |
| Cutoff, Hz | number | 5000 |
| Resonance (Q) | number | 1 |

## Audio Reverb Filter

The filter works on an object with an Audio Source (its sound) or an Audio Listener (all sound).

| Field | What it is | At first |
| --- | --- | --- |
| Dry signal | number from 0 to 1 | 1 |
| Room | number from 0 to 1 | 0.4 |
| Decay, s | number | 1.5 |
| HF damping | number from 0 to 1 | 0.5 |

## Audio Reverb Zone

Inside the min. distance the listener hears the full reverb; it fades out at the max. distance.

| Field | What it is | At first |
| --- | --- | --- |
| Min. distance | number | 10 |
| Max. distance | number | 15 |
| Room | number from 0 to 1 | 0.6 |
| Decay, s | number | 2.5 |
| HF damping | number from 0 to 1 | 0.5 |

## Audio Source

Choose a clip or drag wav/ogg/mp3/flac from the Project window onto the object.

| Field | What it is | At first |
| --- | --- | --- |
| Clip | choice from a list | — none — |
| Volume | number from 0 to 1 | 1 |
| Pitch | number from 0.1 to 3 | 1 |
| Loop | checkbox | off |
| On start | checkbox | on |
| Group | choice: Sounds, Music, Voice | Sounds |
| 3D sound | checkbox | on |
| Range | number from 1 to 200 | 20 |
