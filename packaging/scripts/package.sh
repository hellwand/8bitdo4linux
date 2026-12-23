#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Package the release binaries in target/release: tarball, deb, rpm, Arch package.
# Usage: package.sh X.Y.Z[-rc.N] OUTDIR       (run from anywhere; needs nfpm and makepkg)
# Arch container (root): makepkg runs as the user "builder", the files are handed back after.
set -eu
ver=${1:?usage: package.sh X.Y.Z OUTDIR}
out=$(mkdir -p "${2:?}" && cd "$2" && pwd)
cd "$(dirname "$0")/../.."
root=$(pwd)

case $(uname -m) in
x86_64) carch=x86_64 nfpm_arch=amd64 ;;
aarch64) carch=aarch64 nfpm_arch=arm64 ;;
*) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac

# not a development build, nor one of another version
built=$(target/release/8bitdo4linux --version)
if [ "${built#* }" != "$ver" ]; then
  echo "target/release has version ${built#* }, not $ver; build with EIGHTBITDO4LINUX_RELEASE=1" >&2
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
name=8bitdo4linux-$ver-$carch-linux
stage=$work/$name
mkdir -p "$stage"
cp target/release/8bitdo4linux target/release/8bitdo4linux-app "$stage"
cp -r packaging/systemd packaging/udev packaging/desktop third-party "$stage"
cp README.md CHANGELOG.md LICENSE "$stage"
tar -C "$work" -czf "$out/$name.tar.gz" "$name"

export VERSION=$ver NFPM_ARCH=$nfpm_arch
sed "s|@STAGE@|$stage|g" packaging/nfpm.yaml > "$work/nfpm.yaml"
nfpm package -f "$work/nfpm.yaml" -p deb -t "$out/8bitdo4linux_${ver}_$nfpm_arch.deb"
# nfpm turns the "-" of 1.0.0-rc.1 into "~" inside the packages (sorts before 1.0.0)
nfpm package -f "$work/nfpm.yaml" -p rpm -t "$out/8bitdo4linux-$ver-1.$carch.rpm"

# Arch: PKGBUILD.release repackages the tarball
mkdir "$work/arch" "$work/pkg"
cp packaging/arch/PKGBUILD.release "$work/arch/PKGBUILD"
cp "$out/$name.tar.gz" "$work/arch/"
makepkg_env="VER=$ver CARCH=$carch TARBALL=$work/arch/$name.tar.gz PKGDEST=$work/pkg PKGEXT=.pkg.tar.zst"
if [ "$(id -u)" = 0 ]; then
  id builder >/dev/null 2>&1 || useradd -m builder
  chmod -R a+rwX "$work"
  su builder -c "cd $work/arch && env $makepkg_env makepkg --noconfirm"
else
  (cd "$work/arch" && env $makepkg_env makepkg --noconfirm)
fi
cp "$work"/pkg/*.pkg.tar.zst "$out"
cd "$root"
