#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
check=false
if [[ ${1:-} == --check ]]; then
    check=true
    shift
fi
if (( $# > 1 )); then
    echo "Usage: $0 [--check] [GROUP[/NAME]]" >&2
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
    if [[ $1 != */* && -d cases/$1 ]]; then
        cases=(cases/"$1"/*/)
    else
        cases=("cases/$1/")
    fi
fi
if (( ${#cases[@]} == 0 )); then
    echo 'No conformance cases found' >&2
    exit 2
fi

tmp=$(mktemp)
trap 'rm -f -- "$tmp"' EXIT
failed=0
adjustments=0
for case_dir in "${cases[@]}"; do
    id=${case_dir#cases/}
    id=${id%/}
    expected=${case_dir}expected.html
    oracle_expected=$expected
    if [[ -f ${case_dir}expected.laravel.html ]]; then
        if [[ ! -s ${case_dir}README.md || ! -f $expected ]]; then
            echo "$id: documented adjustment requires a case note and expected.html" >&2
            failed=$((failed + 1))
            continue
        fi
        oracle_expected=${case_dir}expected.laravel.html
        adjustments=$((adjustments + 1))
    elif [[ -s ${case_dir}README.md && -f ${case_dir}setup.json ]] &&
        "${PHP_BIN:-php}" -r '
            require "php/fixtures.php";
            $error = fixtureObject($argv[1])->expected_render_error ?? null;
            exit(is_string($error) && $error !== "" ? 0 : 1);
        ' "${case_dir}setup.json"; then
        adjustments=$((adjustments + 1))
    fi
    if ! "${PHP_BIN:-php}" php/render.php "$case_dir" >"$tmp"; then
        echo "$id: PHP oracle failed" >&2
        failed=$((failed + 1))
        continue
    fi

    if [[ $oracle_expected != "$expected" ]] && cmp -s -- "$expected" "$tmp"; then
        echo "$id: Laravel and oxblade now match; remove the documented adjustment" >&2
        failed=$((failed + 1))
        continue
    fi

    if "$check"; then
        if ! cmp -s -- "$oracle_expected" "$tmp"; then
            echo "$id: ${oracle_expected##*/} differs from Laravel output" >&2
            diff -u -- "$oracle_expected" "$tmp" >&2 || true
            failed=$((failed + 1))
        fi
    elif ! cmp -s -- "$oracle_expected" "$tmp"; then
        cp -- "$tmp" "$oracle_expected"
        echo "$id: regenerated ${oracle_expected##*/}"
    fi
done

printf '%s cases, %s documented adjustments, %s failures\n' "${#cases[@]}" "$adjustments" "$failed"
(( failed == 0 ))
