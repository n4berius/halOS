#!/usr/bin/env python3
"""The approvals that halOS machines ask for before they install something. See signing/README.md.

approval.py request image <version> <sha256:...>       what to paste into approve.html
approval.py request engine <file>...
approval.py keys <text from approve.html>              writes the public keys into the image
approval.py image <version> <sha256:...> <approval> <new folder>
                                                       checks it, and writes the signature as an OCI
                                                       folder for skopeo to publish
approval.py verify <version> <sha256:...> <folder>    checks the signature of a published version, as
                                                       skopeo copies it into an OCI folder
approval.py engine <file> <approval>                   checks it, and writes <file>.sig
approval.py engine-missing <file>...                   the files without a fitting approval
approval.py sign <request>                             an approval by the key in HALOS_SIGNING_KEY, as
                                                       approve.html writes it. For GitHub's workflow
approval.py test-sign <secret.pem> <request>           an approval by a test's own key

KEYS names another folder with main.pem and spare.pem. Needs OpenSSL."""
import base64
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

KEYS = Path(os.environ.get("KEYS") or Path(__file__).parent.parent / "image/files/usr/share/halos/keys")
REPOSITORY = "ghcr.io/n4berius/halos"


def compact(value):
    return json.dumps(value, separators=(",", ":"))


def unpack(name, text):
    text = "".join(text.split())
    start = f"{name}:"
    if not text.startswith(start):
        sys.exit(f"That isn't what approve.html gives: it starts with {start}")
    return json.loads(base64.b64decode(text[len(start):], validate=True))


def signed_by(pem, text, signature):
    with tempfile.TemporaryDirectory() as d:
        (Path(d) / "key").write_text(pem)
        (Path(d) / "sig").write_bytes(bytes.fromhex(signature))
        return subprocess.run(
            ["openssl", "dgst", "-sha256", "-verify", f"{d}/key", "-signature", f"{d}/sig"],
            input=text.encode(), capture_output=True, check=False).returncode == 0


def image_text(version, digest):
    """What the container tools call a "simple signing" payload. approve.html writes the same."""
    return compact({
        "critical": {"identity": {"docker-reference": REPOSITORY},
                     "image": {"docker-manifest-digest": digest},
                     "type": "cosign container image signature"},
        "optional": {"version": version}})


def engine_text(file):
    data = Path(file).read_bytes()
    engine = json.loads(data)
    return compact({"type": "halOS engine file", "id": engine["id"], "version": engine["version"],
                    "sha256": hashlib.sha256(data).hexdigest()})


def approved(approval, text):
    """The item of the approval for exactly this text, by one of the keys in the image."""
    for item in unpack("halos-approval", approval):
        if item["text"] == text:
            for key in ("main", "spare"):
                if signed_by((KEYS / f"{key}.pem").read_text(), text, item["signature"]):
                    print(f"Approved with the {key} key.")
                    return item
            sys.exit("The approval was made with a key that halOS doesn't know.")
    sys.exit(f"The approval is for something else than:\n{text}")


def valid_digest(digest):
    if not re.fullmatch("sha256:[0-9a-f]{64}", digest):
        sys.exit(f"{digest} is no digest.")
    return digest


def request(kind, *rest):
    if kind == "image":
        version, digest = rest
        print(compact([{"halos": version, "image": valid_digest(digest).removeprefix("sha256:")}]))
        return
    items = [json.loads(engine_text(f)) for f in rest]
    print(compact([{"engine": i["id"], "version": i["version"], "file": i["sha256"]} for i in items]))


def keys(text):
    given = unpack("halos-keys", text)
    for name, signature in zip(("main", "spare"), given["signatures"], strict=True):
        if not signed_by(given[name], given["text"], signature):
            sys.exit(f"The {name} key doesn't fit its proof.")
    if given["main"] == given["spare"]:
        sys.exit("Both keys are the same.")
    KEYS.mkdir(parents=True, exist_ok=True)
    for name in ("main", "spare"):
        (KEYS / f"{name}.pem").write_text(given[name])
    print(f"Written to {KEYS}")


