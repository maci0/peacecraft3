#!/usr/bin/env bash
# Idempotent bootstrap for PeaceCraft III remote Sortie VMs.
# Runs via Sortie `setup:` (piped to bash over SSH with empty stdin).
# Installs zero original game assets; derives the pinned Rust toolchain,
# components, and targets directly from rust-toolchain.toml.
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
READY_FILE="${PCX_SORTIE_READY_FILE:-$HOME/.sortie-ready}"
SWAP_FILE="/swapfile"
MIN_SWAP_KB=$((6 * 1024 * 1024))
TARGET_SWAP_GB=8

log() {
  printf '[peacecraft3-bootstrap] %s\n' "$*" >&2
}

as_root() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  else
    sudo "$@"
  fi
}

# 1. Ensure enough swap for Bevy/release LTO links on cloud VMs.
current_swap_kb="$(awk 'NR>1 { sum += $3 } END { print sum + 0 }' /proc/swaps 2>/dev/null || echo 0)"
if [ "$current_swap_kb" -lt "$MIN_SWAP_KB" ]; then
  if [ ! -e "$SWAP_FILE" ]; then
    log "Creating ${TARGET_SWAP_GB}G swapfile at ${SWAP_FILE}"
    as_root fallocate -l "${TARGET_SWAP_GB}G" "$SWAP_FILE" || as_root dd if=/dev/zero of="$SWAP_FILE" bs=1M count=$((TARGET_SWAP_GB * 1024)) status=none
    as_root chmod 600 "$SWAP_FILE"
    as_root mkswap "$SWAP_FILE" >/dev/null
  fi
  if ! grep -q "^${SWAP_FILE}[[:space:]]" /proc/swaps 2>/dev/null; then
    as_root swapon "$SWAP_FILE"
  fi
fi

# 2. Install Linux build/link/sync dependencies (matches README.md + Makefile doctor).
if command -v apt-get >/dev/null 2>&1; then
  log "Installing Linux build dependencies via apt-get"
  as_root apt-get update -qq
  as_root apt-get install -y -qq --no-install-recommends \
    build-essential \
    ca-certificates \
    curl \
    git \
    libasound2-dev \
    libudev-dev \
    libwayland-dev \
    libx11-dev \
    libxcb-xkb1 \
    libxkbcommon-dev \
    libxkbcommon-x11-0 \
    pkg-config \
    python3 \
    rsync >/dev/null
else
  log "WARNING: apt-get not found; assuming system packages are preinstalled"
fi

# 3. Ensure workspace directory exists and is owned by the login user.
WORKSPACE="${PCX_SORTIE_WORKSPACE:-/workspace}"
if [ ! -e "$WORKSPACE" ]; then
  as_root mkdir -p "$WORKSPACE"
fi
if [ -d "$WORKSPACE" ] && [ ! -w "$WORKSPACE" ]; then
  as_root chown "$(id -u):$(id -g)" "$WORKSPACE"
fi

# 4. Locate repository checkout (for rust-toolchain.toml and locked crate prefetch).
REPO_DIR=""
for candidate in "$WORKSPACE" "$PWD" "$HOME/peacecraft3" "$HOME/repo" /src; do
  if [ -f "${candidate}/rust-toolchain.toml" ] && [ -f "${candidate}/Cargo.toml" ]; then
    REPO_DIR="$candidate"
    break
  fi
done
if [ -z "$REPO_DIR" ]; then
  log "ERROR: could not locate rust-toolchain.toml and Cargo.toml (checked ${WORKSPACE}, ${PWD}, ${HOME}/peacecraft3, ${HOME}/repo, /src)"
  exit 1
fi

# 5. Parse pinned Rust toolchain from rust-toolchain.toml (never hard-code duplicates).
mapfile -t TOOLCHAIN_SPEC < <(python3 - "${REPO_DIR}/rust-toolchain.toml" <<'PY'
import sys, tomllib
with open(sys.argv[1], "rb") as f:
    tc = tomllib.load(f).get("toolchain", {})
channel = tc.get("channel")
if not channel:
    raise SystemExit("missing [toolchain].channel in rust-toolchain.toml")
profile = tc.get("profile", "minimal")
components = tc.get("components", [])
targets = tc.get("targets", [])
print(channel)
print(profile)
print(" ".join(components))
print(" ".join(targets))
PY
)
CHANNEL="${TOOLCHAIN_SPEC[0]}"
PROFILE="${TOOLCHAIN_SPEC[1]}"
read -r -a COMPONENTS <<< "${TOOLCHAIN_SPEC[2]:-}"
read -r -a TARGETS <<< "${TOOLCHAIN_SPEC[3]:-}"

# 6. Install rustup and the pinned toolchain/components/targets.
export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v rustup >/dev/null 2>&1; then
  log "Installing rustup"
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --default-toolchain none --profile "$PROFILE" >/dev/null
  export PATH="$HOME/.cargo/bin:$PATH"
fi

log "Installing Rust toolchain ${CHANNEL} (profile=${PROFILE})"
rustup toolchain install "$CHANNEL" --profile "$PROFILE" --no-self-update >/dev/null
rustup default "$CHANNEL" >/dev/null
if [ "${#COMPONENTS[@]}" -gt 0 ]; then
  rustup component add --toolchain "$CHANNEL" "${COMPONENTS[@]}" >/dev/null
fi
if [ "${#TARGETS[@]}" -gt 0 ]; then
  rustup target add --toolchain "$CHANNEL" "${TARGETS[@]}" >/dev/null
fi

# 7. Prefetch locked dependencies for host + configured WASM targets (no assets needed).
if [ -f "${REPO_DIR}/Cargo.lock" ]; then
  host_target="$(rustc -vV | awk '/^host:/{print $2}')"
  fetch_args=(--locked --target "$host_target")
  for target in "${TARGETS[@]}"; do
    fetch_args+=(--target "$target")
  done
  log "Fetching locked Cargo dependencies (${fetch_args[*]}) from ${REPO_DIR}"
  (
    cd "$REPO_DIR"
    cargo fetch "${fetch_args[@]}" >/dev/null
  )
fi

# 8. Record readiness marker outside the repo checkout (safe across rsync --delete).
rustc_ver="$(rustc --version)"
printf '%s\nrepo=%s\nutc=%s\n' "$rustc_ver" "$REPO_DIR" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$READY_FILE"
log "Ready: ${rustc_ver} (repo=${REPO_DIR}, marker=${READY_FILE})"
