"""End-to-end checks for a Windows build. Uses only offscreen lab data."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import uuid

folder = Path(sys.argv[1]).resolve(strict=True)
key = "cli-" + uuid.uuid4().hex
lab = folder / "lab" / key
desktop = lab / "desktop"
host = [folder / "PomDesk.exe", "--lab", key]
cli = [folder / "pomdesk-cli.exe", "--lab", key]
env = dict(os.environ, POMDESK_OFFSCREEN="1")
env.pop("POMDESK_TEST_EDITOR", None)


def call(*args, code=0, error=None):
    result = subprocess.run([*cli, *args, "--json"], stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=15)
    obj = json.loads(result.stdout)
    assert result.returncode == code and obj["ok"] == (code == 0), (args, result.returncode, obj)
    assert obj["schema_version"] == 1
    if error:
        assert obj["error"]["code"] == error, obj
    return obj["data"]


def start():
    p = subprocess.Popen(host, env=env, stdin=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        for _ in range(80):
            assert p.poll() is None, p.returncode
            time.sleep(.15)
            try:
                status = call("status")
            except AssertionError:
                continue
            assert status["pid"] == p.pid and status["lab"]
            if not status["busy"]:
                return p
        raise TimeoutError("Isolated host did not become ready")
    except BaseException:
        if p.poll() is None:
            p.terminate()
            p.wait(timeout=5)
        raise


def stop(p):
    if p.poll() is None:
        subprocess.run([*host, "--quit"], env=env, check=True, timeout=10)
        assert p.wait(timeout=10) == 0


def verify():
    assert "Usage:" in subprocess.check_output([*cli, "box", "set", "--help"]).decode()
    assert call("schema")["commands"]
    for args in [("collect","apply"), ("box","set","--id","1","--id","2","--patch","{}"),
                 ("unknown",), ("rule","set","--patch","oops"), ("box","list","--force")]:
        call(*args, code=2, error="invalid_input")
    call("status", code=1, error="host_unavailable")
    print("offline schema, help, input and host errors OK",flush=True)
    p = start()
    try:
        boxes = call("box","list")
        assert len(boxes) == 4
        call("desktop","arrange",code=1,error="unavailable")
        mapped = lab / "sample folder"
        mapped.mkdir()
        (mapped / "资料 甲.txt").write_text("mapped",encoding="utf-8")
        item = call("box","create","--name","资料","--path",mapped)
        box = str(item["id"])
        for _ in range(40):
            time.sleep(.15)
            try:
                files = call("file","list","--id",box,"--limit","1")
                if files["items"]:
                    break
            except AssertionError:
                continue
        assert Path(files["items"][0]).name == "资料 甲.txt"
        edited = call("box","set","--id",box,"--patch",'{"title":"示例","rect":{"x":48},"folded":true}')
        assert edited["tabs"][0]["title"] == "示例" and edited["rect"]["x"] == 48 and edited["folded"]
        call("box","undo")
        assert call("box","list")[-1]["tabs"][0]["title"] == "资料"
        ordinary = call("box","create","--name","资料")
        assert ordinary["id"] != item["id"] and Path(ordinary["tabs"][0]["root"]).is_dir()
        print("mapped and managed boxes, Unicode names, paging and undo OK",flush=True)
        original = call("config","get")
        call("theme","set","--patch",'{"icon_size":900}',code=2,error="invalid_input")
        call("config","set","--patch",'{"bogus":true}',code=2,error="invalid_input")
        response = call("config","set","--patch",json.dumps({"snap":not original["snap"]}))
        assert call("config","get")["snap"] != original["snap"]
        call("backup","restore","--id",response["backup_id"])
        assert call("config","get")["snap"] == original["snap"]
        backup = call("backup","create")
        assert any(row["id"] == backup["id"] for row in call("backup","list"))
        call("theme","set","--id",box,"--patch",'{"icon_size":49}')
        assert next(g for g in call("box","list") if str(g["id"])==box)["style"]["icon_size"] == 49
        call("backup","restore","--id",backup["id"])
        print("settings, theme validation, checkpoint and manual restore OK",flush=True)
        call("box","set","--id","2","--patch",'{"title":"测试快捷方式"}')
        assert any(row["target"]=="测试快捷方式" for row in call("rule","list")["entries"])
        call("box","undo")
        assert call("rule","list")==original["rules"]
        sample = desktop / "中文 案例.txt"
        sample.write_bytes(b"input")
        plan = call("collect","preview")
        target = Path(plan["items"][0]["destination"])
        assert sample.exists() and not target.exists() and lab in target.parents
        call("rule","set","--patch",'{"exclude":"*.png"}')
        assert call("rule","list")["exclude"] == "*.png"
        (desktop / "跳过.png").write_bytes(b"ignored")
        call("collect","apply","--plan",plan["plan_id"],code=3,error="plan_stale")
        plan = call("collect","preview")
        assert plan["skipped"][0]["reason"]=="excluded_or_unmatched"
        sample.rename(desktop / "原件.txt")
        sample.write_bytes(b"replacement")
        call("collect","apply","--plan",plan["plan_id"],code=3,error="plan_stale")
        assert not target.exists()
        plan = call("collect","preview")
        moved = call("collect","apply","--plan",plan["plan_id"])
        assert moved["completed"] == 2 and not sample.exists() and target.read_bytes() == b"replacement"
        assert call("collect","apply","--plan",plan["plan_id"]) == moved
        sample.write_bytes(b"never overwrite")
        conflict = call("collect","preview")
        assert conflict["items"][0]["conflict"]
        call("collect","apply","--plan",conflict["plan_id"],code=3,error="conflict")
        assert sample.read_bytes()==b"never overwrite" and target.read_bytes()==b"replacement"
        print("rule invalidation, replacement, collect, retry and no overwrite OK",flush=True)
        stop(p)
        p = start()
        assert call("rule","list")["exclude"]=="*.png"
        call("collect","apply","--plan",plan["plan_id"],code=3,error="plan_stale")
        print("persistence and plan expiry after restart OK",flush=True)
    finally:
        stop(p)


if __name__ == "__main__":
    lab.mkdir(parents=True)
    try:
        for path in (desktop, lab / "samples" / "Pictures", lab / "samples" / "Active"):
            path.mkdir(parents=True)
        verify()
    finally:
        shutil.rmtree(lab)
