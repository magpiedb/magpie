# Upgrade without export and safe writer takeover

Read date for every source: **2026-12-02**. Research only; no products, builds, tests, or benchmarks were run. Only this report was written. No repository file was edited, no commit or push was made, and no authentication, contact, or form submission was used. Public requests contained only public technology names and public source addresses.

**my inference — recommendations:** For upgrades, keep explicit compatibility readers and use a resumable rebuild into a separate store generation when semantics change; publish both indexes together. For takeover, use one authoritative, conditionally updated commit history, and require remote durability before acknowledging writes if acknowledged-write survival is part of the promise. A local-only WAL plus asynchronous snapshots cannot provide that promise.

Attribution convention: **from the docs/source** marks reported behavior, with links; it is not a claim that I executed or verified the implementation. **my inference** marks analysis, proposed designs, and their expected consequences. A source tag at the start of a table row applies to its factual cells; separately marked inferences remain inferences. Issue reports are individual reports, not prevalence estimates. `main`, `master`, and `latest` sources are observations on the read date, not promises for every released version. A source index with every public link used is at the end.

## Local baseline, read without sending it to the web

**from the docs/source ([root instructions][L01], [core instructions][L02], [storage rules][L03], [S3 instructions][L04], [product][L05], [plan][L06]):** The unit of local ownership is a store directory. The two indexes must represent the same WAL sequence. D25 requires refusing a checksum-valid log record that cannot be decoded; it must not silently discard an accepted operation. D97 covers the OS writer lock and the lifetime of background work. The local WAL is JSON, and committed log history is trimmed. Masking precedes WAL recording; recovery does not remask old records.

**from the docs/source ([schema version][L07], [open checks and commit points][L08]):** This checkout has `SCHEMA_VERSION = 11`. `payload_seq` checks exact equality, and `check_schema` compares the actual serialized Tantivy schema. `CommitPoint` contains the WAL sequence, both index metadata files, and live index files. Its uploaded file set does not include the local `wal/` or temporary spool.

**from the docs/source ([writer implementation][L09], [S3 as built][L10]):** The checkout already has writer epochs, unique writer IDs, conditional creation of numbered manifests, an age-based lease check, explicit takeover, restore into an empty directory, and detection of a competing manifest. A detected fence stops uploads and cleanup, and the documented server behavior is write rejection with HTTP 503. An upload error and a detected fence are separate states. The source explicitly describes the remaining local writes after a takeover as absent from the authoritative remote store. The documentation says its S3 testing was against localhost MinIO; real S3 remained open. That is a repository-reported test boundary, not a test performed for this report.

**my inference:** The question's missing capability is therefore an autonomous, specified recovery service and its durability contract, rather than the complete absence of ownership machinery. The code was read to ground the designs below, not audited end to end. In particular, this report does not certify the existing lease, numbered-manifest, retry, or garbage-collection implementation.

## Question 1 — upgrade without export and import

### Systems, compatibility, interruption, and downgrade

**my inference — reading the table:** “New reads old” means a documented or implemented compatibility range, not arbitrary historical compatibility. “Old reads new” generally requires that no unsupported feature or encoding has been enabled. A successful merge is not evidence that original text was reanalyzed.

