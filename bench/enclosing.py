#!/usr/bin/env python3
"""Đối chiếu "dòng này trong hàm nào" của archctl với Universal Ctags và `ast` của Python.

    python3 bench/enclosing.py <thư mục mã> [...]

Đọc hàm của archctl qua `cargo run --example functions`. Ctags ghi
hàm kèm dòng đầu, dòng cuối (`--fields=+ne`). So từng hàm theo `(tên cuối, dòng đầu, dòng cuối)`.
"""

import ast
import collections
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXT = {".rs": "Rust", ".go": "Go", ".java": "Java", ".ts": "TypeScript", ".tsx": "TypeScript", ".js": "JavaScript",
       ".c": "C", ".h": "C++", ".cc": "C++", ".cpp": "C++", ".py": "Python"}
KINDS = {"function", "method", "func", "generator", "getter", "setter", "constructor"}
SKIP = {"node_modules", "target", ".git", "vendor", "dist", "build", ".venv"}


def last(name):
    for sep in ("::", "."):
        name = name.rsplit(sep, 1)[-1]
    return name.replace("operator ", "operator")


def ours(files):
    p = subprocess.run(["cargo", "run", "-q", "--release", "--example", "functions"], cwd=ROOT, text=True,
                       input="\n".join(map(str, files)), capture_output=True, check=True)
    out = collections.defaultdict(set)
    for row in p.stdout.splitlines():
        file, start, end, name = row.split("\t")
        out[file].add((last(name), int(start), int(end)))
    return out


def ctags(files):
    p = subprocess.run(["ctags", "--output-format=json", "--fields=+neK", "-f", "-", "-L", "-"], text=True,
                       input="\n".join(map(str, files)), capture_output=True, check=True)
    out = collections.defaultdict(set)
    for row in p.stdout.splitlines():
        t = json.loads(row)
        # Có ngôn ngữ ctags không ghi dòng cuối (`None`): chỉ so tên và dòng đầu.
        if t.get("kind") in KINDS and not t["name"].startswith("__anon"):
            out[t["path"]].add((last(t["name"]), t["line"], t.get("end")))
    return out


def python_ast(files):
    out = {}
    for f in files:
        try:
            tree = ast.parse(Path(f).read_text())
        except (SyntaxError, ValueError, UnicodeDecodeError):
            continue
        out[str(f)] = {(n.name, n.lineno, n.end_lineno) for n in ast.walk(tree)
                       if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))}
    return out


def main():
    by_lang = collections.defaultdict(list)
    for root in sys.argv[1:]:
        for f in sorted(Path(root).rglob("*")):
            if f.suffix in EXT and f.is_file() and not SKIP & set(f.parts) and f.stat().st_size < 2_000_000:
                by_lang[EXT[f.suffix]].append(f)
    for lang, files in sorted(by_lang.items()):
        have = ours(files)
        want = python_ast(files) if lang == "Python" else ctags(files)
        same = wrong = missing = extra = 0
        shown = []
        for f in map(str, files):
            if f not in want and lang == "Python":
                continue
            w, h = want.get(f, set()), have.get(f, set())
            starts = {(n, s) for n, s, _ in h}
            w = {(n, s, e) for n, s, e in w if e or (n, s) not in starts} | {
                (n, s, e) for n, s, e in h if (n, s, None) in w}
            same += len(w & h)
            for n, s, e in sorted(w - h, key=str):
                moved = (n, s) in starts
                wrong += moved
                missing += not moved
                shown.append(f"{'lệch cuối' if moved else 'thiếu'} {f}:{s} {n} (tới {e})")
            for n, s, e in sorted(h - w):
                if (n, s) not in {(a, b) for a, b, _ in w}:
                    extra += 1
                    shown.append(f"thừa {f}:{s} {n} (tới {e})")
        print(f"{lang:11} {len(files):5} file: khớp {same}, lệch dòng cuối {wrong}, thiếu {missing}, thừa {extra}")
        step = max(1, len(shown) // 8)
        for line in shown[::step][:8]:
            print("     ", line)


if __name__ == "__main__":
    main()
