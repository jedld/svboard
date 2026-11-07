# PicoRV32 upstream provenance

- Source: <https://github.com/YosysHQ/picorv32> (upstream states the project
  is no longer actively developed; HEAD is the archiving merge).
- Pinned revision: `ef203c2b0a3fb793280f5114941416c425c5b461`
  (commit date 2026-09-07, "Merge pull request #296 from
  YosysHQ/krys/archiving").
- Files vendored here, byte-for-byte unmodified:
  - `picorv32.v` — sha256 `0836050971b3c6cdd28ac3b1e5719a67fb645161912bef1e472e63995ceb0622`
  - `COPYING` — the upstream ISC-style permission notice (retained as
    required by the license; it also appears in the `picorv32.v` header).
- Upstream `README.md` and `Makefile` are *not* vendored; harness code,
  generated program images, and all differential drivers live in
  `tests/capstone/` alongside this directory and are independently
  authored (see `tests/capstone/README.md`).
- License: ISC (see `COPYING`). Verified at pin time by reading both the
  `COPYING` file and the header of `picorv32.v`.

Do not edit `picorv32.v`. If a simulation gap blocks the capstone, fix the
svboard engine generically or record the gap; never patch upstream RTL.
