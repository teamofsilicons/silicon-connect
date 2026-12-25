"""Put the program of one published image at a path, verified from the image digest down.

    fetch_release.py sha256:<digest of ghcr.io/teamofsilicons/silicon-connect-server> <path>
"""
import hashlib, io, json, os, sys, tarfile, urllib.request

IMAGE = "teamofsilicons/silicon-connect-server"
digest, path = sys.argv[1:]
token = json.load(urllib.request.urlopen(f"https://ghcr.io/token?scope=repository:{IMAGE}:pull", timeout=30))["token"]


def fetch(kind, digest):
    accept = ", ".join(f"application/vnd.{t}+json" for t in (
        "oci.image.index.v1", "oci.image.manifest.v1", "docker.distribution.manifest.v2", "docker.distribution.manifest.list.v2"))
    request = urllib.request.Request(f"https://ghcr.io/v2/{IMAGE}/{kind}/{digest}")
    request.add_header("Accept", accept)
    request.add_unredirected_header("Authorization", f"Bearer {token}")
    data = urllib.request.urlopen(request, timeout=120).read()
    if "sha256:" + hashlib.sha256(data).hexdigest() != digest:
        sys.exit(f"{digest} does not match what was downloaded")
    return data


manifest = json.loads(fetch("manifests", digest))
if "manifests" in manifest:
    manifest = json.loads(fetch("manifests", next(
        m["digest"] for m in manifest["manifests"] if m["platform"]["architecture"] == "arm64")))
for layer in reversed(manifest["layers"]):
    with tarfile.open(fileobj=io.BytesIO(fetch("blobs", layer["digest"]))) as files:
        for member in files:
            if member.name.lstrip("./") == "usr/local/bin/silicon-connect-server":
                with open(path + ".new", "wb") as out:
                    out.write(files.extractfile(member).read())
                os.chmod(path + ".new", 0o755)
                os.replace(path + ".new", path)
                sys.exit(0)
sys.exit("the image has no silicon-connect-server")
