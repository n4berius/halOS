#!/bin/sh
# Starts ComfyUI. Arguments are passed on to it.
set -eu
data=/data
venv=$data/venv

# What custom nodes install with pip goes into this folder, so that it is still there next time.
# It sees the image's own packages. A new Python makes it anew.
want=$(python -c 'import sys; print("%d.%d" % sys.version_info[:2])')
if [ "$(cat "$venv/.halos-python" 2>/dev/null || true)" != "$want" ]; then
  find "$venv" -mindepth 1 -delete
  python -m venv --system-site-packages "$venv"
  echo "$want" > "$venv/.halos-python"
fi

# The folders for models, as ComfyUI expects them.
cp -Rn /opt/comfyui/models/. "$data/models/" 2>/dev/null || true

# ComfyUI-Manager installs custom nodes and models. It listens on every address inside this
# container, which only halOS's sign-in reaches, and that is what "personal_cloud" says.
manager=$data/user/__manager
if [ ! -e "$manager/config.ini" ]; then
  mkdir -p "$manager"
  printf '[default]\nsecurity_level = normal\nnetwork_mode = personal_cloud\n' > "$manager/config.ini"
fi

exec "$venv/bin/python" /opt/comfyui/main.py --listen 0.0.0.0 --port 8188 --base-directory "$data" \
  --enable-manager --disable-partner-nodes \
  --extra-model-paths-config /opt/halos/paths.yaml \
  --whitelist-custom-nodes halos_downloads "$@"
