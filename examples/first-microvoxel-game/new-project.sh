#!/bin/sh
set -eu

if [ "$#" -ne 1 ] || [ -z "$1" ]; then
    printf 'Usage: sh %s NEW_PROJECT_DIRECTORY\n' "$0" >&2
    exit 2
fi

repo=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
case "$1" in
    /*) destination=$1 ;;
    *) destination="$(pwd)/$1" ;;
esac

# Only create a new directory. Never replace an existing project.
mkdir -- "$destination"
mkdir -- "$destination/scenes"
cp -R -- "$repo/assets/scenes/yard" "$repo/assets/scenes/walk-course" "$destination/scenes/"

cat > "$destination/project.ron" <<'PROJECT'
(format: 1, name: "first-microvoxel-game", cache: ".cache", scenes: "scenes")
PROJECT

printf 'Created %s\n' "$destination"
