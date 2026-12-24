"""Rustio release jobs. All inputs except the GitHub token come from the tag and local files."""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
PUBLIC_KEY = ROOT / "signing/release-public.der"
MANIFEST = "rustio-release.json"
DIST = Path("dist")


def version_code(tag):
    match = re.fullmatch(r"v?(0|[1-9][0-9]{0,3})\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})", tag)
    if not match:
        raise ValueError(f"Expected a stable Rustio tag vX.Y.Z or X.Y.Z, got {tag!r}")
    major, minor, patch = map(int, match.groups())
    code = major * 1_000_000 + minor * 1000 + patch
    if not 0 < code < 2_100_000_000:
        raise ValueError("Version outside the Android versionCode range")
    return code


def branch_tag(subject):
    match = re.fullmatch(r"Release Rustio (v[0-9]+\.[0-9]+\.[0-9]+)", subject)
    if not match:
        raise ValueError("Expected the exact subject 'Release Rustio vX.Y.Z'")
    tag = match.group(1)
    version_code(tag)
    return tag


def build_version():
    if os.environ.get("GITHUB_REF_TYPE") == "tag":
        tag = os.environ["GITHUB_REF_NAME"]
    elif os.environ.get("RUSTIO_RELEASE_BUILD") == "true":
        if os.environ["GITHUB_REF"] != "refs/heads/rustio":
            raise ValueError("Only the rustio branch can request a release")
        subject = subprocess.check_output(["git", "log", "-1", "--format=%s"], text=True)
        tag = branch_tag(subject.rstrip("\n"))
    else:
        tag = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
    code = version_code(tag)
    print(f"tag={tag}")
    print(f"version={tag.removeprefix('v')}")
    print(f"code={code}")


def check_order(tag, published):
    proposed = version_code(tag)
    for existing in published:
        try:
            code = version_code(existing)
        except ValueError:
            continue
        if proposed <= code:
            raise ValueError(f"{tag} must be newer than the existing release {existing}")


def sha256(file):
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def asset(file):
    if file.is_symlink() or not file.is_file() or file.stat().st_size == 0:
        raise ValueError(f"Missing or invalid asset {file}")
    return {"name": file.name, "size": file.stat().st_size, "sha256": sha256(file)}


def sign(folder, tag, repository, key, public=PUBLIC_KEY):
    version_code(tag)
    version = tag.removeprefix("v")
    assets = [asset(folder / f"Rustio-{version}-android.apk")]
    mac = folder / f"Rustio-{version}-macos-arm64.zip"
    if mac.exists():
        assets.append(asset(mac))
    if {p.name for p in folder.iterdir()} != {entry["name"] for entry in assets}:
        raise ValueError("Unexpected files in release directory")
    data = {"tag": tag, "version": version, "repository": repository, "assets": assets}
    manifest = folder / MANIFEST
    signature = folder / (MANIFEST + ".sig")
    manifest.write_bytes((json.dumps(data, indent=2) + "\n").encode())
    # Keep the private key out of the command line, workspace and uploaded artifacts.
    subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", "/dev/stdin",
                    "-in", manifest, "-out", signature], input=key, check=True)
    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                    "-inkey", public, "-in", manifest, "-sigfile", signature], check=True)
    if signature.stat().st_size != 64:
        raise ValueError("Expected an Ed25519 signature")
    entries = [*assets, asset(manifest), asset(signature)]
    (folder / "SHA256SUMS").write_text("".join(f"{e['sha256']}  {e['name']}\n" for e in entries))


def verify_upload(folder, tag, release):
    if release["tag_name"] != tag or not release["draft"] or release["prerelease"]:
        raise ValueError("Unexpected draft release")
    files = {f.name: asset(f) for f in folder.iterdir()}
    if len(files) not in (4, 5) or len(release["assets"]) != len(files):
        raise ValueError("Unexpected release file set")
    for remote in release["assets"]:
        expected = files.pop(remote["name"])
        if (remote["state"] != "uploaded" or remote["size"] != expected["size"]
                or remote["digest"] != "sha256:" + expected["sha256"]):
            raise ValueError(f"GitHub could not confirm the digest for {remote['name']}")


def main(action):
    if action == "version":
        build_version()
        return
    tag = os.environ.get("RUSTIO_TAG") or os.environ["GITHUB_REF_NAME"]
    version_code(tag)
    if action == "check-order":
        check_order(tag, sys.stdin.read().splitlines())
    elif action == "sign":
        key = base64.b64decode(os.environ.pop("RUSTIO_UPDATE_KEY_BASE64"), validate=True)
        if not key:
            raise ValueError("Missing Rustio signing key")
        sign(DIST, tag, os.environ["GITHUB_REPOSITORY"], key)
    elif action == "verify-upload":
        verify_upload(DIST, tag, json.load(sys.stdin))
    else:
        raise ValueError(f"Unknown action {action}")


if __name__ == "__main__":
    main(sys.argv[1])
