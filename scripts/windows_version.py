"""Expected four-part Windows package version for a QingBox build."""
import re


def package_version(version: str) -> str:
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-dev\.([1-9]\d*))?", version)
    if not match:
        raise ValueError(f"Unsupported version {version!r}")
    major, minor, patch, build = map(int, match.groups("0"))
    if build:
        patch -= 1
    parts = (major, minor, patch, build)
    if not all(0 <= n <= 65535 for n in parts):
        raise ValueError(f"Invalid Windows package version for {version!r}")
    return ".".join(map(str, parts))
