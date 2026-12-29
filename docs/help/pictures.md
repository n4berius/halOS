# Pictures

halOS makes pictures from a description, and changes pictures you give it. A separate program, stable-diffusion.cpp, does this beside your chat model, so chat keeps working.

## Set it up

1. Open **Chat**, then **Pictures**. Only admins can download.
2. Download the models you want. All may be used freely (Apache 2.0). The first download also brings stable-diffusion.cpp.

| Model | Good for | Memory while it works |
| --- | --- | --- |
| **FLUX.2 klein 4B** | Quick new pictures, and changes | about 12 GB |
| **Z-Image Turbo** | Photo-like new pictures | about 15 GB |
| **ERNIE-Image Turbo** | New pictures with words in them, such as signs and posters | about 16 GB |
| **Qwen-Image-Edit 2511** | Changes only, including words in a picture. Much slower | about 22 GB |

3. Choose the **Engine** and the **Model**, describe what you want and press **Make picture**. The options below fit the model you chose.

Halogen can also make pictures, on the NPU: turn on **flux2-klein-4b** under **Engines**, **Halogen**, **GPU and NPU**, and it is offered as an engine here. It draws up to 1024x1024, and halOS hasn't tried it on real hardware yet.

**Shape** offers square, wide and tall. **Custom size** takes your own width and height: 256 to 2048 a side, in steps of 16, and together at most as many dots as 1536x1024. These limits are the same for every model. A changed picture keeps the shape of yours.

To change a picture, pick one of yours under **Or change a picture of yours**, or press **Change** under one that halOS made. Say what should be different. FLUX.2 klein 4B and Qwen-Image-Edit 2511 can do this.

## Good to know

- This is new. halOS hasn't tried it on real hardware yet.
- The memory a model takes comes back five minutes after the last picture. If there isn't enough beside your chat model, halOS says so: choose a smaller chat model, or stop the engine under **Engines**.
- One request is made at a time. Others wait.
- You can leave the page, load it again or switch to another app on your phone: the picture is still made, and shows when you come back. **Stop** ends it.
- Pictures you make on this page are kept under **Chat**, then **Artifacts**. Admins can see them. Pictures an app makes with an API key are not kept.
- The files don't carry your description or the settings.

## Use it from an app or a script

Send requests with an **API key**, which you make under **Connect an app** or **Users and keys**. They work like OpenAI's images API.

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
| `model` | `flux2-klein-4b-gpu`, `z-image-turbo`, `ernie-image-turbo` or `qwen-image-edit-2511` (changes only) |
| `prompt` | The description, at most 4000 letters |
| `size` | `WIDTHxHEIGHT`. Each side is a multiple of 16 from 256 to 2048, at most 1536x1024 dots in all. A new picture is 1024x1024 if you leave it out, and a changed one keeps the shape of yours |
| `n` | How many, 1 to 4 |
| `seed` | Optional. The same number gives the same picture again |
| `output_format` | `png` (the default), `jpeg`, or for new pictures `webp` |
| `image[]` | For changes: 1 to 4 PNG or JPEG files |

Masks and picture links (`response_format: "url"`) aren't supported.

Halogen's NPU model `flux2-klein-4b` also makes pictures, through the same addresses. The name in `model` decides which of the two answers.
