#!/usr/bin/env python3
"""Assemble and publish the complete offline FUZIX kit per host."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

from package import SCHEMA, archive_directory, digest, write_json
from registry import HOSTS, catalog_from, add_assets, download_asset, download_catalog, host_catalog, release_exists, revision_location, valid_commit

BUNDLE_RELEASE = "sdk-full-v1"
LEGACY_RELEASE = "prebuilt-latest"
RELEASE_ASSET_LIMIT = 2_147_483_648
ARCHIVE_TARGET = RELEASE_ASSET_LIMIT * 4 // 5


def download(repo, release, names, directory):
    directory.mkdir(parents=True, exist_ok=True)
    for name in sorted(set(names)):
        if not (directory / name).is_file():
            download_asset(repo, release, name, directory / name)


def add_revision(repo, host, releases, commit, release, manifest_asset):
    valid_commit(commit)
    folder = releases / release
    download(repo, release, [manifest_asset], folder)
    manifest = json.loads((folder / manifest_asset).read_text())
    if manifest["schema"] != SCHEMA or manifest["commit"] != commit:
        raise ValueError(f"Invalid manifest for {commit}")

    packages = set()
    toolsets = []
    if package := manifest["packages"].get(host):
        packages.add((package.get("release", release), package["asset"]))
    if tools := manifest["tools"].get(host):
        toolsets.append(tools)
    for target in manifest["targets"].values():
        availability = target["hosts"].get(host, {})
        if package := availability.get("package"):
            packages.add((package.get("release", release), package["asset"]))
            if tools := package.get("tools"):
                toolsets.append(tools)
    source_release = manifest.get("source_release", release)
    packages.add((source_release, manifest["source_asset"]))
    for package_release, asset in sorted(packages):
        download(repo, package_release, [asset], releases / package_release)
    for tools in toolsets:
        download(repo, tools["release"], [tools["asset"]], releases / tools["release"])


def add_legacy(repo, host, root, releases, cli_override):
    published = release_exists(repo, LEGACY_RELEASE)
    if not published:
        raise RuntimeError("The release with the CLI and emulator images is missing")
    available = {asset["name"] for asset in published["assets"]}
    cli = f"fuzix-cli-{host}.tar.gz"
    marker = f"bundle-cli-{host}.json"
    needed = {f"fuzix-sdk-{host}.tar.gz"} if cli_override else {cli, marker, f"fuzix-sdk-{host}.tar.gz"}
    optional = {f"fuzix-sdk-m68k-{host}.tar.gz"}
    optional.update(name for name in available if name.startswith("fuzix-emulator-")
                    and name.endswith(f"-{host}.tar.gz"))
    if f"fuzix-emulator-cpmsim-{host}.tar.gz" not in available:
        optional.add(f"z80pack-runtime-{host}.tar.gz")
    legacy = releases / LEGACY_RELEASE
    if not needed <= available:
        raise RuntimeError(f"The release lacks the bundle-capable CLI or base SDK for {host}")
    assets = needed | (optional & available)
    if marker in available:
        download(repo, LEGACY_RELEASE, [marker], legacy)
        checksums = json.loads((legacy / marker).read_text()).get("assets", {})
    else:
        checksums = {}
    download(repo, LEGACY_RELEASE, assets, legacy)
    for name in sorted(assets & checksums.keys()):
        if digest(legacy / name) != checksums[name]:
            raise RuntimeError(f"The published {name} changed while assembling the offline kit")
    if cli_override:
        shutil.copyfile(cli_override, root / "fuzix")
        write_json(root / "cli.json", {"schema": SCHEMA, "commit": os.environ["GITHUB_SHA"], "build": "cross"})
        (legacy / marker).unlink(missing_ok=True)
    else:
        with tarfile.open(legacy / cli, "r:gz") as archive:
            entry = archive.getmember("fuzix")
            if not entry.isfile():
                raise ValueError("The CLI archive does not contain a regular executable")
            with (root / "fuzix").open("wb") as binary:
                shutil.copyfileobj(archive.extractfile(entry), binary)
        (legacy / cli).unlink()
        (legacy / marker).rename(root / "cli.json")
    (root / "fuzix").chmod(0o755)


def archive_parts(entries):
    part = []
    size = 0
    for path in entries:
        # Tar headers, padding, and long filenames add to the input size.
        entry_size = path.stat().st_size + 4096
        if part and size + entry_size > ARCHIVE_TARGET:
            yield part
            part = []
            size = 0
        part.append(path)
        size += entry_size
    if part:
        yield part


def write_bundle_archive(root, entries, output, stem):
    archive = output / f"{stem}.tar.gz"
    # Most members are already compressed SDK or emulator archives.
    archive_directory(root, archive, entries, compresslevel=1)
    if archive.stat().st_size >= RELEASE_ASSET_LIMIT:
        raise RuntimeError(f"{archive.name} exceeds the GitHub release asset limit")
    asset = archive.with_name(f"{stem}-{digest(archive)}.tar.gz")
    archive.rename(asset)
    return asset.name


def prepare(repo, host, output, cli_override=None):
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="fuzix-full-") as temporary:
        root = Path(temporary)
        releases = root / "releases"
        catalog_path = releases / "sdk-catalog-v1" / "catalog.json"
        catalog_path.parent.mkdir(parents=True)
        download_catalog(catalog_path, repo, host)
        if not catalog_path.is_file():
            raise RuntimeError("The SDK catalog has not been published")
        catalog = catalog_from(catalog_path)
        for commit in sorted(catalog["processed"]):
            add_revision(repo, host, releases, commit, *revision_location(catalog, commit))
        add_legacy(repo, host, root, releases, cli_override)
        (root / "platform").write_text(host + "\n")
        (root / "repository").write_text(repo + "\n")
        entries = sorted(path for path in root.rglob("*") if path.is_file())
        stem = f"fuzix-full-{host}"
        parts = []
        if sum(path.stat().st_size + 4096 for path in entries) <= ARCHIVE_TARGET:
            asset = write_bundle_archive(root, entries, output, stem)
        else:
            base = [path for path in entries if path.parent == root or path == catalog_path]
            legacy = [path for path in entries if path.parent == releases / LEGACY_RELEASE]
            combined = next(archive_parts([*base, *legacy]))
            if set(base) <= set(combined):
                base = sorted(combined)
            asset = write_bundle_archive(root, base, output, stem)
            base_files = set(base)
            for part in archive_parts(path for path in entries if path not in base_files):
                parts.append(write_bundle_archive(root, part, output, f"{stem}-sdk"))
        index = {
            "schema": SCHEMA,
            "asset": asset,
            "generation": generation(),
            "sdk_generation": catalog.get("publication_run", 0),
        }
        if parts:
            index["parts"] = parts
        if cli_override:
            index["cli_commit"] = os.environ["GITHUB_SHA"]
        write_json(output / f"bundle-{host}.json", index)


def generation():
    return int(os.environ.get("GITHUB_RUN_NUMBER", "0"))


def bundle_release(host, cross=False):
    return f"{BUNDLE_RELEASE}-{host}" + ("-cross" if cross else "")


def current_index(repo, release, name):
    metadata = release_exists(repo, release)
    if not metadata or not any(asset["name"] == name for asset in metadata["assets"]):
        return {}
    data = subprocess.check_output(
        ["gh", "release", "download", release, "--repo", repo, "--pattern", name, "--output", "-"],
        text=True,
    )
    return json.loads(data)


def freshness(index):
    return index.get("sdk_generation", 0), index.get("generation", 0)


def publish(repo, host, directory, cross):
    index = directory / f"bundle-{host}.json"
    info = json.loads(index.read_text())
    if info["schema"] != SCHEMA:
        raise ValueError(f"Invalid bundle index for {host}")
    file_names = [info["asset"], *info.get("parts", [])]
    files = []
    for position, name in enumerate(file_names):
        asset = directory / name
        stem = f"fuzix-full-{host}" + ("-sdk" if position else "")
        if name != asset.name or name != f"{stem}-{digest(asset)}.tar.gz":
            raise ValueError(f"Invalid bundle archive for {host}: {name}")
        files.append(asset)
    release = bundle_release(host, cross)
    if freshness(current_index(repo, release, index.name)) > freshness(info):
        print(f"A newer bundle already exists for {host}")
        return
    add_assets(repo, release, files)
    metadata = release_exists(repo, release)
    if not metadata:
        raise RuntimeError(f"Release {release} is not available after adding the bundle")
    label = "Linux cross-build" if cross else "native build"
    download = f"https://github.com/{repo}/releases/download/{release}"
    notes = f"[Download {host} ({label})]({download}/{files[0].name})"
    if len(files) > 1:
        notes += "\n\nFor the complete offline kit, extract the package above and every SDK archive below into the same directory.\n"
        notes += "\n".join(f"- [SDK archive {number}]({download}/{asset.name})"
                           for number, asset in enumerate(files[1:], 1))
    subprocess.run(["gh", "api", "--method", "PATCH", f"repos/{repo}/releases/{metadata['id']}",
                    "--raw-field", f"name=Complete FUZIX package for {host} ({label})",
                    "--raw-field", f"body={notes}", "--silent"], check=True)
    subprocess.run(["gh", "release", "upload", release, index, "--repo", repo, "--clobber"], check=True)


def publish_legacy(repo, host, directory):
    marker = f"bundle-cli-{host}.json"
    previous = current_index(repo, LEGACY_RELEASE, marker)
    if previous.get("generation", 0) > generation():
        print(f"A newer native CLI already exists for {host}")
        return
    files = sorted(path for path in directory.iterdir() if path.name != marker)
    if not (directory / marker).is_file() or any(not path.name.endswith(f"-{host}.tar.gz") for path in files):
        raise ValueError(f"Unexpected legacy assets for {host}")
    if not required_legacy(host) <= {marker, *(path.name for path in files)}:
        raise ValueError(f"Missing required legacy assets for {host}")
    marker_path = directory / marker
    index = json.loads(marker_path.read_text())
    index["assets"] = {**previous.get("assets", {}), **{path.name: digest(path) for path in files}}
    write_json(marker_path, index)
    if not release_exists(repo, LEGACY_RELEASE):
        # The host publishers share this compatibility release, but their asset names are disjoint.
        try:
            subprocess.run(["gh", "release", "create", LEGACY_RELEASE, "--repo", repo,
                            "--title", "Latest CLI, SDK and emulator packages",
                            "--notes", "Native FUZIX packages by host."], check=True)
        except subprocess.CalledProcessError:
            if not release_exists(repo, LEGACY_RELEASE):
                raise
    subprocess.run(["gh", "release", "upload", LEGACY_RELEASE, *files, "--repo", repo, "--clobber"], check=True)
    subprocess.run(["gh", "release", "upload", LEGACY_RELEASE, marker_path,
                    "--repo", repo, "--clobber"], check=True)


def required_legacy(host):
    return {
        f"bundle-cli-{host}.json",
        f"fuzix-cli-{host}.tar.gz",
        f"fuzix-sdk-{host}.tar.gz",
        f"fuzix-emulator-cpmsim-{host}.tar.gz",
        f"fuzix-emulator-v68-{host}.tar.gz",
        f"fuzix-emulator-68knano-{host}.tar.gz",
        f"fuzix-emulator-rc2014-{host}.tar.gz",
        f"fuzix-emulator-rcbus-z80-{host}.tar.gz",
        f"fuzix-emulator-rcbus-z180-{host}.tar.gz",
        f"fuzix-emulator-rcbus-6502-{host}.tar.gz",
        f"fuzix-emulator-mini68k-{host}.tar.gz",
    }


def host_state(repo, host):
    catalog = release_exists(repo, host_catalog(host)) or release_exists(repo, "sdk-catalog-v1")
    legacy = release_exists(repo, LEGACY_RELEASE)
    complete = release_exists(repo, bundle_release(host))
    marker = f"bundle-cli-{host}.json"
    assets = legacy["assets"] if legacy else []
    need_legacy = not required_legacy(host) <= {asset["name"] for asset in assets}
    catalog_times = [asset["updated_at"] for asset in (catalog["assets"] if catalog else [])
                     if asset["name"] == "catalog.json"]
    index_times = [asset["updated_at"] for asset in (complete["assets"] if complete else [])
                   if asset["name"] == f"bundle-{host}.json"]
    legacy_times = [asset["updated_at"] for asset in assets
                    if asset["name"] == marker or asset["name"].endswith(f"-{host}.tar.gz")]
    stale = not index_times or max(index_times) < max(catalog_times + legacy_times, default="")
    return need_legacy, stale


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    for name in ("prepare", "publish", "legacy", "state", "cross-needed"):
        command = subcommands.add_parser(name)
        command.add_argument("repo")
        command.add_argument("host", choices=HOSTS)
        if name in ("prepare", "publish", "legacy"):
            command.add_argument("directory", type=Path)
        if name == "prepare":
            command.add_argument("--cli", type=Path)
        if name == "publish":
            command.add_argument("--cross", action="store_true")
    args = parser.parse_args()
    if args.command == "prepare":
        prepare(args.repo, args.host, args.directory.resolve(), args.cli)
    elif args.command == "publish":
        publish(args.repo, args.host, args.directory.resolve(), args.cross)
    elif args.command == "legacy":
        publish_legacy(args.repo, args.host, args.directory.resolve())
    elif args.command == "cross-needed":
        index = current_index(args.repo, bundle_release(args.host, cross=True), f"bundle-{args.host}.json")
        print(str(index.get("cli_commit") != os.environ["GITHUB_SHA"]).lower())
    else:
        print(" ".join(str(flag).lower() for flag in host_state(args.repo, args.host)))


if __name__ == "__main__":
    main()
