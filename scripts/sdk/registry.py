#!/usr/bin/env python3
"""Queue upstream FUZIX revisions and publish their SDK catalog."""

import argparse
from itertools import islice
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import quote

from package import SCHEMA, archive_directory, digest, uses_bundled_fcc_z80, write_json

CATALOG = "sdk-catalog-v1"
HOSTS = ("darwin-arm64", "linux-amd64", "linux-arm64")
SHA = re.compile(r"[0-9a-f]{40}")
TAG_RECIPE_VERSION = 2
SDK_PATHS = (
    "Kernel/platform",
    ":(glob)Kernel/platform-*/**",
    ":(glob)Kernel/cpu-*/**",
    "Kernel/include",
    ":(glob)Kernel/syscall_exec*.c",
    "Kernel/Makefile",
    "Library",
    "Target",
    ":(glob)Applications/rules.*",
    ":(glob)Applications/util/Makefile.*",
    "Standalone/elf2aout.c",
    ":(exclude,glob)**/*.md",
    ":(exclude,glob)**/*.rst",
    ":(exclude,glob)**/README*",
    ":(exclude,glob)**/docs/**",
)

def run(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def valid_commit(commit):
    if not SHA.fullmatch(commit):
        raise ValueError(f"Invalid commit: {commit!r}")
    return commit


def catalog_from(path):
    if not path.is_file():
        return {"schema": SCHEMA, "refs": {}, "latest": {}, "processed": []}
    result = json.loads(path.read_text())
    if result["schema"] != SCHEMA:
        raise ValueError("Unsupported catalog version")
    return result


def host_catalog(host):
    return f"{CATALOG}-{host}"


def download_asset(repo, release, asset, path):
    url = f"https://github.com/{repo}/releases/download/{quote(release, safe='')}/{quote(asset, safe='')}"
    result = subprocess.run(["curl", "--fail", "--location", "--silent", "--show-error",
                             "--retry", "2", "--connect-timeout", "10",
                             "--remove-on-error", "--output", path, url])
    if result.returncode:
        subprocess.run(["gh", "release", "download", release, "--repo", repo,
                        "--pattern", asset, "--output", path, "--clobber"], check=True)


def download_catalog(path, repo, host):
    for tag in (host_catalog(host), CATALOG):
        release = release_exists(repo, tag)
        if release and any(asset["name"] == "catalog.json" for asset in release["assets"]):
            download_asset(repo, tag, "catalog.json", path)
            return


def changes_sdk(source, parent, commit):
    # Compare tree entries without fetching blobs from the partial clone.
    changed = subprocess.check_output(
        ["git", "diff-tree", "-r", "--no-commit-id", "--name-only", "--no-renames",
         parent, commit, "--", *SDK_PATHS],
        cwd=source,
    )
    return bool(changed)


def make_plan(source, previous, limit, requested=None):
    git = lambda *args: run("git", *args, cwd=source)
    head = valid_commit(git("rev-parse", "refs/remotes/origin/master^{commit}"))
    cursor = previous["refs"].get("master")
    if cursor:
        history = git("rev-list", "--first-parent", head).splitlines()
        if cursor in history:
            new_commits = list(reversed(history[:history.index(cursor)]))
            pending = [
                commit for parent, commit in zip([cursor, *new_commits], new_commits)
                if changes_sdk(source, parent, commit)
            ]
        else:
            print(f"::warning::The published master {cursor} is no longer in upstream master history")
            pending = [head]
    else:
        pending = [head]

    refs = {}
    for tag in git("tag", "--sort=-version:refname").splitlines():
        refs[tag] = valid_commit(git("rev-parse", "--verify", "--end-of-options", f"refs/tags/{tag}^{{commit}}"))

    # Reserve a slot for a release tag even when the branch is catching up.
    known = set(previous["processed"])
    pending_tags = list(dict.fromkeys(commit for commit in refs.values() if commit not in known))
    checked = set(previous.get("m68k_checked", []))
    tag_recipes = previous.get("tag_recipe_versions", {})
    # Retry missing boards on the current master even if upstream hasn't changed.
    revisions = [head if pending else cursor, *refs.values()]
    refresh_tags = {commit for commit in revisions if tag_recipes.get(commit, 0) < TAG_RECIPE_VERSION}
    refresh_z80 = refs.get("v0.4")
    if refresh_z80 == previous.get("z80_rescan"):
        refresh_z80 = None
    repair = refresh_z80 or next((commit for commit in revisions if commit in known and commit in refresh_tags), None)
    if not repair:
        repair = next((commit for commit in (cursor, *refs.values()) if commit in known and commit not in checked), None)
    rebuild = None
    if requested:
        rebuild = valid_commit(git("rev-parse", "--verify", "--end-of-options", f"{requested}^{{commit}}"))
        repair = rebuild
    branch_limit = max(1, limit - bool(pending_tags) - bool(repair))
    master = pending[:branch_limit]
    commits = [commit for commit in master if commit not in known]
    if repair and repair not in commits:
        commits.append(repair)
    for commit in islice((commit for commit in pending_tags if commit not in commits), limit - len(commits)):
        commits.append(commit)

    aliases_changed = any(previous["refs"].get(tag) != commit for tag, commit in refs.items() if commit in known)
    return {
        "build": commits,
        "publish": bool(commits or master or aliases_changed),
        "master": master,
        "refs": refs,
        "refresh_z80": refresh_z80 if refresh_z80 in commits and refresh_z80 != rebuild else None,
        "rebuild": rebuild,
        "refresh_tags": [commit for commit in commits if commit in refresh_tags],
        "repair": [commit for commit in commits if commit in known],
        "repair_manifests": {
            commit: previous.get("manifests", {}).get(commit, "manifest.json")
            for commit in commits if commit in known and commit != rebuild
        },
        "repair_releases": {
            commit: previous.get("revision_releases", {}).get(commit, f"sdk-{commit}")
            for commit in commits if commit in known and commit != rebuild
        },
    }


def release_exists(repo, tag):
    response = subprocess.run(
        ["gh", "api", f"repos/{repo}/releases/tags/{tag}"],
        text=True, capture_output=True,
    )
    if response.returncode == 0:
        return json.loads(response.stdout)
    if "HTTP 404" in response.stderr:
        return None
    raise RuntimeError(response.stderr)


def create_release(repo, tag, files):
    if any(not path.is_file() for path in files):
        raise RuntimeError(f"Missing files for {tag}")
    existing = release_exists(repo, tag)
    if existing and not existing["draft"]:
        expected = {path.name for path in files}
        actual = {asset["name"] for asset in existing["assets"]}
        if not expected <= actual:
            raise RuntimeError(f"Release {tag} is missing assets: {sorted(expected - actual)}")
        return
    gh = ["gh", "release"]
    if not existing:
        subprocess.run([*gh, "create", tag, "--repo", repo, "--draft", "--prerelease",
                        "--title", tag, "--notes", "Automated FUZIX SDK build."], check=True)
    subprocess.run([*gh, "upload", tag, *files, "--repo", repo, "--clobber"], check=True)
    subprocess.run([*gh, "edit", tag, "--repo", repo, "--draft=false", "--latest=false"], check=True)


def revision_location(catalog, commit):
    return (
        catalog.get("revision_releases", {}).get(commit, f"sdk-{commit}"),
        catalog.get("manifests", {}).get(commit, "manifest.json"),
    )


def reference_manifest(repo, commit, directory, release, asset):
    manifest = directory / commit / asset
    if not manifest.is_file():
        manifest.parent.mkdir(parents=True, exist_ok=True)
        download_asset(repo, release, asset, manifest)
    data = json.loads(manifest.read_text())
    if data["schema"] != SCHEMA or data["commit"] != commit:
        raise ValueError(f"Invalid SDK manifest for {commit}")
    return data


def host_report(directory, commit, host):
    data = json.loads((directory / commit / f"report-{host}.json").read_text())
    if data["commit"] != commit or data["host"] != host or data["schema"] != SCHEMA:
        raise ValueError(f"Invalid SDK report for {commit} on {host}")
    return data


def report_asset(directory, commit, host, report):
    asset = f"fuzix-sdk-{host}.tar.gz"
    if report.get("package", {}).get("asset") != asset:
        raise ValueError(f"Unexpected SDK asset in report for {host}")
    return directory / commit / asset


def publish_tools(repo, directory, host):
    tools = directory / f"fuzix-tools-{host}.tar.gz"
    if not tools.is_file():
        return None
    release = f"sdk-tools-{host}-{digest(tools)}"
    create_release(repo, release, [tools])
    return {"release": release, "asset": tools.name}


def add_assets(repo, release, files):
    existing = release_exists(repo, release)
    if not existing or existing["draft"]:
        create_release(repo, release, files)
    else:
        present = {asset["name"] for asset in existing["assets"]}
        missing = [file for file in files if file.name not in present]
        if missing:
            subprocess.run(["gh", "release", "upload", release, *missing, "--repo", repo], check=True)


def name_by_content(path):
    extension = ".tar.gz"
    stamped = path.with_name(f"{path.name.removesuffix(extension)}-{digest(path)}{extension}")
    path.rename(stamped)
    return stamped


def publish_revision(repo, commit, host, reports, output, previous, refresh_z80, rebuild):
    report = host_report(reports, commit, host)
    release = f"sdk-{commit}-{host}"
    files = []
    if previous:
        old_release, old_asset = previous
        manifest = reference_manifest(repo, commit, output, old_release, old_asset)
        # A refreshed manifest can still refer to SDKs from the shared release.
        manifest.setdefault("source_release", old_release)
        for package in manifest["packages"].values():
            package.setdefault("release", old_release)
        for target in manifest["targets"].values():
            for availability in target["hosts"].values():
                if package := availability.get("package"):
                    package.setdefault("release", old_release)
        source = reports / commit / "fuzix-source.tar.gz"
        if source.is_file():
            source = name_by_content(source)
            files.append(source)
            manifest.update(source_asset=source.name, source_release=release)
    z80_ready = set()
    if refresh_z80:
        z80_ready = {
            board for board, info in report["targets"].items()
            if uses_bundled_fcc_z80(info, info["availability"])
        }
        required_z80 = {"z80pack"}
        if previous:
            required_z80.update(board for board, info in manifest["targets"].items()
                                if uses_bundled_fcc_z80(info, info["hosts"].get(host, {})))
        if missing := required_z80 - z80_ready:
            raise RuntimeError(f"Z80 SDK refresh failed for {host}: {', '.join(sorted(missing))}")
    if previous:
        ready = {}
        changed = False
        for board, info in report["targets"].items():
            target = manifest["targets"].setdefault(board, {"hosts": {}})
            hosts = target["hosts"]
            availability = info["availability"]
            old = hosts.get(host, {})
            if old.get("status") == "bundled":
                if availability["status"] != "bundled" or not (rebuild or board in z80_ready):
                    continue
            if old.get("status") == "local":
                if availability["status"] not in ("bundled", "local") or not rebuild:
                    continue
            target.update({key: value for key, value in info.items() if key != "availability"})
            if availability["status"] in ("bundled", "local"):
                ready[board] = availability
            elif availability != old:
                hosts[host] = availability
                changed = True

        if ready:
            supplement = name_by_content(report_asset(reports, commit, host, report))
            files.append(supplement)
            package = {"release": release, "asset": supplement.name, "tools": publish_tools(repo, reports, host)}
            for board, availability in ready.items():
                manifest["targets"][board]["hosts"][host] = {**availability, "package": package}
        if not files and not changed:
            return old_release, old_asset
    else:
        source = name_by_content(reports / commit / "fuzix-source.tar.gz")
        files.append(source)
        manifest = {
            "schema": SCHEMA, "commit": commit, "targets": {}, "packages": {},
            "tools": {}, "source_asset": source.name, "source_release": release,
        }
        for board, info in report["targets"].items():
            availability = info.pop("availability")
            manifest["targets"][board] = {**info, "hosts": {host: availability}}
        if "package" in report:
            archive = name_by_content(report_asset(reports, commit, host, report))
            files.append(archive)
            manifest["packages"][host] = {"asset": archive.name, "release": release}
        if tools := publish_tools(repo, reports, host):
            manifest["tools"][host] = tools

    directory = output / commit
    directory.mkdir(parents=True, exist_ok=True)
    pending = directory / "pending.json"
    write_json(pending, manifest)
    metadata = pending.with_name(f"manifest-{digest(pending)}.json")
    pending.rename(metadata)
    add_assets(repo, release, [*files, metadata])
    return release, metadata.name


def set_latest(catalog, manifest, host, overwrite):
    for board, target in manifest["targets"].items():
        availability = target["hosts"].get(host, {})
        if availability.get("status") in ("bundled", "local"):
            hosts = catalog["latest"].setdefault(board, {})
            if overwrite or host not in hosts:
                hosts[host] = manifest["commit"]


def publish(repo, plan, catalog, reports, work, host):
    run_number = int(os.environ.get("GITHUB_RUN_NUMBER", "0"))
    if catalog.get("publication_run", 0) > run_number:
        print(f"A newer run already published the SDK catalog for {host}")
        return
    repairs = set(plan["repair"])
    checked = set(catalog.get("m68k_checked", []))
    manifests = catalog.setdefault("manifests", {})
    releases = catalog.setdefault("revision_releases", {})
    tag_recipes = catalog.setdefault("tag_recipe_versions", {})
    refresh_tags = set(plan.get("refresh_tags", []))
    known = set(catalog["processed"])
    for commit in plan["build"]:
        valid_commit(commit)
        if commit in known and commit not in repairs:
            continue
        previous = revision_location(catalog, commit) if commit in known else None
        refresh_z80 = commit == plan.get("refresh_z80")
        rebuild = commit == plan.get("rebuild")
        release, asset = publish_revision(repo, commit, host, reports, work, previous, refresh_z80, rebuild)
        manifests[commit] = asset
        releases[commit] = release
        if refresh_z80:
            catalog["z80_rescan"] = commit
        if commit in refresh_tags:
            tag_recipes[commit] = TAG_RECIPE_VERSION
        if host_report(reports, commit, host).get("m68k_compiler"):
            checked.add(commit)
        known.add(commit)
    for commit in plan["master"]:
        manifest = reference_manifest(repo, valid_commit(commit), work, *revision_location(catalog, commit))
        set_latest(catalog, manifest, host, overwrite=True)
        catalog["refs"]["master"] = commit
    for tag, commit in plan["refs"].items():
        if commit in known:
            catalog["refs"][tag] = commit
    tagged = set(plan["refs"].values())
    for commit in plan["build"]:
        if commit in tagged or commit in repairs:
            set_latest(
                catalog, reference_manifest(repo, valid_commit(commit), work, *revision_location(catalog, commit)), host,
                overwrite=commit == catalog["refs"].get("master"),
            )
    catalog["processed"] = sorted(known)
    catalog["m68k_checked"] = sorted(checked)
    catalog["publication_run"] = run_number
    output = work / "catalog.json"
    write_json(output, catalog)
    release = host_catalog(host)
    if release_exists(repo, release):
        subprocess.run(["gh", "release", "upload", release, output,
                        "--repo", repo, "--clobber"], check=True)
    else:
        create_release(repo, release, [output])


def tools_archive(source, host, output):
    tools = source / "toolchain"
    if (tools / "bin/fcc").is_file() or (tools / "m68k/bin/m68k-elf-gcc").is_file():
        output.mkdir(parents=True, exist_ok=True)
        archive_directory(source, output / f"fuzix-tools-{host}.tar.gz")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="action", required=True)
    plan = subcommands.add_parser("plan")
    plan.add_argument("source", type=Path)
    plan.add_argument("repository")
    plan.add_argument("output", type=Path)
    plan.add_argument("--limit", type=int, default=4)
    plan.add_argument("--revision")
    plan.add_argument("--host", choices=HOSTS, required=True)
    release = subcommands.add_parser("publish")
    release.add_argument("repository")
    release.add_argument("plan", type=Path)
    release.add_argument("reports", type=Path)
    release.add_argument("--host", choices=HOSTS, required=True)
    tools = subcommands.add_parser("tools")
    tools.add_argument("source", type=Path)
    tools.add_argument("host", choices=HOSTS)
    tools.add_argument("output", type=Path)
    args = parser.parse_args()

    if args.action == "tools":
        tools_archive(args.source, args.host, args.output)
        return
    with tempfile.TemporaryDirectory(prefix="fuzix-registry-") as temporary:
        work = Path(temporary)
        previous = work / "previous.json"
        download_catalog(previous, args.repository, args.host)
        catalog = catalog_from(previous)
        if args.action == "plan":
            if args.limit < 2:
                parser.error("--limit must be at least 2")
            write_json(args.output, make_plan(args.source, catalog, args.limit, args.revision))
        else:
            publish(args.repository, json.loads(args.plan.read_text()), catalog, args.reports, work, args.host)


if __name__ == "__main__":
    main()
