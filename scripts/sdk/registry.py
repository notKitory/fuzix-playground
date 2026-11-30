#!/usr/bin/env python3
"""Queue upstream FUZIX revisions and publish their SDK catalog."""

import argparse
from itertools import islice
import json
from pathlib import Path
import re
import subprocess
import tempfile

from package import SCHEMA, archive_directory, digest, write_json

CATALOG = "sdk-catalog-v1"
HOSTS = ("darwin-arm64", "linux-amd64", "linux-arm64")
SHA = re.compile(r"[0-9a-f]{40}")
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


def download_catalog(path, repo):
    if not release_exists(repo, CATALOG):
        return
    subprocess.run(["gh", "release", "download", CATALOG, "--repo", repo,
                    "--pattern", "catalog.json", "--output", path], check=True)


def changes_sdk(source, parent, commit):
    result = subprocess.run(
        ["git", "diff", "--quiet", "--no-renames", parent, commit, "--", *SDK_PATHS],
        cwd=source, check=False,
    )
    if result.returncode not in (0, 1):
        result.check_returncode()
    return result.returncode == 1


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
    branch_limit = limit - bool(pending_tags)
    master = pending[:branch_limit]
    commits = [commit for commit in master if commit not in known]
    if requested:
        commit = valid_commit(git("rev-parse", "--verify", "--end-of-options", f"{requested}^{{commit}}"))
        if commit not in known and commit not in commits:
            if len(commits) == limit:
                master = master[:-1]
                commits.pop()
            commits.append(commit)
    for commit in islice((commit for commit in pending_tags if commit not in commits), limit - len(commits)):
        commits.append(commit)

    aliases_changed = any(previous["refs"].get(tag) != commit for tag, commit in refs.items() if commit in known)
    return {
        "build": commits,
        "publish": bool(commits or master or aliases_changed),
        "master": master,
        "refs": refs,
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


def reference_manifest(repo, commit, directory):
    manifest = directory / commit / "manifest.json"
    if not manifest.is_file():
        manifest.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(["gh", "release", "download", f"sdk-{commit}", "--repo", repo,
                        "--pattern", "manifest.json", "--output", manifest], check=True)
    data = json.loads(manifest.read_text())
    if data["schema"] != SCHEMA or data["commit"] != commit:
        raise ValueError(f"Invalid SDK manifest for {commit}")
    return data


def assemble_manifest(repo, commit, reports, output):
    existing = release_exists(repo, f"sdk-{commit}")
    if existing and not existing["draft"]:
        reference_manifest(repo, commit, output)
        return
    manifest = {
        "schema": SCHEMA, "commit": commit, "targets": {}, "packages": {},
        "tools": {}, "source_asset": "fuzix-source.tar.gz",
    }
    files = []
    for host in HOSTS:
        host_files = reports / f"sdk-{host}"
        report = json.loads((host_files / commit / f"report-{host}.json").read_text())
        if report["commit"] != commit or report["host"] != host or report["schema"] != SCHEMA:
            raise ValueError(f"Invalid SDK report for {commit} on {host}")
        for board, info in report["targets"].items():
            availability = info.pop("availability")
            target = manifest["targets"].setdefault(board, {**info, "hosts": {}})
            if any(target[key] != value for key, value in info.items()):
                raise ValueError(f"Inconsistent SDK inventory for {board} at {commit}")
            target["hosts"][host] = availability
        if "package" in report:
            asset = f"fuzix-sdk-{host}.tar.gz"
            if report["package"]["asset"] != asset:
                raise ValueError(f"Unexpected SDK asset in report for {host}")
            files.append(host_files / commit / asset)
            manifest["packages"][host] = {"asset": asset}
        tools = host_files / f"fuzix-tools-{host}.tar.gz"
        if tools.is_file():
            release = f"sdk-tools-{host}-{digest(tools)}"
            create_release(repo, release, [tools])
            manifest["tools"][host] = {"release": release, "asset": tools.name}
        if host == "linux-amd64":
            files.append(host_files / commit / "fuzix-source.tar.gz")
    if any(set(target["hosts"]) != set(HOSTS) for target in manifest["targets"].values()):
        raise ValueError(f"Host inventories differ for {commit}")
    metadata = output / commit / "manifest.json"
    metadata.parent.mkdir(parents=True, exist_ok=True)
    write_json(metadata, manifest)
    create_release(repo, f"sdk-{commit}", [*files, metadata])


def set_latest(catalog, manifest, overwrite):
    for board, target in manifest["targets"].items():
        for host, availability in target["hosts"].items():
            status = availability["status"]
            if status in ("bundled", "local"):
                hosts = catalog["latest"].setdefault(board, {})
                if overwrite or host not in hosts:
                    hosts[host] = manifest["commit"]


def publish(repo, plan, catalog, reports, work):
    for commit in plan["build"]:
        assemble_manifest(repo, valid_commit(commit), reports, work)
    known = set(catalog["processed"]) | set(plan["build"])
    for commit in plan["master"]:
        manifest = reference_manifest(repo, valid_commit(commit), work)
        set_latest(catalog, manifest, overwrite=True)
        catalog["refs"]["master"] = commit
    for tag, commit in plan["refs"].items():
        if commit in known:
            catalog["refs"][tag] = commit
    tagged = set(plan["refs"].values())
    for commit in plan["build"]:
        if commit in tagged:
            set_latest(catalog, reference_manifest(repo, valid_commit(commit), work), overwrite=False)
    catalog["processed"] = sorted(known)
    output = work / "catalog.json"
    write_json(output, catalog)
    if release_exists(repo, CATALOG):
        subprocess.run(["gh", "release", "upload", CATALOG, output,
                        "--repo", repo, "--clobber"], check=True)
    else:
        create_release(repo, CATALOG, [output])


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
    release = subcommands.add_parser("publish")
    release.add_argument("repository")
    release.add_argument("plan", type=Path)
    release.add_argument("reports", type=Path)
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
        download_catalog(previous, args.repository)
        catalog = catalog_from(previous)
        if args.action == "plan":
            if args.limit < 2:
                parser.error("--limit must be at least 2")
            write_json(args.output, make_plan(args.source, catalog, args.limit, args.revision))
        else:
            publish(args.repository, json.loads(args.plan.read_text()), catalog, args.reports, work)


if __name__ == "__main__":
    main()
