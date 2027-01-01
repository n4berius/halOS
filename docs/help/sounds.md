# Music and sound effects

halOS makes songs and sound effects from a description. There are two ways. A separate program, audio.cpp, does it beside your chat model, so chat keeps working. Or Halogen (0.25.0 or newer) does it with a community package: as the [second model](engine.md) beside your chat model, or in place of it.

## Set it up with audio.cpp

1. Open **Chat**, then **Music & sounds**. Only admins can download.
2. Download **ACE Music V1 Flash** for songs, **MOSS SoundEffect v2.0** for sound effects, or both. ACE Music asks you to accept its terms first. The first download also brings audio.cpp.
3. Choose **Music** or **Sound effects**, the **Engine** and the **Model**. Describe what you want and press **Make music** or **Make sound**.

## Or let Halogen make them

1. Open **Models** and download a package marked **Music** or **Sound effects**. The music one asks you to accept ACE Music's terms first.
2. Use it, as you would a chat model. Chat waits from now on.
3. Open **Chat**, then **Music & sounds**. Halogen is chosen under **Engine**. If you also have audio.cpp's models, you can choose audio.cpp there instead.
4. To chat again, switch back to a chat model under **Models**.

These packages are new, and halOS hasn't tried them on real hardware yet. In the list under Good to know, the points on time and memory are about audio.cpp.

## Good to know

- A song can take a few minutes.
- While it works, a bar shows about how long is left. audio.cpp doesn't report how far it is, so this is an estimate from earlier sounds on your machine, and the first one is a guess.
- While it makes something, music takes about 20 GB of memory and sound effects about 8 GB. The memory comes back five minutes after the last sound. If there isn't enough beside your chat model, halOS says so: choose a smaller chat model, or stop the engine under **Engines**.
- You can leave the page, load it again or switch to another app on your phone: halOS finishes what you asked for, and shows it when you come back. **Stop** ends it.
- One sound is made at a time. Others wait.
- Sounds you make on this page are kept under **Chat**, then **Artifacts**. Admins can see them. Sounds an app makes with an API key are not kept.
- Music is made with [ACE Music](https://acemusic.ai), whose terms ask for that credit wherever you offer it.

## Use it from an app or a script

Send a request to `/v1/audio/speech` with an **API key**, which you make under **Connect an app** or **Users and keys**. The answer is the sound itself, a WAV file.

A song:

```
curl http://halos.local/v1/audio/speech \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "ace-music-v1-flash", "input": "Warm lo-fi hip hop with piano, 80 bpm", "options": {"duration_sec": 30}}' \
  --output song.wav
```

A sound effect:

```
curl http://halos.local/v1/audio/speech \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "moss-soundeffect-v2", "input": "Heavy rain on a tin roof", "options": {"duration_sec": 5, "negative_prompt": "voices, music"}}' \
  --output rain.wav
```

Use your machine's own address in place of `halos.local`, and `https://` when HTTPS is on. A song can take several minutes, so give your app a long time-out. If something goes wrong, the answer is not a sound but a message that says why.

| Field | What it is |
| --- | --- |
| `model` | `ace-music-v1-flash` or `moss-soundeffect-v2` |
| `input` | The description, at most 4000 letters |
| `seed` | Optional. The same number gives the same sound again |
| `options` | Optional settings, below |

| Option | For | What it does |
| --- | --- | --- |
| `duration_sec` | both | Length in seconds: up to 600 for music, 30 for effects |
| `lyrics` | music | What is sung, with marks such as `[Verse]`. Without it the music has no singing |
| `language` | music | The language of the lyrics, such as `en` |
| `num_inference_steps` | music | More steps, more time. 15 if you leave it out |
| `negative_prompt` | effects | What to leave out |
| `num_steps` | effects | More steps, more time. 100 if you leave it out |
| `guidance_scale` | effects | How closely it keeps to the description, 4 if you leave it out |

Other fields and options are turned down or left aside. Answers come in one piece, never as a stream.

When Halogen is set to a sound package, send the same request with the name that `/v1/models` gives as `model`, and with `options`. A request without `options` goes to Halogen as it is, in the words of Halogen's own documentation, such as `seconds` for the length.
