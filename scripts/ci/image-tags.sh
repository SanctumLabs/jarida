#!/bin/sh
# Prints the Docker image tags to publish for a git ref, one per line.
#
# Usage: image-tags.sh <branch|tag> <ref-name> <short-sha>
#
# Mirrors what docker/metadata-action produces in .github/workflows/ci.yml, so an image gets the
# same tags whichever CI system built it:
#
#   branch main      ->  main, sha-<short-sha>
#   tag v1.2.3       ->  1.2.3, 1.2, 1, latest, sha-<short-sha>
#   tag v0.4.0       ->  0.4.0, 0.4, latest, sha-<short-sha>      (no bare "0" tag for 0.x)
#   tag v1.0.0-rc.1  ->  1.0.0-rc.1, sha-<short-sha>              (pre-releases never move latest)
#
# "latest" therefore always points at the newest stable release, and "main" at the tip of main.
set -eu

if [ "$#" -ne 3 ]; then
    echo "usage: $0 <branch|tag> <ref-name> <short-sha>" >&2
    exit 2
fi

ref_type=$1
ref_name=$2
short_sha=$3

case $ref_type in
    branch)
        # Branch names may hold characters that are invalid in an image tag (feature/x).
        printf '%s\n' "$ref_name" | sed 's/[^A-Za-z0-9_.-]/-/g'
        ;;
    tag)
        version=${ref_name#v}
        if ! printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'; then
            echo "tag '$ref_name' is not a semantic version (expected vMAJOR.MINOR.PATCH[-prerelease])" >&2
            exit 1
        fi
        printf '%s\n' "$version"
        case $version in
            *-*) ;; # pre-release: only the exact version
            *)
                major=${version%%.*}
                rest=${version#*.}
                minor=${rest%%.*}
                printf '%s.%s\n' "$major" "$minor"
                [ "$major" != "0" ] && printf '%s\n' "$major"
                printf 'latest\n'
                ;;
        esac
        ;;
    *)
        echo "ref type must be 'branch' or 'tag', got '$ref_type'" >&2
        exit 2
        ;;
esac

printf 'sha-%s\n' "$short_sha"
