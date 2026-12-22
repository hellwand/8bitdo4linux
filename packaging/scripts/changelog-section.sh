#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Print the CHANGELOG.md section (Keep a Changelog) of a release tag (vX.Y.Z or X.Y.Z, optionally
# with a -rc.N style suffix). Fails unless the workspace Cargo.toml has that version and the
# section ("## [X.Y.Z] - date" or "## X.Y.Z") has content.
set -eu
cd "$(dirname "$0")/../.."

ver=${1:?usage: changelog-section.sh vX.Y.Z}
ver=${ver#v}
printf '%s\n' "$ver" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?' || {
  echo "not a version: $ver" >&2
  exit 1
}

crate=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
if [ "$crate" != "$ver" ]; then
  echo "Cargo.toml has version $crate, tag is $ver" >&2
  exit 1
fi

notes=$(awk -v v="$ver" '
  /^## / { on = ($2 == v || $2 == "[" v "]"); next }
  on
' CHANGELOG.md)
if [ -z "$(printf %s "$notes" | tr -d ' \n')" ]; then
  echo "CHANGELOG.md has no non-empty section for $ver" >&2
  exit 1
fi
printf '%s\n' "$notes"
