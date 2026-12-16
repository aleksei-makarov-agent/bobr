# Getting Started

Recipes and build configurations are written in [Nickel](https://nickel-lang.org/).
Basic familiarity with the language will help you follow the examples below.

## Download the recipes

Create a directory for the Bobr store and use it as your working directory.

```sh
mkdir ~/bobr-store
cd ~/bobr-store
```

Download the
[bobr-recipes](https://github.com/aleksey-makarov/bobr-recipes) release matching
your installed version of Bobr.

```sh
BOBR_VERSION="$(bobr --version | awk '{print $2}')"
curl -fLO "https://github.com/aleksey-makarov/bobr-recipes/archive/refs/tags/v${BOBR_VERSION}.tar.gz"
tar -xf "v${BOBR_VERSION}.tar.gz"
mv "bobr-recipes-${BOBR_VERSION}" bobr-recipes
```

## Configure a request

The store must contain the recipe collection under the name `bobr-recipes`,
either as a directory or a symbolic link.

Create `bobr.ncl` in the store. This is the configuration entry point.
It imports the configuration supplied by `bobr-recipes`.

```nickel
(import "bobr-recipes/config.ncl") {}
```

Create `bobr.values.ncl` alongside it. This file contains user-defined
values that override the configuration defaults.

```nickel
{
  build.goals = ["gzip_src"],
}
```

`build.goals` is an ordered array of package-set attributes. The default
goals build a GNOME QEMU image, initrd, and kernel. For a quick first run,
`gzip_src` fetches a single source archive.

Use [`bobr-config`](./BOBR_CONFIG.md) to generate `request.json`, then run Bobr.

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
```

Bobr puts the latest run's logs under `logs/latest`. You can reuse the
same request for subsequent runs.

For the examples below, edit `bobr.values.ncl` and regenerate the request
after each change. Alternatively, use the interactive configuration editor.

```sh
bobr-config ./bobr.ncl
```

Press **F2** to save and generate, and **F10** to exit.

## Build and boot a QEMU system

Select the console image.

```nickel
{
  build.goals = ["qemu_image", "initrd", "linux_bzimage"],
  qemu = 'plain,
}
```

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
./run-qemu.sh
```

The boot artifacts are available through the `qemu-image`, `initrd`, and
`linux-bzimage` links in `object-refs/`. The QEMU runner needs an x86-64 Linux
host with access to `/dev/kvm` and `qemu-system-x86_64` and `mkfs.ext4` on
`PATH`.

The terminal becomes the guest's root console, with automatic login. Shut
down with `poweroff` or press **Ctrl-A, X** to exit QEMU. The script creates
`bobr-home.img` in the store on first launch, a persistent 1 GiB ext4 disk
for `/home`. Changes elsewhere are discarded on reboot.

## Build and boot a graphical system

GNOME is the default for both the build and the runner. To select it
explicitly, use these values.

```nickel
{
  build.goals = ["qemu_gnome_image", "initrd", "linux_bzimage"],
  qemu = 'gnome,
}
```

For a minimal Wayland session with Weston, use `qemu_weston_image` in the goals
and set `qemu` to `'weston`.

Generate, build, and run `./run-qemu.sh` as before. The session opens in
a window. Host QEMU needs SDL/OpenGL and virtio GPU with Venus, and the host
needs a working Vulkan driver.
See the [QEMU graphics requirements](https://www.qemu.org/docs/master/system/devices/virtio/virtio-gpu.html).

All three runners share `bobr-home.img`. Shut down one guest before
starting the other.

## Boot QEMU from a host bundle

You can also run programs built by Bobr on your host using a host bundle, which
packages a program with its runtime dependencies. Host bundles are still a proof
of concept, but `host_bundle_qemu` includes QEMU and the boot images, so no host
QEMU installation is needed. Access to `/dev/kvm` is still required.

Set `build.goals` to `["host_bundle_qemu"]`, then build and run from the store:

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
object-refs/host-bundle-qemu/bin/bobr-run-qemu
```

The runner creates a persistent `home.img` in the current directory. Use `--help`
for options.

`host_bundle_qemu_gnome` is also available, but it is a large download and requires
a working Vulkan driver on the host.

## Build a specific target

List the base targets.

```sh
bobr-recipes/bin/bobr-list-pkgs.sh
```

Set `build.goals` to `["gzip"]`, then generate the request and build:

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
```

Inspect its filesystem-tree manifest:

```sh
cat object-refs/gzip-1.14
```

The list shows the attribute used by `build.goals` and the recipe name used in
`object-refs/`.

The manifest lists paths, file metadata, and content hashes. Regular file contents
are stored separately in `fs-files/`, shared between trees with
identical files. The manifest itself does not contain those bytes.

For details, see [Filesystem trees](./FS_TREE.md).

## Reuse results from another local store

You can reuse the `gzip` result from `~/bobr-store` in another store
without rebuilding it or downloading it from a remote repository.

Create a new store next to the first one.

```sh
mkdir ~/bobr-store-2
cd ~/bobr-store-2
```

Link to the recipes and copy the configuration entry point from the first
store.

```sh
ln -s ../bobr-store/bobr-recipes
cp ../bobr-store/bobr.ncl .
```

Create `bobr.values.ncl` in the new store.

```nickel
{
  build.goals = ["gzip"],
  build.providers = [
    'Local { store = "../bobr-store" },
  ],
}
```

The `store` path can be absolute or relative to the new store.
This configuration uses the first store as its only source of prebuilt
objects.

Generate the request and run Bobr.

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
```

Bobr imports the existing build result from `~/bobr-store`.

By default, Bobr uses hard links to share files between stores. This
requires both stores to reside on the same filesystem. To copy files
instead, replace the `build.providers` field in the new store's
`bobr.values.ncl` and regenerate the request before running Bobr.

```nickel
build.providers = [
  'Local { store = "../bobr-store", transfer = "copy" },
],
```

Before continuing, remove the entire `build.providers` field from
`~/bobr-store-2/bobr.values.ncl`. This restores the default configuration,
which uses the `public` repository for prebuilt objects. Setting
`build.providers = []` would disable all providers.

Regenerate the request to apply the change.

```sh
bobr-config --generate ./bobr.ncl
```

## Add a recipe with an overlay

An overlay adds or changes recipes without editing `bobr-recipes`, following the
same model as Nix overlays. The package set is defined as a fixed point: recipes
refer to the final set, including all overlay changes. Each overlay receives
`final`, that final set, and `prev`, the set before this overlay, and returns the
fields to add or replace.

Create `overlay.ncl` beside `bobr.ncl`:

```nickel
fun final => fun prev => {
  greeting = {
    name = "greeting",
    tag = "Tree",
    config.tree.entries = [
      {
        type = "file",
        path = "etc/greeting.txt",
        text = "Hello from my overlay!\n",
        executable = false,
      },
    ],
    inputs = {},
  },
}
```

`tag` selects the builder; [`Tree` in Request](./REQUEST.md#tree) describes how
this builder creates files and directories from inline data.
The nested path makes the result a directory containing `etc/greeting.txt`.

In `bobr.ncl`, pass the overlay to `config.ncl`:

```nickel
(import "bobr-recipes/config.ncl") {
  overlays = [import "./overlay.ncl"],
}
```

In `bobr.values.ncl`, set `build.goals` to `["greeting"]`. Build the new
target and read the resulting file.

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
cat object-refs/greeting/etc/greeting.txt
```

Change `text` in `overlay.ncl`. Bobr reads the recipe from `request.json`,
so run `bobr-config --generate ./bobr.ncl` again to include your change.
Then run `bobr ./request.json` to rebuild the file.

## Import a file into an fs-tree

Add another recipe inside the record returned by `overlay.ncl`, alongside
`greeting`:

```nickel
greeting = {
  # Keep the greeting recipe from the previous example.
},
greeting_tree = {
  name = "greeting-tree",
  tag = "FsTreeImport",
  config.install.rules = [
    {
      path = "**",
      attrs = {
        uid = 0,
        gid = 0,
        directory_mode = 0o755,
        regular_file_mode = 0o644,
        executable_file_mode = 0o755,
      },
    },
  ],
  inputs = { input = final.greeting },
},
```

[`FsTreeImport`](./REQUEST.md#fstreeimport) imports the directory into an fs-tree,
assigning root ownership and file mode `0644`. `final.greeting` refers to the
recipe from the final overlaid set.

In `bobr.values.ncl`, set `build.goals` to `["greeting_tree"]`. Regenerate
the request, build the target, and inspect the manifest.

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
cat object-refs/greeting-tree
```

The manifest records the `etc/greeting.txt` path, ownership, mode, and fs-file hash.
The file contents are stored separately in `fs-files/`.

The files in `fs-files/` already carry their required ownership and permissions.
Bobr can assemble a usable filesystem by hardlinking them into the layout
described by an fs-tree manifest.

## Compile a local program

Create `hello-src/` beside `bobr.ncl`, containing these two files.

`hello.c`:

```c
#include <stdio.h>

int main(void)
{
    puts("Hello from Bobr!");
    return 0;
}
```

`Makefile`:

```make
.RECIPEPREFIX := >

hello: hello.c
>$(CC) $(CFLAGS) -o $@ $<

install: hello
>mkdir -p /usr/bin
>install -m 0755 hello /usr/bin/hello

.PHONY: install
```

Record the source directory’s absolute path and content hash:

```sh
realpath hello-src > hello-source.path
bobr-fsobj-hash hello-src > hello-source.fsobj-hash
```

Create `hello.ncl` beside `bobr.ncl`:

```nickel
let hello_source = {
  name = "hello-source",
  tag = "Source",
  object_hash =
    std.string.trim (import "./hello-source.fsobj-hash" as 'Text),
  origin = {
    tag = "Path",
    path = std.string.trim (import "./hello-source.path" as 'Text),
  },
}
in
fun pkgs => {
  name = "hello",
  tag = "Makefile",
  deps = {
    build = [],
    runtime = [pkgs.c_runtime],
  },
  config = {},
  inputs.source = hello_source,
}
```

In `overlay.ncl`, insert the following line immediately after
`fun final => fun prev => {`. Keep the existing recipes.

```nickel
  hello = (import "./hello.ncl") final,
```

In `bobr.values.ncl`, set `build.goals` to `["hello"]`.

Regenerate the request, build `hello`, inspect the stored sources, and
read the resulting fs-tree manifest.

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
ls object-refs/hello-source/
cat object-refs/hello
```

`hello-source` points to the source directory stored by Bobr; `hello` points to
the resulting fs-tree manifest.

The first compilation requires a substantial download of the build environment.
The recipe runs `make` and `make install`, producing an fs-tree containing
`/usr/bin/hello`.

After changing either source file, update the source hash before rebuilding:

```sh
bobr-fsobj-hash hello-src > hello-source.fsobj-hash
```

## Add a library dependency

A recipe’s result contains only the files installed by that recipe. Bobr does
not inspect compiled programs to infer their dependencies. `deps.build` adds
tools, headers, and libraries to the build environment; `deps.runtime` declares
what must accompany the result when it is included in a root filesystem.

Make `hello` use zlib by replacing `hello.c` with:

```c
#include <stdio.h>
#include <zlib.h>

int main(void)
{
    printf("Hello from Bobr with zlib %s!\n", zlibVersion());
    return 0;
}
```

Add `-lz` to the link command in `Makefile`:

```make
>$(CC) $(CFLAGS) -o $@ $< -lz
```

Then change `deps` in `hello.ncl`:

```nickel
deps = {
  build = [pkgs.zlib],
  runtime = [pkgs.c_runtime, pkgs.zlib],
},
```

`pkgs.zlib` in `build` provides `zlib.h` and the library used by the linker.
The entries in `runtime` cause the C runtime and zlib to accompany `hello` when
the next section adds it to the QEMU root filesystem.

Update the source hash and rebuild:

```sh
bobr-fsobj-hash hello-src > hello-source.fsobj-hash
bobr-config --generate ./bobr.ncl
bobr ./request.json
```

## Add the program to a QEMU system

Add these fields to the record returned by `overlay.ncl`:

```nickel
greeting = {
  # Keep the greeting recipe from the previous example.
},
greeting_tree = {
  # Keep the greeting_tree recipe from the previous example.
},
hello = (import "./hello.ncl") final,
qemu_rootfs = prev.qemu_rootfs & {
  inputs.hello = final.hello,
},
```

This adds `hello` and its runtime dependencies to the image’s root filesystem.

In the store's `bobr.values.ncl`, set both `build.goals` and `qemu` for
the console image.

```nickel
{
  build.goals = ["qemu_image", "initrd", "linux_bzimage"],
  qemu = 'plain,
}
```

Regenerate the request and `run-qemu.sh`, then build and boot the image.

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
./run-qemu.sh
```

Allow several minutes (about six in a test run): changing the rootfs requires
downloading its constituent objects and repacking the EROFS image. In the guest,
run:

```sh
hello
```

It prints `Hello from Bobr with zlib 1.3.1!`; the version is the one selected
by the recipes.

## Rebuild world using repository sources

Set up a new store with its own `bobr.ncl` and `bobr-recipes`. Choose the
`world` goal and enable the public repository for content only:

```nickel
{
  build.goals = ["world"],
  build.providers = ['Remote { name = "public", mappings = false }],
}
```

The repository supplies content whose hash is already known, such as source
archives. Bobr rebuilds packages and fetches missing sources from their
declared origins. The build uses a prebuilt bootstrap environment. To verify
source hashes independently, download the files from upstream and run
`bobr-fsobj-hash --mode=direct`. For non-executable files this gives the same
hash as `sha256sum`.

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
```

Expect several gigabytes of downloads and many hours of compilation. `world`
builds all shipped images and host bundles.

## Build world without secondary stores

For a fresh build using upstream sources and local recipe files, set
`build.goals` to `["world"]` and `build.providers` to `[]`
in a new store.
Run the same generate and build commands. Subsequent runs reuse results in
that store.

## Next steps

- [Concepts](./CONCEPTS.md) — content addressing, objects, keys, and recipes.
- [Request](./REQUEST.md) — the request format and the built-in builders.
- [Recipes in Nickel](./NICKEL.md) — authoring recipes.
- [HostBundle](./HOST_BUNDLE.md) — relocatable host-side application bundles.
- [Store](./STORE.md) — how results are stored, named, and reused.
