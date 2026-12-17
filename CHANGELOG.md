# Changelog

## [Unreleased]

### Added

- The `entrypoint` manifest field can hold fixed arguments after the program,
  such as `entrypoint: cowsay -f tux`. They go before the arguments the user
  types, under both Docker and Apptainer. Quotes work as in a shell.

### Changed

- `bulker exec -p` quotes the command it prints, so it can be pasted into a
  shell. Before, a broken command could look correct when printed.
- A blank `entrypoint` is now an error under both Docker and Apptainer.
- An unclosed quote in `docker_args` or `apptainer_args` is now an error.

### Fixed

- Quoted values in `docker_args` stay together. `--label "note=my label"` used
  to be split into two arguments. Empty quoted values are kept too, also in
  `apptainer_args`.
- A short flag in `docker_args` with its value attached, such as `-uroot` or
  `-v/tmp:/data`, no longer loses the letter `t`.
- `bulker mock record` uses `entrypoint`. It used to run the command name
  instead.
- `bulker mock record` works with Apptainer. It used to stop with a template
  error.
- A crate that fails to load no longer leaves an empty `bulker_*` folder in the
  temp directory.

## [0.0.18] - 2026-12-16

### Fixed

- Arguments are passed to the tool exactly as typed. Previously, any argument
  that matched an existing file or folder was replaced with its full path, so
  `jq .` and `find .` failed, and `grep chr1 f.txt` silently found nothing when
  a folder named `chr1` existed.
- The current directory is always mounted. Outside `$HOME`, tools used to see
  an empty folder unless a path in it was given as an argument.
- `host_commands` are available in strict mode again (`activate -s`,
  `exec -s`). They went missing in 0.0.15.

### Changed

- Output that includes paths, such as logs, checksum files, and BAM `@PG`
  lines, now shows paths as typed instead of full paths.
- For a symlinked input, the tool sees the link's own path. An index that
  exists only beside the real file is no longer found, the same as when the
  tool runs natively.
- Paths in `--flag=value`, `key=value`, and comma-separated arguments are now
  auto-mounted too.
- System folders such as `/etc`, `/usr/bin`, `/opt`, and `/var` are no longer
  auto-mounted over the container's own. Folders inside `/opt` and `/var` still
  are. To mount one anyway, list it under `volumes`.
- Commands with `no_default_volumes` now see the current directory.

## [0.0.17] - 2026-10-23

### Added

- `bulker crate digest <crate> --json`: one JSON object with `crate`,
  `crate_manifest_digest`, `crate_image_digest`, per-command `commands`
  (`command`, `image`, `pair_digest`, `oci_digest`), and `imports`.

### Changed

- `crate digest --resolve` always re-resolves and reports only the fresh
  crate-image-digest (none if any image failed), never a cached one.
- Re-caching a changed manifest drops its old cached crate-image-digest.

### Fixed

- Image digest resolution now handles the anonymous bearer-token login
  Docker Hub and quay.io require, registry ports with no tag
  (`localhost:5000/foo`), and `image@sha256:...` references (no network call).

## [0.0.16] - 2026-07-10

### Fixed

- Multi-crate activation (`bulker activate crateA,crateB`) now resolves
  commands from every activated crate. Previously `BULKERCRATE` recorded only
  the first crate, so shims for later crates' unique commands were on `PATH`
  but failed at exec with "command not found in crate". `activate` and `exec`
  now export all activated crates comma-joined, and the shim resolver searches
  every activated crate plus its imports.

## [0.0.15] - 2026-04-24

### Added

- `entrypoint` manifest field on `PackageCommand`. When set, bulker emits
  `--entrypoint=<value>` under Docker and uses `<value>` as the exec command
  under Apptainer. Unifies the command-resolution path across engines.

### Fixed

- Deprecation warnings emitted from the shimlink-dispatch path now actually
  reach stderr. `env_logger` is initialized in the shim branch of `main`;
  previously `log::warn!` calls fired into a null logger when bulker was
  invoked via a shim symlink (i.e. the normal execution path).

### Deprecated

- `docker_command`, `apptainer_command`, `singularity_command` — use
  `entrypoint` instead. A deprecation warning is logged on every use; these
  fields will be removed in the next minor bump.
- `--entrypoint` as a flag inside `docker_args` — use the `entrypoint`
  manifest field instead. A warning is logged when `--entrypoint` is seen
  inside `docker_args`.
