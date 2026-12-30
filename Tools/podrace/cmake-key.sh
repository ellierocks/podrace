#!/usr/bin/env bash
# Prints a cache key for what CMake finds out about the machine when it configures the emulator:
#
#   Tools/podrace/cmake-key.sh NAME
#
# Those hundreds of small test compiles take 25 to 120 seconds, and give the same answers until the runner's
# image, its packages, the submodules or any CMake file changes. A build that starts with the CMakeCache.txt
# and CMakeFiles/VERSION folder of one with the same key still configures, but tests nothing again.
set -euo pipefail
sources=$(
  # Submodules are "commit" entries: their CMake files change only with them.
  git ls-tree -r HEAD | grep -E '^160000 |(^|/|\s)(CMakeLists\.txt|CMakePresets\.json|[^/]*\.cmake(\.in)?)$'
  # The switches.
  git ls-tree HEAD .github/workflows/podrace-checks.yml .github/workflows/podrace-release.yml \
    Tools/podrace-package-linux.sh
)
packages=$(dpkg-query -W 2>/dev/null || true)
hash=$(printf '%s\n%s\n' "$sources" "$packages" | sha256sum | cut -c1-16)
echo "podrace-cmake-$1-${ImageVersion:-local}-$hash"
