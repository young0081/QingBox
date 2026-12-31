"""Build only the explicit files consumed by the installer. No absolute member paths."""
import hashlib
import tomllib
from pathlib import Path
import zipfile
import xml.etree.ElementTree as XML
from windows_version import package_version

root = Path(__file__).resolve().parents[1]
dist = root/"dist"
target = root/"target"
files = {
    "QingBox.exe": dist/"QingBox.exe",
    "qingbox-cli.exe": dist/"qingbox-cli.exe",
    "Uninstall.exe": dist/"QingBox-Uninstall.exe",
    "qingbox_shell.dll": target/"shipping/qingbox_shell.dll",
    "QingBox.Explorer.msix": target/"QingBox.Explorer.msix",
    "使用说明.txt": root/"docs/使用说明.txt",
}
for f in sorted((dist/"Notices").rglob("*")):
    if f.is_file():
        files[f.relative_to(dist).as_posix()] = f
assert len(files)==10
with zipfile.ZipFile(files["QingBox.Explorer.msix"]) as z:
    manifest = z.read("AppxManifest.xml").decode("utf-8-sig")
    assert 'Name="QingBox.Explorer"' in manifest
    assert 'AllowExternalContent>true' in manifest
    assert 'windows.fileTypeAssociation' not in manifest
    assert 'RuntimeBehavior="win32App"' in manifest
    assert 'windows.fileExplorerContextMenus' in manifest
    assert 'Type="Directory"' in manifest and 'Type="*"' in manifest
    tree = XML.fromstring(manifest)
    version = tomllib.loads((root/"Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    assert tree.find("{*}Identity").get("Version") == package_version(version)
    group = "6671e3a8-0ad9-48bc-a320-95411b4ab025"
    classes = {c.get("Id") for c in tree.findall(".//{*}Class") if c.get("Path") == "qingbox_shell.dll"}
    assert classes == {f"6671e3a8-0ad9-48bc-a320-95411b4ab02{i}" for i in range(7)}
    for kind in ("*", "Directory"):
        verb, = tree.findall(f".//{{*}}ItemType[@Type='{kind}']/{{*}}Verb")
        assert verb.get("Id") == "QingBoxMenu" and verb.get("Clsid") == group
    assert not any(name.lower().endswith((".exe",".dll")) for name in z.namelist())
    assert ("AppxSignature.p7x" in z.namelist()) != ("OID.2.25.311729368913984317654407730594956997722=1" in manifest)
out = target/"setup-payload.zip"
with zipfile.ZipFile(out,"w",zipfile.ZIP_DEFLATED,compresslevel=8) as z:
    for name,f in files.items():
        z.writestr(name,f.read_bytes())
with zipfile.ZipFile(out) as z:
    assert z.testzip() is None and all(z.read(n)==f.read_bytes() for n,f in files.items())
print("Verified",len(files),"payload files,",out.stat().st_size,"bytes,",hashlib.sha256(out.read_bytes()).hexdigest())
