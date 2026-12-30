# shellcheck shell=bash
# Shared by scripts/verify, scripts/fuzz-all and scripts/build-android-ffi (sourced): where they build and with how much.
cache="$HOME/.cache/homeflight"
mkdir -p "$cache/target" "$cache/cargo/bin"
export PATH="$cache/cargo/bin:$PATH"

# The toolchain of the fuzz crate; CI pins one by its date.
nightly=${HF_NIGHTLY:-nightly}

# sccache (when installed) caches builds across checkouts.
if command -v sccache >/dev/null 2>&1; then
  export RUSTC_WRAPPER=sccache SCCACHE_DIR="$HOME/.cache/sccache" SCCACHE_CACHE_SIZE=10G
  export CARGO_INCREMENTAL=0
fi

# Leave some of the computer for other work.
: "${CARGO_BUILD_JOBS:=8}"
: "${RUST_TEST_THREADS:=4}"
export CARGO_BUILD_JOBS RUST_TEST_THREADS

# No debug info nor symbols: most of what a build writes (panics still name their line).
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_STRIP=symbols

# Takes one of the three build locks and holds it (fd 9) until the process exits, waiting only when all are
# busy. Sets CARGO_TARGET_DIR to a folder of this checkout ($slot; $slot-fuzz and $slot-vectorgen are its too):
# Cargo names artifacts by path inside the workspace, so two checkouts sharing one would reuse each other's.
take_slot() {
  local waited=0 s free
  slot="$cache/target/wt-$(basename "$PWD")"
  # Never start a build with less than HF_MIN_BUILD_GB free: wait.
  while free=$(df -BG --output=avail / | tail -n 1 | tr -dc '0-9'); [ "$free" -lt "${HF_MIN_BUILD_GB:-15}" ]; do
    [ "$waited" -eq 0 ] && echo "== only ${free} GB free on /, waiting for ${HF_MIN_BUILD_GB:-15}" >&2
    sleep 30
    waited=$((waited + 30))
  done
  while true; do
    for s in a b c; do
      exec 9>"$cache/target/slot-$s.lock"
      if flock -n 9; then
        export CARGO_TARGET_DIR="$slot"
        [ "$waited" -gt 0 ] && echo "== slot-$s free after ${waited}s"
        return 0
      fi
    done
    [ "$waited" -eq 0 ] && echo "== all build slots busy, waiting"
    sleep 2
    waited=$((waited + 2))
  done
}
