"""Verify reusable core artifacts before use and inspect both final packages per OS."""
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import tempfile
import zipfile

import core_release
from core_inputs import LOCK, SCRIPTS, TOOLS, load_lock, require, sha

TARGETS = {
    "macos": ("macos-arm64", "dylib", "target/RetroBox.app/Contents/Resources", [".app.zip", ".dmg"]),
    "windows": ("windows-x86_64", "dll", "target/win-dist/cores", ["-portable.zip", "-setup.exe"]),
    "linux": ("linux-x86_64", "so", "target/RetroBox.AppDir/usr/lib/retrobox/cores", [".tar.gz", ".AppImage"]),
}


def expected(platform):
    ext = TARGETS[platform][1]
    names = {name for name in load_lock() if name.endswith("." + ext)}
    names.update(f"{name}_libretro.{ext}" for name in
                 ("fbneo", "fceumm", "freej2me", "ruffle", "vita3k", "cemu"))
    if len(names) != 26:
        raise ValueError("expected 26 distinct cores")
    return names


def inventory(platform, directory):
    found = {p.name: sha(p) for p in directory.glob("*_libretro.*")
             if p.is_file() and not p.is_symlink() and p.stat().st_size}
    if set(found) != expected(platform):
        raise ValueError(f"incomplete core inventory in {directory}: {set(found) ^ expected(platform)}")
    return found


def core_repo_root():
    if os.environ.get("RETROBOX_FORCE_LOCAL_CORES", "0") == "1":
        return None
    env_dir = os.environ.get("RETROBOX_CORE_DIR", "").strip()
    if env_dir:
        return Path(env_dir)
    sibling = Path(__file__).resolve().parents[3] / "RetroBoxCore"
    if sibling.is_dir() and (sibling / "manifests/cores.json").is_file():
        return sibling
    return None


def platform_dir(platform):
    subdir = "macos" if platform == "macos" else TARGETS[platform][0]
    root = core_repo_root()
    if root is not None:
        ext = root / "dist" / subdir
        if os.environ.get("RETROBOX_CORE_DIR", "").strip() or ext.is_dir():
            return ext
    return Path("platforms") / subdir


def _is_within(path, parent):
    try:
        return os.path.commonpath([os.path.realpath(path), os.path.realpath(parent)]) == os.path.realpath(parent)
    except ValueError:
        return False


def build_record(platform, directory):
    licenses = directory / "licenses"
    files = {p.relative_to(licenses).as_posix(): sha(p) for p in licenses.rglob("*")
             if p.is_file() and p.name != "core-build-v1.json"}
    if not {"fceumm/source.tgz", "fceumm/build.txt", "CORES-PROVENANCE.txt"} <= files.keys():
        raise ValueError("missing source or license metadata")
    scripts = list(SCRIPTS.glob("*.patch")) + list(SCRIPTS.glob("build-cores-*")) + [
        SCRIPTS / "build-fceumm.sh", SCRIPTS / "build-citra-vulkan.sh", SCRIPTS / "core_inputs.py"]
    source_script = SCRIPTS / ("build-cores-windows.ps1" if platform == "windows"
                               else f"build-cores-{platform}.sh")
    revisions = dict(re.findall(r'^([A-Z0-9]+)_REV="\$\{\w+:-([0-9a-f]{40})\}"',
                                (SCRIPTS / "build-cores-linux.sh").read_text(encoding="utf-8"), re.M))
    if platform == "windows":
        revisions.pop("FBNEO")
    if len(revisions) != (5 if platform == "windows" else 6) or any(
            rev not in source_script.read_text(encoding="utf-8") or os.environ.get(name + "_REV", rev) != rev
            for name, rev in revisions.items()):
        raise ValueError("review platform-specific source revisions")
    revisions["FCEUMM"] = re.search(r"^rev=(\w+)", (SCRIPTS / "build-fceumm.sh").read_text(encoding="utf-8"), re.M)[1]
    fceumm = (SCRIPTS / "build-fceumm.sh").read_text(encoding="utf-8")
    require(licenses / "fceumm/source.tgz", re.search(r"^sha=(\w+)", fceumm, re.M)[1])
    inputs = {n: rec for n, rec in load_lock().items() if n in expected(platform)}
    if platform == "macos" and os.environ.get("BUILD_CITRA_VULKAN") == "1":
        revisions["CITRA"] = re.search(r'REV="(\w+)"', (SCRIPTS / "build-citra-vulkan.sh").read_text(encoding="utf-8"))[1]
        del inputs["citra_libretro.dylib"]
    return dict(commit=os.environ["GITHUB_SHA"], platform=platform, lock=sha(LOCK),
                buildbot=inputs, revisions=revisions, cores=inventory(platform, directory),
                licenses=files, scripts={p.name: sha(p) for p in scripts},
                tools={k: list(v) for k, v in TOOLS.items()} if platform == "linux" else {})


