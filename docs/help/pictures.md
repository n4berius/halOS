# Pictures

halOS makes pictures from a description, and changes pictures you give it. A separate program, stable-diffusion.cpp, does this beside your chat model, so chat keeps working.

## Set it up

1. Open **Chat**, then **Pictures**. Only admins can download.
2. Download **FLUX.2 klein 4B**, **Z-Image Turbo**, or both. Both may be used freely (Apache 2.0). The first download also brings stable-diffusion.cpp.
3. Describe what you want and press **Make picture**.

To change a picture, pick one of yours under **Or change a picture of yours**, or press **Change** under one that halOS made. Say what should be different. Only FLUX.2 klein 4B can do this.

## Good to know

- This is new. halOS hasn't tried it on real hardware yet.
- While it makes something, FLUX.2 klein takes about 12 GB of memory and Z-Image Turbo about 15 GB. The memory comes back five minutes after the last picture. If there isn't enough beside your chat model, halOS says so: choose a smaller chat model, or stop the engine under **Engines**.
- One request is made at a time. Others wait.
- **Stop waiting** takes the page's request back, but a picture that has started is still made.
- Pictures you make on this page are kept under **Chat**, then **Artifacts**. Admins can see them. Pictures an app makes with an API key are not kept.
- The files don't carry your description or the settings.

## Use it from an app or a script

Send requests with an **API key**, which you make under **Connect an app** or **Credentials**. They work like OpenAI's images API.

A new picture:

```
curl http://halos.local/v1/images/generations \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "z-image-turbo", "prompt": "A lighthouse at sunset", "size": "1344x768"}'
```

A changed picture:

```
curl http://halos.local/v1/images/edits \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -F model=flux2-klein-4b-gpu -F "prompt=Make the bicycle blue" -F "image[]=@bicycle.png"
```

The answer holds each picture in `data[].b64_json`. Use your machine's own address in place of `halos.local`, and `https://` when HTTPS is on. Give your app a long time-out.

| Field | What it is |
| --- | --- |
| `model` | `flux2-klein-4b-gpu` or `z-image-turbo` |
| `prompt` | The description, at most 4000 letters |
| `size` | `WIDTHxHEIGHT`. Each side is a multiple of 16 from 256 to 2048, at most 1536x1024 dots in all. A new picture is 1024x1024 if you leave it out, and a changed one keeps the shape of yours |
| `n` | How many, 1 to 4 |
| `seed` | Optional. The same number gives the same picture again |
| `output_format` | `png` (the default), `jpeg`, or for new pictures `webp` |
| `image[]` | For changes: 1 to 4 PNG or JPEG files |

Masks and picture links (`response_format: "url"`) aren't supported.

Halogen's NPU helper `flux2-klein-4b` also makes pictures, through the same addresses. The name in `model` decides which of the two answers.
