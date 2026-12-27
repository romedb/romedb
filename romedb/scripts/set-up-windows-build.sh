#!/usr/bin/env bash
# Prepares a GitHub runner to build RomeDB for Windows x64; see romedb/docs/windows-build.md.
set -euo pipefail
folder="$1"
mkdir -p "$folder"/{llvm-mingw,headers,node}
curl -fsSL -o "$folder/llvm-mingw.tar.xz" https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64.tar.xz
echo "7f4e94c4c3a22644d55d161c15c3c0cb4aae2373a83af87e460bb8c0af7058be  $folder/llvm-mingw.tar.xz" | sha256sum --check
tar -xJf "$folder/llvm-mingw.tar.xz" -C "$folder/llvm-mingw" --strip-components=1
curl -fsSL -o "$folder/node/node.lib" https://nodejs.org/dist/v22.0.0/win-x64/node.lib
echo "8ded03c4ad28e5a64be37cd4c4278094c96a512569a8fa68a20bccbcc960339f  $folder/node/node.lib" | sha256sum --check
echo '#include <windows.h>' > "$folder/headers/Windows.h"
bin="$folder/llvm-mingw/bin"
(echo 'LIBRARY node.exe'; echo EXPORTS; strings -a "$folder/node/node.lib" | grep -oE '^(napi_|node_api_)[a-z0-9_]+$' | sort -u) > "$folder/node/node.def"
"$bin/x86_64-w64-mingw32-dlltool" -d "$folder/node/node.def" -l "$folder/node/libnode.dll.a"
touch "$folder/node/libnode.dll"
sudo apt-get install --yes --no-install-recommends libclang1-18
libclang=$(find /usr/lib/llvm-18/lib /usr/lib/x86_64-linux-gnu -name 'libclang.so*' -o -name 'libclang-18.so*' | head -n 1)
test -n "$libclang"
mkdir -p "$folder/libclang"
ln -s "$libclang" "$folder/libclang/libclang.so"
target=x86_64_pc_windows_gnullvm
cat >> "$GITHUB_ENV" <<VARIABLES
CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS=-C target-feature=+crt-static
CC_$target=x86_64-w64-mingw32-clang
CXX_$target=x86_64-w64-mingw32-clang++
AR_$target=x86_64-w64-mingw32-ar
CXXSTDLIB_$target=static:-bundle=c++
CFLAGS_$target=-I$folder/headers
CXXFLAGS_$target=-I$folder/headers
BINDGEN_EXTRA_CLANG_ARGS_$target=--target=x86_64-w64-mingw32 --sysroot=$folder/llvm-mingw/x86_64-w64-mingw32
LIBCLANG_PATH=$folder/libclang
LIBNODE_PATH=$folder/node
VARIABLES
echo "$bin" >> "$GITHUB_PATH"