def check_record(platform, directory, create=False):
    root = core_repo_root()
    if os.environ.get("RETROBOX_CORE_RELEASE") == "1":
        pin = json.loads(core_release.PIN.read_text())
        record = core_release.verify(platform, Path(directory), pin)
        record["core_commit"] = record["commit"]
        record["core_archive"] = pin["archives"][core_release.TARGET[platform]]
        record["commit"] = os.environ["GITHUB_SHA"]
        return record
    if root is not None and _is_within(directory, root) and (root / "scripts/core_provenance.py").is_file():
        env = os.environ.copy()
        env["REBUILT"] = "true" if create else "false"
        core_sha = env.get("RETROBOX_CORE_SHA", "").strip()
        if not core_sha:
            core_sha = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()
        env["GITHUB_SHA"] = core_sha
        subprocess.run([sys.executable, str(root / "scripts/core_provenance.py"), "record", platform], cwd=root, env=env, check=True)
        record = json.loads((Path(directory) / "licenses/core-build-v1.json").read_text(encoding="utf-8"))
        if record.get("cores") != inventory(platform, Path(directory)):
            raise ValueError("external RetroBoxCore bundle inventory mismatch")
        if "GITHUB_SHA" in os.environ:
            record["core_commit"] = record.get("commit")
            record["commit"] = os.environ["GITHUB_SHA"]
        return record
    record = build_record(platform, directory)
    target = directory / "licenses/core-build-v1.json"
    if create:
        target.write_text(json.dumps(record, sort_keys=True, indent=2) + "\n")
    elif json.loads(target.read_text(encoding="utf-8")) != record:
        raise ValueError("bundle differs from its source, commit, license or core inventory")
    return record


def select_artifact(run, artifacts, repo, commit, run_id, name):
    if (str(run["id"]) != run_id or run["path"] != ".github/workflows/cores-ci.yml"
            or run["head_sha"] != commit or run["status"] != "completed"
            or run["conclusion"] != "success" or run["event"] not in ("push", "workflow_dispatch")
            or run["repository"]["full_name"] != repo or run["head_repository"]["full_name"] != repo):
        raise ValueError("reuse requires successful same-repository cores-ci on the exact commit")
    matches = [a for a in artifacts if a["name"] == name]
    if len(matches) != 1:
        raise ValueError("missing or duplicate core artifact")
    item = matches[0]
    if (item["expired"] or not re.fullmatch("sha256:[0-9a-f]{64}", item.get("digest") or "")
            or item["workflow_run"]["head_sha"] != commit or str(item["workflow_run"]["id"]) != run_id):
        raise ValueError("invalid artifact identity, expiry or digest")
    return item


