#!/usr/bin/env python3
"""앱 업데이트 파일을 게시한다(서버 계약은 API.md "업데이트" 절).

사용: publish_update.py <android|windows|macos> <파일> <버전> [--code N] [--dir 폴더] [--apk 파일]

- 파일은 같은 폴더의 임시 이름으로 복사한 뒤 이름을 바꾼다. sha256과 크기는 복사한 바이트로 계산한다.
- manifest.json은 원자적으로 바꾼다. 파일을 바꾸는 동안 그 플랫폼은 목록에서 뺀다.
- android는 --code(versionCode)가 필수다. 같은 파일을 --apk 경로(기본: 폴더의 상위 폴더 airis.apk, /apk 주소용)에도 둔다.
- 폴더는 --dir, 없으면 AIRIS_UPDATES_DIR, 없으면 /root/Airis/Relay/dist/updates 다.
"""
import argparse
import hashlib
import json
import os
import re
import sys

PLATFORMS = {"android": "android.apk", "windows": "windows.exe", "macos": "macos.dmg"}
MANIFEST = "manifest.json"
VERSION = re.compile(r"^\d+\.\d+\.\d+$")
DEFAULT_DIR = "/root/Airis/Relay/dist/updates"


def fail(message):
    print(f"publish_update: {message}", file=sys.stderr)
    sys.exit(1)


def copy_atomic(source, dest):
    """source를 dest와 같은 폴더의 임시 이름으로 복사하고 이름을 바꾼다. (크기, sha256)을 돌려준다."""
    tmp = f"{dest}.tmp-{os.getpid()}"
    digest = hashlib.sha256()
    size = 0
    try:
        with open(source, "rb") as src, open(tmp, "wb") as out:
            for chunk in iter(lambda: src.read(1 << 20), b""):
                out.write(chunk)
                digest.update(chunk)
                size += len(chunk)
            out.flush()
            os.fsync(out.fileno())
        os.replace(tmp, dest)
    except BaseException:
        try:
            os.remove(tmp)
        except FileNotFoundError:
            pass
        raise
    return size, digest.hexdigest()


def read_manifest(folder):
    path = os.path.join(folder, MANIFEST)
    if not os.path.lexists(path):
        return {}
    try:
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
    except (OSError, ValueError) as e:
        fail(f"{path}를 읽을 수 없습니다. 고친 뒤 다시 하세요: {e}")
    if not isinstance(data, dict):
        fail(f"{path}가 JSON 객체가 아닙니다. 고친 뒤 다시 하세요.")
    return data


def write_manifest(folder, data):
    path = os.path.join(folder, MANIFEST)
    tmp = f"{path}.tmp-{os.getpid()}"
    try:
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(data, f, ensure_ascii=False, indent=2, sort_keys=True)
            f.write("\n")
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    except BaseException:
        try:
            os.remove(tmp)
        except FileNotFoundError:
            pass
        raise


def parse(argv):
    parser = argparse.ArgumentParser(description="앱 업데이트 파일 게시")
    parser.add_argument("platform")
    parser.add_argument("file")
    parser.add_argument("version")
    parser.add_argument("--code", type=int)
    parser.add_argument("--dir", default=os.environ.get("AIRIS_UPDATES_DIR") or DEFAULT_DIR)
    parser.add_argument("--apk")
    args = parser.parse_args(argv)
    if args.platform not in PLATFORMS:
        fail(f"플랫폼은 {', '.join(PLATFORMS)} 중 하나여야 합니다: {args.platform}")
    if not VERSION.match(args.version):
        fail(f"버전은 A.B.C 형식이어야 합니다: {args.version}")
    if args.platform == "android":
        if args.code is None or args.code <= 0:
            fail("android 게시에는 --code N(1 이상의 versionCode)이 필요합니다.")
    elif args.code is not None:
        fail("--code는 android에만 씁니다.")
    if os.path.islink(args.file) or not os.path.isfile(args.file):
        fail(f"일반 파일이 아닙니다(링크는 받지 않습니다): {args.file}")
    if os.path.getsize(args.file) == 0:
        fail(f"빈 파일입니다: {args.file}")
    return args


def publish(args):
    folder = os.path.abspath(args.dir)
    os.makedirs(folder, exist_ok=True)
    name = PLATFORMS[args.platform]
    dest = os.path.join(folder, name)

    # 1) Remove this platform from the list while its file is being changed.
    manifest = read_manifest(folder)
    manifest.pop(args.platform, None)
    write_manifest(folder, manifest)

    # 2) Copy the file under a temporary name, then replace it.
    size, sha256 = copy_atomic(args.file, dest)

    # 3) For android, also keep a file with the same content for the /apk address.
    apk = None
    if args.platform == "android":
        apk = os.path.abspath(args.apk) if args.apk else os.path.join(os.path.dirname(folder), "airis.apk")
        copy_atomic(dest, apk)

    # 4) Add the new entry.
    entry = {"version": args.version, "size": size, "sha256": sha256}
    if args.platform == "android":
        entry["code"] = args.code
    manifest[args.platform] = entry
    write_manifest(folder, manifest)

    result = {"platform": args.platform, "file": dest, "apk": apk, **entry}
    return result


def main(argv):
    result = publish(parse(argv))
    print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
