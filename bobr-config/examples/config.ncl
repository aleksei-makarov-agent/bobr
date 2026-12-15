let Module = import "lib/module.ncl" in
let modules = [
  import "modules/outputs.ncl",
  import "modules/qemu.ncl",
  import "modules/openssh.ncl",
  import "modules/weston.ncl",
  import "modules/timesyncd.ncl",
  import "modules/diagnostics.ncl",
]
in
let merged = std.array.fold_left (fun acc module => acc & module) {} modules in

{
  evaluate = fun definitions =>
    let result | Module = merged & { config = definitions } in
    result.config,
}
