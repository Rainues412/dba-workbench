"""Scan API - discover local files and index them into the workspace.

Scans configured directories, classifies files by extension, and proposes
new entries for resources (installers) / articles (docs) / scripts.
Existing entries are matched by absolute path and never duplicated.
Files are NEVER moved or modified - only indexed.
"""
import logging
import json
import os
import re
from pathlib import Path

from fastapi import APIRouter, HTTPException
from pydantic import BaseModel, Field

from backend.database import get_db_ctx
from backend.local_capabilities import (
    audit_local_action,
    require_local_action,
    resolve_allowed_path,
)

logger = logging.getLogger(__name__)
router = APIRouter()
_RULES = json.loads((Path(__file__).resolve().parents[1] / "scan_rules.json").read_text(encoding="utf-8"))

# Extension → module classification
INSTALLER_EXTS = set(_RULES["INSTALLER_EXTS"])
DOC_EXTS = set(_RULES["DOC_EXTS"])
SCRIPT_EXTS = set(_RULES["SCRIPT_EXTS"])
SKIP_DIRS = set(_RULES["SKIP_DIRS"])
MAX_DEPTH = 6
MAX_SCRIPT_READ = 512 * 1024  # 512KB limit for inline script content

# Database type mapping
DB_MAP = dict(_RULES["DB_MAP"])

# Document category rules (priority order)
CATEGORY_RULES = _RULES["CATEGORY_RULES"]

# Directory name to category mapping
DIR_CATEGORY_MAP = dict(_RULES["DIR_CATEGORY_MAP"])


def classify(ext: str) -> str:
    ext = ext.lower()
    if ext in INSTALLER_EXTS:
        return "resource"
    if ext in DOC_EXTS:
        return "article"
    if ext in SCRIPT_EXTS:
        return "script"
    return ""


def detect_db_type(path: Path) -> str:
    """Detect database type from path components."""
    parts = [p.lower() for p in path.parts]
    for part in parts:
        for key, db_type in DB_MAP.items():
            if key in part:
                return db_type
    return "其他"


def detect_category(path: Path) -> str:
    """Detect document category from path components."""
    # Check directory names first
    for part in path.parts:
        if part in DIR_CATEGORY_MAP:
            return DIR_CATEGORY_MAP[part]

    # Check full path against keyword rules
    full_path = str(path).lower()
    for pattern, category in CATEGORY_RULES:
        if re.search(pattern, full_path, re.IGNORECASE):
            return category

    return "学习笔记"  # Default fallback


def extract_tags(path: Path, db_type: str, category: str) -> list:
    """Extract relevant tags from path and filename."""
    tags = [db_type]
    name_lower = path.name.lower()

    keywords = dict(_RULES["TAG_KEYWORDS"])

    for kw, tag in keywords.items():
        if kw in name_lower and tag not in tags:
            tags.append(tag)

    return tags[:5]


def guess_script_type(path: Path) -> str:
    """Guess database type from filename keywords (order matters: more specific first)."""
    name = path.name.lower()
    # 更精确的匹配，避免 "ora" 匹配到 "storage" 等词
    rules = _RULES["SCRIPT_RULES"]
    for keywords, db_type in rules:
        for kw in keywords:
            if kw in name:
                return db_type
    return "其他"


class ScanRequest(BaseModel):
    paths: list[str] = Field(min_length=1)


def _existing_paths(conn) -> set[str]:
    """All absolute paths already indexed (lowercased for comparison)."""
    paths = set()
    for table, col in [("resources", "path"), ("articles", "file_path"), ("scripts", "file_path")]:
        for (path,) in conn.execute(f"SELECT {col} FROM {table} WHERE {col} != ''"):
            paths.add(os.path.normpath(path).lower())
    return paths


def _walk(base: Path):
    """Yield files under base up to MAX_DEPTH, skipping noisy dirs."""
    base_depth = len(base.parts)
    for root, dirs, files in os.walk(base):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS and not d.startswith(".")]
        if len(Path(root).parts) - base_depth >= MAX_DEPTH:
            dirs[:] = []
        for f in files:
            if f.startswith("~$") or f == "desktop.ini":
                continue
            yield Path(root) / f


