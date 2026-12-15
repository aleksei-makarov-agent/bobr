let plan = fun config =>
  config.meta.outputs
  |> std.record.values
  |> std.array.map (fun output =>
    let path = output.path | String in
    if std.string.is_match "^/" path then
      {
        include path,
        executable = std.record.get_or "executable" false output | Bool,
        content =
          output.format
          |> match {
            'Text => output.content | String,
            'Json => std.serialize 'Json output.content ++ "\n",
            'Toml => std.serialize 'Toml output.content,
          },
      }
    else
      std.fail_with "Output path must be absolute: %{std.serialize 'Json path}"
  )
in
{ include plan }
