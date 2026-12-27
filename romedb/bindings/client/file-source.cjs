'use strict';
// A file on disk as the source of an upload, for Node.js. It reads one part at a time.
// `fs.openAsBlob` cannot do this for large files: Node keeps the size of a Blob in 32 bits,
// so a file over 4 GiB looks smaller than it is, without an error.
const { open } = require('node:fs/promises');
const { basename } = require('node:path');
const { UploadError } = require('./uploads.cjs');

/** Opens `path` and returns { name, size, type, part(start, end), close() }. */
async function openFileSource(path) {
  const handle = await open(path, 'r');
  try {
    const opened = await handle.stat();
    if (!opened.isFile()) throw new TypeError('uploadPath takes the path of a regular file');
    return {
      name: basename(path), size: opened.size, type: '',
      async part(start, end) {
        const bytes = new Uint8Array(end - start);
        for (let at = 0; at < bytes.length;) {
          const { bytesRead } = await handle.read(bytes, at, bytes.length - at, start + at);
          if (bytesRead === 0) throw changed();
          at += bytesRead;
        }
        const now = await handle.stat();
        if (now.size !== opened.size || now.mtimeMs !== opened.mtimeMs) throw changed();
        return bytes;
      },
      close: () => handle.close(),
    };
  } catch (error) { await handle.close(); throw error; }
}
function changed() { return new UploadError('UPLOAD_SOURCE', 'The file changed while it was uploaded'); }

module.exports = { openFileSource };
