"""The JavaScript in the app's windows: the bundled packages, and code the build tool adds."""

from __future__ import annotations

from pathlib import Path

import notices_known as known
from notices_text import Entry, NoticeError, Text, children, comment_block, license_files, read_json, read_text
from notices_text import text_block


def resolve_js(name: str, start: Path) -> Path:
    """Node's lookup: node_modules/<name> in `start` or a parent, followed to its real folder."""
    for folder in (start, *start.parents):
        candidate = folder / "node_modules" / name
        if (candidate / "package.json").is_file():
            return candidate.resolve()
    raise NoticeError(f"JS package {name} not found (run pnpm install in app/)")


def read_manifest(folder: Path, name: str) -> dict:
    manifest = read_json(folder / "package.json", name)
    for key in ("name", "version"):
        if not isinstance(manifest.get(key), str):
            raise NoticeError(f"{name}: package.json has no {key}")
    return manifest


def repository_url(manifest: dict) -> str:
    repository = manifest.get("repository")
    url = repository.get("url", "") if isinstance(repository, dict) else (repository or "")
    return url or "(none listed)"


def js_embedded(name: str, folder: Path) -> list[Entry]:
    external = folder / "external"
    present = {p.name for p in children(external, name) if p.is_dir()} if external.is_dir() else set()
    unknown = sorted(present - known.JS_EXTERNAL_KNOWN.get(name, frozenset()))
    if unknown:
        raise NoticeError(f"{name}: external/ has folders nobody checked: {', '.join(unknown)}")
    entries = []
    for part in (p for p in known.JS_EMBEDDED if p.package == name):
        entry = Entry(title=f"{part.name}, inside {name}", fields=[("License", part.license)])
        body = comment_block(folder / part.path, part.start, part.end, part.name)
        entry.texts.append(Text(f"notice in {part.path}", body))
        entries.append(entry)
    return entries


def js_package_entries(name: str, start: Path, seen: set[str]) -> list[Entry]:
    folder = resolve_js(name, start)
    manifest = read_manifest(folder, name)
    key = f"{manifest['name']}@{manifest['version']}"
    if key in seen:
        return []
    seen.add(key)
    entry = Entry(title=f"{manifest['name']} {manifest['version']}")
    entry.fields += [("License", manifest.get("license") or "(none declared)"), ("Repository", repository_url(manifest))]
    entry.texts.extend(license_files(folder, key))
    if not entry.texts:
        raise NoticeError(f"no license text found for JS package {key}")
    entries = [entry, *js_embedded(name, folder)]
    for dep in sorted(manifest.get("dependencies") or {}):
        entries += js_package_entries(dep, folder, seen)
    return entries


def injected_entry(part: known.JsInjected, app_dir: Path) -> Entry:
    folder = resolve_js(part.package, app_dir)
    manifest = read_manifest(folder, part.package)
    owner = f"{manifest['name']} {manifest['version']}"
    head, found, _ = read_text(folder / part.path, owner).partition(part.before)
    if not found:
        raise NoticeError(f"{owner}: '{part.before}' not found in {part.path}")
    body = text_block(head, part.start, part.end, owner, f"{part.path} (before '{part.before}')")
    entry = Entry(title=f"{owner} (code it adds to the bundle)", notes=[part.what])
    entry.fields += [("License", part.license), ("Repository", repository_url(manifest))]
    entry.texts.append(Text(f"top of {part.path}", body))
    return entry


def js_entries(app_dir: Path) -> list[Entry]:
    manifest = read_json(app_dir / "package.json", "app/package.json")
    seen: set[str] = set()
    entries = []
    for name in sorted(manifest.get("dependencies") or {}):
        entries += js_package_entries(name, app_dir, seen)
    return entries + [injected_entry(part, app_dir) for part in known.JS_INJECTED]
