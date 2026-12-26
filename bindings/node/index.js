'use strict'
// The Store class. Each call sends its argument to the native module as JSON text. The native module parses
// it, runs the store call and makes the answer on a worker thread (src/lib.rs), so the JavaScript thread does not
// wait. Every method is async: invalid input is a rejected Promise, never a thrown error or a crash.

const native = require('./binding.js')

const token = Symbol('magpie')

class Store {
  #native

  /** Use `Store.open`. */
  constructor(key, handle) {
    if (key !== token) throw new TypeError('use Store.open(path, options) to get a Store')
    this.#native = handle
  }

  static async open(path, options) {
    if (typeof path !== 'string') throw new TypeError('Store.open: path must be a string')
    return new Store(token, await native.open(path, JSON.stringify(options ?? null)))
  }

  async #call(op, arg) {
    return JSON.parse(await this.#native.call(op, JSON.stringify(arg ?? null)))
  }

  write(spans) { return this.#call('write', spans) }
  upsert(spans) { return this.#call('upsert', spans) }
  writeScores(scores) { return this.#call('writeScores', scores) }
  async deleteTrace(traceId) { await this.#call('deleteTrace', traceId) }
  dropBefore(cutoffMs) { return this.#call('dropBefore', cutoffMs) }
  deleteTraces(what) { return this.#call('deleteTraces', what) }
  deleteUser(userId) { return this.#call('deleteTraces', { userId }) }
  deleteSession(sessionId) { return this.#call('deleteTraces', { sessionId }) }
  purgeDeleted() { return this.#call('purgeDeleted') }
  commit() { return this.#call('commit') }
  search(query) { return this.#call('search', query) }
  searchPage(query) { return this.#call('searchPage', query) }
  count(filter) { return this.#call('count', filter) }
  getTrace(traceId) { return this.#call('getTrace', traceId) }
  getScores(traceId) { return this.#call('getScores', traceId) }
  getSessionScores(sessionId) { return this.#call('getSessionScores', sessionId) }
  aggregateScores(query) { return this.#call('aggregateScores', query) }
  traceSpans(query) { return this.#call('traceSpans', query) }
  getSpan(key) { return this.#call('getSpan', key) }
  diffTraces(query) { return this.#call('diffTraces', query) }
  whyTraces(query) { return this.#call('whyTraces', query) }
  checkContract(contract) { return this.#call('checkContract', contract) }
  verifyContract(query) { return this.#call('verifyContract', query) }
  export(query) { return chunks(this.#native, 'spans', query) }
  exportScores(query) { return chunks(this.#native, 'scores', query) }
  findTraces(query) { return this.#call('findTraces', query) }
  findSessions(query) { return this.#call('findSessions', query) }
  getSession(sessionId) { return this.#call('getSession', sessionId) }
  aggregate(query) { return this.#call('aggregate', query) }
  maskCounts() { return this.#call('maskCounts') }
  spanCount() { return this.#call('spanCount') }
  traceCount() { return this.#call('traceCount') }
  segmentCount() { return this.#call('segmentCount') }
  diskBytes() { return this.#call('diskBytes') }
  async refresh() { await this.#call('refresh') }
  async close() { await this.#native.close() }
}

// The chunks of an export, one at a time: the next one is made when the loop asks for it. A loop that is left
// early (break, an error) gives the export up, which frees the files it holds.
async function* chunks(native, kind, query) {
  const ex = await native.export(kind, JSON.stringify(query ?? null))
  try {
    for (let chunk; (chunk = await ex.next()) !== null;) yield chunk
  } finally {
    await ex.close()
  }
}

// The upgrade in place of a store that an older release wrote (an older file format). Each call takes the path of
// the store folder, with no store open on it in this process.
const upgradeCall = async (op, path, options, loseWrites) => {
  if (typeof path !== 'string') throw new TypeError(`upgrade.${op}: path must be a string`)
  return JSON.parse(await native.upgrade(op, path, JSON.stringify(options ?? null), loseWrites === true))
}
const upgrade = {
  check: (path, options) => upgradeCall('check', path, options),
  run: (path, options) => upgradeCall('run', path, options),
  finalize: (path) => upgradeCall('finalize', path),
  undo: (path, options) => upgradeCall('undo', path, undefined, options?.loseWrites),
}

module.exports = { Store, upgrade }
