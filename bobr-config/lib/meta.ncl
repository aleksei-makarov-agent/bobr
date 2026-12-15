let Module = import "module.ncl" in
let AbsolutePath =
  std.contract.from_validator (fun path =>
    if std.is_string path && std.string.is_match "^/" path then
      'Ok
    else
      'Error { message = "expected an absolute path" }
  )
in
let Output = {
  path | AbsolutePath,
  format | [| 'Text, 'Json, 'Toml |],
  content | Dyn,
  executable | Bool | optional,
}
in
{
  Schema.meta.work_dir | AbsolutePath | doc "Absolute working directory for this configuration.",
  Schema.meta.entry_path | AbsolutePath | doc "Absolute entry file path available to project rules.",
  Schema.meta.outputs | { _ : Output } | not_exported | default = {},
  config = {},
} | Module
