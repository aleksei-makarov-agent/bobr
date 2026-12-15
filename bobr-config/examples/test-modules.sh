#!/usr/bin/env bash
# Check each module in isolation. In the merged configuration, another
# module can supply a missing dependency and hide a forgotten import.
set -euo pipefail

cd -- "$(dirname -- "$0")"

for module in modules/*.ncl; do
    [[ $module == modules/port-type.ncl ]] && continue
    echo "Checking $module"
    if [[ $module == modules/outputs.ncl ]]; then
        nickel eval --field config "$module" -- \
            'config.meta.work_dir="/tmp"' 'config.meta.entry_path="/tmp/config.ncl"' >/dev/null
    else
        nickel eval --field config "$module" >/dev/null
    fi
done
