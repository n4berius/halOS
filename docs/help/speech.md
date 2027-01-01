# Speech

halOS reads text aloud, and writes down what a recording says. audio.cpp does this beside your chat model, so chat keeps working. Halogen can also do either one itself, with a community package: as the [second model](engine.md) beside your chat model, or in place of it.

## Set it up

1. Open **Chat**, then **Speech**. Only admins can download.
2. Download **Supertonic 3** to read text aloud. Its maker asks you to accept its terms first.
3. Download **Parakeet TDT** or **Qwen3-ASR** to write down recordings. Parakeet is quick and knows 25 European languages. Qwen3-ASR also knows Chinese, Japanese, Korean and Arabic, among others, and is slower.

The first download also brings audio.cpp.

Halogen can do both on the NPU as well. Turn on one of its speech models under **Engines**, **Halogen**, **GPU and NPU**, and Halogen is offered as an engine on this page. halOS hasn't tried these on real hardware yet.

## A voice that Halogen runs

**VoxCPM2** reads text aloud in 30 languages, in a voice you describe. The community made it for Halogen 0.25 or newer, and halOS hasn't tried it on real hardware yet.

1. Open **Models**, then **Find models**, and download **VoxCPM2**. It is about 5 GB.
2. Choose it under **Engines** → **Second model**, so that chat goes on. If there isn't room, use it instead: it takes the place of your chat model, and chat waits until you switch back.
3. Open **Chat**, then **Speech**, and choose **Halogen** as the **Engine**.

## Copy a voice

VoxCPM2 can also read in a voice copied from a short recording. Only copy your own voice, or the voice of someone who said you may. halOS hasn't tried this on real hardware yet.

1. With VoxCPM2 in use, open **Chat**, then **Speech**, and press **Add a voice** under **Your voices**.
2. Give it a name. Press **Choose a file**, or **Record**. Use 5 to 30 seconds of one person speaking, with no music or noise.
3. If you like, type what the recording says. The copy is usually closer then.
4. Tick the box to say you may copy this voice, and press **Save voice**.
5. Above, choose the name under **Voice**, type your text and press **Read aloud**. Under **Manner** you can say how to speak. Leave it empty for the closest copy: what the recording says isn't used with a manner, or with a very long text.

You can keep 10 voices. Other people who sign in, admins too, can't see, hear or use yours. Somebody with full access to the machine itself could still read the files. The recordings are on the encrypted part of the drive, and are not in backups of the settings. **Remove** deletes a recording, and removing an account deletes its voices. Speech you make is kept under **Artifacts** like any other, where admins can see it.

An app with your own API key can ask for one of your voices by its name: `"voice": "Grandma"`. A key that belongs to nobody in particular, such as a service token, can't. halOS doesn't let apps add or remove voices.

## A described voice

Under **Voice and manner**, say what the voice should be like, such as "A calm older narrator", or leave it empty. It takes at most 2,000 letters at a time, and fewer in Chinese or Japanese. It gives a WAV file.

For a described voice, an app sends `input`, `"voice": "default"` and, if it likes, `instructions` for the voice to `/v1/audio/speech`, and gets WAV back.

## Writing down that Halogen does

**Cohere Transcribe 2.0** writes down recordings in 14 languages: Arabic, Chinese, Dutch, English, French, German, Greek, Italian, Japanese, Korean, Polish, Portuguese, Spanish and Vietnamese. The community made it for Halogen 0.25 or newer, and halOS hasn't tried it on real hardware yet.

1. Open **Models**, then **Find models**, and download **Cohere Transcribe 2.0**. It is about 4 GB.
2. Choose it under **Engines** → **Second model**, so that chat goes on. If there isn't room, use it instead: it takes the place of your chat model, and chat waits until you switch back.
3. Open **Chat**, then **Speech**, and choose **Halogen** as the **Engine** under **Write down a recording**.

The page takes about 13 minutes of recording at a time.

An app sends the recording as `file` to `/v1/audio/transcriptions`, with `"model": "wenis/cohere-transcribe-2-0"`.

## Read text aloud

Choose the **Engine** and the **Model**. Type or paste the text, choose a voice and the language of the text, and press **Read aloud**. You can listen and save it: audio.cpp gives an MP3 file, Halogen a WAV file. Halogen takes at most 4,096 letters at a time.

The voices are each model's own, except for the voices you copy with VoxCPM2.

## Write down a recording

Choose the **Engine** and the **Model**. Press **Choose a file** and pick sound or video, or press **Record** to use your microphone. Then press **Write it down**. You can copy the words or save them as a text file. With Halogen, your browser turns the recording into a form Halogen reads, which works for about 13 minutes of sound.

A browser gives a page the microphone only over HTTPS. Turn it on under **Settings**, **HTTPS**, or choose a file instead.

## Good to know

- A long recording takes a while.
- One piece of speech or sound is made at a time. Others wait.
- The memory comes back five minutes after the last use. If there isn't enough beside your chat model, halOS says so: choose a smaller chat model, or stop the engine under **Engines**.
- You can leave the page, load it again or switch to another app on your phone: halOS finishes what you asked for, and shows it when you come back. **Stop** ends it.
- Speech and written-down words are also kept under **Chat**, **Artifacts**. What an app makes with an API key is not kept.

## Use it from an app or a script

Apps that work with OpenAI's audio addresses can use halOS. Give them your machine's address, an **API key** and the model's name. You make keys under **Connect an app** or **Users and keys**.

Write down a recording:

```
curl http://halos.local/v1/audio/transcriptions \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -F model=parakeet-tdt-0.6b-v3 \
  -F file=@meeting.m4a
```

| Field | What it is |
| --- | --- |
| `file` | Sound or video, at most 200 MB and three hours. WAV, MP3, M4A, OGG, FLAC, WebM, MP4 and more |
| `model` | `parakeet-tdt-0.6b-v3` or `qwen3-asr-1.7b` |
| `language` | Optional, such as `de`. Parakeet finds the language by itself |
| `response_format` | `json` (the default), `text` or `verbose_json`, which also says how long the recording is |

Read text aloud:

```
curl http://halos.local/v1/audio/speech \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "supertonic-3", "input": "Dinner is ready.", "voice": "F1"}' \
  --output dinner.mp3
```

| Field | What it is |
| --- | --- |
| `model` | `supertonic-3` |
| `input` | The text, at most 20,000 letters |
| `voice` | `F1` to `F5` or `M1` to `M5`. OpenAI's names, such as `alloy`, work too and pick one of these |
| `language` | The language of the text, such as `de`. Without it the text is read as English |
| `speed` | 0.25 to 4. 1 if you leave it out |
| `response_format` | `mp3` (the default), `wav`, `opus`, `aac`, `flac` or `pcm` |

Use your machine's own address in place of `halos.local`, and `https://` when HTTPS is on. Times for each word, subtitles and streaming are not there yet.
