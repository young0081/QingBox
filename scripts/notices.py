"""Build a Windows dependency inventory and offline notices from the locked Cargo graph."""
from __future__ import annotations

import csv
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
HERE = Path(__file__).resolve().parent
target = "x86_64-pc-windows-msvc"
graph = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target],
    cwd=ROOT,
))
locked = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))["package"]
checksums = {(p["name"], p["version"]): p["checksum"] for p in locked if "checksum" in p}
out = ROOT / "dist/Notices"
out.mkdir(exist_ok=True, parents=True)
version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
packages = sorted((p for p in graph["packages"] if p["source"]), key=lambda p: (p["name"], p["version"]))
egui = {"egui", "ecolor", "eframe", "egui-winit", "egui_glow", "emath", "epaint", "epaint_default_fonts"}
texts: dict[str, str] = {}
rows = []
index = [
    "QingBox " + version + " | License and third-party notices",
    "",
    (ROOT / "LICENSE").read_text(encoding="utf-8").strip(),
    "",
    "======== Third-party notices ========",
    "Windows x64 dependency inventory, including build dependencies.",
    "Package entries identify original sources and refer to the full notices below.",
    "MPL-2.0 source archives are provided unmodified in the sources folder.",
    "Each .crate is a gzip-compressed tar archive from crates.io.",
    "Microsoft system fonts are read from the computer and are not redistributed.",
    "",
]
prefixes = ("license", "licence", "copying", "notice", "copyright", "authors")
for pkg in packages:
    name = pkg["name"]
    ver = pkg["version"]
    license_id = pkg["license"]
    base = Path(pkg["manifest_path"]).parent
    repo = pkg["repository"] or pkg["homepage"] or f"https://crates.io/crates/{name}/{ver}"
    checksum = checksums[(name, ver)]
    if not license_id:
        raise ValueError(f"Review missing license declaration for {name}")
    files = [p for p in base.iterdir() if p.is_file() and p.name.lower().startswith(prefixes)]
    for folder in ["LICENSES", "licenses", "license"]:
        if (base / folder).is_dir():
            files.extend(f for f in (base / folder).iterdir() if f.is_file())
    if pkg["license_file"]:
        files.append(base / pkg["license_file"])
    fallback = HERE / "licenses" / ("egui" if name in egui else name)
    if fallback.exists():
        source = (fallback / "source.txt").read_text(encoding="utf-8").strip()
        vcs = json.loads((base / ".cargo_vcs_info.json").read_text(encoding="utf-8"))
        if not source.endswith(vcs["git"]["sha1"]):
            raise ValueError(f"Recheck upstream notices for {name} {ver}")
        files.extend(fallback.glob("LICENSE*"))
    if name == "epaint_default_fonts":
        files.extend((base / "fonts").glob("*.txt"))
    if not files:
        raise ValueError(f"Missing notices for {name} {ver}")
    refs = []
    for file in sorted(set(files)):
        data = file.read_text(encoding="utf-8-sig").strip()
        if not data:
            raise ValueError(f"Empty notice in {name}/{file.name}")
        tag = texts.setdefault(data, f"N{len(texts)+1:03}")
        refs.append(f"{file.name} [{tag}]")
    if "MPL-2.0" in license_id:
        archive = base.parents[2] / "cache" / base.parent.name / f"{name}-{ver}.crate"
        if hashlib.sha256(archive.read_bytes()).hexdigest() != checksum:
            raise ValueError(f"Unexpected source checksum for {name}")
        (out / "sources").mkdir(exist_ok=True)
        shutil.copyfile(archive, out / "sources" / archive.name)
    index.extend((f"{name} {ver}    {license_id}", repo, "    ".join(refs), ""))
    rows.append((name, ver, pkg["rust_version"] or "", license_id, repo, checksum))
for data, tag in texts.items():
    index.extend((f"======== [{tag}] ========", data, ""))
(out / "THIRD-PARTY-NOTICES.txt").write_text("\n".join(index), encoding="utf-8")
with (out / "dependencies.csv").open("w", encoding="utf-8-sig", newline="") as file:
    table = csv.writer(file)
    table.writerow(["name", "version", "rust-version", "license", "upstream", "crate-sha256"])
    table.writerows(rows)
measurements = ROOT / "docs/measurements"
measurements.mkdir(parents=True, exist_ok=True)
shutil.copyfile(out / "dependencies.csv", measurements / f"dependencies-{version}.csv")
print(f"Notices verified for {len(rows)} packages and {len(texts)} distinct texts.")