| System | What is versioned; compatibility in both directions | Rewrite, interruption, and rollback | Complaint or practical boundary |
|---|---|---|---|
| Lucene | **from the docs/source:** Codecs and segment versions coexist with an index creation major. Backward codecs read supported older formats; an older binary is not promised to read new output. The historical one-major rule is not an eternal rule: development `main` describes Lucene 11 switching to an explicit minimum supported major, currently 9. [S01][S01] [S02][S02] [S03][S03] | Normal merges can rewrite supported old segments; `IndexUpgrader` explicitly forces upgrade merges. It keeps only the last commit and requires permission to delete other commits. The creation major is unchanged by merge; eventually a real reindex is needed. **my inference:** Retain a separate snapshot for rollback; this tool is not a reversible migration transaction. | **from the docs/source:** The upgrader can reorder document IDs and remove prior commits. No separate user incident was verified. [S01][S01] |
| Elasticsearch | **from the docs/source:** Index creation version and cluster/binary compatibility both matter. Current upgrade guidance requires reindexing, deleting, or using supported read-only/archive treatment for sufficiently old indexes; “reads one prior major” needs these exceptions and release-specific rules. [S04][S04] | The 5.6 documentation declared the old `_upgrade` API no longer useful, announced its removal, and directed users to reindexing. Current upgrades have no supported binary downgrade; restore a pre-upgrade snapshot into a compatible older cluster. Snapshot/index compatibility is checked separately. [S05][S05] [S06][S06] | **from the docs/source:** Upgrade Assistant troubleshooting includes reindex failures and mapping/template problems. These are documented failure classes, not a reproduced incident here. [S07][S07] |
| OpenSearch | **from the docs/source:** OpenSearch 3 uses Lucene 10 and reads indexes created in OpenSearch 2; older indexes require intermediate reindexing. Elasticsearch lineage compatibility is a separate restriction. [S08][S08] | Unlike current Elasticsearch, the 3.3 source still implements `POST /_upgrade` and `/{index}/_upgrade`. The shard implementation invokes upgrade merges and flushes, rather than rebuilding one giant segment. **my inference:** It cannot erase the documented index-creation compatibility boundary or supply rollback. [S09][S09] [S10][S10] | **from the docs/source:** Issue 18515 reports cluster-setting updates blocked after upgrades to 3.x; discussion identifies removed legacy plugin settings and archived-setting handling. This concerns metadata/configuration, not proved segment corruption. A universal downgrade guarantee was not verified. [S83][S83] |
| Tantivy 0.27 | **from the docs/source:** File footers carry `Version` including library semver and an independent index-format number. This release writes format 7 and accepts format 4 through 7. The docstore separately dispatches V1/V2. This is a concrete implementation range, not a promise to read every old release. [S11][S11] [S12][S12] [S13][S13] | New segments use the current implementation; backward readers allow old files to remain. Footer checks reject unsupported versions and malformed footer structure. No general in-place upgrade command, reversible whole-store migration, or future downgrade guarantee was established. | **from the docs/source:** The changelog includes explicit backward-compatibility work and historical breaking-format changes. The footer also has an intermediary-upgrade diagnostic for old formats. No independent customer upgrade incident was verified. [S12][S12] [S15][S15] |
| Quickwit | **from the docs/source:** Splits/Tantivy, index mappings, and metastore migrations are different compatibility layers. The 0.8→0.9 guide says split/layout compatibility is retained, while the metastore is migrated. The 0.6→0.7 OTEL migration created a new trace index and queried old and new. [S16][S16] [S17][S17] | The 0.9 guide requires stopping 0.8 components; mixed versions are unsupported. First start runs metastore migrations. Rollback means stopping 0.9 and restoring the backed-up metastore with the old deployment, not merely replacing binaries. [S17][S17] | **from the docs/source:** A production user's “Journey to v9” discussion reports instability and opaque initial metastore migration progress. It is a deployment account, not proof of format corruption or a universal 0.9 defect. [S18][S18] |
| ClickHouse | **from the docs/source:** MergeTree has a table `format_version.txt`; the format header distinguishes legacy/custom-partition formats. This is not a single version for all part encodings. Old parts are normally read alongside new parts, within the server's compatibility policy; the upgrade guide limits downgrade assumptions when new features are used. [S19][S19] [S20][S20] [S21][S21] | `ADD COLUMN` can read defaults without rewriting old parts. Data-changing mutations rewrite parts asynchronously and persist across restart; mixed old/new parts can be visible during execution. Progress is tracked; `KILL MUTATION` cancels work but does not undo completed changes. [S22][S22] | **from the docs/source:** Issue 68408 reports old parts marked broken after a 24.7 upgrade, then difficulty attaching them after returning to 24.6. This is an unreplicated user report about that version pair. [S23][S23] |
| PostgreSQL | **from the docs/source:** `PG_VERSION`, the catalog version in `pg_control`, and data/binary compatibility are distinct. `pg_upgrade` creates new system catalogs and reuses user data files because their physical layout changes less often. It checks compatibility; it does not authorize an old server to open new catalogs. [S24][S24] [S25][S25] | Copy/clone modes preserve the old files; hard-link mode shares them. After the new cluster starts in link mode, the old cluster is unsafe to restart; restore a backup. Failure handling is phase-specific, with `pg_control.old` guarding the linked old cluster. [S24][S24] | **from the docs/source:** External modules require compatibility that the utility cannot fully check. No separate user incident was verified. [S24][S24] |
| RocksDB | **from the docs/source:** `format_version` selects the SST output format; it is not the database's single global upgrade number. New releases aim to read old data, while old readers need compatible emitted formats, options, and features. [S26][S26] [S27][S27] | Flushes/compactions emit the selected format; old SSTs can coexist. MANIFEST VersionEdits and CURRENT determine the live file set for recovery. **my inference:** A partly rewritten database is recoverable if all surviving formats are supported, but lowering an option does not convert already-written SSTs. [S28][S28] | **from the docs/source:** The compatibility guide documents option-parsing/feature constraints and limited backward-read expectations. No specific customer postmortem was verified. [S26][S26] |
| LevelDB | **from the docs/source:** SSTs, WALs, MANIFEST, and CURRENT form the on-disk state. Compaction replaces SSTs and MANIFEST records the live set. [S29][S29] | Recovery follows CURRENT/MANIFEST and logs. **my inference:** This is a useful publication pattern, not evidence of a RocksDB-style `format_version` API or an automatic version migrator. A general cross-release upgrade/downgrade contract was not established. | **my inference:** User-incident coverage and a version compatibility matrix remain unverified; do not borrow RocksDB's contract for LevelDB. |
| SQLite | **from the docs/source:** Schema format 1–4 is separate from header read/write versions, which distinguish rollback journal and WAL. An unknown higher read version prevents opening; a supported read version with an unsupported write version permits read-only access. File-format stability does not make every newer SQL feature understandable to old code. [S30][S30] | The journal/WAL participates in crash recovery. **my inference:** Application-schema migration still needs its own transaction/backup and reverse migration policy; changing `user_version` is not a physical conversion. | **from the docs/source:** Header rules provide explicit refusal/read-only behavior. No separate upgrade-loss incident was verified. [S30][S30] |
| Parquet | **from the docs/source:** A file carries metadata and encoding/type choices; new readers still need support for the encodings actually used. Its extensibility rules are file-level, not an Iceberg/Delta table transaction or a pair of table reader/writer versions. [S31][S31] [S32][S32] | Footer metadata is written after data. **my inference:** Write a new complete file before publishing it in a table manifest; a footer alone neither atomically upgrades a directory of files nor makes the old reader understand a new encoding. | **my inference:** No cross-implementation compatibility matrix or concrete upgrade incident was verified in this pass. |
| Iceberg | **from the docs/source:** `format-version` is one table-format number; v1/v2/v3 are specified, with v4 under development in the observed spec. Version transitions define how old metadata is interpreted; newer delete/row features require capable readers. [S33][S33] | A table commit atomically replaces a metadata reference; data and old snapshots are immutable. Failed proposals can leave unreferenced files. **my inference:** Restoring an old snapshot is not automatically a protocol downgrade; no general downgrade procedure was established here. | **my inference:** A concrete format-upgrade customer incident was not verified. Catalog commit failures are covered under Q2. |
| Delta Lake | **from the docs/source:** Protocol actions contain distinct `minReaderVersion` and `minWriterVersion`, plus feature sets for newer protocols. Old writers can be excluded while suitable old readers remain usable. [S34][S34] [S35][S35] | Transaction-log commits publish changes. Feature downgrade is now possible for a supported subset through `DROP FEATURE`; it may rewrite data/metadata and protect or truncate history. It is not a generic edit of two header numbers. [S36][S36] | **from the docs/source:** Full legacy-client downgrade may require two stages at least 24 hours apart and loss of older history. This is documented cost, not an incident report. [S36][S36] |
| Kafka | **from the docs/source:** Historically, binary, inter-broker protocol, and message/log-format versions were separately gated. In 3.8 guidance, sufficiently new protocol versions already make the old message-format setting ineffective. In KRaft-era 4.0, metadata feature finalization is the relevant gate. [S37][S37] [S38][S38] | Roll binaries while holding supported old features; finalize only after validation. Downgrade is release/feature dependent; the 4.0 guide explicitly forbids crossing some metadata-version boundaries backward. **my inference:** Feature activation is a better rollback boundary than process start alone. | **my inference:** No specific failed rolling-upgrade incident was verified; do not present the historical two-config recipe as current for every Kafka release. |
| Loki | **from the docs/source:** `schema_config` routes data to dated schema periods. Add a future UTC start date and retain historical entries; existing data stays under its prior schema. [S39][S39] | Once the new period has data, deleting or rewriting that entry can make it inaccessible. Returning future writes to a prior schema needs a later period; reading the intervening period still needs support. **my inference:** This is coexistence, not format reversal. | **from the docs/source:** The schema guide calls out UTC/date mistakes and activation hazards. No independent customer postmortem was verified. [S39][S39] |

### What the source details change

**from the docs/source ([Lucene migration notes][S03]):** The observed development policy no longer supports the blanket sentence “Lucene always reads exactly one previous major.” It explicitly separates the index creation major, which upgrade merges do not change, from segment formats. **my inference:** A product should publish its own tested matrix of source versions and semantic features, rather than repeat a dependency's marketing-level compatibility summary.

**from the docs/source ([Tantivy 0.27 footer][S12], [managed directory][S14], [docstore reader][S13]):** Opening a managed file extracts its footer and checks the format range. Full content CRC validation is a separate `validate_checksum` operation. The docstore decoder has explicit V1/V2 paths and rejects unknown versions. **my inference:** “The file opened” proves neither a full integrity scan nor compatibility of the application's tokenizer, saved aggregates, IDs, or replay semantics. Compatibility code already exists below this store's exact schema gate, but weakening that gate without a migration design would remove protection.

**from the docs/source ([Tantivy changelog][S15]):** The 0.24 notes explicitly discuss compatibility with 0.21/0.22 and compatibility tests; older releases contain reindex-required changes. **my inference:** Use pinned fixtures from each supported application release and build configuration. The footer's inclusive range is useful implementation evidence, not a substitute for those fixtures, supported compression features, or a promise about later Tantivy releases.

### Three patterns that fit

| Pattern | Proposed mechanism and scope | Expected cost and rollback boundary |
|---|---|---|
| A. Compatibility readers plus delayed feature activation | **my inference:** Record separate application format, analyzer identity, WAL envelope version, and required reader/writer capabilities. Read known old representations explicitly; keep emitting the old representation until the operator finalizes new features. Use lazy merge conversion only for proven encoding-compatible changes. Models: RocksDB, Delta, Kafka. | **my inference:** Lowest rewrite cost for compatible changes; permanent decoder/fixture maintenance. Mixed codecs are acceptable only within the verified range. Rollback lasts until the first unsupported record, segment, or metadata feature is durably published—not necessarily until the next restart. |
| B. Rebuild into a new store generation | **my inference:** A migration reader interprets the old store and WAL, reconstructs canonical live state, and builds both new indexes in an isolated generation. A small manifest publishes their common WAL boundary atomically. Keep the old generation until validation and the rollback window finish. Models: `pg_upgrade`'s separate cluster, immutable-manifest systems, reindex-to-new-index workflows. | **my inference:** Reads/reindexes the retained data and temporarily needs old files, new files, merge workspace, and any retained WAL tail. No numeric disk multiplier or time is measured. Initially use an offline writer pause; online catch-up adds durable dual-version log handling. Automatic user export/import disappears, but the physical work does not. |
| C. Historical generations queried together | **my inference:** New writes go to a generation with a new schema/analyzer; old generations keep their reader/analyzer. Route queries across them and eventually retire or rebuild history. Model: Loki schema periods and Quickwit's old/new OTEL indexes. | **my inference:** Fast cutover and deferred rewrite, at the cost of multiple query implementations, cross-generation deduplication, deletes, scores, joins, trace/session summaries, and retention. A trace spanning generations makes this substantially harder than append-only time series. Rollback must still read data written under every activated generation. |

