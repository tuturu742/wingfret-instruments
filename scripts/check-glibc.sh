#!/usr/bin/env bash
# Fail if a built plugin needs a newer glibc than the floor (default 2.35, Ubuntu 22.04).
# Hosts in Flatpak sandboxes and older distributions cannot load a plugin that does.
# Usage: scripts/check-glibc.sh [floor] <bundle or shared object>...
set -euo pipefail
floor=2.35
if [[ "${1:-}" =~ ^[0-9] ]]; then floor=$1; shift; fi
status=0
checked=0
check() {
    local f=$1 need newest
    checked=$((checked + 1))
    need=$({ objdump -T "$f" || true; } | { grep -oE 'GLIBC_[0-9.]+' || true; } | sed 's/GLIBC_//' | sort -uV | tail -1)
    if [[ -z "$need" ]]; then
        echo "FAIL $f: no glibc symbol versions found (not a Linux shared object?)"
        status=1
        return
    fi
    newest=$(printf '%s\n%s\n' "$need" "$floor" | sort -V | tail -1)
    if [[ "$newest" != "$floor" ]]; then
        echo "FAIL $f needs glibc $need (floor $floor). Symbols above the floor:"
        objdump -T "$f" | { grep -E 'GLIBC_[0-9.]+' || true; } | while read -r line; do
            v=$(grep -oE 'GLIBC_[0-9.]+' <<<"$line" | sed 's/GLIBC_//')
            if [[ $(printf '%s\n%s\n' "$v" "$floor" | sort -V | tail -1) != "$floor" ]]; then
                echo "  $v ${line##* }"
            fi
        done
        status=1
    else
        echo "ok   $f needs glibc $need (floor $floor)"
    fi
}
for path in "$@"; do
    if [[ -d "$path" ]]; then
        found=0
        while IFS= read -r -d '' f; do
            found=1
            check "$f"
        done < <(find "$path" -type f -name '*.so' -print0)
        if [[ $found -eq 0 ]]; then
            echo "FAIL $path: no .so files found"
            status=1
        fi
    else
        check "$path"
    fi
done
if [[ $checked -eq 0 ]]; then
    echo "FAIL: no shared objects checked"
    status=1
fi
exit $status
