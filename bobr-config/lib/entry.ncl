let AbsolutePath =
  std.contract.from_validator (fun path =>
    if std.is_string path && std.string.is_match "^/" path then
      'Ok
    else
      'Error { message = "expected an absolute path" }
  )
in
let Paths = {
  work_dir | AbsolutePath | doc "Absolute working directory for this configuration.",
  entry_path | AbsolutePath | doc "Absolute entry file path available to project rules.",
  ..
}
in
let Output = {
  path | AbsolutePath,
  format | [| 'Text, 'Json, 'Toml |],
  content | Dyn,
  executable | Bool | optional,
}
in
let Meta =
  Paths
  & {
    outputs | { _ : Output } | not_exported | default = {},
    ..
  }
in
let Definitions = { meta | Paths, .. } in
let Config = { meta | Meta, .. } in
{
  Entry = { evaluate | Definitions -> Config, .. },
  include Meta,
}