### Recommendation, reasons, and risks

**my inference:** Implement **B for semantic changes, supported by A for genuinely compatible changes**. Begin with an explicit offline upgrade command that owns the directory lock, makes a new generation, verifies it, then switches a small authoritative pointer. Do not begin with an online dual-write migrator or permanent cross-generation query federation. The current whole-trace summaries, two-index commit invariant, and replay rules make an offline generation boundary easier to explain and prove.

**my inference — proposed upgrade state machine:**

1. **Inspect:** Validate the source application/schema/analyzer/WAL versions before opening a new writer or replaying old records with new structs. Refuse unknown versions without modifying the source. Check free space and the supported upgrade path.
2. **Prepare:** Persist a migration record containing source generation, source committed WAL sequence, destination versions, migration implementation ID, and phase. Retain required old files and WAL. Either use a matching old reader in-process or a bundled, versioned migration helper; this must not require the user to export a file manually.
3. **Build:** Read the committed source state plus its valid uncommitted log tail using old decoding rules. Rebuild spans, scores, trace/session state, pieces, and derived summaries under the new rules. Persist checkpoints only at replay boundaries with defined idempotence. Resume a known complete boundary or safely rebuild the destination after a crash.
4. **Verify:** Check both new indexes, their common source boundary, integrity, and semantic comparison queries. Preserve masked canonical data and deletion outcomes. Record completion before publication.
5. **Publish:** Flush destination files and metadata, then replace a single generation pointer using a filesystem operation whose atomicity and directory persistence are tested on supported platforms. The pointer names both indexes and one WAL boundary. After a restart, it must select a complete old or complete new generation, never one index from each.
6. **Finalize:** Release old files only after the defined rollback/read-pin period. Rollback before new-format writes may select the untouched source generation. After new writes, require reverse-compatible log replay or a documented restore-with-data-loss procedure; never advertise an unconditional rollback button.

**my inference — traps that must be explicit:**

- **Tokenizer changes:** The same query analyzed today can differ from postings built yesterday. A codec merge copies indexed representations; it does not recover omitted tokens or automatically retokenize original text. Treat analyzer identity and query semantics as format requirements, including synonyms, Unicode normalization, positions, and phrase behavior.
- **Mixed old/new merges:** Both segments may decode but use incompatible field meaning, numeric representation, trace IDs, or analyzer behavior. Prevent such merges unless there is an explicit semantic translation. Rewriting the application version number does not translate anything.
- **First-open WAL:** A new binary must select an old decoder before replay, including the outer log envelope. Renamed fields, denied unknown fields, new numeric/JSON limits, reserved-key handling, and changed validation can turn accepted records into unreadable records. Preserve D25's refusal behavior; never “recover” by skipping them.
- **Insufficient rebuild source:** The local WAL is not full history after trimming. Prove that retained stored documents contain all canonical live data needed to rebuild; index postings, previews, or summaries may be lossy. If a historical format omitted necessary data, that upgrade cannot be promised without another source or an earlier intermediate build.
- **Deletes, scores, sessions, and pieces:** Replaying only surviving spans may lose score-only state or recreate deleted/masked material. A migration must preserve visible semantics and administrative deletion guarantees, not merely document counts.
- **Two-index publication:** A successful Tantivy commit upgrades one index, not the application pair. Preserve the common WAL sequence and switch the pair together, including on S3 restore.
- **Hard links and cleanup:** Sharing immutable files can save space, but never share mutable WAL/control files between old and new writers. Old merges and garbage collectors must not delete migration inputs or retained reader files. Keeping a rollback copy also extends retention of its data; define purge behavior.
- **Feature finalization:** Opening a store can itself replay a log and write newer segments. “We did not send a user write” is not proof that binary rollback remains safe.

### Open points before an upgrade decision

All items below are **my inference — required proof; OPEN / not tested**:

1. Build a supported-source matrix: exact application versions, Tantivy formats, compression features, analyzer identities, WAL envelopes, and intermediate-version requirements. Decide how long readers are retained and how users identify an unsupported source before downtime.
2. Inventory canonical data in every historical format, including JSON fidelity, score records, sessions, trace numbers, pieces, cut text, delete state, and masked values. Prove a full-state rebuild without relying on a trimmed WAL.
3. Compare query answers before/after: phrase and Unicode cases, structured filters, cross-span trace predicates, scores and sums, replacements/deletes, sessions, and pagination. Expected semantic changes need explicit specifications rather than equality assertions.
4. Interrupt every state-machine step, including partial file writes, checksum-valid bad records, disk full, permission failures, and power loss around pointer replacement and directory synchronization. Test repeated resume, rollback, and source corruption without silently changing the source generation.
5. Run old-reader/new-writer and new-reader/old-writer matrices, mixed-format merges, read-only readers pinned across publication, and upgrade followed by S3 backup/restore. The old binary must refuse unsupported state before it mutates anything.
6. Measure peak disk use, memory, rebuild throughput, verification time, temporary file lifetime, and downtime on representative large stores. No upgrade cost or duration was measured here.
7. If online migration is later required, test capture of writes during the rebuild, ordered catch-up, crash-safe cutover, idempotent replay, and whether rollback can retain all writes made after cutover.

## Question 2 — a second machine takes over safely

### Systems, authority, fencing, and accepted-write loss

