#!/bin/bash -e
# SPDX-License-Identifier: Apache-2.0

# To maintainers: keep this script straight forward to follow and
# review.

# delete previous clone
rm -rf temp

# Copying repo at the specified version into `./temp`
git clone --depth 1 --branch "$1" --recurse-submodules https://github.com/BitBoxSwiss/bitbox02-firmware temp

cd temp;

# The shallow clone above doesn't fetch tags. The build uses release tags to decide whether the
# firmware and bootloader versions should include pre-release metadata, so we fetch tags here to
# keep current and previous releases buildable.
git fetch --tags;

# The v9.26.3 release binaries accidentally included pre-release metadata. Delete the tag after
# fetching tags to reproduce the released binaries.
if [[ "$1" == "firmware/v9.26.3" ]]; then
  git tag --delete "$1"
fi

# For v9.15.0, the reproducible build using this script failed with this error:
# ```
# error: failed to compile `bindgen-cli v0.65.1`, intermediate artifacts can be found at `/tmp/cargo-installmxLBVh`
#
# Caused by:
#   package `clap_lex v0.5.1` cannot be built because it requires rustc 1.70.0 or newer, while the currently active rustc version is 1.69.0
#   Try re-running cargo install with `--locked`
# Error: error building at STEP "RUN CARGO_HOME=/opt/cargo cargo install bindgen-cli --version 0.65.1": error while running runtime: exit status 101
# ```
# The following patches the Dockerfile to fix the build accordingly.
# Note: the same patch is likely necessary for previous versions as well. Apply the below patch as needed.
if [[ "$1" == "firmware-btc-only/v9.15.0" || "$1" == "firmware/v9.15.0" ]]; then
  sed -i 's/RUN CARGO_HOME=\/opt\/cargo cargo install bindgen-cli --version 0.65.1/RUN CARGO_HOME=\/opt\/cargo cargo install bindgen-cli --version 0.65.1 --locked/' Dockerfile
fi


# Build the Docker image (this can take a while):
# -  The firmware is only reproducible with the same host compiler. For now we force linux/amd64.
image_id=$(mktemp)
trap 'rm -f "$image_id"' EXIT
docker build --pull --platform linux/amd64 --force-rm --no-cache --iidfile "$image_id" .

# Revert the above local patch to the Dockerfile again to have a clean state.
git checkout -- Dockerfile

# Build the firmware.
#
# For firmware versions v4.1.0 and older, you'll need to manually install `python` inside the Docker
# container, as it is missing in the Dockerfile of that release.
#
# The safe.directory config is so that git commands work even though the repo folder mounted in
# Docker is owned by root, which can be different from the owner on the host.
run_args=()
if [[ -t 0 && -t 1 ]]; then
  run_args+=(-it)
fi
# Tags before the pinned Docker build can require downloads during compilation.
if [[ -f py/requirements-docker.txt ]]; then
  run_args+=(--network=none)
fi
docker run --rm --pull=never --platform linux/amd64 "${run_args[@]}" \
  --volume "$PWD:/bb02" --workdir /bb02 "$(cat "$image_id")" bash -ec '
    git config --global --add safe.directory /bb02
    if [[ -f py/requirements-docker.txt ]]; then
      ./.ci/check-hashes
    fi
    exec bash -c "$1"
  ' bash "$2"

echo "Binaries created at:"
for binary in "$PWD"/build/bin/firmware*.bin "$PWD"/build-bitbox02*-cmake-*/bin/*.bin; do
  if [[ -f "$binary" ]]; then
    echo "$binary"
  fi
done
