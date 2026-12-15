let plan = fun config =>
  let meta = config.meta in
  # Force both launch paths even when no output uses them.
  std.seq meta.work_dir (std.seq meta.entry_path meta.outputs)
  |> std.record.values
  |> std.array.map (fun output => {
    path = output.path,
    executable = std.record.get_or "executable" false output,
    content =
      output.format
      |> match {
        'Text => output.content | String,
        'Json => std.serialize 'Json output.content ++ "\n",
        'Toml => std.serialize 'Toml output.content,
      },
  })
in
{ include plan }