| System | Where authority lives; how failure is detected | What stops a paused or partitioned old writer | Recovery, lost writes, and client view |
|---|---|---|---|
| Litestream | **from the docs/source:** An application writes its local SQLite database; Litestream asynchronously replicates it. Its tips explicitly require the application/operator to prevent independent writers sharing the same replica destination. It is not a leader-election service. [S40][S40] | **from the docs/source:** No automatic cross-machine fencing guarantee is supplied by that replication workflow. **my inference:** An external ownership protocol must fence publication and coordinate the application. | **from the docs/source:** A failed machine can lose writes not yet replicated; outages make the interval larger than a configured sync period. **my inference:** Promotion/routing and retry behavior belong to the surrounding application. [S40][S40] |
| LiteFS | **from the docs/source:** Consul-backed leasing selects a primary, while FUSE enforces local primary/replica write permissions. Session loss triggers demotion/election. [S41][S41] | **from the docs/source:** The architecture discusses async replication, split-brain/divergence handling, and checksums/TXIDs rather than promising that lease expiry alone prevents every delayed local write. Handoff source transfers the lease to a connected replica. [S41][S41] [S42][S42] | **from the docs/source:** A promoted lagging replica can lack previously accepted transactions; divergent replicas can require a fresh snapshot. **my inference:** Verify catch-up and client routing separately for graceful handoff versus crash promotion; do not import a no-loss claim. |
| Quickwit | **from the docs/source:** Indexers build immutable splits. The metastore atomically publishes splits with source checkpoints; distributed deployments are directed to PostgreSQL. Ingest shard acquisition/publication uses a publish token; the inspected file-backed implementation rejects an invalid token. [S43][S43] [S44][S44] [S45][S45] | **from the docs/source:** Metastore publication validates the assignment/token; merely uploading an unreferenced split does not publish it. **my inference:** This is a metadata-authorized immutable-object design, not several writers sharing one Tantivy directory. | **from the docs/source:** Retained sources resume from checkpoints. **my inference:** Loss depends on source retention and ingestion acknowledgement mode; I did not establish a universal zero-loss promise for every ingest endpoint. Consumers can lag indexing without source loss. [S43][S43] |
| Loki ingesters | **from the docs/source:** A ring assigns replicated streams; ingesters hold recent data and use a WAL. Replay completes before readiness; WAL availability/integrity limitations are documented. Ring membership is not one exclusive writer token for an object-store directory. [S46][S46] [S47][S47] | **from the docs/source:** Replication and ring state handle placement and failure; historical transfer/handoff has been deprecated in favor of WAL-based restart. **my inference:** This architecture does not prove strict single-writer fencing for a shared mutable object. [S47][S47] | **from the docs/source:** Local WAL helps process restart, while corruption or inability to log weakens durability. **my inference:** Losing all relevant replica disks before object upload can still lose acknowledged data; a ring alone does not retain it. [S46][S46] |
| Mimir | **from the docs/source:** Classic architecture uses a replication ring and quorum writes; the ingest-storage architecture makes Kafka the durable ingestion boundary and changes ingester responsibilities. Local WAL/WBL replay is required for recovery, but does not survive loss of that disk by itself. [S48][S48] [S49][S49] [S50][S50] | **from the docs/source:** Classic replication and Kafka-backed consumption are different protocols; the ring is not a fence for one mutable S3 manifest. **my inference:** Reuse the durable-log principle, not ring membership as an exclusive ownership proof. | **from the docs/source:** The newer write path acknowledges after committing to Kafka; recovery replays from its retained position. Runbooks describe WAL corruption/repair and the potential for discarded records. **my inference:** Kafka retention and quorum settings remain part of the loss boundary. [S49][S49] [S51][S51] |
| Tempo | **from the docs/source:** Older distributed Tempo uses replicated ingesters, local WAL, and object blocks. **Version correction:** Tempo 3.0 removes ingesters; microservices mode uses Kafka with separate live-store/block-building responsibilities. [S52][S52] [S53][S53] | **my inference:** Old ingester ring behavior must not be described as the current 3.0 mechanism. In the new design, the durable Kafka log and consumer coordination replace the local-only buffer as the recovery basis. | **from the docs/source:** The 3.0 release describes acknowledgement after Kafka persistence; monolithic mode is a separate deployment path. **my inference:** Verify the exact mode and Kafka configuration before promising loss bounds. [S52][S52] |
| Kafka | **from the docs/source:** Controllers assign partition leadership/epochs. KIP-320 introduces leader-epoch checks that fence stale leaders/followers and detect truncation; its implementation is tracked in KAFKA-7395. [S54][S54] [S55][S55] | **from the docs/source:** Epoch-bearing requests allow rejection of stale leadership rather than trusting a timeout. Unclean election remains a possible data-loss choice. [S54][S54] [S82][S82] | **from the docs/source:** `acks=all` combined with `min.insync.replicas` defines a stronger acknowledgement requirement; insufficient replicas cause errors. **my inference:** Leader epochs do not make an `acks=1` local-only acknowledgement survive disk loss. Clients refresh metadata and retry after leadership changes. [S54][S54] [S82][S82] |
| etcd | **from the docs/source:** A lease-backed lock key represents ownership; lease expiration releases it. The API explicitly allows that key to participate in transaction comparisons. [S57][S57] | **my inference:** Validate ownership in the same transaction that updates authoritative metadata, or make the storage recipient enforce a monotonic token. Checking the key and then issuing an unconditional external write has a race. | **my inference:** etcd stores coordination state, not the application's missing WAL. Clients wait/retry on failed comparisons or unavailable quorum; loss still depends on where data was durable before acknowledgement. |
| Consul | **from the docs/source:** Sessions are invalidated by configured health/TTL rules; KV lock acquisition exposes `LockIndex` and session identity. A key/LockIndex/session tuple can identify successive holders. Locks are expressly advisory; lock-delay is a mitigation. [S58][S58] | **my inference:** A recipient must enforce the sequencing/ownership rule. A stale client can otherwise perform an external write after losing its session. A delay does not bound an arbitrarily long process pause. | **my inference:** Election does not replicate the store. Session loss should make the application stop or reject writes, and recovery requires an independent durable data source. |
| ZooKeeper | **from the docs/source:** Ephemeral sequential znodes implement lock/election order; loss of the owning session removes an ephemeral node and allows a successor. The recipe handles ambiguous creation with a GUID. [S59][S59] | **from the docs/source:** Kleppmann describes using ordered tokens such as ZooKeeper transaction/version numbers at the storage recipient. **my inference:** A watch notification or an ephemeral node by itself cannot cancel an already-delayed external request. [S56][S56] | **my inference:** Application data durability and retries remain separate. Persist the sequencing namespace across recovery; recreating it without a new authority generation can permit token reuse. |
| Delta on S3 | **from the docs/source:** Transaction-log publication is the commit authority. The Spark storage guide distinguishes single-driver behavior from experimental multi-cluster DynamoDB coordination; all writers must use a compatible LogStore. A separate official ingestion implementation now documents S3 conditional writes with a DynamoDB fallback. [S68][S68] [S71][S71] | **from the docs/source:** Atomic creation of a numbered log entry, or a coordinating LogStore, chooses the winning commit. **my inference:** Optimistic concurrent writers are allowed here; this is a commit-atomicity model, not a permanent single-writer lease. | **from the docs/source:** DynamoDB commit-state recovery addresses incomplete publication. A migration note documents a TTL cleanup bug in older releases. **my inference:** Failed/unknown commit responses require reconciliation; uploaded data files alone do not establish committed rows. [S68][S68] [S69][S69] |
| Iceberg on S3 | **from the docs/source:** The authoritative catalog atomically changes the table's metadata pointer. Glue uses optimistic version checks; DynamoDB catalog uses a version attribute. The AWS guide warns about SDK/locking requirements. [S33][S33] [S72][S72] | **from the docs/source:** A competing metadata update fails its catalog comparison; writers can retry from new table state. **my inference:** S3FileIO's existence does not make arbitrary catalog/file replacement atomic. | **my inference:** No lease needs to “die” for an abandoned optimistic commit; unpublished files are orphans. Readers see committed snapshots. Lost-response handling must resolve whether the catalog update committed before deleting candidate files. |
| SlateDB | **from the docs/source:** The manifest design uses writer epochs and conditional manifest publication; its WAL also needs fencing. Current initialization source explicitly writes a WAL fence and retries/rechecks conflicting allocation. [S73][S73] [S74][S74] [S75][S75] | **from the docs/source:** Fencing covers both manifest and WAL, not an epoch field attached to otherwise-unconditional writes. **my inference:** This is the closest object-store-native model for a single logical writer, but the RFC and present implementation should not be treated as identical text. | **from the docs/source:** Current write docs return a handle after buffering and provide `await_durable()` to wait for object storage. **my inference:** An application that responds before that wait chooses a different loss boundary. [S76][S76] |
| Neon | **from the docs/source:** The storage controller keeps durable placement/generation state; pageserver objects use generation-aware identities. Separately, safekeepers replicate WAL with proposer terms and persisted voting promises. [S77][S77] [S78][S78] [S80][S80] | **from the docs/source:** Generation-qualified objects and validated deletion/remote-progress handling protect against stale pageserver effects; safekeeper term checks fence an old WAL proposer. **my inference:** These are two fences at two resources, not “S3 timestamps elect a database.” [S79][S79] [S80][S80] | **from the docs/source:** WAL acknowledgement uses a quorum of safekeepers. A 2024 pageserver incident lost no data but required lengthy reassignment. **my inference:** Safe ownership and durable data do not by themselves make recovery fast. [S80][S80] [S81][S81] |

### Object-store primitives: what is supported, and since when

