#!/usr/bin/env bash
# Install the CI toolchain into the pinned CI image. Runs as root, once, at image
# build time (scripts/ci/image/Dockerfile); no CI job runs it. The package list is
# scripts/ci/toolchain-packages.txt.
#
# Until 2026-11-13 every job installed this with apt on every run, and nine Build
# runs in a row on 2026-11-11 failed in that step because the runner could not
# resolve the Ubuntu mirror. A mirror outage now fails an image build, which is
# retried, and never a job. The install still goes through scripts/ci/apt-install.sh,
# so a stalled mirror is abandoned and retried instead of holding the build.
set -euo pipefail

LLVM_VERSION=19
RUFF_VERSION=0.17.4
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LIST="$HERE/toolchain-packages.txt"

[ "$(id -u)" = 0 ] || { echo "toolchain.sh: run as root (image build only)" >&2; exit 1; }
export DEBIAN_FRONTEND=noninteractive
APT=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30)

# Ubuntu 26.04 defaults to uutils coreutils, whose `timeout -s KILL` leaves a
# stalled child running, so the identity gate's time bounds stop holding and
# apt-install.sh's own bounds with them. The swap removes an Essential package,
# so it goes first, on its own, with plain apt-get.
apt-get update "${APT[@]}"
apt-get install -y --allow-remove-essential "${APT[@]}" coreutils-from-gnu coreutils-from-uutils-
timeout --version | grep -q 'GNU coreutils'

mapfile -t PACKAGES < <(sed -e 's/#.*//' -e "s/@LLVM@/$LLVM_VERSION/g" "$LIST" | awk 'NF {print $1}')
[ "${#PACKAGES[@]}" -gt 0 ] || { echo "toolchain.sh: no packages in $LIST" >&2; exit 1; }
# The whole toolchain is about 1 GB of packages and 4 GB unpacked, so each phase
# gets more than a job's few packages need; the worst case still fits the
# publishing job (test_ci_toolchain_install.py recomputes it).
APT_DOWNLOAD_SECONDS=600 APT_INSTALL_SECONDS=900 bash "$HERE/apt-install.sh" "${PACKAGES[@]}"

# ruff lints the Python tooling (lint Check 35); pinned, installed for every user.
PIPX_HOME=/opt/pipx PIPX_BIN_DIR=/usr/local/bin pipx install "ruff==$RUFF_VERSION"
ruff --version | grep -q "$RUFF_VERSION"

# Rust: the kernel network stack (src/rust_net, Makefile line 534) builds with
# `cargo build --release --target x86_64-unknown-none`, and setup.sh's sentinel
# demands cargo >= 1.90.0. Ubuntu's rustc is years behind, so the image installs
# the pinned toolchain from static.rust-lang.org instead -- under the same
# wall-clock bound as apt-install.sh, since that mirror can stall too. The
# installer is a binary, so it is downloaded first and run; piping it into sh
# only feeds ELF bytes to a shell (a 2026-12-25 CI image build died that way).
# rustup's proxies land in CARGO_HOME/bin and the toolchain under
# RUSTUP_HOME/toolchains; both live under /opt/rust, system-writable only by
# root, and the three binaries the build needs are linked into /usr/local/bin
# so uid 1001 gets them on the default PATH without sourcing an env file.
RUST_VERSION=1.90.0
RUSTUP_INSTALL=/tmp/rustup-init
timeout -k 10 "${RUSTUP_INSTALL_SECONDS:-600}" curl -sSfL \
  https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init -o "$RUSTUP_INSTALL"
chmod +x "$RUSTUP_INSTALL"
RUSTUP_HOME=/opt/rust CARGO_HOME=/opt/rust/cargo \
  timeout -k 10 "${RUSTUP_INSTALL_SECONDS:-600}" "$RUSTUP_INSTALL" -y \
  --default-toolchain "$RUST_VERSION" --profile minimal --no-modify-path
rm -f "$RUSTUP_INSTALL"
ln -sf /opt/rust/cargo/bin/cargo /usr/local/bin/cargo
ln -sf /opt/rust/cargo/bin/rustc /usr/local/bin/rustc
ln -sf /opt/rust/cargo/bin/rustup /usr/local/bin/rustup
RUSTUP_HOME=/opt/rust CARGO_HOME=/opt/rust/cargo cargo --version | grep -q "$RUST_VERSION"
# The kernel build needs the freestanding target's std; the image's one job.
RUSTUP_HOME=/opt/rust CARGO_HOME=/opt/rust/cargo rustup target add x86_64-unknown-none

apt-get clean
rm -rf /var/lib/apt/lists/*
