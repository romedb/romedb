# RomeDB / RomeQL 0.2.51

Released on 2027-01-02 for Linux x64, Linux ARM64, macOS on Apple silicon and Windows x64. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.51).

RomeDB 0.2.51 brings the C library to Windows, Linux ARM64 and macOS. The engine is the same as in 0.2.50, and so are the storage format and the catalog version. If you use RomeDB from Node.js, there is nothing new for you in this release.

**New: the C library for every system.** Until now, only the Linux x64 archive had it. Each archive now has the library in `lib/` and its header, `include/romedb.h`:

| Archive | Library |
| --- | --- |
| `romedb-0.2.51-linux-x64.tar.gz` | `lib/libromedb_c.so` |
| `romedb-0.2.51-linux-arm64.tar.gz` | `lib/libromedb_c.so` |
| `romedb-0.2.51-darwin-arm64.tar.gz` | `lib/libromedb_c.dylib` |
| `romedb-0.2.51-win32-x64.zip` | `lib/romedb_c.dll` |

With it, a program in Go, C, C++ or another language that can load a shared library can use RomeDB inside its own process on these systems. The Windows archive has no import library, so load the DLL at run time with `LoadLibrary`.

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.
- The Python wheel is for Linux x64 only.
- `romedb serve --daemon` needs systemd, so it works on Linux only. The Linux ARM64 build needs glibc 2.35 or later. Alpine Linux and Macs with an Intel processor have no build. The Windows and macOS commands and libraries are not signed with a developer certificate.

Upgrading. 0.2.51 opens databases from 0.2.13 to 0.2.50 with no change, and adds no storage format change, so 0.2.50 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.50 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.51-qualification.json). No shipping package is new.

The build source is `fb116f40f070d08dcbc4a595e800501b48cd948b`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/53273136574) passes. All 98 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.50 packages. These checks are for Linux x64; the Node test suites and the C library check also pass on the other three systems. The production-profile Rust consumer and the bounded application workload also pass.
