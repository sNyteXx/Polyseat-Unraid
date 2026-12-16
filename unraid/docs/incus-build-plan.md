# 🚧 WIP — DO NOT USE — Incus build and verification

## Scope of the current workflow

`.github/workflows/incus-feasibility.yml` runs only on a disposable Ubuntu
GitHub Actions runner. `unraid/scripts/build-incus-artifact.sh` actively
refuses to run outside a GitHub-hosted Linux runner or on an Unraid host.

The workflow uses the signed Incus **v7.7.0** tag's immutable target commit
and release-tagged C dependencies (pins of 2026-12-16; until then v7.5.1 and cowsql
v1.15.9, which aborts with SQLite 3.55). 7.7.0 is the latest feature release, not an
LTS branch. The toolchain is Go 1.26.12. `unraid/build-pins.env` is authoritative:

| Source | Revision |
|---|---|
| `lxc/incus` (`v7.7.0`) | `93a694552f246e9d950d97a77a918206ba411db3` |
| `cowsql/raft` (`v0.22.1`) | `9edb176a7924ce2b943cb56552366dc4b5a1a6b7` |
| `cowsql/cowsql` (`v1.15.10`) | `f2230bba5ec11427bab2127aeb016ab548fac982` |

The workflow builds the C libraries in a temporary prefix and then compiles
Incus with the matching headers and libraries. It records the three exact
source revisions, Go/toolchain information, Go module inventory, dynamic
dependency listing plus ELF dynamic/ABI version requirements **for all four
built Incus binaries**, a limited CycloneDX **build-source** SBOM and SHA-256
checksums. The runner checks that the inventory is parseable JSON.

After building, CI executes `incus --version` and `incusd --version` against
the temporary binaries. The **disposable Ubuntu-only CPU smoke**
successfully starts a real `incusd` with an isolated Unix socket and a
disk-only profile, imports a locally generated BusyBox rootfs, performs
start/execute/stop/restart/delete on one container, and cleans up its daemon. The
[full CPU-only lifecycle](https://github.com/sNyteXx/Polyseat-Unraid/actions/runs/41097086718)
passed. **Neither a successful Ubuntu daemon
nor a container boot certifies Unraid kernel/runtime support.**

For the former 7.5.1 pin, the [isolated build + no-GPU binary smoke](https://github.com/sNyteXx/Polyseat-Unraid/actions/runs/41091221184)
passed compilation, version-only execution, limited source SBOM, dynamic
dependency inspection, checksums and artifact upload. The later real CPU
container smoke passed independently. **Nothing authorizes Unraid execution.**

**Limitations:** Ubuntu package dependencies and GitHub's runner image are
not pinned, so this is source-pinned but not bit-for-bit reproducible. The output
does **not** include all required runtime libraries, a tested Unraid loader
path, complete target-runtime SBOM, signature, vulnerability review, or
provenance attestation. **Newer upstream sources do not by themselves make a
redistributable package safe.**
Checksums establish integrity of the CI output, not its trustworthiness.

## Remaining gates before any runtime use

1. Keep the selected source revision pinned; separately review vulnerability advisories,
   support window, and lock system packages/toolchain and all runtime inputs.
2. Produce a complete, relocatable runtime with SBOM, signed provenance,
   dependency inventory and verified checksums.
3. Scan and inspect all archive entries (symlinks, paths, ownership and modes)
   before any extraction.
4. Verify in a disposable compatible Linux VM, then on an isolated
   Unraid-compatible test host; never on a production host first.
5. Test non-systemd supervision, root socket permissions, idmaps, storage,
   device cgroups, GPU/NVENC, network isolation, boot, and rollback.
6. Require a separate explicit approval before deploying any runtime to Unraid.

Incus runs with host-level privileges. Never expose its management socket to
the LAN by default, mount the Docker socket, or run an unreviewed installer.
