"""Verify and package the local build. Never installs or publishes an artifact."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as XML
from zipfile import ZipFile, ZIP_DEFLATED
from windows_version import package_version

root = Path(__file__).resolve().parents[1]
dist = root / "dist"
ver = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
stem = "QingBox-" + ver + "-x64"
portable = dist / (stem + "-portable.zip")
msix = dist / (stem + (".msix" if "--signed" in sys.argv else "-unsigned.msix"))
exe = dist / "QingBox.exe"
cli = dist / "qingbox-cli.exe"
notes = dist / "Notices/THIRD-PARTY-NOTICES.txt"
manual = root / "docs/使用说明.txt"
assert ver in manual.read_text(encoding="utf-8")
notices_text = notes.read_text(encoding="utf-8")
assert ver in notices_text.splitlines()[0]
assert (root / "LICENSE").read_text(encoding="utf-8").strip() in notices_text
assert exe.stat().st_size <= 12 * (1 << 20), "Desktop executable exceeds 12 MiB"
assert subprocess.check_output([cli, "--version"]).strip().decode() == f"QingBox {ver}"
assert msix.is_file()
members = {exe.name:exe, cli.name:cli, manual.name:manual}
for f in sorted((dist/"Notices").rglob("*")):
    if f.is_file():
        members[f.relative_to(dist).as_posix()] = f

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

with ZipFile(msix) as package:
    assert package.testzip() is None
    assert package.read("QingBox.exe") == exe.read_bytes()
    assert package.read("qingbox_shell.dll") == (root / "target/shipping/qingbox_shell.dll").read_bytes()
    assert package.read("Notices/THIRD-PARTY-NOTICES.txt") == notes.read_bytes()
    manifest = XML.fromstring(package.read("AppxManifest.xml"))
    assert manifest.find("{*}Identity").attrib["Version"] == package_version(ver)
    group = "6671e3a8-0ad9-48bc-a320-95411b4ab025"
    classes = {c.get("Id") for c in manifest.findall(".//{*}Class") if c.get("Path") == "qingbox_shell.dll"}
    assert classes == {f"6671e3a8-0ad9-48bc-a320-95411b4ab02{i}" for i in range(7)}
    assert len(manifest.findall(".//{*}Verb")) == 2
    for kind in ("*", "Directory"):
        verb, = manifest.findall(f".//{{*}}ItemType[@Type='{kind}']/{{*}}Verb")
        assert verb.get("Id") == "QingBoxMenu" and verb.get("Clsid") == group
    types = {node.text for node in manifest.findall(".//{*}FileType")}
    assert len(types) >= 26 and {".iso",".wim",".lha",".rpm",".zip",".7z",".001"} <= types
    assert ("AppxSignature.p7x" in package.namelist()) == ("--signed" in sys.argv)
    print(f"MSIX verified: {len(types)} extensions, {len(classes)} COM classes and one menu per selection type.")

with tempfile.TemporaryDirectory(dir=root/"target") as work:
    temp = Path(work)
    package = temp/portable.name
    with ZipFile(package, "w", compression=ZIP_DEFLATED, compresslevel=9) as z:
        for name,file in members.items():
            z.write(file,name)
    with ZipFile(package) as z:
        assert z.testzip() is None
        assert set(z.namelist()) == members.keys()
    # Run the shipping extractor against the shipping archive, then use only the
    # unpacked CLI in a fresh working directory and compare every output byte.
    env = dict(os.environ, LOCALAPPDATA=str(temp/"profile"))
    subprocess.run([cli,"extract","-o",temp,package],env=env,cwd=temp,check=True,stdout=subprocess.PIPE)
    unpacked = temp/package.stem
    for name,path in members.items():
        assert sha(unpacked/name) == sha(path), name
    subprocess.run([unpacked/cli.name,"test",package],cwd=unpacked,env=env,check=True,stdout=subprocess.PIPE)
    os.replace(package,portable)
print(f"Portable ZIP verified: {len(members)} files, {portable.stat().st_size} bytes.")
installer=dist/"QingBox-Setup.exe"
uninstaller=dist/"QingBox-Uninstall.exe"
setup_archive = root / "target/setup-payload.zip"
with ZipFile(setup_archive) as archive:
    assert archive.read("Notices/THIRD-PARTY-NOTICES.txt") == notes.read_bytes()
payload=setup_archive.read_bytes()
assert payload in installer.read_bytes()
assert payload not in uninstaller.read_bytes()
files = [installer,uninstaller,portable,msix,exe,cli] + sorted((dist/"Notices").rglob("*"))
manifest = dist/"SHA256SUMS.txt"
manifest.write_text("".join(f"{sha(f)}  {f.relative_to(dist).as_posix()}\n" for f in files if f.is_file()),encoding="utf-8")
for line in manifest.read_text().splitlines():
    digest,name=line.split("  ",1)
    assert sha(dist/name)==digest
print("SHA-256 verification passed.")
