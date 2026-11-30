"""Remove only redundant Linux JavaCPP classifiers from a Windows viewer JAR."""
from __future__ import annotations

import argparse
import copy
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile


def office_class(path: Path, javac: Path, work: Path) -> bytes:
    work.mkdir(parents=True, exist_ok=True)
    prefixes = ("jodconverter-core-", "jodconverter-local-", "jakarta.annotation-api-", "spring-boot-", "spring-core-", "spring-beans-", "spring-context-")
    with tempfile.TemporaryDirectory(prefix="viewer-office-", dir=work) as scratch:
        root = Path(scratch)
        libraries = []
        with zipfile.ZipFile(path) as jar:
            for name in jar.namelist():
                if name.startswith("BOOT-INF/lib/") and Path(name).name.startswith(prefixes) and name.endswith(".jar"):
                    target = root / Path(name).name
                    target.write_bytes(jar.read(name))
                    libraries.append(str(target))
        classes = root / "classes"
        subprocess.run([str(javac), "--release", "17", "-encoding", "UTF-8", "-cp", os.pathsep.join(libraries), "-d", str(classes), str(Path(__file__).with_name("OfficePluginManager.java"))], check=True)
        return (classes / "cn/keking/service/OfficePluginManager.class").read_bytes()


def trim(path: Path, replacement: bytes | None = None) -> int:
    temporary = path.with_suffix(".windows.tmp")
    pattern = re.compile(r"BOOT-INF/lib/(?:opencv|openblas|ffmpeg)-[0-9][\w.-]*-linux-x86_64\.jar")
    try:
        with zipfile.ZipFile(path) as source:
            names = set(source.namelist())
            retained = {info.filename: (info.CRC, info.file_size, info.compress_type) for info in source.infolist()}
            removed = {name for name in names if pattern.fullmatch(name)}
            if not removed and replacement is None:
                return 0
            for name in removed:
                if name.replace("-linux-x86_64.jar", "-windows-x86_64.jar") not in names:
                    raise ValueError(f"Matching Windows library missing: {name}")
            # BOOT.SF may be an empty Spring Boot placeholder. Actual signed
            # archives must be rebuilt from source instead of invalidating a signature.
            if any(info.filename.startswith("META-INF/") and info.filename.upper().endswith((".SF", ".RSA", ".DSA", ".EC")) and info.file_size
                   for info in source.infolist()):
                raise ValueError("Cannot trim a signed executable JAR")
            saved = sum(source.getinfo(name).file_size for name in removed)
            with zipfile.ZipFile(temporary, "x") as destination:
                destination.comment = source.comment
                for info in source.infolist():
                    if info.filename in removed:
                        continue
                    if replacement is not None and info.filename == "BOOT-INF/classes/cn/keking/service/OfficePluginManager.class":
                        destination.writestr(copy.copy(info), replacement)
                        continue
                    if info.filename in {"BOOT-INF/classpath.idx", "BOOT-INF/layers.idx"}:
                        lines = source.read(info).decode("utf-8").splitlines(keepends=True)
                        destination.writestr(copy.copy(info), "".join(line for line in lines if not any(name in line for name in removed)))
                    else:
                        # Retain each ZipInfo, including STORED for nested jars;
                        # changing their bytes or compression breaks Boot's loader.
                        with source.open(info) as reader, destination.open(copy.copy(info), "w") as writer:
                            shutil.copyfileobj(reader, writer, length=1024 * 1024)
            with zipfile.ZipFile(temporary) as result:
                if set(result.namelist()) != names - removed:
                    raise ValueError("Viewer archive inventory changed unexpectedly")
                changed = {"BOOT-INF/classpath.idx", "BOOT-INF/layers.idx"}
                if replacement is not None:
                    changed.add("BOOT-INF/classes/cn/keking/service/OfficePluginManager.class")
                for name in names - removed - changed:
                    after = result.getinfo(name)
                    if retained[name] != (after.CRC, after.file_size, after.compress_type):
                        raise ValueError(f"Retained library or asset changed: {name}")
        os.replace(temporary, path)
        print(f"Removed {len(removed)} Linux-only libraries ({saved / 1024**2:.1f} MiB); Windows libraries and preview assets retained")
        return saved
    finally:
        temporary.unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--javac", type=Path)
    parser.add_argument("--work-dir", type=Path)
    args = parser.parse_args()
    if args.javac and not args.work_dir:
        parser.error("--javac requires --work-dir")
    replacement = office_class(args.jar, args.javac, args.work_dir) if args.javac else None
    trim(args.jar, replacement)
    if replacement is not None:
        args.jar.with_name(".dba-isolated-office-v1").write_text("Isolated Office manager; no process-name termination.\n", encoding="utf-8")
        notice = args.jar.with_name("THIRD-PARTY-NOTICES.txt")
        if notice.is_file() and "DBA Workbench Windows adaptation:" not in notice.read_text(encoding="utf-8-sig"):
            with notice.open("a", encoding="utf-8") as output:
                output.write("\nDBA Workbench Windows adaptation: Linux JavaCPP classifiers omitted; OfficePluginManager replaced to honor the configured Office home and manage isolated instances without process-name termination. Source: packaging/windows/OfficePluginManager.java (Apache-2.0).\n")
