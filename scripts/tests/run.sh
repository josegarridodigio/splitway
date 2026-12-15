#!/bin/sh
# Every test of the scripts.
set -eu
cd "$(dirname "$0")"
./install.sh
./release.sh
./problems.sh
