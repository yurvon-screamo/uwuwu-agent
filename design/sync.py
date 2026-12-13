#!/usr/bin/env python3
"""Sync a Stitch DESIGN_V2 project into ./design (full VFS mirror + PNG renders).

The remote Stitch MCP v2 is the transport: canvas_list discovers screen nodes,
file_list/file_get mirror the whole project VFS (screens, components,
tailwind.config.js, DESIGN.md, ...). Mirroring everything matters: screens
reference ../../tailwind.config.js, and without the design tokens their
renders come out unstyled (white inputs, missing pill fills). DESIGN_V2
screens have no stored screenshot file (the canvas renders their HTML live),
so after downloading this script renders every canvas screen (screens/*.html
files that have a canvas node; non-canvas VFS leftovers are ignored)
sequentially in ONE
headless Chromium process (CDP over --remote-debugging-pipe; its HTTP cache
serves the CDN/fonts across screens) and caches the PNG next to the HTML.
Rendering needs
network access (Tailwind CDN + Google Fonts referenced by the screens).
Re-runs skip screens whose HTML hash is unchanged (design/manifest.json).

Auth: STITCH_API_KEY from the environment (Stitch Settings -> API Keys).
Fallback for interactive shells: an `export STITCH_API_KEY=...` line in
~/.bashrc is used when the variable is not set in the environment.

Usage:
    python3 design/sync.py [--project ID] [--out design] [--dry-run]
                           [--force] [--no-render] [--only SUBSTR]
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import select
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from datetime import datetime, timezone
from pathlib import Path, PurePosixPath

MCP_V2_URL = "https://stitch.googleapis.com/mcp/v2"
DEFAULT_PROJECT_ID = "3911757777371676503"  # uwuwu.agent


def api_key() -> str:
    key = os.environ.get("STITCH_API_KEY")
    if key:
        return key
    bashrc = Path.home() / ".bashrc"
    try:
        text = bashrc.read_text(errors="replace")
    except OSError:
        text = ""
    match = re.search(r"export STITCH_API_KEY=(?:'([^']+)'|\"([^\"]+)\"|(\S+))", text)
    if match:
        print("warning: STITCH_API_KEY taken from ~/.bashrc fallback", file=sys.stderr)
        return next(g for g in match.groups() if g)
    raise SystemExit(
        "STITCH_API_KEY is not set. Create a key in Stitch Settings -> API Keys "
        "and export it (value must not be committed to the repo)."
    )


class Mcp:
    """Minimal JSON-RPC tools/call client for the remote Stitch MCP v2."""

    def __init__(self, key: str) -> None:
        self.key = key

    def call(self, name: str, arguments: dict, timeout: int = 120):
        body = json.dumps(
            {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
             "params": {"name": name, "arguments": arguments}}
        ).encode()
        req = urllib.request.Request(MCP_V2_URL, data=body, method="POST")
        req.add_header("Content-Type", "application/json")
        req.add_header("Accept", "application/json, text/event-stream")
        req.add_header("X-Goog-Api-Key", self.key)
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode(errors="replace")
        for line in reversed(raw.splitlines()):
            line = line.strip()
            if line.startswith("data:"):
                line = line[5:].strip()
            if line.startswith("{"):
                try:
                    return self._payload(json.loads(line))
                except json.JSONDecodeError:
                    continue
        raise RuntimeError(f"empty/invalid MCP response for {name}")

    @staticmethod
    def _payload(envelope: dict):
        result = envelope.get("result", {})
        if result.get("isError"):
            raise RuntimeError(f"MCP error: {json.dumps(result)[:500]}")
        structured = result.get("structuredContent")
        if isinstance(structured, (dict, list)):
            return structured
        for item in result.get("content", []):
            if isinstance(item, dict) and "text" in item:
                try:
                    return json.loads(item["text"])
                except json.JSONDecodeError:
                    return item["text"]
        return result


def list_values(payload, *keys: str) -> list:
    """First list found under any of keys, else any list-of-dicts value."""
    if isinstance(payload, list):
        return payload
    if isinstance(payload, dict):
        for key in keys:
            if isinstance(payload.get(key), list):
                return payload[key]
    return []


def entry_path(entry: dict) -> str:
    return entry.get("path") or entry.get("sourceUri") or entry.get("name") or ""


def walk_files(mcp: Mcp, project_id: str) -> list[str]:
    """All VFS file paths via recursive file_list (dirs have no dot in basename)."""
    files: list[str] = []
    queue = [""]
    visited: set[str] = set()
    while queue:
        directory = queue.pop(0)
        if directory in visited:
            continue
        visited.add(directory)
        args = {"projectId": project_id, "pageSize": 200}
        if directory:
            args["directoryPath"] = directory
        try:
            payload = mcp.call("file_list", args)
        except Exception as exc:  # not a directory / leaf entry
            print(f"warning: file_list({directory!r}) failed: {exc}", file=sys.stderr)
            continue
        entries = list_values(payload, "fileEntries", "files", "entries")
        token = payload.get("nextPageToken") if isinstance(payload, dict) else None
        while token:
            page = mcp.call("file_list", {**args, "pageToken": token})
            entries += list_values(page, "fileEntries", "files", "entries")
            token = page.get("nextPageToken") if isinstance(page, dict) else None
        for entry in entries:
            if not isinstance(entry, dict):
                continue
            path = entry_path(entry)
            if not path:
                continue
            basename = PurePosixPath(path).name
            is_dir = (
                entry.get("isDirectory") is True
                or entry.get("type") == "DIRECTORY"
                or "." not in basename
            )
            if is_dir:
                queue.append(path)
            else:
                files.append(path)
    return sorted(set(files))


def download_files(mcp: Mcp, project_id: str, paths: list[str], out_dir: Path) -> None:
    for start in range(0, len(paths), 50):
        batch = paths[start:start + 50]
        payload = mcp.call("file_get", {"projectId": project_id, "paths": batch})
        entries = list_values(payload, "fileEntries", "files", "entries")
        by_path = {entry_path(e): e for e in entries if isinstance(e, dict)}
        for path in batch:
            entry = by_path.get(path)
            if entry is None:
                print(f"warning: no content returned for {path}", file=sys.stderr)
                continue
            target = safe_join(out_dir, path)
            target.parent.mkdir(parents=True, exist_ok=True)
            content = entry.get("content")
            if content is not None:
                target.write_text(content, encoding="utf-8")
            elif entry.get("data"):
                target.write_bytes(base64.b64decode(entry["data"]))
            else:
                print(f"warning: empty entry for {path}", file=sys.stderr)


def safe_join(root: Path, rel: str) -> Path:
    parts = [p for p in PurePosixPath(rel).parts if p not in ("..", "/", "")]
    return root.joinpath(*parts)


def find_chromium(explicit: str | None) -> str:
    candidates = [explicit, os.environ.get("CHROMIUM_BIN"),
                  shutil.which("chromium"), shutil.which("google-chrome"),
                  shutil.which("chromium-browser")]
    for cand in candidates:
        if cand and shutil.which(cand) is not None or (cand and Path(cand).exists()):
            return cand  # type: ignore[return-value]
    raise SystemExit("no chromium binary found (install chromium or pass --chromium)")


def write_index(out_dir: Path, project_id: str, synced_at: str,
                screens: dict[str, dict]) -> Path:
    """Auto-generated gallery: every screen with its PNG in one markdown file."""
    lines = [
        "# Эталоны Stitch — все экраны",
        "",
        f"Автосборка `design/sync.py` (проект `{project_id}`, синк {synced_at}).",
        "Файл генерируется при каждом запуске скрипта — правки вручную сотрутся.",
        f"Экранов: {len(screens)}.",
        "",
    ]
    for uri in sorted(screens):
        entry = screens[uri]
        title = entry.get("title") or uri
        png_rel = entry.get("png")
        lines.append(f"## {title}")
        lines.append("")
        if png_rel and (out_dir / png_rel).exists():
            lines.append(f"![{title}]({png_rel})")
            lines.append("")
        lines.append(f"- HTML: [`{uri}`]({uri})")
        lines.append(f"- Размер ноды: {entry.get('width')}x{entry.get('height')}")
        if entry.get("etag"):
            lines.append(f"- etag ноды: `{entry['etag']}`")
        lines.append(f"- sha256 HTML: `{str(entry.get('htmlSha256', ''))[:12]}...`")
        lines.append("")
    index_path = out_dir / "INDEX.md"
    index_path.write_text("\n".join(lines), encoding="utf-8")
    return index_path


class ChromiumCDP:
    """One Chromium process for all renders, driven over CDP (--remote-debugging-pipe).

    A single browser keeps its HTTP cache (Tailwind CDN, Google Fonts) across
    screens, so the expensive downloads happen once per run instead of per
    screen. Protocol: JSON messages terminated by NUL on fds 3 (commands in)
    and 4 (responses/events out). Stdlib only.
    """

    def __init__(self, binary: str) -> None:
        self.binary = binary
        self.pid: int | None = None
        self.session_id: str | None = None
        self._next_id = 1
        self._buf = b""
        self._events: list[dict] = []
        self._wfd: int | None = None
        self._rfd: int | None = None
        self._profile: str | None = None

    def __enter__(self) -> "ChromiumCDP":
        self._profile = tempfile.mkdtemp(prefix="stitch-sync-chromium-")
        cmd_r, cmd_w = os.pipe()
        resp_r, resp_w = os.pipe()
        null_fd = os.open(os.devnull, os.O_RDWR)
        # posix_spawn dup2 actions put the pipe ends on fds 3/4 in the child.
        # (subprocess preexec/pass_fds interop was verified to close them.)
        actions = [
            (os.POSIX_SPAWN_DUP2, cmd_r, 3),
            (os.POSIX_SPAWN_DUP2, resp_w, 4),
            (os.POSIX_SPAWN_DUP2, null_fd, 0),
            (os.POSIX_SPAWN_DUP2, null_fd, 1),
            (os.POSIX_SPAWN_DUP2, null_fd, 2),
        ]
        argv = [self.binary, "--headless", "--disable-gpu", "--no-sandbox",
                "--no-zygote", "--hide-scrollbars", "--remote-debugging-pipe",
                f"--user-data-dir={self._profile}", "about:blank"]
        self.pid = os.posix_spawnp(self.binary, argv, os.environ,
                                   file_actions=actions)
        os.close(cmd_r)
        os.close(resp_w)
        os.close(null_fd)
        self._wfd, self._rfd = cmd_w, resp_r
        os.set_blocking(resp_r, False)
        try:
            target = self._call("Target.createTarget", {"url": "about:blank"})["targetId"]
            self.session_id = self._call(
                "Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
            self._call("Page.enable", {}, session=True)
            self._call("Runtime.enable", {}, session=True)
        except Exception:
            self.__exit__()  # __enter__ failed: do not leak browser/profile/fds
            raise
        return self

    def __exit__(self, *exc: object) -> None:
        if self.pid is not None:
            try:
                os.kill(self.pid, 15)  # SIGTERM
            except ProcessLookupError:
                pass
            deadline = time.monotonic() + 5
            reaped = False
            while time.monotonic() < deadline and not reaped:
                done, _ = os.waitpid(self.pid, os.WNOHANG)
                reaped = done == self.pid
                if not reaped:
                    time.sleep(0.1)
            if not reaped:
                try:
                    os.kill(self.pid, 9)  # SIGKILL
                    os.waitpid(self.pid, 0)
                except (ProcessLookupError, ChildProcessError):
                    pass
        for fd in (self._wfd, self._rfd):
            if fd is not None:
                try:
                    os.close(fd)
                except OSError:
                    pass
        if self._profile:
            shutil.rmtree(self._profile, ignore_errors=True)

    def _send(self, obj: dict) -> None:
        data = json.dumps(obj).encode() + b"\x00"
        view = memoryview(data)
        while view:
            written = os.write(self._wfd, view)  # type: ignore[arg-type]
            view = view[written:]

    def _read_one(self, timeout: float) -> dict:
        deadline = time.monotonic() + timeout
        while b"\x00" not in self._buf:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("timed out waiting for Chromium CDP message")
            ready, _, _ = select.select([self._rfd], [], [], remaining)  # type: ignore[arg-type]
            if not ready:
                continue
            chunk = os.read(self._rfd, 65536)  # type: ignore[arg-type]
            if not chunk:
                raise RuntimeError("Chromium CDP pipe closed (browser died)")
            self._buf += chunk
        raw, self._buf = self._buf.split(b"\x00", 1)
        return json.loads(raw)

    def _call(self, method: str, params: dict, session: bool = False,
              timeout: float = 60) -> dict:
        msg_id = self._next_id
        self._next_id += 1
        obj: dict = {"id": msg_id, "method": method, "params": params}
        if session:
            obj["sessionId"] = self.session_id
        self._send(obj)
        while True:
            msg = self._read_one(timeout)
            if msg.get("id") == msg_id:
                if "error" in msg:
                    raise RuntimeError(f"CDP {method} failed: {msg['error']}")
                return msg.get("result", {})
            self._events.append(msg)

    def _wait_event(self, method: str, timeout: float = 60) -> None:
        for i, event in enumerate(self._events):
            if event.get("method") == method:
                del self._events[i]
                return
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"timed out waiting for {method}")
            msg = self._read_one(remaining)
            if msg.get("method") == method:
                return
            self._events.append(msg)

    def render(self, html: Path, png: Path, width: int, height: int) -> None:
        self._call("Emulation.setDeviceMetricsOverride",
                   {"width": width, "height": height,
                    "deviceScaleFactor": 1, "mobile": False}, session=True)
        self._events = [e for e in self._events
                        if e.get("method") != "Page.loadEventFired"]
        self._call("Page.navigate", {"url": html.resolve().as_uri()}, session=True)
        self._wait_event("Page.loadEventFired", timeout=60)
        try:
            self._call("Runtime.evaluate",
                       {"expression": "document.fonts ? "
                         "document.fonts.ready.then(() => document.fonts.status) : 'loaded'",
                        "awaitPromise": True, "timeout": 10000},
                       session=True, timeout=15)
        except Exception:
            pass  # fonts settle is best-effort; screenshot below still captures layout
        time.sleep(0.3)  # Tailwind Play CDN injects generated styles around load
        shot = self._call("Page.captureScreenshot", {"format": "png"}, session=True)
        png.parent.mkdir(parents=True, exist_ok=True)
        png.write_bytes(base64.b64decode(shot["data"]))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project", default=os.environ.get("STITCH_PROJECT_ID", DEFAULT_PROJECT_ID),
                        help="Stitch project ID (default: uwuwu.agent)")
    parser.add_argument("--out", default="design", help="output directory (default: design)")
    parser.add_argument("--dry-run", action="store_true", help="list plan, write nothing")
    parser.add_argument("--force", action="store_true", help="re-render even if HTML unchanged")
    parser.add_argument("--no-render", action="store_true", help="download HTML only")
    parser.add_argument("--only", default="", help="render only screens whose path contains SUBSTR")
    parser.add_argument("--chromium", default=None, help="path to chromium binary")
    args = parser.parse_args()

    out_dir = Path(args.out)
    mcp = Mcp(api_key())

    canvas = mcp.call("canvas_list", {"projectId": args.project, "pageSize": 200})
    nodes = list_values(canvas, "nodes", "canvasNodes", "items", "screens")
    canvas_by_uri = {
        n["sourceUri"]: n for n in nodes
        if isinstance(n, dict)
        and str(n.get("sourceUri", "")).startswith("screens/")
        and str(n.get("sourceUri", "")).endswith(".html")
    }
    print(f"project {args.project}: {len(nodes)} canvas nodes, "
          f"{len(canvas_by_uri)} screens on canvas")

    all_files = walk_files(mcp, args.project)
    html_count = sum(1 for p in all_files if p.endswith(".html"))
    print(f"VFS files: {len(all_files)} ({html_count} html)")

    # Only screens placed on the canvas are synced. screens/*.html files that
    # exist in the VFS but have no canvas node (old variants carried over by
    # project remix/migration, invisible in the Stitch UI) are ignored:
    # not downloaded, not rendered, not in manifest/INDEX.
    screen_files = [p for p in all_files
                    if p.startswith("screens/") and p.endswith(".html")
                    and p in canvas_by_uri]
    ignored = [p for p in all_files
               if p.startswith("screens/") and p.endswith(".html")
               and p not in canvas_by_uri]
    screens = []
    for uri in screen_files:
        node = canvas_by_uri[uri]
        screens.append({
            "sourceUri": uri,
            "title": node.get("title") or uri,
            "etag": node.get("etag"),
            "width": node.get("width") or 1280,
            "height": node.get("height") or 1024,
            "canvasNode": True,
        })
    print(f"screen files to render: {len(screens)} "
          f"({len(ignored)} non-canvas VFS files ignored)")

    if args.only:
        screens = [s for s in screens if args.only in str(s.get("sourceUri", ""))]
        print(f"--only {args.only!r}: {len(screens)} screens to render")

    download_paths = [p for p in all_files if p not in ignored]
    if args.dry_run:
        for path in download_paths:
            print(f"  would download {path}")
        for node in screens:
            uri = node["sourceUri"]
            print(f"  would render {uri} -> {Path(uri).with_suffix('.png')}")
        return 0

    download_files(mcp, args.project, download_paths, out_dir)
    print(f"downloaded {len(download_paths)} VFS files into {out_dir}/")

    manifest_path = out_dir / "manifest.json"
    old_manifest = {}
    if manifest_path.exists():
        try:
            old_manifest = json.loads(manifest_path.read_text(encoding="utf-8")).get("screens", {})
        except (OSError, ValueError):
            old_manifest = {}

    chromium = None if args.no_render else find_chromium(args.chromium)
    rendered, skipped, failed = 0, 0, []
    # keep entries for screens outside this run (--only) so manifest/index stay
    # complete, but prune entries that are no longer canvas screens (orphans)
    new_manifest: dict[str, dict] = {
        uri: entry for uri, entry in old_manifest.items()
        if not (uri.startswith("screens/") and uri.endswith(".html")
                and uri not in canvas_by_uri)
    }
    jobs: list[tuple[str, Path, Path, int, int]] = []
    for node in screens:
        uri = node["sourceUri"]
        html_path = safe_join(out_dir, uri)
        png_path = html_path.with_suffix(".png")
        digest = hashlib.sha256(html_path.read_bytes()).hexdigest() if html_path.exists() else ""
        width = int(node.get("width") or 1280)
        height = int(node.get("height") or 1024)
        entry = {
            "sourceUri": uri,
            "title": node.get("title"),
            "etag": node.get("etag"),
            "width": width,
            "height": height,
            "html": uri,
            "png": str(png_path.relative_to(out_dir)) if not args.no_render else None,
            "htmlSha256": digest,
            "canvasNode": bool(node.get("canvasNode")),
        }
        new_manifest[uri] = entry
        if args.no_render:
            continue
        unchanged = (
            not args.force
            and png_path.exists()
            and old_manifest.get(uri, {}).get("htmlSha256") == digest
        )
        if unchanged:
            skipped += 1
            print(f"skip (unchanged) {uri}")
            continue
        jobs.append((uri, html_path, png_path, width, height))

    if jobs:
        # ONE Chromium process renders everything sequentially: its HTTP cache
        # (Tailwind CDN, fonts) is shared across screens within the run.
        try:
            with ChromiumCDP(chromium) as browser:  # type: ignore[arg-type]
                for uri, html_path, png_path, width, height in jobs:
                    try:
                        browser.render(html_path, png_path, width, height)
                        rendered += 1
                        print(f"rendered {uri} -> {png_path}")
                    except Exception as exc:
                        failed.append((uri, str(exc)[:160]))
                        print(f"FAIL {uri}: {exc}", file=sys.stderr)
        except Exception as exc:
            for uri, *_ in jobs:
                if all(u != uri for u, _ in failed) and rendered == 0:
                    failed.append((uri, f"browser start failed: {exc}"[:160]))
            print(f"FAIL chromium launch: {exc}", file=sys.stderr)

    synced_at = datetime.now(timezone.utc).isoformat()
    manifest = {
        "projectId": args.project,
        "syncedAt": synced_at,
        "screens": new_manifest,
    }
    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    index_path = write_index(out_dir, args.project, synced_at, new_manifest)

    print(f"done: rendered={rendered} skipped={skipped} failed={len(failed)} "
          f"manifest={manifest_path} index={index_path}")
    for uri, why in failed:
        print(f"  FAILED {uri}: {why}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
