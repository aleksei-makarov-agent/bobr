let Module = import "../lib/module.ncl" in
let system = import "system.ncl" in
let qemu = import "qemu.ncl" in
(
  system
  & qemu
  & {
    Schema.diagnostics = {
      include_tools | Bool | doc "Include troubleshooting tools in the guest." | default = false,
      journal_storage
        | [| 'auto, 'volatile, 'persistent |]
        | doc "Journal storage. auto uses disk if present, volatile uses RAM, persistent uses disk."
        | default
        = 'auto,
      verbose_boot | Bool | doc "Show systemd service status and enable debug logging during boot." | default = false,
    },

    config.system = {
      packages_contributions.diagnostics =
        if config.diagnostics.include_tools then ["iproute2", "procps_ng", "vim"] else [],
      files_contributions."etc/systemd/journald.conf.d/60-storage.conf" = "[Journal]\nStorage=%{std.to_string config.diagnostics.journal_storage}\n",
      kernel_args_contributions.diagnostics = {
        order = 200,
        values =
          if config.diagnostics.verbose_boot then
            ["systemd.log_level=debug", "systemd.show_status=1"]
          else
            [],
      },
    },
  }
) | Module
