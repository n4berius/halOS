#!/bin/bash
# Tries the image without a graphics card: ComfyUI starts, a custom node loads from the mounted
# folder, and pip installs into the folder that is kept. Usage: images/comfyui/test.sh IMAGE
set -euo pipefail
image=$1
data=$(mktemp -d)
name=comfyui-test
trap 'docker logs $name 2>&1 | tail -80; docker rm -f $name >/dev/null 2>&1 || true; sudo rm -rf "$data"' EXIT

mounts=()
for f in custom_nodes home input models output temp user venv; do
  mkdir "$data/$f"
  mounts+=(--volume "$data/$f:/data/$f")
done
mkdir "$data/custom_nodes/halos_test"
cat > "$data/custom_nodes/halos_test/__init__.py" <<'P'
class HalosTest:
    CATEGORY = "halos"
    FUNCTION = "run"
    RETURN_TYPES = ("STRING",)

    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {}}

    def run(self):
        return ("ok",)


NODE_CLASS_MAPPINGS = {"HalosTest": HalosTest}
P

start() {
  docker rm -f $name >/dev/null 2>&1 || true
  docker run -d --name $name --read-only --cap-drop=all --security-opt=no-new-privileges --user "0:0" \
    --stop-signal=SIGINT --publish 127.0.0.1:8188:8188 "${mounts[@]}" "$image" --cpu \
    --temp-directory /data/temp "$@" >/dev/null
  for _ in $(seq 120); do
    curl -fsS http://127.0.0.1:8188/system_stats >/dev/null 2>&1 && return
    sleep 2
  done
  echo "ComfyUI didn't answer" >&2
  return 1
}
# Without capabilities, root in the container writes only what belongs to it.
sudo chown -R 0:0 "$data"

start
grep -q HalosTest <<< "$(curl -fsS http://127.0.0.1:8188/object_info/HalosTest)"
docker logs $name 2>&1 | grep -i 'ComfyUI-Manager'
curl -fsS http://127.0.0.1:8188/v2/manager/version
grep -q personal_cloud <(sudo cat "$data/user/__manager/config.ini")
# A picture without any model, previewed and saved: both folders take it.
curl -fsS -H 'Content-Type: application/json' http://127.0.0.1:8188/prompt -d '{"prompt":{
  "1":{"class_type":"EmptyImage","inputs":{"width":64,"height":64,"batch_size":1,"color":255}},
  "2":{"class_type":"PreviewImage","inputs":{"images":["1",0]}},
  "3":{"class_type":"SaveImage","inputs":{"images":["1",0],"filename_prefix":"halos"}}}}' >/dev/null
made() { [ -n "$(sudo find "$data/output" "$data/temp/temp" -name "$1")" ]; }
for _ in $(seq 60); do made 'halos_*.png' && made 'ComfyUI_temp_*.png' && break; sleep 1; done
made 'halos_*.png'
made 'ComfyUI_temp_*.png'
# The Download button's part of halOS is there, and fetches nothing but models from the known sites.
downloads() {
  grep -q halos_downloads/downloads.js <<< "$(curl -fsS http://127.0.0.1:8188/extensions)"
  local answer
  answer=$(curl -sS -H 'Content-Type: application/json' http://127.0.0.1:8188/halos/models/download \
    -d '{"url":"https://example.com/a.safetensors","name":"a.safetensors","directory":"vae"}')
  grep -q "only fetches models" <<< "$answer"
  # A form on another page can't ask for one.
  [ "$(curl -sS -o /dev/null -w '%{http_code}' -d a=b http://127.0.0.1:8188/halos/models/download)" = 415 ]
}
downloads
# A download is only ever sent on to a public name.
docker exec -w /opt/halos/custom_nodes/halos_downloads $name python -B -c '
from links import outside
assert outside("https://cas-bridge.xethub.hf.co/x?sig=1")
for u in ["http://huggingface.co/x", "https://192.168.1.1/x", "https://127.1/x", "https://0x7f.0x1/x",
          "https://2130706433/x", "https://[::ffff:10.0.0.1]/x", "https://router/x", "https://localhost./x",
          "https://halos.local/x"]:
    assert not outside(u), u
'
docker exec $name /data/venv/bin/python -m pip install --no-cache-dir six==1.17.0
# It stops by itself, and soon, and empties its temporary folder without complaining.
docker stop --time 20 $name >/dev/null
if [ "$(docker inspect --format '{{.State.ExitCode}}' $name)" != 0 ]; then
  echo "ComfyUI didn't stop by itself" >&2
  exit 1
fi
if grep -q "Failed to remove temp directory" <<< "$(docker logs $name 2>&1)"; then
  echo "ComfyUI couldn't empty its temporary folder" >&2
  exit 1
fi
start --disable-all-custom-nodes
if grep -q HalosTest <<< "$(curl -fsS http://127.0.0.1:8188/object_info/HalosTest)"; then
  echo "The custom node was loaded although they are turned off" >&2
  exit 1
fi
downloads
docker exec $name /data/venv/bin/python -c 'import six'
echo "All good."
