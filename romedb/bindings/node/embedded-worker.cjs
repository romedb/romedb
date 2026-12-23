'use strict';
const { parentPort, receiveMessageOnPort, workerData } = require('node:worker_threads');
const { createHash } = require('node:crypto');
const { NativeDatabase, cancelOperation } = require('./native.cjs');
const { validatePrepared } = require('./client.cjs');
let database;
let sequence = 0;
const receipts = new Map();
const copies = new Map();
try {
  if (workerData.readerOf !== undefined) database = NativeDatabase.openReader(workerData.readerOf);
  else {
    database = new NativeDatabase(workerData.path, '10000', '67108864', workerData.create ? 'create-mvcc' : 'mvcc');
    const foreignKeys = JSON.parse(database.execute('PRAGMA foreign_keys=ON', '{}'));
    if (foreignKeys.execution.error) throw new Error(foreignKeys.execution.error.message);
  }
  parentPort.postMessage({ ready: true, key: database.interruptKey() });
} catch (error) {
  const coded = /^(RDB_[A-Z0-9_]+): (.*)$/s.exec(error.message);
  parentPort.postMessage({ readyError: { code: /file is locked/i.test(error.message) ? 'RDB_BUSY' : coded?.[1] ?? (error.code?.startsWith('RDB_') ? error.code : 'RDB_STORAGE'), message: coded?.[2] ?? error.message } });
  database?.close();
  parentPort.close();
}

if (database && workerData.readerOf !== undefined) parentPort.on('message', readBesideWriter);
else if (database) parentPort.on('message', message => {
  const queue = [message];
  // Writes that arrived while an earlier request ran can share one commit. Everything
  // taken from the port here is handled in the order it was sent.
  if (message.operation === 'write') for (let next; (next = receiveMessageOnPort(parentPort));) queue.push(next.message);
  while (queue.length) {
    const done = writeTogether(queue);
    if (done) queue.splice(0, done);
    else handle(queue.shift());
  }
});

// Runs on a reader: another thread writes to the same database.
function readBesideWriter({ id, operation, body, cancellationKey }) {
  if (operation === 'close') {
    database.close();
    parentPort.close();
    return;
  }
  try {
    const { request } = admit(body, true, Infinity);
    if (!database.canReadAfter(request.afterSequence)) {
      parentPort.postMessage({ id, needsWriter: true });
      return;
    }
    const report = JSON.parse(database.executeSharedRead(atomicBody(request, true), cancellationKey));
    if (database.hasStoppedRequests() && report.execution.error) failUncertain();
    if (report.execution.error) fail(report.execution.error.code, report.execution.error.message, 'read-failed');
    const { sequence: snapshot, reply } = report.execution.result;
    parentPort.postMessage({ id, result: { ...reply, readVersion: 2, requestId: request.requestId, sequence: snapshot } });
  } catch (error) {
    replyWithError(id, 'read', error);
  }
}

// Runs the writes at the start of the queue in one durable commit and returns how many it
// answered. Every request still succeeds or fails on its own. Returns 0 when the first one
// has to run alone.
function writeTogether(queue) {
  const writes = [];
  const identities = new Set();
  let position = sequence;
  if (!database.hasStoppedRequests()) for (const { id, operation, body, cancellationKey } of queue) {
    if (operation !== 'write') break;
    let admitted;
    try { admitted = admit(body, false, position); } catch { break; }
    const { request, hash } = admitted;
    if (admitted.replayed || identities.has(request.requestId)) break;
    if (request.ifSequence !== undefined && request.ifSequence !== position) break;
    identities.add(request.requestId);
    writes.push({ id, request, hash, cancellationKey });
    position++;
  }
  if (writes.length < 2) return 0;
  let report;
  try {
    report = JSON.parse(database.executeAtomicRequests(writes.map(({ request }) => atomicBody(request, false)), writes.map(({ cancellationKey }) => cancellationKey)));
  } catch (error) { report = { execution: { error: { message: error.message } } }; }
  if (report.execution.error || report.transaction.after !== 'autocommit') {
    database.stopRequests();
    for (const { id } of writes) parentPort.postMessage({ id, error: { code: 'RDB_STORAGE', message: 'Atomic request outcome is uncertain; close and reconcile the database', outcome: 'unknown' } });
    return writes.length;
  }
  const outcomes = report.execution.result;
  if (outcomes === null) {
    for (const message of queue.slice(0, writes.length)) handle(message);
    return writes.length;
  }
  writes.forEach(({ id, request, hash }, index) => {
    const { error, result } = outcomes[index];
    parentPort.postMessage({ id, result: publish(request, hash, error ? { error } : result) });
  });
  return writes.length;
}

// Checks a request against the adapter's position and its saved receipts.
function admit(body, reading, position) {
  const request = JSON.parse(body);
  let writeBody = body;
  if (reading) {
    if (request.readVersion !== 2 || request.ifSequence !== undefined) fail('RDB_VALIDATION', 'Invalid fresh read envelope', 'read-failed');
    const { readVersion, ...rest } = request;
    writeBody = JSON.stringify(rest);
  }
  validatePrepared({ version: 1, url: workerData.url, databaseId: workerData.databaseId, body: writeBody });
  // Only a write is saved under its hash.
  const hash = reading ? undefined : createHash('sha256').update(body).digest('hex');
  if (!reading && receipts.has(request.requestId)) {
    const receipt = receipts.get(request.requestId);
    if (receipt.hash !== hash) fail('RDB_REQUEST_IDENTITY', 'Request ID was reused with another body', 'unknown');
    return { request, hash, replayed: receipt.result };
  }
  if (request.afterSequence > position || (!reading && position - request.afterSequence >= 64)) fail('RDB_CONFLICT', 'Request position is ahead or its replay window expired; reconcile the request', reading ? 'read-failed' : 'unknown');
  if (position >= Number.MAX_SAFE_INTEGER - 1 && !reading) fail('RDB_LIMIT', 'Adapter sequence is exhausted', 'not-sent');
  return { request, hash };
}

