# bobr-config

A terminal configuration editor and file generator for Nickel projects.

Run `bobr-config --init-lib` in your project directory to create
`lib/entry.ncl`, `lib/module.ncl`, `lib/meta.ncl`, and `lib/README.txt`.
The command fills in missing files and reports any mismatches before writing.

Run `bobr-config [--work-dir DIR] project.ncl` to edit a configuration.
The tree shows full option paths and current values. Select an option to
see its documentation above the editor. Records and nonempty arrays start
collapsed. **Right** replaces a container row with its children. **Left**
returns to the nearest container row and its actions.
**Save and generate** writes the project's output files. If you changed
any values, it also saves them as a Nickel record in the values file
`project.values.ncl` next to the entry file `project.ncl`. Saving rewrites
the record with Nickel's formatter. **Reset** removes an explicit value
except for the two required launch paths.

Run `bobr-config --generate [--work-dir DIR] project.ncl` to generate using
saved values and defaults. The source checkout also supplies
`./bobr-config.sh [--work-dir DIR] project.ncl` for standalone Nickel.

The positional argument selects the entry file. Relative paths on the
command line resolve from the launch directory. When opening a project,
the configurator creates the values file if needed. It fills in a missing
`meta.entry_path` with the absolute path of the entry file and a missing
`meta.work_dir` with the absolute path of the directory specified by
`--work-dir` or, by default, the launch directory.

Run the included example from the `bobr-config/` directory.
Delete the generated `examples/etc/` directory before each generation to
clear files from disabled modules.

```sh
bobr-config --work-dir examples examples/config.ncl
bobr-config --generate --work-dir examples examples/config.ncl
```

Both commands write `examples/config.json` and the default guest files
under `examples/etc/`.
Select `Enabled` for `openssh`, then expand it to edit its ports and firewall
setting.
Add an item to `system.files` with an absolute guest path such as
`/etc/custom.conf` to write `examples/etc/custom.conf`.
Choose `diagnostics.journal_storage` to configure how journald stores logs.
In `config.json`, enabled optional records appear as objects and disabled
ones as `null`.

## Nickel interface

The entry file evaluates to a function. Both `bobr-config` and `bobr-config.sh`
apply the [`Entry` contract](lib/entry.ncl) automatically. Projects can
implement this interface without importing the module library.

```text
Entry = Definitions -> Config

Config.meta.outputs = { _ : Output }
Output = { path, format: Format, content, executable? }
Format = [| 'Text, 'Json, 'Toml |]
```

- The configurator passes the user values as `Definitions`. Both `Definitions` and
  the returned `Config` must include absolute paths in `meta.work_dir` and
  `meta.entry_path`. Both records can contain project-specific fields.
- The editor reads fields and `| doc "…"` descriptions from the returned configuration.
  It skips fields and branches marked `| not_exported` or with a merge
  priority above zero, including `| force`. User values have priority zero.
  Use `| default` for values that users can override.
- The editor shows the saved value or the value from the configuration. It accepts
  plain text for strings, number literals for numbers, and checkboxes for
  booleans. Editable dictionaries cause an error.
- Closed enumerations open a list of choices in declaration order. A variant
  such as `'Fixed { rows = 5 }` has an argument. Edit scalar arguments next to
  the list using **Tab**, and expand record, array, and nested enumeration
  arguments from the tree.
- Arrays have numbered children. **Add** appends an item, and **Add after**
  and **Remove** act on the selected item. When adding an enumeration item,
  choose its variant before it is inserted. The values file stores the entire
  array. **Reset** on the outer array removes its override.
- New array items and newly selected arguments start with `""`, `0`, `false`,
  `[]`, or `{}` according to their contract. Nickel fills record defaults.
  A custom argument contract can supply an initial value by replacing `null`.
  See [`examples/modules/system.ncl`](examples/modules/system.ncl) for examples.
- The values file stores enumerations in Nickel syntax. The first edit to an
  inherited argument preserves its current editable fields. Choosing another
  variant replaces the argument. **Reset** removes the entire enumeration
  override so the project supplies the value again.
- `Config.meta.outputs` holds the named file descriptors to generate.
  The `Meta` contract hides this field from the editor and defaults it to
  `{}`, so projects that generate no files can omit it.
  The project supplies an absolute `path` for each file. The generator creates
  missing parent directories and evaluates `content` at generation time. Format `'Text`
  writes a string verbatim. Formats `'Json` and `'Toml` serialize the value,
  so project rules must convert enumeration variants with arguments to
  serializable data first.
  `executable` is a boolean that defaults to `false`. Set it to `true` to
  grant execute permission to the file owner.
  A symbolic link at the output path is followed if its target exists and
  replaced if its target is missing.

## Module library

[`lib/module.ncl`](lib/module.ncl) supplies the general `Module` contract.
[`lib/meta.ncl`](lib/meta.ncl) uses the `Meta` schema from
[`lib/entry.ncl`](lib/entry.ncl).
Each module imports its dependencies, merges them with its own declarations
using Nickel's `&`, and applies the `Module` contract.
[`examples/config.ncl`](examples/config.ncl) lists only the root modules
and merges them with the user values. For example, `timesyncd` brings in
`networking`, which in turn brings in `system` and `firewall`.
Modules read each other's settings through the merged `config`.
Modules contribute files under `config.meta.outputs.<name>`. The name
identifies the contribution, and its `path` sets the destination.

Run `./examples/test-modules.sh` to check each module independently with
standalone Nickel. To check a single module, use `nickel eval`.
Modules that include `meta` need the two launch paths.

```sh
nickel eval --field config examples/modules/firewall.ncl
nickel eval --field config <<'NCL'
(import "examples/modules/openssh.ncl") & {
  config.meta = { work_dir = "/tmp", entry_path = "/tmp/config.ncl" },
}
NCL
```

For each collection `x`, the editable field `x` holds the explicit values.
The hidden `x_contributions` record combines them with module contributions.
List contributions are keyed by contributor. Kernel argument contributions
carry an explicit `order`. The `outputs_contributions` record maps
absolute guest paths to file contents. The `outputs` module prefixes each
path with `meta.work_dir` when creating `meta.outputs`.
