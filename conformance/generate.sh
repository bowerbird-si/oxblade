#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
check=false
if [[ ${1:-} == --check ]]; then
    check=true
    shift
fi
if (( $# > 1 )); then
    echo "Usage: $0 [--check] [GROUP/NAME]" >&2
    exit 2
fi
if [[ ! -f php/vendor/autoload.php ]]; then
    echo 'Install the oracle dependencies with composer install --working-dir=conformance/php' >&2
    exit 2
fi

export LC_ALL=C
shopt -s nullglob
cases=(cases/*/*/)
if (( $# )); then
    cases=("cases/$1/")
fi
if (( ${#cases[@]} == 0 )); then
    echo 'No conformance cases found' >&2
    exit 2
fi

tmp=$(mktemp)
trap 'rm -f -- "$tmp"' EXIT
failed=0
for case_dir in "${cases[@]}"; do
    id=${case_dir#cases/}
    id=${id%/}
    expected=${case_dir}expected.html
    if ! "${PHP_BIN:-php}" php/render.php "$case_dir" >"$tmp"; then
        echo "$id: PHP oracle failed" >&2
        failed=$((failed + 1))
        continue
    fi

    if "$check"; then
        if ! cmp -s -- "$expected" "$tmp"; then
            echo "$id: expected.html differs from Laravel output" >&2
            diff -u -- "$expected" "$tmp" >&2 || true
            failed=$((failed + 1))
        fi
    elif ! cmp -s -- "$expected" "$tmp"; then
        cp -- "$tmp" "$expected"
        echo "$id: regenerated expected.html"
    fi
done

printf '%s cases, %s failures\n' "${#cases[@]}" "$failed"
(( failed == 0 ))
