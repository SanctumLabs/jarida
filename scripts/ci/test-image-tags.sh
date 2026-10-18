#!/bin/sh
# Tests for image-tags.sh. Run: scripts/ci/test-image-tags.sh
set -u

here=$(cd "$(dirname "$0")" && pwd)
script="$here/image-tags.sh"
failures=0

# expect <description> <expected tags, space separated> <image-tags.sh args...>
expect() {
    description=$1
    expected=$2
    shift 2
    actual=$("$script" "$@" 2>/dev/null | tr '\n' ' ' | sed 's/ $//')
    if [ "$actual" = "$expected" ]; then
        echo "ok   - $description"
    else
        echo "FAIL - $description"
        echo "       expected: $expected"
        echo "       actual:   $actual"
        failures=$((failures + 1))
    fi
}

# expect_error <description> <image-tags.sh args...>
expect_error() {
    description=$1
    shift
    if "$script" "$@" >/dev/null 2>&1; then
        echo "FAIL - $description (expected a non-zero exit)"
        failures=$((failures + 1))
    else
        echo "ok   - $description"
    fi
}

expect "main branch"                      "main sha-abc1234"                          branch main abc1234
expect "branch with a slash is sanitized" "feature-add-venues sha-abc1234"            branch feature/add-venues abc1234
expect "branch keeps dots and dashes"     "release-1.2.x sha-abc1234"                 branch release-1.2.x abc1234
expect "stable release"                   "1.2.3 1.2 1 latest sha-abc1234"            tag v1.2.3 abc1234
expect "tag without v prefix"             "1.2.3 1.2 1 latest sha-abc1234"            tag 1.2.3 abc1234
expect "0.x release has no major tag"     "0.4.0 0.4 latest sha-abc1234"              tag v0.4.0 abc1234
expect "multi-digit components"           "10.20.30 10.20 10 latest sha-abc1234"      tag v10.20.30 abc1234
expect "pre-release only gets its version" "1.0.0-rc.1 sha-abc1234"                  tag v1.0.0-rc.1 abc1234

expect_error "tag that is not a version"  tag release-2026 abc1234
expect_error "two-part version"           tag v1.2 abc1234
expect_error "unknown ref type"           pr 42 abc1234
expect_error "missing arguments"          branch main

if [ "$failures" -ne 0 ]; then
    echo "$failures test(s) failed" >&2
    exit 1
fi
echo "all image-tags tests passed"
