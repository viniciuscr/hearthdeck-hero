#!/usr/bin/env python3
"""Every upstream file the fork edits is accounted for in docs/FORK.md.

An upstream file differs from the merge base with upstream for one of two
reasons, and this check accepts only those:

- the deviation register (docs/FORK.md) names it: a path in backticks,
  brace lists (`app/src/collection/{mod,load}.rs`) and `*` globs included,
  or a directory that holds it (`packaging/*`, `crates/i18n/locales/*`);
- every line it changes is the F-005 rename: each removed or added line
  names the app ("Heronite" / "Hearthdeck Hero") or `fork_brand`, or the file
  is upstream's with the name replaced, but for whitespace and trailing commas
  (rustfmt rewraps a renamed line).

Files the fork added are not deviations and are not checked. Anything else is
an unregistered edit of upstream code — the case that let 17 release-profile
entries vanish from Cargo.toml unnoticed — and fails the check.

Usage: scripts/fork/check-register.py [UPSTREAM_REF]   (default upstream/main)
"""

import fnmatch
import re
import subprocess
import sys

REGISTER = "docs/FORK.md"
BRAND = re.compile(r"heronite|hearthdeck|fork_brand|fork-brand", re.IGNORECASE)


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def expand(token: str) -> list[str]:
    """`a/{b,c}.rs` -> [`a/b.rs`, `a/c.rs`], nested lists included."""
    match = re.search(r"\{([^{}]*)\}", token)
    if not match:
        return [token]
    out = []
    for part in match.group(1).split(","):
        out.extend(expand(token[: match.start()] + part + token[match.end() :]))
    return out


def registered_patterns(text: str) -> list[str]:
    patterns = []
    for token in re.findall(r"`([^`\s]+)`", text):
        if "/" not in token and "." not in token:
            continue
        for path in expand(token):
            path = path.split("::")[0].rstrip(",;")
            patterns.append(path)
            if path.endswith("/"):
                patterns.append(path + "*")
    return patterns


def covered(path: str, patterns: list[str]) -> bool:
    for pattern in patterns:
        if path == pattern or fnmatch.fnmatch(path, pattern):
            return True
        # A directory named in the register covers what it holds.
        base = pattern.rstrip("*").rstrip("/")
        if base and path.startswith(base + "/"):
            return True
    return False


def rename_only(base: str, path: str) -> bool:
    diff = git("diff", "-U0", base, "HEAD", "--", path)
    changed = [line for line in diff.splitlines() if line[:1] in "+-" and not line.startswith(("+++", "---"))]
    if changed and all(BRAND.search(line) for line in changed):
        return True
    # The rename can make rustfmt wrap a line differently: the file is still the
    # rename alone when upstream's text, renamed, matches it but for whitespace.
    try:
        before = git("show", f"{base}:{path}").replace("Heronite", "Hearthdeck Hero")
        after = git("show", f"HEAD:{path}")
    except subprocess.CalledProcessError:
        return False
    return layout_free(before) == layout_free(after)


def layout_free(text: str) -> str:
    """The text without what rustfmt chooses: whitespace and trailing commas."""
    return re.sub(r",([}\])])", r"\1", re.sub(r"\s+", "", text))


def main() -> int:
    upstream = sys.argv[1] if len(sys.argv) > 1 else "upstream/main"
    base = git("merge-base", "HEAD", upstream).strip()
    patterns = registered_patterns(open(REGISTER, encoding="utf-8").read())
    modified = git("diff", "--name-only", "--diff-filter=MD", base, "HEAD").split()
    missing = [path for path in modified if not covered(path, patterns) and not rename_only(base, path)]
    if missing:
        print(f"{len(missing)} upstream file(s) edited without a row in {REGISTER}:")
        for path in missing:
            print(f"  {path}")
        print("Register the deviation (or revert the edit). Rename-only edits are F-005's and pass.")
        return 1
    print(f"{len(modified)} upstream file(s) edited, all registered or rename-only (F-005).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
