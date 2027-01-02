# Building RomeDB for Windows x64

From 0.2.47, each release has the Node addon and `romedb.exe` for Windows x64, and from
0.2.51 the C library `romedb_c.dll`. This page records what works, what differs from Linux
and how to make the build. The [deployment contract](deployment.md) says what a release
checks on each system.

## What works

Checked on 2026-12-18 on Windows 11 x64, with binaries built on Linux for the
target `x86_64-pc-windows-gnullvm`:

| Part | Result on Windows |
|---|---|
| `romedb.exe` (engine and CLI scripts) | The example scripts give the same output as the released Linux binary. |
| `romedb.exe serve` | The service and CLI test suites pass (21 test binaries, 119 tests). |
| RomeDB engine tests (`romedb`, `romedb-tests`) | Pass, except the tests marked Unix-only (see below). |
| Node package (`romedb_node.dll` loaded as `romedb.node`) | 246 tests on Node 22.0.0: 240 pass, 6 are skipped. |
| C library (`romedb_c.dll`) | The C ABI check passes (5 of 5), driven from Python 3.12 with `ctypes`. |
| Python package (`_native.dll` loaded as `_native.pyd`) | 9 of 9 tests pass on CPython 3.12. |

The lint check (`cargo clippy -- -D warnings`) passes for the Windows target for all
RomeDB crates.

## What differs from Linux

- **Private files.** On Linux the service gives its token, lock, manifest and stored
  files mode 0600, and its folders 0700. On Windows it gives them a protected access
  list with one entry: full control for the user who runs the process. A token file is
  accepted when its owner and every entry that allows access is that user, the system
  or the administrators, and the file has one name. See
  [`service/src/private.rs`](../service/src/private.rs).
- **Links.** On Linux a symbolic link in the place of a private file is refused with
  `O_NOFOLLOW`. On Windows the path is opened with `FILE_FLAG_OPEN_REPARSE_POINT` and a
  reparse point (a symbolic link or a junction) is refused.
- **Folder flush.** Linux flushes a folder after a file is made, renamed or removed in
  it. Windows has no such call; NTFS journals these changes itself.
- **Stopping `romedb serve`.** Linux: `SIGINT` or `SIGTERM`. Windows: Ctrl-C,
  Ctrl-Break, a closed console window or the end of the session.
- **Streamed file exports in Node.** Windows cannot remove the name of an open file, so
  the embedded client removes the export's temporary folder when the stream ends, not
  when it starts.

## What is missing

- **A wheel.** Releases have the Node addon, the command and the C library only. The C
  library comes without an import library: load it at run time (`LoadLibrary`).
- **A build with Microsoft's tools.** Only the LLVM MinGW build is checked. The Node
  addon of that build takes the N-API functions from `node.exe` by name; Electron and
  other hosts with another program name are not checked.
- **The engine's own test suite** (the Turso `core` crate) was not run on Windows.
- **Interactive CLI line editing and Ctrl-C cancellation** stay Unix-only, and the
  offline migration commands stay Linux-only.
- **Files the engine and Node make outside the service** (database side files, the
  request journal, export files) get the access list of their folder, not a private
  one. Keep the database in a folder that only the service account can use.
- **Tests marked Unix-only**: those that need a symbolic link without a privilege,
  Unix file modes, `SIGKILL`, or the Unix I/O layer of the engine.

## How the build is made

The workflow `.github/workflows/romedb-platforms.yml` does these steps with
`romedb/scripts/set-up-windows-build.sh`.

No Microsoft tool is needed. On Linux x64:

1. Install Rust 1.89 with the `rust-std` component for `x86_64-pc-windows-gnullvm`.
2. Unpack [LLVM MinGW](https://github.com/mstorsjo/llvm-mingw) (the `ucrt` build) and
   put its `bin` folder on `PATH`.
3. Set the cross-compilation variables:

   ```bash
   export CARGO_BUILD_TARGET=x86_64-pc-windows-gnullvm
   export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
   export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS="-C target-feature=+crt-static"
   export CC_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang
   export CXX_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang++
   export AR_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-ar
   export CXXSTDLIB_x86_64_pc_windows_gnullvm="static:-bundle=c++"
   ```

4. The JavaScript engine (`rquickjs`) ships no bindings for this target, so they are
   generated at build time. Set `LIBCLANG_PATH` to a folder with `libclang.so`, and
   `BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_gnullvm` to
   `--target=x86_64-w64-mingw32 --sysroot=<llvm-mingw>/x86_64-w64-mingw32`.
5. `usearch` includes `<Windows.h>`; LLVM MinGW names the header `windows.h` and Linux
   file names are case-sensitive. Add a folder with a one-line `Windows.h`
   (`#include <windows.h>`) to `CFLAGS_x86_64_pc_windows_gnullvm` and
   `CXXFLAGS_x86_64_pc_windows_gnullvm` with `-I`.
6. Build: `cargo build --profile romedb-production -p romedb-cli -p romedb-c`.

The Node addon also needs `LIBNODE_PATH`: a folder with an import library
`libnode.dll.a` made with `dlltool` from the `napi_*` and `node_api_*` exports of
`node.exe`. The Python package needs `PYO3_CROSS_LIB_DIR`: a folder with
`python3.dll` of a Windows CPython.

Under WSL2 a Windows program runs directly from Linux, so `cargo test` with the
variables above builds each test binary on Linux and runs it on Windows.