| Backend | Publicly established capability | Limits that affect this design |
|---|---|---|
| AWS S3 | **from the docs/source:** Conditional create (`If-None-Match: *`) for `PutObject` and `CompleteMultipartUpload` was announced **2024-08-20**. ETag compare-and-swap (`If-Match`) for those writes was announced **2024-11-25**. Strong GET/PUT/LIST consistency was announced **2020-12-01**. [S60][S60] [S61][S61] [S63][S63] | **from the docs/source:** Failed preconditions normally return 412; concurrent delete/write races can return 409 or 404. Multipart retries have specific restart requirements. A current delete marker can make conditional creation succeed again. **my inference:** Use small single PUTs for control records, never delete/reuse the authority key, and treat ETag as an opaque comparison token, not an ordered epoch or universal content checksum. [S62][S62] |
| MinIO / AIStor | **from the docs/source:** Current AIStor compatibility documentation lists both conditional headers on `PutObject` and on `CreateMultipartUpload`. It lists `CompleteMultipartUpload` as an API but does not list it in the conditional-header table. [S67][S67] | **my inference:** That table is insufficient proof of final multipart CAS or of behavior in every community MinIO release. Earliest support dates and the exact intended community/server build were **not verified**. Qualify its small-object conditional PUTs under concurrency; do not extrapolate a successful localhost check to all deployments. |
| Cloudflare R2 | **from the docs/source:** Current S3 conditional-operation documentation includes `PutObject` and `CompleteMultipartUpload`, with conditions evaluated atomically when the write commits. Its consistency documentation describes strong object consistency. [S64][S64] [S65][S65] | **from the docs/source:** The conditional-operation page discusses ambiguous writes and deletion/recreation hazards. **my inference:** Reconcile by unique operation identity after an unknown result. The page's update date is not proof of its original launch date; first availability was **not verified**. |
| Google Cloud Storage | **from the docs/source:** Native generation-match preconditions support conditional modification; `ifGenerationMatch=0` creates only if there is no live object. Metageneration checks should be paired with generation checks where relevant. [S66][S66] | **my inference:** Use generation-based CAS through a backend adapter. This does **not** establish that an arbitrary S3-compatible SDK sending AWS's write headers has equivalent behavior. Earliest support date and XML/S3 interoperability for the intended client were **not verified**. |

**from the docs/source ([Delta storage guide][S68], [AWS announcements][S60] [S61]):** The Delta storage page still contains broad wording that S3 lacks conditional creation, while AWS documents adding it in 2024. **my inference:** Treat that Delta text as a description of its documented integration and historical assumptions, not as a current capability statement about AWS S3. Verify the exact Delta/Spark/LogStore or delta-rs implementation; “Delta supports S3” does not identify the concurrency algorithm.

**from the docs/source ([Kleppmann][S56]):** A lease can expire during a process pause, and delayed requests can arrive after a new holder is active. A fencing token works only when the receiving resource rejects obsolete operations. **my inference:** A JSON field named `epoch` in an uploaded object has no enforcing power by itself. S3 does not compare that field against a separate lease object's field. The protocol must put the authoritative transition behind a real conditional operation or a transaction at the authority.

### Three designs for this store

**my inference — required definition:** “No two writers ever” should mean **no two ownership epochs can produce conflicting authoritative commits or acknowledge unprotected new writes**. No network protocol can physically stop a paused process from resuming and writing its own private disk. Private, unpublished objects can be harmless; a stale acknowledgement, pointer update, or deletion is not. If the requirement literally forbids all disk activity by a zombie, it also needs infrastructure fencing such as power/volume access revocation, with its own verified guarantees.

| Design | Authority and promotion | Backend needs | What can be lost; main cost |
|---|---|---|---|
| A. Conditional checkpoint publication with an owner/epoch | **my inference:** One authority record combines ownership, unique revision, lease metadata, and the committed checkpoint pointer. Promote or publish by CAS against its previous revision. Immutable files live under distinct writer/generation keys. The existing next-manifest conditional-create sequence can implement a similar serialization rule if its invariants are proved. | **my inference:** Linearizable conditional PUT/CAS, strongly consistent reads of authority, durable objects; listing is needed if numbered manifests are discovered by LIST. All publishers must follow the same rule. No independent lock service is necessary. | **my inference:** With local acknowledgement, every accepted write after the last remotely published checkpoint is exposed to machine loss; there is no fixed time bound during upload failure. To meet a stronger acknowledgement promise immediately, wait for the containing checkpoint to be uploaded and conditionally published before replying. That is potentially expensive. |
| B. Coordinator owns the commit pointer | **my inference:** etcd/PostgreSQL/DynamoDB or another suitable transactional service holds owner, epoch, and committed checkpoint. Lease/session timeout nominates a successor; an atomic transaction validates ownership and publishes each pointer. Data objects are immutable. | **my inference:** A durable highly available coordinator, transactional ownership validation and pointer update, non-resetting epochs, and durable object PUT/GET. Never check the coordinator then overwrite an S3 pointer outside the transaction. | **my inference:** A coordinator alone does not save local WAL. Async checkpoints have A's loss window; synchronous checkpoint acknowledgement or synchronous WAL replication is still needed. Adds an operational dependency, quorum availability, backups, and routing integration. |
| C. Fenced remote WAL before acknowledgement | **my inference:** Keep an authoritative record/history with owner/epoch, durable WAL boundary, and checkpoint pointer. Upload ordered immutable log batches, then conditionally publish the durable boundary under the owning epoch before acknowledging. New ownership is serialized through that same authority. Restore the checkpoint and replay the committed log before serving writes. | **my inference:** A proven CAS/conditional-create protocol for both WAL and metadata, or a durable replicated log/coordinator that enforces equivalent terms. Records need versioned decoding, checksums, sequence order, deduplication, and safe retention. | **my inference:** Acknowledged writes survive writer-machine loss under the remote storage/quorum durability assumptions. Unknown responses can produce committed-but-unacknowledged operations and require idempotent retry. Adds remote latency, batching, request cost, log replay, and more recovery states; no performance claim is measured. |

### How A must work to be a fence, rather than a lease-shaped race

All steps in this subsection are **my inference — proposed protocol**, not a certification of the existing implementation:

1. Read the authoritative owner, epoch, revision, and checkpoint. A missing/stale heartbeat permits an attempt to promote; it is a failure suspicion, not proof that the owner is dead. Local clock skew must affect availability only, not commit safety.
2. Claim ownership by conditionally replacing that exact authority revision with a new epoch and a unique revision nonce, preserving the committed checkpoint. Two candidates cannot both win the same comparison. Do not delete and recreate this record; do not reset epoch numbering after restoring an old coordinator backup.
3. Restore into a private directory while holding the local OS lock. Heartbeat/renew as needed, but remain unready until both indexes and required replay are consistent. Promotion should have bounded retry/backoff and a clear failure state; its timeout is not the full recovery time.
4. Upload immutable data under unique identities. Publish their complete checkpoint by comparing against an authority revision still owned by this epoch. A stale writer must not reread the successor's state and retry its own checkpoint as if still authorized. A lost response is reconciled using operation ID and resulting committed content.
5. On a failed owner check or conflicting publication, permanently fence that writer instance. Stop accepted writes and authority-changing cleanup, report the loss of ownership, and route clients toward the new owner. An old local tail must be quarantined for explicit reconciliation, not silently replayed over the new authoritative history.
6. A distinct lease key plus a mutable `latest` key is unsafe if the writer checks the former and later writes the latter unconditionally. Put ownership and publication in the same atomic update, or supply a protocol proving that every old publication path collides with a durable fence.

**my inference — numbered-manifest alternative:** The current immutable `manifest/n+1` approach is worth preserving if it passes the proof obligations. Conditional creation can serialize claim and commit without `If-Match`. Require a single contiguous successor rule, a permanent terminal fence on ownership conflict, unambiguous recovery after lost replies, and safe handling of initial creation. Epoch labels alone are not the proof. Deleting an old contested slot can let an arbitrarily delayed `If-None-Match` request create it again; readers, retries, and garbage collection must never mistake that resurrection for valid authority. A never-deleted head/high-water record or permanent fence retention can simplify the argument. This is a design hazard to test, not a reproduced bug finding against this checkout.

### Why remote durability needs its own boundary

