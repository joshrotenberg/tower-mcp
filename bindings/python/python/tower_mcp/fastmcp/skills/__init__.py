"""`fastmcp.skills`: Agent Skills served as `skill://` resources.

A skill is a `SKILL.md` with `name` and `description` frontmatter plus
supporting files. A provider (see `.provider`) added with
`FastMCP.add_provider` lists each file as a resource and a `_manifest` with
sizes and digests, the way FastMCP's skill providers do.
"""

MAX_SKILL_FILES, MAX_SKILL_BYTES = 1000, 50 * 1024 * 1024


def _frontmatter(text):
    """The YAML mapping between the leading `---` lines of a SKILL.md."""
    lines = text.splitlines()
    if not lines or lines[0].strip() != "---":
        raise ValueError("SKILL.md must start with YAML frontmatter")
    for end in range(1, len(lines)):
        if lines[end].strip() == "---":
            break
    else:
        raise ValueError("SKILL.md frontmatter is not closed")
    block = "\n".join(lines[1:end])
    try:
        import yaml
    except ImportError:
        yaml = None
    if yaml is not None:
        try:
            data = yaml.safe_load(block)
        except yaml.YAMLError as e:
            raise ValueError(f"SKILL.md frontmatter is not valid YAML: {e}") from None
    else:
        # Without PyYAML: flat `key: value` lines, which covers name and description.
        data = {}
        for line in lines[1:end]:
            if line[:1] not in (" ", "\t", "#", "") and ":" in line:
                key, _, value = line.partition(":")
                value = value.strip()
                if len(value) > 1 and value[0] == value[-1] and value[0] in "\"'":
                    value = value[1:-1]
                data[key.strip()] = value
    if not isinstance(data, dict):
        raise ValueError("SKILL.md frontmatter must be a mapping")
    return data


def _check(data):
    import re
    name, description = data.get("name"), data.get("description")
    if not isinstance(name, str) or len(name) > 64 or not re.fullmatch(r"(?!-)(?!.*--)[a-z0-9-]+(?<!-)", name):
        raise ValueError("name must be 1-64 lowercase letters, digits, or hyphens; "
                         "it cannot start or end with a hyphen or contain consecutive hyphens")
    if not isinstance(description, str) or not description.strip() or len(description) > 1024:
        raise ValueError("description must contain 1-1024 characters")


def _check_path(path):
    if not isinstance(path, str) or not path:
        raise ValueError("Skill file paths must be non-empty strings")
    if path.startswith("/") or "\\" in path or "\x00" in path or (len(path) > 1 and path[1] == ":"):
        raise ValueError(f"Skill file path must be relative POSIX: {path!r}")
    if any(part in ("", ".", "..") for part in path.split("/")):
        raise ValueError(f"Skill file path contains an invalid segment: {path!r}")


class Skill:
    """An immutable skill: `SKILL.md` and its supporting files, as bytes."""

    def __init__(self, name=None, description=None, instructions="", files=None, **frontmatter):
        import json
        head = {"name": name, "description": description, **frontmatter}
        lines = "\n".join(f"{key}: {json.dumps(value, ensure_ascii=False)}" for key, value in head.items())
        self._load({**(files or {}), "SKILL.md": f"---\n{lines}\n---\n\n{instructions}"})

    @classmethod
    def from_files(cls, files):
        """A skill from relative paths mapped to text or bytes; `SKILL.md` is required."""
        skill = object.__new__(cls)
        skill._load(files)
        return skill

    @classmethod
    def from_directory(cls, path):
        """Read a skill folder once. Its name must be the `name` of its SKILL.md."""
        import pathlib
        root = pathlib.Path(path).absolute()
        files = {}
        for file in sorted(root.rglob("*")):
            if file.is_symlink():
                raise ValueError(f"Skill folders may not contain symlinks: {file}")
            if file.is_file():
                files[file.relative_to(root).as_posix()] = file.read_bytes()
        skill = cls.from_files(files)
        if skill.name != root.name:
            raise ValueError(f"Skill folder {root.name!r} must match its SKILL.md name {skill.name!r}")
        return skill

    def _load(self, files):
        data = {}
        for path, content in files.items():
            _check_path(path)
            data[path] = content.encode() if isinstance(content, str) else bytes(content)
        if "SKILL.md" not in data:
            raise ValueError("A skill must contain SKILL.md")
        if len(data) > MAX_SKILL_FILES:
            raise ValueError(f"A skill may contain at most {MAX_SKILL_FILES} files")
        if sum(map(len, data.values())) > MAX_SKILL_BYTES:
            raise ValueError(f"A skill may contain at most {MAX_SKILL_BYTES} bytes")
        try:
            text = data["SKILL.md"].decode("utf-8")
        except UnicodeDecodeError:
            raise ValueError("SKILL.md must be UTF-8 text") from None
        frontmatter = _frontmatter(text)
        _check(frontmatter)
        # SKILL.md first, then the other files by path.
        ordered = {"SKILL.md": data["SKILL.md"], **{p: data[p] for p in sorted(data) if p != "SKILL.md"}}
        object.__setattr__(self, "_files", ordered)
        object.__setattr__(self, "_frontmatter", frontmatter)

    def __setattr__(self, name, value):
        raise AttributeError("a Skill is immutable")

    name = property(lambda self: self._frontmatter["name"])
    description = property(lambda self: self._frontmatter["description"])
    frontmatter = property(lambda self: dict(self._frontmatter))
    files = property(lambda self: dict(self._files))

    def __eq__(self, other):
        return isinstance(other, Skill) and self._files == other._files

    def __hash__(self):
        return hash(tuple(self._files.items()))

    def __repr__(self):
        return f"Skill(name={self.name!r}, files={len(self._files)})"


__all__ = ["Skill"]