function atomicBody(request, readOnly) {
  return JSON.stringify({ readOnly, statements: request.statements, ...(request.workLimits === undefined ? {} : { workLimits: request.workLimits }) });
}

// Gives a finished write its place in the sequence and saves its reply for a retry.
function publish(request, hash, outcome) {
  const result = { ...outcome, requestId: request.requestId, sequence: ++sequence };
  receipts.set(request.requestId, { hash, result });
  if (receipts.size > 64) receipts.delete(receipts.keys().next().value);
  return result;
}

function handle({ id, operation, body, cancellationKey }) {
  try {
    if (operation === 'close') {
      for (const key of copies.keys()) cancelOperation(key);
      void Promise.allSettled(copies.values()).then(() => {
        if (!database.hasStoppedRequests()) try { database.execute('PRAGMA wal_checkpoint(TRUNCATE)', '{}'); } catch {}
        database.close();
        parentPort.postMessage({ id });
        parentPort.close();
      });
      return;
    }
    if (database.hasStoppedRequests()) failUncertain();
    if (operation === 'export') {
      // Writes run on this thread, so none commits between the start of the copy's snapshot and reading the sequence.
      const copy = JSON.parse(body);
      const pending = database.startFileExport(copy.destination, cancellationKey, copy.emptyTables, copy.newIdentity);
      const snapshot = sequence;
      const finished = pending.finish().then(
        bytes => parentPort.postMessage({ id, result: { sequence: snapshot, bytes: Number(bytes) } }),
        error => {
          const coded = /^(RDB_[A-Z0-9_]+): (.*)$/s.exec(error.message);
          parentPort.postMessage({ id, error: { code: coded?.[1] ?? 'RDB_STORAGE', message: (coded?.[2] ?? error.message).slice(0, 2048), outcome: 'read-failed' } });
        },
      ).finally(() => copies.delete(cancellationKey));
      copies.set(cancellationKey, finished);
      return;
    }
    if (operation === 'info') {
      const mode = JSON.parse(database.execute('PRAGMA journal_mode', '{}'));
      if (mode.execution.error) fail('RDB_STORAGE', 'Cannot inspect embedded journal mode', 'read-failed');
      const engine = JSON.parse(database.execute('SELECT romedb_version()', '{}'));
      if (engine.execution.error) fail('RDB_STORAGE', 'Cannot read the embedded engine version', 'read-failed');
      parentPort.postMessage({ id, result: {
        id: workerData.databaseId, sequence, adapterVersion: 1,
        engineVersion: engine.execution.result.rows[0][0].value,
        journalMode: mode.execution.result.rows[0][0].value,
        capabilities: { readVersion: 2, atomicWrites: true, replayWindow: 64, exactSequenceCondition: true, sequenceScope: 'adapter', replayDurability: 'adapter-lifetime', metadata: true, checkedWork: true, foreignKeys: true },
        limits: { maxRequestBytes: 8388608, maxStatements: 256, maxRows: 10000, maxResultBytes: 8388608, maxResponseBytes: 16777216, activeRequests: 1 + workerData.mostReaders, queuedRequests: 32, rowsRead: 1000000, rowMutations: 100000, vmSteps: 10000000 },
      } });
      return;
    }
    if (!['read', 'write'].includes(operation)) fail('RDB_UNSUPPORTED', 'Unknown embedded operation', 'not-sent');
    const reading = operation === 'read';
    const { request, hash, replayed } = admit(body, reading, sequence);
    if (replayed) {
      parentPort.postMessage({ id, result: replayed });
      return;
    }
    let result;
    if (!reading && request.ifSequence !== undefined && request.ifSequence !== sequence) {
      database.countRefusedWrite();
      result = { error: { code: 'RDB_CONFLICT', message: 'Sequence changed; refresh before saving' } };
    } else {
      const run = reading ? 'executeAtomicRequest' : 'executeSharedWrite';
      const report = JSON.parse(database[run](atomicBody(request, reading), cancellationKey));
      if (report.execution.error) {
        const error = report.execution.error;
        if (['RDB_STORAGE', 'RDB_ROLLBACK'].includes(error.code) || report.transaction.after !== 'autocommit') {
          database.stopRequests();
          fail('RDB_STORAGE', 'Atomic request outcome is uncertain; close and reconcile the database', 'unknown');
        }
        if (reading) fail(error.code, error.message, 'read-failed');
        result = { error };
      } else result = report.execution.result;
    }
    if (reading) result = { ...result, readVersion: 2, requestId: request.requestId, sequence };
    else result = publish(request, hash, result);
    parentPort.postMessage({ id, result });
  } catch (error) {
    replyWithError(id, operation, error);
  }
}

function replyWithError(id, operation, error) {
  const coded = operation === 'export' ? /^(RDB_[A-Z0-9_]+): (.*)$/s.exec(error.message) : null;
  parentPort.postMessage({ id, error: { code: coded?.[1] ?? error.code ?? 'RDB_VALIDATION', message: String(coded?.[2] ?? error.message).slice(0, 2048), outcome: error.outcome ?? (operation === 'read' || operation === 'export' ? 'read-failed' : 'unknown') } });
}

function failUncertain() {
  fail('RDB_STORAGE', 'Embedded outcome is uncertain; close and reconcile the database', 'unknown');
}

function fail(code, message, outcome) {
  const error = new Error(message);
  Object.assign(error, { code, outcome });
  throw error;
}
