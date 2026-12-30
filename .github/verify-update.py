"""Check staged Velopack assets against the client trust anchor before publishing."""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def verify(dist, tag):
    source = Path("apps/desktop/src/updater.rs").read_text(encoding="utf-8")
    raw = source.split("const PUBLIC_KEY: [u8; 32] = [")[1].split("];")[0]
    key = bytes(map(int, re.findall(r"\d+", raw)))
    if len(key) != 32:
        raise ValueError("Invalid public key")
    feed = dist / "releases.win.json"
    with tempfile.TemporaryDirectory() as tmp:
        public = Path(tmp) / "public.der"
        public.write_bytes(bytes.fromhex("302a300506032b6570032100") + key)
        subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                        "-inkey", str(public), "-keyform", "DER", "-in", str(feed),
                        "-sigfile", str(feed) + ".sig"], check=True)
    assets = json.loads(feed.read_bytes())["Assets"]
    current = [a for a in assets if a["Version"] == tag.removeprefix("v")]
    if not any(a["Type"] == "Full" for a in current):
        raise ValueError("Missing full update")
    for item in current:
        name = item["FileName"]
        if name != Path(name).name or not name.endswith(".nupkg"):
            raise ValueError("Invalid package name")
        file = dist / name
        with file.open("rb") as handle:
            digest = hashlib.file_digest(handle, "sha256").hexdigest()
        if file.stat().st_size != item["Size"] or digest != item["SHA256"].lower():
            raise ValueError(f"Package checksum mismatch for {name}")
        print(f"Verified {name}")


if __name__ == "__main__":
    verify(Path(sys.argv[1]), sys.argv[2])