**my inference:** In C, distinguish the **local accepted sequence**, **remotely durable committed WAL sequence**, and **indexed checkpoint sequence**. A client success must wait for the remote durable boundary required by the advertised mode. “Bytes uploaded” is insufficient when an old epoch can upload uncommitted bytes; the batch must also belong to the authoritative committed history. The new owner restores the last complete index pair and replays the committed log tail, including writes that survived remotely but were never indexed.

**my inference:** One implementable starting design uses the same CAS authority for ownership changes and publication of both the durable WAL boundary and checkpoint pointer. A writer uploads a batch, then CASes that boundary; a concurrent takeover either occurs before that commit and excludes it, or occurs after it and must replay it. This makes the linearization point explicit. Do not attach two unrelated fences to WAL and manifests and assume their ordering is correct. SlateDB's separately implemented WAL fence is a useful reference, but requires its own complete protocol if adopted.

**my inference:** Replies may be delayed after a commit that preceded takeover. Those are not new conflicting commits. The new owner must include that already-committed history, and clients need request IDs or operation-specific idempotence to handle a reply lost during promotion. Use explicit retryable errors/unknown-outcome responses while recovering or fenced; expose current epoch and durable progress. Stale routes must not quietly accept local-only success in a mode advertised as remotely durable.

### Garbage collection is another writer

**from the docs/source ([Neon remote client][S79], [generation RFC][S78]):** Neon's design treats generation-aware deletion and remote progress as separate safety concerns from uploading generation-qualified files. **my inference:** The same separation is needed here. Distinct segment key prefixes protect new files from old uploads, but an old collector can still delete shared predecessor files referenced by a successor.

**my inference:** A “check lease, then DELETE” sequence still has a pause window. For an initial takeover release, disable automatic shared-object deletion unless its protocol is proved. A stronger design authorizes deletion through committed, monotonic tombstones: successors must never reference tombstoned objects, and all retained reader/snapshot pins must have expired before deletion. Then an arbitrarily delayed DELETE remains safe. A fixed grace period alone does not fence a stalled collector or a reader paused longer than the grace period. Object lifecycle rules, versioning, and administrative prefix deletion also need to respect permanent authority and retention invariants.

### Recommendation, reasons, and risks

**my inference:** Use **A as the simplest checkpoint-based recovery mode**, extending the existing ownership/manifest machinery with autonomous supervision, readiness, client routing, and explicit loss reporting. Describe it honestly as recovery to the last remotely published checkpoint when acknowledgements remain local. It must not claim that accepted writes always survive or that the old process cannot continue private work while partitioned.

**my inference:** For the requested strong failover contract, target **C: fenced remote WAL before acknowledgement**, using the same authoritative ownership/commit history. This preserves the current local Tantivy indexes as recoverable materialized state and avoids making a complete index upload the normal durability barrier for every write. If a simpler first implementation is necessary, synchronously acknowledge A's complete remote checkpoints and measure the cost. Add B only when a coordinator's operational benefits justify that extra service; leasing by itself does not improve the loss boundary.

**my inference — principal risks:** A protocol bug can lose data despite strong S3 consistency. Legacy local-only acknowledgements, old-format JSON replay, ambiguous CAS outcomes, stale garbage collectors, and mixed-version writers are the highest-risk boundaries. Remote log batching trades latency and request cost against throughput; availability during an object-store/coordinator outage must be an explicit choice. A promise to preserve acknowledged writes requires refusing or delaying success when that durability boundary is unavailable.

### Open points before a takeover decision

All items below are **my inference — required proof; OPEN / not tested**:

1. Specify the contract: whether success means local durability, published checkpoint, or remotely committed WAL; whether reads require read-your-writes; what an unknown outcome means; what happens during a remote outage; and which disasters the durability promise covers.
2. Model/check the actual authority protocol, including initial empty-prefix claims, simultaneous promoters, every claim/publication race, counter exhaustion, no counter reuse, and readers discovering the latest complete manifest. Do not infer safety from a sequential “second create failed” probe.
3. Fault-inject arbitrary pauses before and after lease checks, upload completion, CAS, acknowledgement, cleanup authorization, and DELETE. Let the old process return after the lease and GC grace period have both elapsed. Verify it cannot change authoritative state or delete successor/reader data.
4. Qualify **each intended backend and exact SDK/server version**: conditional PUT, simultaneous CAS, multipart completion if used, GET/LIST semantics, 409/412/404 behavior, lost replies, delayed retries, versioned buckets/delete markers, proxy header handling, and conditional-request permissions. No real AWS/R2/GCS/MinIO experiment was performed here.
5. Prove remote WAL order and replay: gaps, duplicate requests, partial uploads, valid-checksum invalid JSON, source-version decoding, committed-but-unacknowledged operations, failed checkpoint publication, and log GC racing checkpoint upload. Never acknowledge a WAL batch whose authoritative reachability is unresolved.
6. Test the old machine returning with a longer divergent local tail, a reused local directory, a restored-old bucket/coordinator backup, and old application binaries. Require explicit quarantine/refusal rather than accidental replay or epoch reuse.
7. Measure recovery time as detection + promotion + download + integrity checks + WAL replay + index readiness + routing/cache warm-up. Measure cold large stores and slow object storage. No recovery-time or maximum-data-loss number is established here.
8. Measure durable-write latency/throughput/cost for synchronous checkpoints versus remote WAL batches, including sustained remote failure and backpressure. Bound local WAL/disk growth while success is blocked.
9. Test planned handoff independently: stop new writes, durably finish the accepted prefix, transfer authority, wait for successor readiness, redirect clients, and verify retry deduplication. A graceful handoff result does not prove crash/partition safety.
10. Cover lifecycle operations under the same fence: create/drop store, delete trace, purge, restore, upgrade, compaction publication, backup retention, and GC. Test old read-only snapshots and query streams crossing promotion or upgrade.

## What could not be verified

**Research record:** No runtime claim in this report was experimentally verified. The local source read is not a full concurrency audit. No throughput, resource usage, RPO (lost-write bound), or RTO (recovery-time bound) was measured.

**my inference — evidence gaps:** There is no established universal backward-compatibility or downgrade promise for Tantivy, LevelDB, Parquet implementations, or arbitrary Iceberg engines in the sources examined. Exact supported pairs and optional codecs/features need pinned-version checks. Lucene 11 material is development source, not a claim about a shipped release. Quickwit 0.7 and 0.9 migration examples must not be extrapolated to every upgrade.

**Research record:** Independent upgrade complaints were verified for ClickHouse, Quickwit, and OpenSearch, and operational failure documentation for Elasticsearch and several other systems. Concrete customer upgrade incidents were **not verified** for every other row. Absence in this report does not mean none exist. Quickwit's discussion was readable during collection but a later web-tool fetch timed out; its account was not reproduced.

**from the docs/source ([Delta issue 1830][S70], [Delta migration note][S69]):** A public concurrent-overwrite discussion describes the need for correct S3 commit coordination; the migration note identifies earlier DynamoDB TTL cleanup behavior requiring changes. **my inference:** These support testing the exact commit implementation and cleanup path, not a statement that all current Delta implementations lose data.

**Research record:** The earliest launch dates for R2/GCS/MinIO conditional support, the selected community MinIO release's full multipart semantics, a complete Quickwit ingest-v2 acknowledgement audit, and LiteFS graceful-handoff durability under arbitrary faults were **not established**. The report uses published architecture and selected source paths, not a formal proof of those products.

## Source index

**Research record:** 83 unique public sources used; all read on 2026-12-02. Local inputs below are excluded from that count. Links identify the exact pages/source files, not search-result pages. All source descriptions are **from the docs/source** at the linked location; version scope is stated alongside each.