def verified_artifact(platform):
    repo, commit, run_id = (os.environ[k] for k in ("GITHUB_REPOSITORY", "GITHUB_SHA", "CORES_RUN_ID"))
    if not re.fullmatch("[1-9][0-9]*", run_id):
        raise ValueError("invalid run id")
    actions = f"repos/{repo}/actions"
    path = f"{actions}/runs/{run_id}"
    run = json.loads(subprocess.check_output(["gh", "api", path]))
    artifacts = json.loads(subprocess.check_output(["gh", "api", path + "/artifacts?per_page=100"]))
    item = select_artifact(run, artifacts["artifacts"], repo, commit, run_id, "cores-" + TARGETS[platform][0])
    return item


def reuse(platform):
    item = verified_artifact(platform)
    actions = f"repos/{os.environ['GITHUB_REPOSITORY']}/actions"
    run_id = os.environ["CORES_RUN_ID"]
    dest = platform_dir(platform)
    with tempfile.TemporaryDirectory() as tmp:
        local = Path(tmp) / "bundle.zip"
        with local.open("wb") as out:
            subprocess.run(["gh", "api", f"{actions}/artifacts/{item['id']}/zip"], stdout=out, check=True)
        require(local, item["digest"].split(":")[1])
        with zipfile.ZipFile(local) as z:
            for member in z.namelist():
                rel = PurePosixPath(member)
                if rel.is_absolute() or ".." in rel.parts or "\\" in member or ":" in member:
                    raise ValueError("unsafe artifact path")
            stage = Path(tmp) / "stage"
            z.extractall(stage)
            check_record(platform, stage)
            z.extractall(dest)
    print(f"verified {run_id} {item['name']} {item['digest']}")


def archive_cores(path, prefix):
    found = {}

    def add(name, stream):
        rel = PurePosixPath(name.replace("\\", "/"))
        if rel.parent != PurePosixPath(prefix) or rel.name in found:
            raise ValueError(f"unexpected core path: {name}")
        h = hashlib.sha256()
        with stream:
            for chunk in iter(lambda: stream.read(1024**2), b""):
                h.update(chunk)
        found[rel.name] = h.hexdigest()

    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as z:
            for info in z.infolist():
                if re.fullmatch(r".+_libretro\.(so|dylib|dll)", PurePosixPath(info.filename.replace(chr(92), "/")).name) and not info.filename.startswith("__MACOSX/"):
                    if (info.external_attr >> 16) & 0o170000 == 0o120000:
                        raise ValueError("linked core")
                    add(info.filename, z.open(info))
    else:
        with tarfile.open(path) as tar:
            for member in tar:
                if re.fullmatch(r".+_libretro\.(so|dylib|dll)", Path(member.name).name):
                    if not member.isfile():
                        raise ValueError("non-file core")
                    add(member.name, tar.extractfile(member))
    return found


def inspect_package(platform, path):
    prefix = dict(macos="RetroBox.app/Contents/Resources", windows="RetroBox/cores",
                  linux="RetroBox.AppDir/usr/lib/retrobox/cores")[platform]
    if path.suffix in (".zip", ".gz"):
        return archive_cores(path, prefix)
    with tempfile.TemporaryDirectory() as name:
        tmp = Path(name)
        if platform == "macos":
            subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", name, str(path)], check=True)
            try:
                return inventory(platform, tmp / prefix)
            finally:
                subprocess.run(["hdiutil", "detach", name], check=True)
        if platform == "windows":
            subprocess.run(["7z", "x", "-y", "-o" + name, str(path)], check=True)
            return inventory(platform, tmp / "$PLUGINSDIR/payload/cores")
        subprocess.run([str(path.resolve()), "--appimage-extract", "usr/lib/retrobox/cores/*"],
                       cwd=tmp, check=True)
        return inventory(platform, tmp / "squashfs-root/usr/lib/retrobox/cores")


def filenames(platform, version):
    tag, _, _, suffixes = TARGETS[platform]
    return [f"RetroBox-{version}-{tag}{suffix}" for suffix in suffixes]


