let Module = import "module.ncl" in
let { Meta, .. } = import "entry.ncl" in
{
  Schema.meta = Meta,
  config = {},
} | Module