- [S01 — Lucene IndexUpgrader][S01]. 10.3.1 API.
- [S02 — Lucene backward codecs][S02]. main source.
- [S03 — Lucene migration notes][S03]. main; Lucene 11 policy is development material.
- [S04 — Elasticsearch upgrade preparation][S04]. current docs.
- [S05 — Elasticsearch legacy upgrade API removal notice][S05]. 5.6 historical API.
- [S06 — Elasticsearch snapshot compatibility][S06]. current docs.
- [S07 — Elasticsearch Upgrade Assistant troubleshooting][S07]. current docs.
- [S08 — OpenSearch index upgrade compatibility][S08]. latest docs; OpenSearch 3 boundary.
- [S09 — OpenSearch REST upgrade routes][S09]. 3.3 source.
- [S10 — OpenSearch shard upgrade implementation][S10]. 3.3 source, upgrade method.
- [S11 — Tantivy version and format constants][S11]. 0.27.0.
- [S12 — Tantivy file footer checks][S12]. 0.27.0.
- [S13 — Tantivy old/new document-store decoding][S13]. 0.27.0.
- [S14 — Tantivy managed-file open and checksum validation][S14]. 0.27.0.
- [S15 — Tantivy changelog][S15]. 0.27.0 and historical entries.
- [S16 — Quickwit upgrade and OTEL migration guidance][S16]. main-branch docs; 0.6 to 0.7 example.
- [S17 — Quickwit 0.9 upgrade guide][S17]. main-branch docs; 0.8 to 0.9.
- [S18 — Quickwit user discussion: Journey to v9][S18]. individual production account, 2025; not reproduced.
- [S19 — ClickHouse server upgrade/downgrade guidance][S19]. current docs; may redirect to operations/update.
- [S20 — ClickHouse MergeTree format version definitions][S20]. master source.
- [S21 — ClickHouse table format-version state][S21]. master source.
- [S22 — ClickHouse ALTER and mutation persistence][S22]. current docs.
- [S23 — ClickHouse failed upgrade and detached parts report][S23]. 2024 report, 24.7/24.6; not reproduced.
- [S24 — PostgreSQL pg_upgrade][S24]. version 16 documentation.
- [S25 — PostgreSQL catalog version checks][S25]. REL_16_STABLE source.
- [S26 — RocksDB release compatibility][S26]. project wiki; redirects may use facebook organization.
- [S27 — RocksDB SST format_version options][S27]. main source.
- [S28 — RocksDB MANIFEST][S28]. project wiki.
- [S29 — LevelDB implementation and recovery files][S29]. main documentation.
- [S30 — SQLite database file format][S30]. current file-format specification.
- [S31 — Parquet file layout][S31]. current specification.
- [S32 — Parquet extensibility][S32]. current specification.
- [S33 — Iceberg table specification][S33]. observed spec: v1/v2/v3; v4 development.
- [S34 — Delta transaction-log protocol][S34]. master specification.
- [S35 — Delta feature compatibility][S35]. current documentation.
- [S36 — Delta DROP FEATURE and downgrade][S36]. 4.0+ workflow; historical implementation since 3.0.
- [S37 — Kafka rolling upgrades and protocol gates][S37]. 3.8 documentation.
- [S38 — Kafka KRaft metadata finalization and downgrade][S38]. 4.0 documentation.
- [S39 — Loki dated schema configuration][S39]. latest docs.
- [S40 — Litestream operational tips and replication limits][S40]. current docs.
- [S41 — LiteFS architecture][S41]. main architecture documentation.
- [S42 — LiteFS primary lease handoff implementation][S42]. main; Handoff/processHandoff and lease monitor.
- [S43 — Quickwit indexing and checkpoint publication][S43]. current conceptual docs.
- [S44 — Quickwit metastore configuration][S44]. main-branch docs.
- [S45 — Quickwit shard publish-token validation][S45]. pinned source f9f0477; file-backed implementation.
- [S46 — Loki WAL guarantees and limitations][S46]. latest docs.
- [S47 — Loki components and handoff guidance][S47]. latest docs.
- [S48 — Mimir ingester recovery][S48]. latest docs; classic and ingest-storage distinctions.
- [S49 — Mimir hash ring and quorum distinctions][S49]. latest docs.
- [S50 — Mimir ingest-storage architecture][S50]. latest docs.
- [S51 — Mimir operational runbooks][S51]. latest docs; WAL corruption recovery.
- [S52 — Tempo 3.0 release architecture][S52]. 3.0 release notes.
- [S53 — Tempo distributed chart ingester architecture][S53]. main chart docs; older ingester architecture, not Tempo 3.0.
- [S54 — Kafka KIP-320: leader epochs and log truncation][S54]. accepted protocol design; implementation versions discussed.
- [S55 — Kafka broker-side fencing implementation issue][S55]. resolved implementation issue.
- [S56 — Martin Kleppmann: How to do distributed locking][S56]. 2016 engineering article.
- [S57 — etcd concurrency API][S57]. 3.6 documentation.
- [S58 — Consul sessions and advisory locks][S58]. current documentation.
- [S59 — ZooKeeper lock and election recipes][S59]. 3.9.3 documentation.
- [S60 — AWS S3 conditional-create announcement][S60]. 2024-08-20.
- [S61 — AWS S3 conditional-update announcement][S61]. 2024-11-25.
- [S62 — AWS S3 conditional-write semantics][S62]. current docs.
- [S63 — AWS S3 strong-consistency announcement][S63]. 2020-12-01.
- [S64 — Cloudflare R2 S3 conditional operations][S64]. current docs; launch date not established.
- [S65 — Cloudflare R2 consistency][S65]. current docs.
- [S66 — Google Cloud Storage request preconditions][S66]. native API documentation.
- [S67 — MinIO AIStor S3 compatibility][S67]. current AIStor docs; not a pinned community release guarantee.
- [S68 — Delta storage configuration and S3 LogStores][S68]. current docs with historical S3 capability wording.
- [S69 — Delta migration guidance: DynamoDB TTL correction][S69]. historical 1.2.1/2.0.0/2.1.0 issue; fixed-version guidance.
- [S70 — Delta concurrent S3 overwrite discussion][S70]. public issue; not reproduced.
- [S71 — Kafka Delta Ingest S3 conditional-write configuration][S71]. current official project README; implementation-specific.
- [S72 — Iceberg AWS catalogs and optimistic locking][S72]. latest docs; Glue/DynamoDB catalog distinctions.
- [S73 — SlateDB manifest and writer-epoch RFC][S73]. historical design; not alone proof of current code.
- [S74 — SlateDB introduction and fencing model][S74]. current documentation.
- [S75 — SlateDB WAL fencing during writer initialization][S75]. pinned source a4ef070.
- [S76 — SlateDB write acknowledgement and durability handles][S76]. current docs; distinguish buffered from durable completion.
- [S77 — Neon storage controller][S77]. main documentation.
- [S78 — Neon generation-number RFC][S78]. pinned historical RFC; old S3 capability assumptions not current.
- [S79 — Neon generation-aware remote timeline client][S79]. main source; deletion queue and remote progress.
- [S80 — Neon safekeeper terms, quorum, and recovery][S80]. pinned source fa50421.
- [S81 — Neon pageserver outage incident review][S81]. 2024-08-21 postmortem about 2024-08-14.
- [S82 — Kafka minimum ISR and election settings][S82]. 4.0 documentation.
- [S83 — OpenSearch archived settings blocking upgrade operations][S83]. Issue 18515; 2025 user and maintainer reports, not reproduced.

### Local inputs (never sent to public services)

- [L01 — Repository instructions][L01]. Read-only local input.
- [L02 — Core instructions][L02]. Read-only local input.
- [L03 — Storage rules][L03]. Read-only local input.
- [L04 — S3 instructions][L04]. Read-only local input.
- [L05 — Product plan][L05]. Read-only local input.
- [L06 — Plan, including D25 and D97][L06]. Read-only local input.
- [L07 — Application schema version][L07]. Read-only local input.
- [L08 — Store opening and commit points][L08]. Read-only local input.
- [L09 — S3 writer and takeover][L09]. Read-only local input.
- [L10 — S3 design and as-built notes][L10]. Read-only local input.
- [L11 — Evidence and measurement lessons][L11]. Read-only local input.

