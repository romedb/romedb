'use strict';
const minimumNodeMajor = 22;
const nodeMajor = Number.parseInt(process.versions.node.split('.')[0], 10);
if (nodeMajor < minimumNodeMajor) {
  const error = new Error(`RomeDB requires Node.js ${minimumNodeMajor} or newer; this process is running Node ${process.versions.node}.`);
  error.code = 'RDB_RUNTIME_VERSION';
  throw error;
}
try {
  module.exports = loadAddon();
} catch (cause) {
  const error = new Error(
    `RomeDB could not load its native addon for ${process.platform}/${process.arch} on Node ${process.versions.node}. ` +
    'RomeDB has builds for Linux x64, Linux ARM64 (with glibc), macOS on Apple silicon and Windows x64. ' +
    'Install the package on the system that runs it, with optional dependencies; for a source checkout, run romedb/scripts/check-node.sh from the repository root. ' +
    'See the package README for supported build and installation instructions.',
    { cause },
  );
  error.code = 'RDB_NATIVE_LOAD';
  throw error;
}

function loadAddon() {
  const systemPackage = `@romedb/node-${process.platform}-${process.arch}`;
  let path;
  try {
    path = require.resolve(`${systemPackage}/romedb.node`);
  } catch {
    path = './romedb.node';
  }
  return require(path);
}
