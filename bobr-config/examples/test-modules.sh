#!/usr/bin/env bash
# Check each module in isolation. In the merged configuration, another
# module can supply a missing dependency and hide a forgotten import.
set -euo pipefail

cd -- "$(dirname -- "$0")"

for module in modules/*.ncl; do
    [[ $module == modules/port-type.ncl ]] && continue
    echo "Checking $module"
    nickel eval --field config >/dev/null <<NCL
let module = import "$module" in
if std.record.has_field "meta" module.Schema then
  module & { config.meta = { work_dir = "/tmp", entry_path = "/tmp/config.ncl" } }
else
  module
NCL
done