[S01]: https://lucene.apache.org/core/10_3_1/core/org/apache/lucene/index/IndexUpgrader.html
[S02]: https://apache.googlesource.com/lucene/%2Bshow/refs/heads/main/lucene/backward-codecs/README.md
[S03]: https://github.com/apache/lucene/blob/main/lucene/MIGRATE.md
[S04]: https://www.elastic.co/docs/deploy-manage/upgrade/prepare-to-upgrade
[S05]: https://www.elastic.co/guide/en/elasticsearch/reference/5.6/indices-upgrade.html
[S06]: https://www.elastic.co/docs/deploy-manage/tools/snapshot-and-restore
[S07]: https://www.elastic.co/docs/troubleshoot/elasticsearch/troubleshooting-upgrade-assistant
[S08]: https://docs.opensearch.org/latest/install-and-configure/upgrade-opensearch/index/
[S09]: https://raw.githubusercontent.com/opensearch-project/OpenSearch/3.3/server/src/main/java/org/opensearch/rest/action/admin/indices/RestUpgradeAction.java
[S10]: https://raw.githubusercontent.com/opensearch-project/OpenSearch/3.3/server/src/main/java/org/opensearch/index/shard/IndexShard.java
[S11]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/lib.rs
[S12]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/directory/footer.rs
[S13]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/store/reader.rs
[S14]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/directory/managed_directory.rs
[S15]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/CHANGELOG.md
[S16]: https://quickwit.io/docs/main-branch/operating/upgrades
[S17]: https://quickwit.io/docs/main-branch/get-started/upgrade
[S18]: https://github.com/quickwit-oss/quickwit/discussions/5961
[S19]: https://clickhouse.com/docs/guides/oss/update
[S20]: https://raw.githubusercontent.com/ClickHouse/ClickHouse/master/src/Storages/MergeTree/MergeTreeDataFormatVersion.h
[S21]: https://github.com/ClickHouse/ClickHouse/blob/master/src/Storages/MergeTree/MergeTreeData.h
[S22]: https://clickhouse.com/docs/reference/statements/alter
[S23]: https://github.com/ClickHouse/ClickHouse/issues/68408
[S24]: https://www.postgresql.org/docs/16/pgupgrade.html
[S25]: https://raw.githubusercontent.com/postgres/postgres/REL_16_STABLE/src/include/catalog/catversion.h
[S26]: https://github.com/meta/rocksdb/wiki/RocksDB-Compatibility-Between-Different-Releases
[S27]: https://github.com/meta/rocksdb/blob/main/include/rocksdb/table.h
[S28]: https://github.com/meta/rocksdb/wiki/MANIFEST
[S29]: https://raw.githubusercontent.com/google/leveldb/main/doc/impl.md
[S30]: https://sqlite.org/fileformat2.html
[S31]: https://parquet.apache.org/docs/file-format/
[S32]: https://parquet.apache.org/docs/file-format/extensibility/
[S33]: https://iceberg.apache.org/spec/
[S34]: https://github.com/delta-io/delta/blob/master/PROTOCOL.md
[S35]: https://docs.delta.io/versioning/
[S36]: https://docs.delta.io/delta-drop-feature/
[S37]: https://kafka.apache.org/38/getting-started/upgrade/
[S38]: https://kafka.apache.org/40/getting-started/upgrade/
[S39]: https://grafana.com/docs/loki/latest/operations/storage/schema/
[S40]: https://litestream.io/tips/
[S41]: https://github.com/superfly/litefs/blob/main/docs/ARCHITECTURE.md
[S42]: https://raw.githubusercontent.com/superfly/litefs/main/store.go
[S43]: https://quickwit.io/docs/overview/concepts/indexing
[S44]: https://quickwit.io/docs/main-branch/configuration/metastore-config
[S45]: https://raw.githubusercontent.com/quickwit-oss/quickwit/f9f04770898828728763c891775a07e0fc3d9a0b/quickwit/quickwit-metastore/src/metastore/file_backed/file_backed_index/shards.rs
[S46]: https://grafana.com/docs/loki/latest/operations/storage/wal/
[S47]: https://grafana.com/docs/loki/latest/get-started/components/
[S48]: https://grafana.com/docs/mimir/latest/references/architecture/components/ingester/
[S49]: https://grafana.com/docs/mimir/latest/references/architecture/hash-ring/
[S50]: https://grafana.com/docs/mimir/latest/get-started/about-grafana-mimir-architecture/about-ingest-storage-architecture/
[S51]: https://grafana.com/docs/mimir/latest/manage/mimir-runbooks/
[S52]: https://grafana.com/docs/tempo/latest/release-notes/v3-0/
[S53]: https://github.com/grafana/helm-charts/blob/main/charts/tempo-distributed/README.md
[S54]: https://cwiki.apache.org/confluence/spaces/KAFKA/pages/87295403/KIP-320+Allow+fetchers+to+detect+and+handle+log+truncation
[S55]: https://issues.apache.org/jira/browse/KAFKA-7395
[S56]: https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html
[S57]: https://etcd.io/docs/v3.6/dev-guide/api_concurrency_reference_v3/
[S58]: https://developer.hashicorp.com/consul/docs/automate/session
[S59]: https://zookeeper.apache.org/doc/r3.9.3/recipes.html
[S60]: https://aws.amazon.com/about-aws/whats-new/2024/08/amazon-s3-conditional-writes/
[S61]: https://aws.amazon.com/about-aws/whats-new/2024/11/amazon-s3-functionality-conditional-writes/
[S62]: https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html
[S63]: https://aws.amazon.com/about-aws/whats-new/2020/12/amazon-s3-now-delivers-strong-read-after-write-consistency-automatically-for-all-applications/
[S64]: https://developers.cloudflare.com/r2/api/s3/conditional-operations/
[S65]: https://developers.cloudflare.com/r2/reference/consistency/
[S66]: https://docs.cloud.google.com/storage/docs/request-preconditions
[S67]: https://docs.min.io/aistor/developers/s3-api-compatibility/
[S68]: https://docs.delta.io/delta-storage/
[S69]: https://docs.delta.io/porting/
[S70]: https://github.com/delta-io/delta/issues/1830
[S71]: https://github.com/delta-io/kafka-delta-ingest
[S72]: https://iceberg.apache.org/docs/latest/aws/
[S73]: https://github.com/slatedb/slatedb/blob/main/rfcs/0001-manifest.md
[S74]: https://slatedb.io/docs/get-started/introduction/
[S75]: https://raw.githubusercontent.com/slatedb/slatedb/a4ef070bbca1c946fd057cf537a5a2dcef3dffc1/slatedb/src/wal/slatedb/writer_init.rs
[S76]: https://slatedb.io/docs/design/writes/
[S77]: https://github.com/neondatabase/neon/blob/main/docs/storage_controller.md
[S78]: https://raw.githubusercontent.com/neondatabase/neon/fa504217c61bbcaf5c512d75830564541f917f8f/docs/rfcs/025-generation-numbers.md
[S79]: https://raw.githubusercontent.com/neondatabase/neon/main/pageserver/src/tenant/remote_timeline_client.rs
[S80]: https://raw.githubusercontent.com/neondatabase/neon/fa504217c61bbcaf5c512d75830564541f917f8f/docs/safekeeper-protocol.md
[S81]: https://neon.com/blog/incident-review-pageserver-outage-in-us-east-1
[S82]: https://kafka.apache.org/40/configuration/broker-configs/
[S83]: https://github.com/opensearch-project/OpenSearch/issues/18515
[L01]: ../../AGENTS.md
[L02]: ../../crates/core/AGENTS.md
[L03]: ../../crates/core/docs/agent-storage.md
[L04]: ../../crates/s3/AGENTS.md
[L05]: ../../docs/PRODUCT.md
[L06]: ../../docs/PLAN.md
[L07]: ../../crates/core/src/span.rs
[L08]: ../../crates/core/src/store.rs
[L09]: ../../crates/s3/src/writer.rs
[L10]: ../../docs/S3.md
[L11]: ../../docs/agents/lessons.md
