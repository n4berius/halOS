"""halOS: ComfyUI's Download button for a missing model saves the file here, on the halOS machine.

ComfyUI's page otherwise hands such a link to the browser, which saves it on the computer in front of
it. web/downloads.js sends the link here instead. Only what that button offers is fetched: model
files from Hugging Face and Civitai, into ComfyUI's model folders. halOS lets only admins reach
ComfyUI.
"""

import asyncio
import logging
import os
import shutil
from urllib.parse import urlsplit

import aiohttp
from aiohttp import web

import folder_paths
from server import PromptServer
from yarl import URL

from .links import outside

WEB_DIRECTORY = "./web"
NODE_CLASS_MAPPINGS = {}

SITES = {"huggingface.co", "civitai.com", "civitai.red"}
KINDS = (".safetensors", ".sft", ".ckpt", ".pth", ".pt", ".gguf")
PART = ".halos-part"
# How many are kept in the list, finished and refused ones included.
LISTED = 50
# Left free on the drive, which halOS's own models share.
SPARE = 2 * 1024**3

# What is being fetched or was, by "folder/name", for the page to show.
downloads = {}
tasks = {}


class Refused(Exception):
    """Something to tell the person, in their words."""


def target(url, name, directory):
    """Where the file goes. Refuses what the button would never ask for."""
    if not all(isinstance(v, str) for v in (url, name, directory)):
        raise Refused("That isn't a model link.")
    link = urlsplit(url)
    if link.scheme != "https" or link.netloc not in SITES:
        raise Refused("halOS only fetches models from Hugging Face and Civitai.")
    if name != os.path.basename(name) or name.startswith(".") or not name.endswith(KINDS):
        raise Refused("That isn't a model file.")
    models = os.path.realpath(folder_paths.models_dir)
    key = folder_paths.map_legacy(directory)
    if key in ("custom_nodes", "configs") or key not in folder_paths.folder_names_and_paths:
        raise Refused(f"ComfyUI has no model folder called {directory}.")
    for folder in folder_paths.get_folder_paths(key):
        real = os.path.realpath(folder)
        if real.startswith(models + os.sep):
            return os.path.join(real, name)
    raise Refused(f"ComfyUI has no model folder called {directory}.")


def room(folder, size):
    if size and shutil.disk_usage(folder).free < size + SPARE:
        raise Refused(f"There isn't room on the drive for {size / 1024**3:.1f} GB.")


async def follow(http, url):
    """The answer at the end of the redirects. Each is looked at before it is asked."""
    url = URL(url)
    for _ in range(10):
        answer = await http.get(url, allow_redirects=False)
        if answer.status not in (301, 302, 303, 307, 308) or "Location" not in answer.headers:
            return answer
        answer.release()
        url = url.join(URL(answer.headers["Location"]))
        if not outside(str(url)):
            raise Refused("The site sent the download to an address halOS doesn't fetch from.")
    raise Refused("The site sent the download on too many times.")


def note(key, state):
    """Puts it in the list, and drops the oldest that aren't running."""
    downloads.pop(key, None)
    downloads[key] = state
    for old in [k for k, d in downloads.items() if d["state"] != "loading"][: max(0, len(downloads) - LISTED)]:
        del downloads[old]


async def fetch(url, path, state):
    part = path + PART
    try:
        os.makedirs(os.path.dirname(path), exist_ok=True)
        # No limit on the whole download, only on waiting for the next piece of it.
        timeout = aiohttp.ClientTimeout(total=None, sock_connect=30, sock_read=120)
        async with aiohttp.ClientSession(timeout=timeout, trust_env=True) as http:
            async with await follow(http, url) as answer:
                if answer.status in (401, 403):
                    raise Refused("The site asks you to sign in for this model. halOS can't do that here yet.")
                if answer.status != 200:
                    raise Refused(f"The site answered with error {answer.status}.")
                if answer.content_type == "text/html":
                    raise Refused("The site sent a web page, not the model. It may want you to sign in.")
                size = answer.content_length or 0
                room(os.path.dirname(path), size)
                state["total"] = size
                with open(part, "wb") as file:
                    async for chunk in answer.content.iter_chunked(1024 * 1024):
                        await asyncio.to_thread(file.write, chunk)
                        state["done"] += len(chunk)
                        if not size:
                            room(os.path.dirname(path), 1)
                if size and state["done"] != size:
                    raise Refused("The download stopped before the end. Try again.")
        os.replace(part, path)
        state["state"] = "done"
    except asyncio.CancelledError:
        state["state"] = "stopped"
    except Refused as e:
        state.update(state="failed", error=str(e))
    except Exception as e:
        logging.error("halOS model download of %s failed: %r", path, e)
        state.update(state="failed", error="The download didn't work. Try again.")
    finally:
        if os.path.exists(part):
            os.remove(part)


async def body(request):
    # A page elsewhere can't send this without asking first, which the answer refuses.
    if request.content_type != "application/json":
        raise web.HTTPUnsupportedMediaType()
    data = await request.json()
    if not isinstance(data, dict):
        raise web.HTTPBadRequest()
    return data


@PromptServer.instance.routes.post("/halos/models/download")
async def download(request):
    data = await body(request)
    name, directory = data.get("name"), data.get("directory")
    try:
        path = target(data.get("url"), name, directory)
    except Refused as e:
        note(f"{directory}/{name}", {"name": str(name), "folder": str(directory), "done": 0,
                                     "total": 0, "state": "failed", "error": str(e)})
        return web.json_response({"error": str(e)}, status=400)
    key = f"{directory}/{name}"
    if key in tasks and not tasks[key].done():
        return web.json_response({})
    state = {"name": name, "folder": directory, "done": 0, "total": 0, "state": "loading", "error": ""}
    note(key, state)
    if os.path.exists(path):
        state["state"] = "done"
    else:
        tasks[key] = asyncio.create_task(fetch(data["url"], path, state))
    return web.json_response({})


@PromptServer.instance.routes.get("/halos/models/downloads")
async def status(_request):
    return web.json_response(downloads)


@PromptServer.instance.routes.post("/halos/models/dismiss")
async def dismiss(request):
    """Stops a download that is running, or takes a finished one off the list."""
    key = (await body(request)).get("key")
    if key in tasks and not tasks[key].done():
        tasks[key].cancel()
    else:
        downloads.pop(key, None)
    return web.json_response({})


# What a stop in the middle of a download left behind.
for folder, _, files in os.walk(folder_paths.models_dir):
    for file in files:
        if file.endswith(PART):
            os.remove(os.path.join(folder, file))
