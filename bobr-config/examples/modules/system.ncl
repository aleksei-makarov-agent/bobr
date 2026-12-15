let Module = import "../lib/module.ncl" in
let WithDefault = fun T initial =>
  std.contract.custom (fun label value =>
    std.contract.check T label (if value == null then initial else value)
  )
in
let Swappiness =
  std.contract.all_of [
    std.number.Nat,
    std.contract.from_predicate (fun value => value <= 200),
  ]
in
{
  Schema.system = {
    hostname | String | doc "Hostname of the guest system." | default = "bobr",
    locale | String | doc "Default locale of the guest system." | default = "C.UTF-8",
    login_banner
      | [| 'Hidden, 'Text (WithDefault String "Welcome to Bobr.") |]
      | doc "Message displayed before the guest console login prompt."
      | default
      = 'Hidden,
    swappiness
      | [| 'SystemDefault, 'Override (WithDefault Swappiness 30) |]
      | doc "Override Linux vm.swappiness with an integer from 0 to 200."
      | default
      = 'SystemDefault,
    kernel_args | Array String | doc "Additional kernel arguments to pass to the guest." | default = [],
    kernel_args_contributions
      | { _ : { order | Number, values | Array String } }
      | not_exported
      | default = {},
    packages | Array String | doc "Guest packages to install in addition to those supplied by modules." | default = [],
    packages_contributions | { _ : Array String } | not_exported | default = {},
    enabled_units | Array String | doc "Systemd units to enable in addition to those enabled by modules." | default = [],
    enabled_units_contributions | { _ : Array String } | not_exported | default = {},
    files
      | Array {
        path
          | std.string.Matches "^(/[^/]+)+$"
          | std.contract.from_predicate (fun path => !std.string.is_match "/[.][.]?(/|$)" path)
          | doc "Absolute file path in the guest system."
          | default = "/etc/custom.conf",
        content | String | doc "Text to write to the file." | default = "",
      }
      | doc "Additional guest files."
      | default
      = [],
    files_contributions | { _ : String } | std.record.FieldsMatch "^/" | not_exported | default = {},
  },

  config.system = {
    kernel_args_contributions.profile = { order = 300, values = config.system.kernel_args },
    packages_contributions.base = ["bash", "coreutils", "iproute2", "systemd", "tzdata"],
    packages_contributions.profile = config.system.packages,
    enabled_units_contributions.profile = config.system.enabled_units,
    files_contributions =
      {
        "/etc/hostname" = "%{config.system.hostname}\n",
        "/etc/locale.conf" = "LANG=%{config.system.locale}\n",
      }
      & (
        config.system.files
        |> std.array.map (fun { path, content } => { field = path, value = content })
        |> std.record.from_array
      )
      & (
        config.system.login_banner
        |> match {
          'Hidden => {},
          'Text text => { "/etc/issue" = "%{text}\n" },
        }
      )
      & (
        config.system.swappiness
        |> match {
          'SystemDefault => {},
          'Override value => { "/etc/sysctl.d/90-swappiness.conf" = "vm.swappiness = %{std.to_string value}\n" },
        }
      ),
  },
} | Module
