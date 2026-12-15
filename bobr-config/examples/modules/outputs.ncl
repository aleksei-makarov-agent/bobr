let Module = import "../lib/module.ncl" in
let meta = import "../lib/meta.ncl" in
let rec to_json = fun value =>
  if std.is_record value then
    std.record.map (fun _ field => to_json field) value
  else if std.is_array value then
    std.array.map to_json value
  else
    value
    |> match {
      'Disabled => null,
      'Enabled settings => to_json settings,
      'Hidden => null,
      'Text text => text,
      'SystemDefault => null,
      'Override value => value,
      other => other,
    }
in

(meta & {
  Schema.outputs_contributions
    | { _ : String }
    | std.record.FieldsMatch "^/"
    | not_exported
    | default = {},

  config.meta.outputs =
    let work_dir = std.string.replace_regex "/+$" "" config.meta.work_dir in
    {
      machine = {
        path = "%{work_dir}/config.json",
        format = 'Json,
        content =
          let public_meta = std.record.remove "outputs" config.meta in
          to_json (std.record.remove "meta" config & { meta = public_meta }),
      },
    }
    & (
      config.outputs_contributions
      |> std.record.map (fun guest_path text => {
        path = "%{work_dir}%{guest_path}",
        format = 'Text,
        content = text,
      })
    ),
}) | Module
