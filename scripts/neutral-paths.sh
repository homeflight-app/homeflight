# Sourced by what builds a program that is given to people:
#   neutral_paths <Rust target>...   nothing built for them from now on carries the folders of who builds it
# Call it when CARGO_TARGET_DIR is already what it will be. scripts/check-paths looks at the result.
#
# The flags of a target are added to those of .cargo/config.toml, but RUSTFLAGS and CARGO_ENCODED_RUSTFLAGS take the
# place of both: where one is set, they go in it. CFLAGS_<target> and not CFLAGS: cargo-ndk adds Android's --target
# to the one it finds, and the C code of this computer reads CFLAGS too. cargo-ndk aligns to 16 KB when it links,
# with no flag of these.
neutral_paths() {
  local maps from triple name cargo_home sysroot rust_flags='' encoded='' c_flags='' sep=$'\x1f'
  cargo_home="${CARGO_HOME:-$HOME/.cargo}"
  sysroot=$(rustc --print sysroot) || return 1
  # The last one that fits wins: from the widest to the narrowest.
  maps=("$HOME=/home" "$cargo_home=/cargo" "$sysroot=/rustc" "$PWD=/homeflight"
    "${CARGO_TARGET_DIR:-$PWD/target}=/target")
  for from in "${maps[@]}"; do
    case "$from" in *[[:space:]]*) echo "neutral-paths: a folder with a space: ${from%=*}" >&2; return 1 ;; esac
    rust_flags+=" --remap-path-prefix=$from"
    encoded+="$sep--remap-path-prefix=$from"
    c_flags+=" -ffile-prefix-map=$from"
  done
  if [ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]; then
    export CARGO_ENCODED_RUSTFLAGS="$CARGO_ENCODED_RUSTFLAGS$encoded"
  elif [ -n "${RUSTFLAGS:-}" ]; then
    export RUSTFLAGS="$RUSTFLAGS$rust_flags"
  elif RUSTC_BOOTSTRAP=1 cargo -Zunstable-options config get build.rustflags >/dev/null 2>&1; then
    echo "neutral-paths: cargo's build.rustflags would be lost: put them under [target.<name>]" >&2
    return 1
  fi
  for triple in "$@"; do
    name=${triple//-/_}
    _neutral_add "CFLAGS_$name" "$c_flags"
    _neutral_add "CXXFLAGS_$name" "$c_flags"
    name=$(tr '[:lower:]' '[:upper:]' <<<"$name")
    _neutral_add "CARGO_TARGET_${name}_RUSTFLAGS" "$rust_flags"
  done
}
_neutral_add() {
  export "$1=${!1:-}$2"
}