def _scan_dir(base: Path, known: set[str], seen: set[str], already_indexed: dict[str, int]) -> list:
    """Return new proposals and count indexed files once across the scanned roots."""
    proposals = []
    if not base.exists():
        return proposals
    for fp in _walk(base):
        if fp.is_symlink():
            continue
        ext = fp.suffix.lower()
        kind = classify(ext)
        if not kind:
            continue
        norm = os.path.normpath(str(fp)).lower()
        if norm in seen:
            continue
        seen.add(norm)
        if norm in known:
            already_indexed[kind] += 1
            continue
        try:
            size_mb = round(fp.stat().st_size / (1024 * 1024), 2)
        except OSError:
            size_mb = 0

        # Detect database type and category for all file types
        db_type = detect_db_type(fp)

        entry = {
            "kind": kind,
            "name": fp.stem,
            "path": str(fp),
            "size_mb": size_mb,
            "selected": True,
            "db_type": db_type,
        }

        if kind == "resource":
            entry["res_kind"] = "安装包" if ext in (".msi", ".exe", ".bin", ".iso", ".rpm", ".deb", ".apk", ".dmg") else "其他"
        elif kind == "script":
            # For scripts, also check filename keywords for more precise classification
            script_db = guess_script_type(fp)
            if script_db != "其他":
                entry["db_type"] = script_db
        elif kind == "article":
            # Detect category for documents
            entry["category"] = detect_category(fp)
            entry["tags"] = extract_tags(fp, db_type, entry["category"])

        proposals.append(entry)
    return proposals


@router.post("/run")
def run_scan(req: ScanRequest):
    """Scan directories and return proposed new entries (nothing is written yet)."""
    require_local_action("scan")
    with get_db_ctx() as conn:
        known = _existing_paths(conn)

    allowed_dirs = []
    for directory in req.paths:
        try:
            allowed_dirs.append(resolve_allowed_path(directory, expect="directory"))
        except HTTPException:
            audit_local_action("scan", "denied_path")
            raise

    proposals = []
    seen: set[str] = set()
    already_indexed = {"resource": 0, "article": 0, "script": 0}
    for directory in allowed_dirs:
        proposals.extend(_scan_dir(directory, known, seen, already_indexed))
    audit_local_action("scan", "completed")
    return {
        "scanned_dirs": [str(directory) for directory in allowed_dirs],
        "proposed": len(proposals),
        "items": proposals,
        "already_indexed": already_indexed,
    }


class CommitItem(BaseModel):
    kind: str            # resource | article | script
    name: str
    path: str
    size_mb: float = 0
    res_kind: str = "其他"
    db_type: str = "其他"
    category: str = "学习笔记"
    tags: list[str] = Field(default_factory=list)
    notes: str = ""


class CommitRequest(BaseModel):
    items: list[CommitItem]


@router.post("/commit")
def commit_scan(req: CommitRequest):
    """Write selected proposals into their tables (idempotent by path)."""
    require_local_action("scan")
    checked_items = []
    for item in req.items:
        try:
            path = resolve_allowed_path(item.path, expect="file")
        except HTTPException:
            audit_local_action("scan", "denied_path")
            raise
        detected_kind = classify(path.suffix)
        if detected_kind != item.kind:
            audit_local_action("scan", "denied_kind", path)
            raise HTTPException(400, "文件类型与导入类型不匹配")
        checked_items.append((item, path))

    with get_db_ctx() as conn:
        # Serialize the duplicate check and insert across concurrent imports.
        conn.execute("BEGIN IMMEDIATE")
        known_paths = _existing_paths(conn)

        counts = {"resource": 0, "article": 0, "script": 0, "skipped": 0}
        for it, path in checked_items:
            normalized_path = str(path)
            norm = os.path.normpath(normalized_path).lower()
            if norm in known_paths:
                counts["skipped"] += 1
                continue

            if it.kind == "resource":
                tags_str = ",".join(it.tags) if it.tags else ""
                conn.execute(
                    "INSERT INTO resources (name, kind, path, size_mb, category, notes, wb_db, tags) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    (it.name, it.res_kind, normalized_path, it.size_mb, "扫描入库", it.notes, it.db_type, tags_str),
                )
                counts["resource"] += 1
            elif it.kind == "article":
                # Use detected category and tags, convert tags list to comma-separated string
                tags_str = ",".join(it.tags) if it.tags else ""
                conn.execute(
                    "INSERT INTO articles (title, summary, content, category, file_path, wb_db, tags) VALUES (?, ?, ?, ?, ?, ?, ?)",
                    (it.name, "", "", it.category, normalized_path, it.db_type, tags_str),
                )
                counts["article"] += 1
            elif it.kind == "script":
                # 仅读取小型文本脚本内容
                content = ""
                try:
                    p = path
                    if p.suffix.lower() in (".sh", ".py", ".ps1", ".bat", ".cmd", ".sql") and p.stat().st_size < MAX_SCRIPT_READ:
                        content = p.read_text(encoding="utf-8", errors="replace")
                except OSError as e:
                    logger.warning("Failed to read an allowed script: %s", e)
                conn.execute(
                    "INSERT INTO scripts (title, description, db_type, content, file_path) VALUES (?, ?, ?, ?, ?)",
                    (it.name, "扫描入库", it.db_type, content, normalized_path),
                )
                counts["script"] += 1

            known_paths.add(norm)

        conn.commit()
        audit_local_action("scan", "committed")
        return {"ok": True, "imported": counts}
