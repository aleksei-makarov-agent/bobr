let Module = import "../lib/module.ncl" in
let networking = import "networking.ncl" in
(networking & {
  Schema.timesyncd
    | [| 'Disabled, 'Enabled {
      servers | Array String | doc "NTP servers used by systemd-timesyncd." | default = ["pool.ntp.org"],
    } |]
    | doc "Enable systemd-timesyncd. Defaults to the networking setting.",

  config.timesyncd | default = if config.networking == 'Disabled then 'Disabled else 'Enabled {},
  config.system = {
    enabled_units_contributions.timesyncd = if config.timesyncd == 'Disabled then [] else ["systemd-timesyncd.service"],
    files_contributions = config.timesyncd |> match {
      'Disabled => {},
      'Enabled clock => {
        "/etc/systemd/timesyncd.conf.d/10-servers.conf" =
          "[Time]\nNTP=%{std.string.join " " clock.servers}\n",
      },
    },
  },
}) | Module
