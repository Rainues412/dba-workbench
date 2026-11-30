"""Optional loopback HTTP service owned by the native desktop host."""
from __future__ import annotations

import os
import sys
from pathlib import Path


def main() -> None:
    token = os.environ.pop("DBA_BROWSER_LAUNCH_TOKEN", "")
    if len(token) < 32:
        raise RuntimeError("Browser service must be launched by the desktop host")
    os.environ["DBA_MODE"] = "local"
    os.environ["DBA_HOST"] = "127.0.0.1"
    os.environ["DBA_OPEN_BROWSER"] = "false"
    os.environ.setdefault("DBA_FOLDER_ENROLLMENT", "true")
    data = Path(os.environ["DBA_DATA_DIR"]).resolve()
    data.mkdir(parents=True, exist_ok=True)
    logs = data / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    sys.stdout = sys.stderr = (logs / "browser-service.log").open("a", encoding="utf-8", buffering=1)
    os.environ["DBA_NATIVE_BACKUP_SCHEDULER"] = "true"
    capability_file = os.environ.get("DBA_LOCAL_CAPABILITIES_FILE")
    if capability_file and Path(capability_file).is_file():
        import json
        capability = json.loads(Path(capability_file).read_text(encoding="utf-8"))
        roots = [str(Path(root).resolve()) for root in capability.get("allowed_roots", [])
                 if isinstance(root, str) and not root.startswith(("\\\\", "//")) and Path(root).is_absolute() and Path(root).is_dir()]
        if roots:
            os.environ["DBA_LOCAL_CAPABILITIES"] = "true"
            os.environ["DBA_ALLOWED_ROOTS"] = os.pathsep.join(roots)
            os.environ["DBA_ALLOWED_LOCAL_ACTIONS"] = "edit,folder,open,pick-folder,scan"

    from backend import auth
    from backend.desktop_settings import DesktopSettings, WindowsStartup
    from backend.config import settings
    from main import app
    import uvicorn

    # The launch token travels only through the parent/child environment, never
    # through a command line, log, persistent configuration or download URL.
    auth._desktop_token = token
    native_host = Path(os.environ["DBA_BROWSER_COMPONENT_NATIVE_HOST"])
    if not native_host.is_absolute() or not native_host.is_file():
        raise RuntimeError("Native desktop host is unavailable")
    startup_name = os.environ.get("DBA_NATIVE_STARTUP_NAME", "DBAWorkbench")
    startup_command = [str(native_host), "--on-logon"]
    if os.environ.get("DBA_NATIVE_SOURCE_ROOT"):
        startup_command += ["--source-root", os.environ["DBA_NATIVE_SOURCE_ROOT"]]
    preferences = DesktopSettings(
        Path(os.environ.get("DBA_DESKTOP_SETTINGS_FILE", str(data / "desktop-settings.json"))),
        WindowsStartup(startup_name, startup_command),
    )
    app.state.desktop_settings = preferences
    uvicorn.run(app, host="127.0.0.1", port=settings.port, loop="asyncio", http="h11", ws="none")


if __name__ == "__main__":
    main()
