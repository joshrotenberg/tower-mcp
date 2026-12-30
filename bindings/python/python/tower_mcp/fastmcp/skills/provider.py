"""`fastmcp.skills.provider`: where a server's skills come from.

`FastMCP.add_provider(provider)` lists, per skill, one resource per file
(`skill://<path>/<file>`) and `skill://<path>/_manifest`, and declares the
`io.modelcontextprotocol/skills` extension. The `skills/list` method of that
extension is not served.

FastMCP asks a provider for its catalog on every request. Here a provider
whose `load_skills` is overridden is asked when the server starts and again
after each tool call, and the resources are added and removed to match; a
change made behind the server's back shows up after the next tool call.
"""

from . import Skill

SKILLS_EXTENSION = "io.modelcontextprotocol/skills"


class SkillCatalogProvider:
    """Skills held in memory, keyed by their path under `skill://`."""

    def __init__(self, skills=None):
        if skills is None:
            skills = {}
        elif not isinstance(skills, dict):
            skills = {skill.name: skill for skill in skills}
        self._skills = dict(skills)
        self._served = {}

    async def load_skills(self):
        return self._skills

    def _changes(self):
        return type(self).load_skills is not SkillCatalogProvider.load_skills


class SkillsDirectoryProvider(SkillCatalogProvider):
    """Every skill folder (one holding a `SKILL.md`) under the given roots."""

    def __init__(self, roots=None, **_):
        import os
        import pathlib
        if isinstance(roots, (str, os.PathLike)):
            roots = [roots]
        found = {}
        for root in roots or ():
            _scan(pathlib.Path(root), "", found)
        SkillCatalogProvider.__init__(self, found)


def _scan(directory, prefix, found):
    try:
        entries = sorted(directory.iterdir())
    except OSError:
        return
    for entry in entries:
        if entry.name.startswith(".") or not entry.is_dir():
            continue
        path = f"{prefix}{entry.name}"
        if (entry / "SKILL.md").is_file():
            # First root wins, as with FastMCP; a malformed skill fails the server at start.
            found.setdefault(path, Skill.from_directory(entry.resolve()))
        elif not entry.is_symlink():
            _scan(entry, f"{path}/", found)


def _entries(path, skill):
    """(uri, name, description, mime type, read) for each resource of one skill."""
    import hashlib
    import json
    import mimetypes
    out, listing = [], []
    for file, content in skill._files.items():
        mime = "text/markdown" if file.endswith(".md") else mimetypes.guess_type(file)[0] or "application/octet-stream"
        value = content
        if mime.startswith("text/"):
            try:
                value = content.decode("utf-8")
            except UnicodeDecodeError:
                pass
        out.append((f"skill://{path}/{file}", f"{path}/{file}",
                    skill.description if file == "SKILL.md" else None, mime, value))
        listing.append({"path": file, "size": len(content), "hash": "sha256:" + hashlib.sha256(content).hexdigest()})
    manifest = json.dumps({"skill": skill.name, "files": listing}, indent=2)
    out.append((f"skill://{path}/_manifest", f"{path}/_manifest", f"File listing for {skill.name}",
                "application/json", manifest))
    return out


def _serve(server, provider, catalog):
    """Make the server's `skill://` resources of this provider match `catalog`."""
    wanted = {}
    for path, skill in catalog.items():
        for uri, name, description, mime, value in _entries(path, skill):
            wanted[uri] = (name, description, mime, value)
    served = provider._served
    for uri in [uri for uri in served if served[uri] != wanted.get(uri)]:
        server.remove_resource(uri)
        del served[uri]
    for uri, entry in wanted.items():
        if uri not in served:
            name, description, mime, value = entry
            server.resource(uri, name=name, description=description, mime_type=mime)(lambda value=value: value)
            served[uri] = entry


def install(server):
    """Called when the server starts: serve what the providers hold now."""
    import asyncio
    server._options.setdefault("extensions", {}).setdefault(SKILLS_EXTENSION, {})
    for provider in server._providers:
        if provider._changes():
            # Its catalog needs the running server (the lifespan's state): asked on the loop.
            try:
                asyncio.get_running_loop().create_task(refresh(server))
            except RuntimeError:
                pass
        else:
            _serve(server, provider, provider._skills)


async def refresh(server):
    """Ask the providers that can change for their catalog and follow it."""
    for provider in server._providers:
        if provider._changes():
            try:
                catalog = await provider.load_skills()
            except Exception:
                # FastMCP: a provider that fails takes only its own skills down.
                catalog = {}
            _serve(server, provider, catalog)


__all__ = ["SkillCatalogProvider", "SkillsDirectoryProvider"]