def packages(platform, version, dist):
    record = check_record(platform, platform_dir(platform))
    staged = inventory(platform, Path(TARGETS[platform][2]))
    if platform != "macos" and staged != record["cores"]:
        raise ValueError("core mismatch between build and staging")
    # macOS deep signing can modify the staged dylibs.
    record.update(staged=staged, packages={})
    for file in filenames(platform, version):
        path = dist / file
        if inspect_package(platform, path) != staged:
            raise ValueError(f"core mismatch in {file}")
        record["packages"][file] = sha(path)
    (dist / f"core-provenance-{platform}-v1.json").write_text(json.dumps(record, sort_keys=True, indent=2) + "\n")


def macos_stage(releases, version, commit):
    tag = f"stage-macos-{version}-{commit}"
    matches = [r for r in releases if r["tag_name"] == tag]
    if len(matches) != 1 or not matches[0]["draft"] or matches[0]["target_commitish"] != commit:
        raise ValueError(f"Missing unique matching macOS draft. Run ci-macos-local.sh stage {version} on the release Mac")
    assets = matches[0]["assets"]
    files = set(filenames("macos", version)) | {"core-provenance-macos-v1.json"}
    if len(assets) != len(files) or {a["name"] for a in assets} != files:
        raise ValueError("Unexpected macOS draft contents")
    for asset in assets:
        if (asset["state"] != "uploaded" or asset["size"] <= 0 or type(asset["id"]) is not int
                or not re.fullmatch(r"sha256:[a-f0-9]{64}", asset.get("digest") or "")):
            raise ValueError("Invalid macOS draft asset")
    return assets


def fetch_macos(version):
    repo = os.environ["GITHUB_REPOSITORY"]
    endpoint = f"repos/{repo}/releases"
    pages = json.loads(subprocess.check_output(["gh", "api", "--paginate", "--slurp", endpoint + "?per_page=100"]))
    assets = macos_stage([r for page in pages for r in page], version, os.environ["GITHUB_SHA"])
    dist = Path("dist")
    dist.mkdir()
    for asset in assets:
        path = dist / asset["name"]
        with path.open("xb") as out:
            subprocess.run(["gh", "api", f"{endpoint}/assets/{asset['id']}",
                            "-H", "Accept: application/octet-stream"], check=True, stdout=out)
        require(path, asset["digest"].split(":")[1])
        if path.stat().st_size != asset["size"]:
            raise ValueError("Truncated macOS package")
    check_dist(dist, version, ("macos",))
    record = json.loads((dist / "core-provenance-macos-v1.json").read_text())
    archive = next(dist.glob("*.app.zip"))
    if inspect_package("macos", archive) != record["staged"]:
        raise ValueError("macOS ZIP core inventory mismatch")


def check_dist(dist, version, platforms=TARGETS):
    pin = json.loads(core_release.PIN.read_text())
    for platform in platforms:
        record = json.loads((dist / f"core-provenance-{platform}-v1.json").read_text(encoding="utf-8"))
        if (record["commit"] != os.environ["GITHUB_SHA"] or record["lock"] != sha(LOCK)
                or record.get("core_commit") != core_release.revision(pin, platform)
                or record.get("core_archive") != pin["archives"][core_release.TARGET[platform]]
                or record["platform"] != platform or set(record["staged"]) != expected(platform)
                or set(record["packages"]) != set(filenames(platform, version))):
            raise ValueError("wrong release provenance")
        for file, checksum in record["packages"].items():
            require(dist / file, checksum)


if __name__ == "__main__":
    action, argument = sys.argv[1:]
    if action == "fetch-macos":
        fetch_macos(argument)
    elif action == "preflight":
        for platform in (("windows", "linux") if argument == "remote" else TARGETS):
            verified_artifact(platform)
    elif action == "reuse":
        reuse(argument)
    elif action == "record":
        check_record(argument, platform_dir(argument), os.environ["REBUILT"] == "true")
    elif action == "packages":
        packages(argument, os.environ["VERSION"], Path("dist"))
    elif action == "release":
        check_dist(Path("dist-all"), argument)
    else:
        raise ValueError(action)
