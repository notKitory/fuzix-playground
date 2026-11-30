#!/usr/bin/env python3
"""Assemble and publish one complete FUZIX download per host."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

from package import SCHEMA, archive_directory, digest, write_json
from registry import HOSTS, catalog_from, create_release, download_catalog, release_exists, valid_commit

BUNDLE_RELEASE = "sdk-full-v1"
LEGACY_RELEASE = "prebuilt-latest"


def download(repo, release, names, directory):
    directory.mkdir(parents=True, exist_ok=True)
    missing = sorted(set(names) - {entry.name for entry in directory.iterdir()})
    if missing:
        command = ["gh", "release", "download", release, "--repo", repo, "--dir", directory]
        for name in missing:
            command.extend(["--pattern", name])
        subprocess.run(command, check=True)
    for name in names:
        if not (directory / name).is_file():
            raise ValueError(f"Missing bundle component {release}/{name}")


def add_revision(repo, host, releases, commit, manifest_asset):
    release = f"sdk-{valid_commit(commit)}"
    folder = releases / release
    download(repo, release, [manifest_asset], folder)
    manifest = json.loads((folder / manifest_asset).read_text())
    if manifest["schema"] != SCHEMA or manifest["commit"] != commit:
        raise ValueError(f"Invalid manifest for {commit}")

    packages = set()
    toolsets = []
    if package := manifest["packages"].get(host):
        packages.add(package["asset"])
    if tools := manifest["tools"].get(host):
        toolsets.append(tools)
    for target in manifest["targets"].values():
        availability = target["hosts"].get(host, {})
        if package := availability.get("package"):
            packages.add(package["asset"])
            if tools := package.get("tools"):
                toolsets.append(tools)
    download(repo, release, [manifest["source_asset"], *packages], folder)
    for tools in toolsets:
        download(repo, tools["release"], [tools["asset"]], releases / tools["release"])


def add_legacy(repo, host, root, releases):
    published = release_exists(repo, LEGACY_RELEASE)
    if not published:
        raise RuntimeError("The release with the CLI and emulator images is missing")
    available = {asset["name"] for asset in published["assets"]}
    cli = f"fuzix-cli-{host}.tar.gz"
    marker = f"bundle-cli-{host}.json"
    needed = {cli, marker, f"fuzix-sdk-{host}.tar.gz"}
    optional = {f"fuzix-sdk-m68k-{host}.tar.gz"}
    optional.update(name for name in available if name.startswith("fuzix-emulator-")
                    and name.endswith(f"-{host}.tar.gz"))
    if f"fuzix-emulator-cpmsim-{host}.tar.gz" not in available:
        optional.add(f"z80pack-runtime-{host}.tar.gz")
    legacy = releases / LEGACY_RELEASE
    if not needed <= available:
        raise RuntimeError(f"The release lacks the bundle-capable CLI or base SDK for {host}")
    download(repo, LEGACY_RELEASE, [*needed, *(optional & available)], legacy)
    with tarfile.open(legacy / cli, "r:gz") as archive:
        entry = archive.getmember("fuzix")
        if not entry.isfile():
            raise ValueError("The CLI archive does not contain a regular executable")
        with (root / "fuzix").open("wb") as binary:
            shutil.copyfileobj(archive.extractfile(entry), binary)
    (root / "fuzix").chmod(0o755)
    (legacy / cli).unlink()
    (legacy / marker).rename(root / "cli.json")


def prepare(repo, host, output):
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="fuzix-full-") as temporary:
        root = Path(temporary)
        releases = root / "releases"
        catalog_path = releases / "sdk-catalog-v1" / "catalog.json"
        catalog_path.parent.mkdir(parents=True)
        download_catalog(catalog_path, repo)
        if not catalog_path.is_file():
            raise RuntimeError("The SDK catalog has not been published")
        catalog = catalog_from(catalog_path)
        for commit in sorted(catalog["processed"]):
            asset = catalog.get("manifests", {}).get(commit, "manifest.json")
            add_revision(repo, host, releases, commit, asset)
        add_legacy(repo, host, root, releases)
        (root / "platform").write_text(host + "\n")
        (root / "repository").write_text(repo + "\n")
        archive = output / f"fuzix-full-{host}.tar.gz"
        archive_directory(root, archive)
        if archive.stat().st_size >= 2_147_483_648:
            raise RuntimeError(f"{archive.name} exceeds the GitHub release asset limit")
        asset = archive.with_name(f"fuzix-full-{host}-{digest(archive)}.tar.gz")
        archive.rename(asset)
        write_json(output / f"bundle-{host}.json", {"schema": SCHEMA, "asset": asset.name})


def publish(repo, artifacts):
    archives = []
    indices = []
    for host in HOSTS:
        directory = artifacts / f"full-{host}"
        index = directory / f"bundle-{host}.json"
        info = json.loads(index.read_text())
        asset = directory / info["asset"]
        if info["schema"] != SCHEMA or asset.name != f"fuzix-full-{host}-{digest(asset)}.tar.gz":
            raise ValueError(f"Invalid bundle for {host}")
        archives.append(asset)
        indices.append(index)

    existing = release_exists(repo, BUNDLE_RELEASE)
    if not existing or existing["draft"]:
        create_release(repo, BUNDLE_RELEASE, [*archives, *indices])
    else:
        names = {asset["name"] for asset in existing["assets"]}
        new_archives = [archive for archive in archives if archive.name not in names]
        if new_archives:
            subprocess.run(["gh", "release", "upload", BUNDLE_RELEASE, *new_archives, "--repo", repo], check=True)
        subprocess.run(["gh", "release", "upload", BUNDLE_RELEASE, *indices, "--repo", repo, "--clobber"], check=True)
    links = [
        f"- [{host}](https://github.com/{repo}/releases/download/{BUNDLE_RELEASE}/{archive.name})"
        for host, archive in zip(HOSTS, archives)
    ]
    notes = "Download the complete package for your host.\n\n" + "\n".join(links)
    subprocess.run(["gh", "release", "edit", BUNDLE_RELEASE, "--repo", repo,
                    "--title", "Complete FUZIX packages", "--notes", notes], check=True)


def stale(repo):
    catalog = release_exists(repo, "sdk-catalog-v1")
    if not catalog:
        return True
    legacy = release_exists(repo, LEGACY_RELEASE)
    bundle = release_exists(repo, BUNDLE_RELEASE)
    if not legacy or not bundle:
        return True
    catalog_time = next((asset["updated_at"] for asset in catalog["assets"] if asset["name"] == "catalog.json"), "")
    indices = {asset["name"]: asset["updated_at"] for asset in bundle["assets"]}
    for host in HOSTS:
        names = {f"fuzix-cli-{host}.tar.gz", f"bundle-cli-{host}.json",
                 f"fuzix-sdk-{host}.tar.gz", f"fuzix-sdk-m68k-{host}.tar.gz"}
        legacy_time = max(
            (asset["updated_at"] for asset in legacy["assets"] if asset["name"] in names
             or (asset["name"].startswith("fuzix-emulator-") and asset["name"].endswith(f"-{host}.tar.gz"))),
            default="",
        )
        if indices.get(f"bundle-{host}.json", "") < max(catalog_time, legacy_time):
            return True
    return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    pack = subcommands.add_parser("prepare")
    pack.add_argument("repo")
    pack.add_argument("host", choices=HOSTS)
    pack.add_argument("directory", type=Path)
    post = subcommands.add_parser("publish")
    post.add_argument("repo")
    post.add_argument("directory", type=Path)
    check = subcommands.add_parser("stale")
    check.add_argument("repo")
    args = parser.parse_args()
    if args.command == "prepare":
        prepare(args.repo, args.host, args.directory.resolve())
    elif args.command == "publish":
        publish(args.repo, args.directory.resolve())
    else:
        print(str(stale(args.repo)).lower())


if __name__ == "__main__":
    main()
