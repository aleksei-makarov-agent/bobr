let Module = import "../lib/module.ncl" in
let system = import "system.ncl" in
(system & {
  Schema.qemu = {
    vcpus | std.number.Nat | doc "Number of virtual CPUs allocated to the QEMU guest." | default = 2,
    memory_mib | std.number.Nat | doc "Memory allocated to the QEMU guest, in MiB." | default = 1024,
  },

  config.system.kernel_args_contributions.qemu = {
    order = 100,
    values = [
      "root=/dev/vda",
      "ro",
      "rootfstype=erofs",
      "systemd.volatile=overlay",
      "console=ttyS0",
      "net.ifnames=0",
    ],
  },
}) | Module
