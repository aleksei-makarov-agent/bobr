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

See [`examples/config.ncl`][config-example] for a complete example.

## Nickel interface

The entry file evaluates to a function. The configurator applies the
[`Entry` contract][entry-contract] automatically.

```text
Entry = Definitions -> Config

Config.meta.outputs = { _ : Output }
Output = { path, format: Format, content, executable? }
Format = [| 'Text, 'Json, 'Toml |]
```

`Definitions` contains the user values. Both `Definitions` and `Config`
must include absolute paths in `meta.work_dir` and `meta.entry_path`.

The editor supports strings, numbers, booleans, records, arrays and closed
enumerations with or without arguments. Array elements and enumeration
arguments must have constructible initial values. Editable dictionaries
are unsupported.

Use `| doc` for documentation and `| default` for overridable values.
The editor hides fields marked `| not_exported` or with a merge priority
above zero, including `| force`.

`meta.outputs` defaults to `{}`. Each output specifies an absolute `path`,
a `format` and `content` evaluated at generation time. `'Text` writes a string
verbatim. `'Json` and `'Toml` serialize the value. `executable` defaults to
`false`.

The generator creates missing parent directories and does not delete
files whose paths disappear from `meta.outputs`.

## Module library

The optional [`Module` contract][module-contract] checks each module's
`config` against its `Schema`. [`lib/meta.ncl`][meta-module] declares
`Schema.meta`. The entry file merges modules and `{ config = definitions }`
with Nickel's `&` and returns the merged `config`. Modules can read each
other's settings through `config` and contribute files under
`config.meta.outputs.<name>`.

[config-example]: examples/config.ncl
[entry-contract]: lib/entry.ncl
[module-contract]: lib/module.ncl
[meta-module]: lib/meta.ncl