def image(version, digest, approval, folder):
    text = image_text(version, valid_digest(digest))
    item = approved(approval, text)
    blobs = Path(folder) / "blobs/sha256"
    blobs.mkdir(parents=True)

    def blob(kind, data):
        name = hashlib.sha256(data).hexdigest()
        (blobs / name).write_bytes(data)
        return {"mediaType": kind, "digest": f"sha256:{name}", "size": len(data)}

    layer = blob("application/vnd.dev.cosign.simplesigning.v1+json", text.encode())
    layer["annotations"] = {
        "dev.cosignproject.cosign/signature": base64.b64encode(bytes.fromhex(item["signature"])).decode()}
    config = blob("application/vnd.oci.image.config.v1+json", compact({
        "architecture": "", "os": "", "config": {},
        "rootfs": {"type": "layers", "diff_ids": [layer["digest"]]}}).encode())
    kind = "application/vnd.oci.image.manifest.v1+json"
    manifest = blob(kind, compact({
        "schemaVersion": 2, "mediaType": kind, "config": config, "layers": [layer]}).encode())
    manifest["annotations"] = {"org.opencontainers.image.ref.name": "signature"}
    (Path(folder) / "oci-layout").write_text('{"imageLayoutVersion":"1.0.0"}')
    (Path(folder) / "index.json").write_text(compact({"schemaVersion": 2, "manifests": [manifest]}))


def verify(version, digest, folder):
    text = image_text(version, valid_digest(digest)).encode()
    blobs = Path(folder) / "blobs/sha256"

    def read(item):
        data = (blobs / valid_digest(item["digest"]).removeprefix("sha256:")).read_bytes()
        if "sha256:" + hashlib.sha256(data).hexdigest() != item["digest"]:
            sys.exit("The signature's files don't fit their names.")
        return data

    for manifest in json.loads((Path(folder) / "index.json").read_bytes())["manifests"]:
        for layer in json.loads(read(manifest))["layers"]:
            signature = layer.get("annotations", {}).get("dev.cosignproject.cosign/signature")
            if not signature or read(layer) != text:
                continue
            for key in ("main", "spare"):
                if signed_by((KEYS / f"{key}.pem").read_text(), text.decode(), base64.b64decode(signature).hex()):
                    print(f"Signed with the {key} key.")
                    return
    sys.exit(f"No key of halOS signed {digest} as version {version}.")


def engine(file, approval):
    Path(f"{file}.sig").write_text(json.dumps(approved(approval, engine_text(file)), indent=2) + "\n")


def engine_missing(*files):
    for file in files:
        sig = Path(f"{file}.sig")
        text = engine_text(file)
        item = json.loads(sig.read_text()) if sig.exists() else {}
        if item.get("text") != text or not any(
                signed_by((KEYS / f"{k}.pem").read_text(), text, item["signature"]) for k in ("main", "spare")):
            print(file)


def secret_pem(key):
    """The key as OpenSSL wants it, from the 14 groups of approve.html: 32 bytes and 3 to check them."""
    letters = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
    key = re.sub("[^0-9A-Z]", "", key.upper().translate(str.maketrans("OIL", "011")))
    if len(key) != 56 or set(key) - set(letters):
        sys.exit("The secret isn't a whole key. It has 14 groups of four.")
    number = 0
    for c in key:
        number = number << 5 | letters.index(c)
    data = number.to_bytes(35, "big")
    if hashlib.sha256(data[:32]).digest()[:3] != data[32:]:
        sys.exit("There is a mistake in the secret. Compare it with the key in the password manager.")
    der = bytes.fromhex("30310201010420") + data[:32] + bytes.fromhex("a00a06082a8648ce3d030107")
    return f"-----BEGIN EC PRIVATE KEY-----\n{base64.b64encode(der).decode()}\n-----END EC PRIVATE KEY-----\n"


def sign(asked):
    key = os.environ.get("HALOS_SIGNING_KEY", "")
    if not key.strip():
        sys.exit("The secret HALOS_SIGNING_KEY isn't there. signing/README.md says how to add it.")
    with tempfile.TemporaryDirectory() as d:
        file = Path(d) / "key"
        file.touch(0o600)
        file.write_text(secret_pem(key))
        test_sign(str(file), asked)


def test_sign(secret, asked):
    items = []
    for r in json.loads(asked):
        if "halos" in r:
            text = image_text(r["halos"], f"sha256:{r['image']}")
        else:
            text = compact({"type": "halOS engine file", "id": r["engine"], "version": r["version"],
                            "sha256": r["file"]})
        signature = subprocess.run(["openssl", "dgst", "-sha256", "-sign", secret],
                                   input=text.encode(), capture_output=True, check=True).stdout
        items.append({"text": text, "signature": signature.hex()})
    print("halos-approval:" + base64.b64encode(compact(items).encode()).decode())


COMMANDS = {"request": request, "keys": keys, "image": image, "verify": verify, "engine": engine, "engine-missing": engine_missing, "sign": sign, "test-sign": test_sign}
if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in COMMANDS:
        sys.exit(__doc__)
    try:
        COMMANDS[sys.argv[1]](*sys.argv[2:])
    except (TypeError, ValueError, KeyError) as e:
        sys.exit(f"That can't be read: {e}")
