# Maintained engine exceptions

Required review checklist for every upstream sync. Baseline and full provenance
are in [UPSTREAM.md](../UPSTREAM.md). The current sync decisions below identify retained, retired and newly approved
exceptions. The retired WASI exception is recorded separately. The dated review
below tracks upstream replacement candidates; no patch is removed from the
existing pinned engine merely because a newer upstream revision contains a fix.
No automatic removal or periodic monitoring is configured.

## Subqueries use names and aggregates of the outer query (2026-12-27)

A subquery in `HAVING` or `ORDER BY` can use a name from the outer select list, such as `big` in
`SELECT b, max(a) AS big FROM t GROUP BY b HAVING EXISTS (SELECT 1 FROM v WHERE x = big)`, and an
outer aggregate can be in the `WHERE` of a subquery. Both were refused, as `no such column` and
`misuse of aggregate function`. The changes:

- `OuterQueryReference::select_names` in `core/translate/plan.rs` has the names, and
  `find_select_name` in `core/translate/expr/binding.rs` uses one where no column of the same or
  a nearer query has the name. `name_a_column_in_aggregate` in `core/translate/subquery.rs` gives an
  aggregate without a column one of the outer query, such as `count(a IS NULL)` for `count(*)`. In
  the subquery, `count(*)` looks the same as the subquery's own. An aggregate of only that name, such
  as `(SELECT sum(n) FROM v)`, is still refused.
- `move_aggregate_to_enclosing_query` in `core/translate/emitter/mod.rs` gives an aggregate to the
  nearest query with its columns, at any depth, instead of always the next query.
- `PER_ROW_COLUMN` in the same file is the column name of a `SELECT` whose aggregates stay inside.
  Its name does not begin with `__romedb_`, because RomeDB treats such names as text that it has
  already rewritten.
  RomeDB runs the assignments of a document `UPDATE` in a query, and there
  `SET n = (SELECT count(d.v) FROM lookup)` must count once per row.
- `SelectPlan::aggregates_of_columns` keeps the results for subqueries inside subqueries.
- An aggregate that a subquery hands up is not added when the outer query already has it. Two
  copies of `max(a)` turned off the rule that `b` in `SELECT max(a), b` is from the row with the
  maximum, so `SELECT max(a), b FROM t HAVING (SELECT max(t.a)) > 1` returned a wrong `b`.

Keep this exception until upstream accepts these queries. The regressions are in
`sqlite/conformance/sqlite-sqltests/subquery/select-names-in-subqueries.sqltest`.

## Columns of a missing row can be NULL in an index search (2026-12-27)

An index search such as `n.x > t.id` leaves out its NULL check when the value cannot be NULL. The
engine decided that from the column alone: a primary key or `NOT NULL`. After a `LEFT JOIN`
without a match, or in a subquery of a query without rows, those columns are NULL too, and the
search then returned every row. `TableReferences::row_is_always_present` in
`core/translate/plan.rs` now has to be true as well.

Keep this exception until upstream checks the join in `is_nonnull`. The regressions are in
`sqlite/conformance/sqlite-sqltests/subquery/missing-outer-row.sqltest`.

## A WITH name means the nearest query with that name (2026-12-27)

When an inner `WITH` query had the name of an outer one, a subquery below it read the outer query,
so `WITH a AS (SELECT 1 AS x) SELECT (WITH a AS (SELECT 2 AS x) SELECT (SELECT x FROM a))` gave 1.
Other queries of this kind were refused with `circular reference`, or never ended. The changes in
`core/translate/planner.rs`, `core/translate/plan.rs` and `core/vdbe/builder.rs`:

- `find_cte_outer_query_ref_by_identifier` takes the nearest query, and a `FROM` subquery compares
  query IDs instead of names.
- A `WITH` query that is planned again only sees the names from where it was written
  (`outer_query_refs_visible_to_cte`).
- The list of `WITH` queries in progress keeps their IDs. A name in it is not a circular reference
  when a later query with that name is visible, and the right entry is removed at the end.
- `collect_from_clause_table_refs` leaves out the names that a nested `WITH` defines and follows the
  nested queries that are read. The names in a nested query that nothing reads are kept apart
  (`in_unread_ctes`), because that query is planned too. They count only when they do not make a
  circle of `WITH` queries (`cte_reads`).

One difference from SQLite is on purpose and older: in `WITH c AS (WITH c AS (SELECT 1) SELECT 2
UNION ALL SELECT * FROM c)`, SQLite takes the last `c` as a recursive read. Here it is the inner `c`.

Keep this exception until upstream does the same. The regressions are in
`sqlite/conformance/sqlite-sqltests/subquery/with-names-used-again.sqltest`.

## A filled query does not decide where its outer query runs (2026-12-27)

A query that is filled early keeps the loop number of its own subqueries. `eval_at_for_select_plan`
in `core/translate/plan.rs` read that number as a loop of the outer query, and the engine refused
the query with `all before-loop subqueries should have already been emitted`. It now looks up the
outer tables that the subquery read. Keep this exception until upstream does the same. The
regressions are the `subquery-inside-a-filled-query` tests in
`sqlite/conformance/sqlite-sqltests/subquery/materialized-with-outer-table.sqltest`.

## A materialized query waits for the tables that it reads (2026-12-27)

`WITH ... AS MATERIALIZED` queries are filled before the loops of the query that uses them. The
engine did this for every such query inside a `FROM` query, also when it read a column of a table
whose loop had not started. The program then had no cursor for that table, and the engine ended
with `No index cursor found for table`. `pre_materialize_multi_ref_ctes_in_tables` in
`core/translate/subquery.rs` now leaves such a query for its own place inside the loop, where
`emit_from_clause_subqueries` fills it. `plan_reads_outer_tables` in `core/translate/plan.rs`
finds them.

Keep this exception until upstream does the same. The regressions are in
`sqlite/conformance/sqlite-sqltests/subquery/materialized-with-outer-table.sqltest`.

## Columns beside one min() or max() come from its row (2026-12-27)

SQLite documents that a column outside aggregates takes its value from the row with the smallest
or largest value when the query has exactly one `min()` or `max()`. The engine took the first row
of each group, so "the latest post of each author" gave the title of another post.
`ColumnSourceRow` in `core/translate/aggregation.rs` now decides for each row whether the columns
take their values from it, with and without `GROUP BY`. Such a query does not use the in-memory
`GroupTable`, which keeps the columns of the first row.

Without `GROUP BY`, `HAVING` read its columns after the last row, where they are NULL. Those
columns, and the ones that subqueries read there, are now kept in
`TranslateCtx::columns_after_aggregation`.

A correlated subquery that is a result column of its own ran once per row, so it never ran when no
rows matched and gave NULL instead of its own value, such as 0 for `count(*)`. As `x IN (SELECT
...)` it read a cursor that was never opened and panicked, which stopped apps with `openEmbedded`. It now runs once,
after the last row, with the kept columns (`assign_select_subquery_eval_phases` in
`core/translate/subquery.rs`).

Keep this exception until upstream returns the same values as SQLite. The regressions are in
`sqlite/conformance/sqlite-sqltests/groupby/columns-from-min-max-row.sqltest` and
`having-without-group-subquery.sqltest` in the same folder, and in
`sqlite/conformance/sqlite-sqltests/subquery/beside-aggregate-without-rows.sqltest`.

## UNION, INTERSECT and EXCEPT as one value and in EXISTS (2026-12-27)

`(SELECT ... UNION SELECT ...)` as a value and in `EXISTS` was refused. `get_subquery_parser` in
`core/translate/subquery.rs` now accepts it, and each part writes its row where a plain subquery
does. `LIMIT` and `OFFSET` of a `UNION ALL` also count the row of a part that has aggregates and
no `GROUP BY` (`emit_ungrouped_aggregation`; such a part does not use `emit_simple_count`).
Before, `LIMIT 1` could return two rows.

Keep this exception until upstream accepts these queries. The regressions are in
`sqlite/conformance/sqlite-sqltests/subquery/compound_select_as_value.sqltest`.

## Commits write into space that the MVCC log already has (2026-12-27)

Each commit made the log file longer, so its sync wrote the data and the new file size: two
flushes of the disk. With `Connection::set_mvcc_log_writes_zeros_ahead`, a small commit that
reaches the end of the file also writes 64 KiB to 1 MiB of zeros, and the next commits write over
them. Recovery stops at the zeros as at a torn tail, so earlier versions read such a file too.
On Linux, `core/io/unix.rs` syncs with `fdatasync`, which leaves out the file times.

It is off by default. `Database::open_mvcc` and `create_mvcc` turn it on. RomeDB Cloud uses the
file size as the end of the log and opens databases in another way, so it must stay off there.

Keep this exception until upstream does not change the log size at each commit. The regressions
are the `zeros` tests in `core/mvcc/persistent_storage/logical_log.rs`.

## Subqueries after grouping read columns that are not selected (2026-12-26)

A subquery in `HAVING` or `ORDER BY` of a grouped query runs once per group, after the rows were
read. When it read a column that the query does not select, it read a cursor that was already at
the end, so `HAVING EXISTS (SELECT 1 FROM o WHERE o.d = t.d)` found no groups.
`find_columns_read_by_grouped_output_subqueries` in `core/translate/plan.rs` now collects those
columns, also from nested and `FROM` subqueries. `GROUP BY` stores them with
each group, and `Resolver::values_of_group` in `core/translate/emitter/mod.rs` gives the stored
values to the subqueries at any depth.

Keep this exception until upstream returns the right groups. The regressions are in
`sqlite/conformance/sqlite-sqltests/groupby/subqueries-after-grouping.sqltest`.

## GROUP BY without sorting every row (2026-12-26)

`GROUP BY` sorted all rows by key before it added them up. For `count`, `sum`, `total`, `avg`,
`min` and `max` without `DISTINCT` and with ordinary comparisons, `plan_group_table` in
`core/translate/group_by.rs` now keeps one row per group in a `GroupTable`
(`core/vdbe/group_table.rs`), found by key. The groups are sorted at the end, so the result
order is the same. When 16,384 groups are held (1,024 with `min` or `max`), rows of further
groups go through the sorter as before. The opcodes are `GroupTableOpen`, `Enter`, `Add`, `Next`
and `Take`.

Aggregates are then computed while the rows are read. A query that can end before the last
group, because of a `LIMIT` or because it is a subquery, still sorts first when an aggregate
argument can fail, so that a row it never needed does not fail it.

Keep this exception until upstream groups without sorting. The regressions are in
`sqlite/conformance/sqlite-sqltests/groupby/group-in-memory.sqltest`.

## Cursors look up their table once (2026-12-26)

Three lookups in `core/mvcc` ran for each cursor or row and now run once or directly:

- `MvccLazyCursor::btree_readable` keeps the result of `is_btree_allocated` for a scan.
- `MvStore::tables_with_root_page` finds the tables of a root page. Opening a cursor read
  every table of the database before.
- `SortableIndexKey::compare` compares two columns directly.

Keep this exception until upstream does the same. The regression for the page lookup is
`mvcc_btree_read_dual_gate` in `core/mvcc/database/tests.rs`.

## Optimized builds keep hash joins in memory (2026-12-26)

Any build with debug assertions gave a hash join 32 KB, so that tests write to disk often. The
RomeDB packages keep assertions on, so every larger join wrote its rows to temporary files.
`core/build.rs` now sets `small_hash_join_memory` only for builds without optimization; other
builds have the 64 MB of a release build. A join of 100,000 rows without an index went from
347 to 206 ms.

Keep this exception while the packages are built with assertions.

## The step meter takes 64 steps at once (2026-12-26)

`take_vm_step_in_loop` in `core/vdbe/mod.rs` takes 64 steps from the `ExecutionMeter` and gives
the unused ones back before the caller sees the meter. Close to a limit it takes one at a time,
so a statement stops at the same step as before.

This belongs to the execution meter of this fork. The regression is
`step_limits_are_exact_in_long_statements` in `romedb/tests/tests/execution_meter.rs`.

## Small full-text segments use little memory (2026-12-26)

`build_segment` in `core/index_method/fts/mod.rs` gave each segment writer 64 MiB, whose word
table alone is 4 MiB that is cleared and read for one inserted document. `segment_memory_budget`
now gives 16 bytes for each byte of text, from 256 KiB to 64 MiB. The writer also starts no
helper thread to compress stored fields.

Keep this exception until upstream sizes the writer by the text.

## Smaller costs for each statement and page (2026-12-26)

- `PageCache::needs_spill` stops counting when it has found enough pages.
- `op_string8` leaves a register that has the same text already.
- `debug_validate_cells_core` in `core/storage/btree.rs` reads the page type and limits once for
  the page. It makes the same checks for each cell.
- The SQL lexer and `blob_literal_bytes` in `sqlite/parser` read each hexadecimal digit
  directly.

None changes a result. Drop each one when upstream changes the same code.

## Scalar functions borrow their arguments (2026-12-26)

`op_function` in `core/vdbe/execute.rs` copied every argument of an extension function into new
memory and freed it after the call. RomeDB reads the fields of a document through such
functions, so a query that groups by one field and averages another copied each document three
times.

`with_lent_values` in `extensions/core/src/types.rs` now builds the arguments from the registers:
text and blobs point at the memory of the row. A function receives them as `*const Value` and
could never keep or free them, so nothing changes for an extension. Aggregate functions still
get copies.

Keep this exception until upstream lends arguments. The regression is
`lent_values_read_like_owned_ones_and_keep_the_memory_of_the_caller` in
`extensions/core/src/types.rs`, which needs the feature `core_only`.

## Scans skip the version lookup when no row has versions (2026-12-26)

A scan of an MVCC file asks for each B-tree row whether a newer version hides it.
`query_btree_version_is_valid` in `core/mvcc/database/mod.rs` now returns at once for table rows
when `MvStore::rows` is empty, which is the state after a checkpoint. Before, each row looked
its key up in an empty skip list.

Keep this exception until upstream does the same. The tests in `core/mvcc` cover the rows that
have versions.

## A statement tells which index it uses (2026-12-26)

`Statement::queries_index_method` and `Statement::seeks_index` in `core/statement.rs` read the
compiled program. Text searches and graph queries check that their index is used before they
run. They compiled each statement a second time as `EXPLAIN QUERY PLAN` for that.

Keep this exception until upstream offers the same. The regression is
`statements_tell_which_index_they_use` in `romedb/frontend/src/meter.rs`.

## BEGIN does not create an unused temp database (2026-12-26)

`BEGIN IMMEDIATE`, `EXCLUSIVE` and `CONCURRENT` open a transaction on every open database, and
`op_transaction_inner` in `core/vdbe/execute.rs` created the temp database for it when there was
none: a directory, three files and two syncs. RomeDB Cloud uses a new connection for each
request, so every write paid that, about 10 ms on this computer's disk.

The step is now skipped when no temp database exists and the statement itself does not write to
it. The first statement that uses a temp object creates the database and starts its
transaction, as after a plain `BEGIN`. The bytecode is unchanged.

Keep this exception until upstream does the same. The regression is
`test_begin_does_not_create_an_unused_temp_database` in `core/connection.rs`.

## A read that ends does not refuse a write (2026-12-24)

A transaction is `Preparing` for a moment while it commits, also when it wrote nothing. A
write that started in that moment failed with `Busy`, because `acquire_exclusive_tx` in
`core/mvcc/database/mod.rs` refuses a new writer while another transaction prepares. The
embedded client runs reads beside its writer, and about one write in 1,000 failed with
`RDB_BUSY` while reads overlapped.

A transaction that commits without a changed row or header now sets `ends_without_writes`
before it becomes `Preparing`, and `has_preparing_tx_other_than` does not count it. Such a
transaction changes nothing that a writer could conflict with. Transactions with writes,
and the snapshot of a checkpoint, are handled as before.

Keep this exception until upstream lets a write start while a read-only transaction ends.
The regressions are `test_write_starts_while_a_read_only_transaction_ends` in
`core/mvcc/database/tests.rs` and `reads_that_end_do_not_refuse_writes` in
`romedb/tests/tests/shared_reads.rs`.

## Full-text merges keep room for new segments (2026-12-24)

A statement that leaves more than `PRAGMA fts_merge_threshold` segments (32) merges the
smallest size layer that holds two of them. When larger segments nearly filled the limit,
that freed almost no room, so almost every insert started another merge.

`clean_segments_to_merge` in `core/index_method/fts/mod.rs` still starts with that layer.
If the merge would leave less than a quarter of the limit free, it also takes the next
smallest segments, until half of the limit is free. At the limit of 32, two merges are
then at least nine inserts apart. Segments over 1 GiB are still never merged for their
size, so an index with more than 24 of those can merge more often. The file format does
not change.

Measured with 1,500 single inserts into an index of each size, two rounds on one computer,
medians and maximums in milliseconds:

| Articles | Merges | Median | p95 | Slowest |
|---|---|---|---|---|
| 40,000 | 197 to 118 | 11.1 to 10.9 | 24.6 to 24.4 | 117 to 306 |
| 45,000 | 273 to 102 | 11.4 to 11.1 | 25.3 to 24.4 | 120 to 372 |
| 50,000 | 701 to 103 | 13.3 to 10.9 | 27.0 to 24.3 | 112 to 508 |
| 55,000 | 451 to 103 | 11.3 to 11.1 | 28.7 to 25.1 | 958 to 614 |

In the first 400 inserts at 55,000 articles the merges go from 399 to 25, and the median
from 23.3 to 11.8 ms. The merges do not change at 20,000, 30,000, 35,000, 60,000, 65,000,
70,000 and 80,000 articles, where enough room was left.

The insert that also merges larger segments is slower than any other, about 110 ms for
each megabyte. There was one in those 1,500 inserts. The old rule makes such a merge
later, and it is larger. In a simulation of 100,000 single inserts after 50,000 articles,
the largest merge goes from 6.8 to 3.1 MB, all merges together from 819 to 496 MB, and
the merges over 1 MB from 9 to 15.

The website benchmark (three alternating rounds, medians) shows `insert` at 11.8 and 11.5
ms, its p95 at 24.9 and 22.7 ms, and `insert 16 at once` at 369 and 409 a second. Those
two differ by less than the rounds do.

Keep this exception until upstream leaves room after a merge. The regressions are
`single_inserts_never_merge_more_often_than_every_ninth_time` and the three `merge_takes_`
and `merge_never_takes_` tests in `core/index_method/fts/tests.rs`, and
`fts_auto_merge_stays_rare_when_large_segments_fill_the_limit` in
`tests/integration/index_method/mod.rs`, which had 39 merges in 40 inserts before.

## Inserts of one transaction share a full-text segment (2026-12-23)

Each statement that wrote to a full-text index built one Tantivy segment when it ended.
Sixteen callers whose inserts share one commit paid for sixteen segments, although the
commit itself was shared.

A statement inside an explicit transaction now leaves its documents in memory when all it
did to index methods was add rows. The connection writes them as one segment before:

- `COMMIT`, or the `RELEASE` that commits;
- a statement that reads, deletes from, optimizes, creates or drops an index-method index,
  changes the schema, or runs a trigger or foreign key action;
- the next statement, once 1,000 documents or 8 MiB of text wait.

An autocommit statement is as before. So is the file format. The parts are:

- `core/index_method/mod.rs`: `hold_statement_rows`, `held_rows`, `take_held_rows`,
  `receive_held_rows` and `write_held_rows`. The defaults hold nothing.
- `core/index_method/fts/mod.rs`: `held_docs`. Each document has the time it was added and
  the time it was written, counted in savepoints. `ROLLBACK TO` drops the documents added
  after its savepoint, and makes documents written after it wait again.
- `core/connection.rs`: `write_held_index_rows` and `savepoint_clock`.
- `core/vdbe/execute.rs`: `must_write_held_index_rows_first`, and the calls in `halt`,
  `op_transaction_inner`, `op_auto_commit` and `op_savepoint`.

No statement savepoint protects the write, so the transaction is marked as one that can
only roll back until the write is complete. A failure therefore never commits rows without
their index entries. Most errors roll the transaction back, as they do for any statement.
After an error that keeps it open, such as `Busy`, `COMMIT` rolls back and `ROLLBACK TO` an
earlier savepoint recovers.

What a caller can notice: an error while building a segment is reported by the `COMMIT`,
`RELEASE` or search that writes it, not by the insert. A search returns
`StatementsInProgress` if documents wait while another write statement of the same
connection is suspended between two rows. The execution meter charges each insert as
before, because it counts rows at the insert opcode and never counted segment rows.

Keep this exception until upstream builds one segment for the inserts of a transaction.
The regressions are the tests named `fts_inserts_of_one_transaction_share_a_segment` to
`fts_search_while_an_insert_is_suspended_reports_statements_in_progress` at the end of
`tests/integration/index_method/mod.rs`, `fts_shared_segment_resumes_at_every_yield` and
`fts_transaction_cannot_commit_after_its_shared_segment_failed` in
`core/vdbe/statement_lifecycle_tests.rs`, and
`text_documents_of_requests_together_share_one_segment` in
`romedb/tests/tests/requests_together.rs`.

Measured with the website benchmark (50,000 articles, three alternating rounds on one
computer, medians): `insert 16 at once` went from 135 to 396 inserts a second. `insert`
went from 10.3 to 10.9 ms, and `insert p95` from 22.3 to 22.7 ms. The other scenarios did
not change beyond noise.

The slower `insert` comes from how often segments merge, not from the insert itself. More
than 32 visible segments start a merge, and `auto_merge_candidates` takes only the
smallest size group. An index build now holds the rows of several statements, so it leaves
other segments than before: 28 instead of 24 for these 50,000 articles. Fewer new segments
then fit between two merges. In 1,500 single inserts that made 702 merges instead of 230,
and a median of 11.9 to 13.1 ms instead of 10.7 to 11.2 ms. At other index sizes the count
goes either way: 20,000 articles gave 19 merges instead of 41 in 400 inserts, and 80,000
gave 21 instead of 66. The worst size measured was 55,000 articles, where 32 segments were
left and almost every insert merged: a median of 21.8 ms instead of 11.7 ms. Away from the
limit a single insert costs the same as before. The entry above changes the merge rule.

## Change counters can be reset (2026-12-23)

`Connection::reset_change_counters` in `core/connection.rs` is an addition. It makes
`last_insert_rowid()`, `changes()` and `total_changes()` read as on a new connection.
`romedb serve` keeps its request connections open between requests and calls it before
each one, so that a request cannot read the counters of the request before it.

Keep this exception while a RomeDB host shares a connection between callers. The
regression is `requests_reuse_a_connection_that_keeps_nothing_of_the_request_before` in
`romedb/service/src/lib.rs`.

## The progress handler is consulted before a statement ends (2026-12-23)

RomeDB checks its cancellation tokens in the progress handler. It asked for the handler at
every instruction, so that a statement of a few instructions also stops, and each check
reads the clock. That took 27% of a `GROUP BY` over documents and 43% over typed rows.
RomeDB now asks for it every 32 instructions.

`Program::check_before_halt` in `core/vdbe/mod.rs` consults the handler once more when a
statement reaches `Halt` and instructions ran since the last time. Without it a statement
shorter than the interval, or one whose last instruction was slow, commits after its
deadline. A handler with an interval of 1 is called as before.

Keep this exception while RomeDB cancels through the progress handler with an interval
above 1. The regressions are the RomeDB tests
`expiry_after_mutation_restores_native_and_collection_writes_and_indexes` (a native
function that outlives its deadline in a one-row write) and
`cancellation_tokens_interrupt_sources_and_preserve_retry_and_transaction_state`.

## Column reads stop at the page when they can (2026-12-23)

The column instructions read a row through `CursorTrait::record_payload`, which reads
every overflow page of the row, also for a column that lies in front of the large one.
A vector index keeps its graph as one BLOB beside a short generation token, and every
search reads the token. With 4,000 vectors of 384 components that read took a third of
the search, and it grows with the index.

`CursorTrait::record_payload_columns` takes the number of leading columns that the caller
decodes. `BTreeCursor` returns the part of the row on its page when those columns lie
whole in it, and reads the whole row otherwise. The MVCC cursor asks its B-tree cursor
when the row is there. The payload that is returned can end after the wanted columns, so
only `op_column` and `op_column_range` use it.

Keep this exception until upstream reads a leading column without the overflow pages. The
regression is `short_columns_of_a_wide_row_are_read_without_its_overflow_pages` in
`core/mvcc/database/tests.rs`: a TEXT column in front of a 1 MiB BLOB is read with fewer
than 32 pages, and a column after the BLOB still reads the whole row.

## Small ephemeral tables stay in memory (2026-12-23)

`op_open_ephemeral` in `core/vdbe/execute.rs` makes a directory and a file on disk for
every ephemeral table, and removes both when the statement ends. The table writes its
first page at once, and the rest of a small table stays in its page cache, so most of
these files never hold more than one page. A `RELATE` runs `UPDATE ... RETURNING` once
for each endpoint, and `RETURNING` uses an ephemeral table. In a profile of 250 edges in
one commit, making and removing these directories took 44% of the time.

`TempFile::in_memory_while_small` in `core/io/mod.rs` keeps the content in memory up to
64 KiB and then moves it to a file made as before. `temp_store`, sorters and hash tables
are unchanged. Nothing about durable files changes.

Keep this exception until upstream opens an ephemeral table without a file. The
regression is `a_temporary_file_moves_to_disk_only_when_it_is_large` in `core/io/mod.rs`.

## Index seeks compare the columns on the page first (2026-12-18)

`indexbtree_move_to_inner` and `indexbtree_seek_impl` in `core/storage/btree.rs` compare
the cells of a page with the seek key. Upstream reads the whole payload of a cell that
has overflow pages before each comparison. An FTS backing index stores rows of
`(path, chunk_no, bytes)` with 512 KiB of `bytes`, so every comparison of a seek read 128
overflow pages to compare a path of about 50 bytes. On the file of the entry below, with
that entry's change in place, one `search::text` still read 1,183 overflow chains, 377 of
them in seeks.

`BTreeCursor::local_payload_orders_cell` now counts the compared columns that lie whole
in the part of the payload on the page. When all of them do, or when those that do
already differ from the key, the comparison uses the bytes on the page and reads no
overflow page. A comparison stops at the first column that differs, so its result is the
same. When the columns on the page are equal to the key and more columns follow, the
overflow pages are read as before. This applies to every index, not only to FTS backing
indexes.

The file reads of the first search went from 421.8 MB to 353.3 MB, for 346.9 MB of
distinct pages. With both changes, the first search in a new process took 2.5 to 2.9 s
instead of 4.3 to 5.2 s when the file was not in the operating system's cache, and 1.03 s
instead of 2.64 s when it was.

Keep this exception until upstream compares an index cell without reading overflow pages
that the comparison does not need. The regression is
`index_seek_on_leading_columns_reads_no_overflow_page` in `core/storage/btree.rs`: a seek
over 40 rows with 64 KiB blobs reads fewer pages than one overflow chain (16 pages) for a
key of the leading column, and fewer than two chains for a key that also has an empty
blob; without the change the first seek reads 82 pages.
`index_seek_over_cells_with_overflow_matches_sorted_rows` checks 3,000 seeks of the four
range kinds, with keys of one to three columns, against a sorted list of 300 rows whose
text and blob columns end before, at and after the part of the payload on the page.

## FTS opens take their segments from the cached searcher (2026-12-18)

`chunk_load_state` in `core/index_method/fts/mod.rs` decides which segments an open of
the index must read from the backing B-tree. Upstream looks only in the cache of segment
bytes, which keeps at most 192 MiB (`FTS_MAX_RETAINED_CACHE_BYTES`). When the index is
larger than that, every statement reads the segments that the cache dropped again, and
then finds a cached searcher for the same segment set and throws the new copy away. The
cached searcher already holds those bytes, because its Tantivy directory reads them.

Measured on a 1.95 GB RomeDB file with 400,000 documents and a 347 MB index in 30
segments: each open after the first read 11 or 17 of the 30 segments again, and one
`search::text` opens the index four times. The first search in a new process read
1,000 MB from the file for 346.9 MB of distinct pages, and each later search read 760 MB
(about 1.8 s with the file in the operating system's cache).

A searcher cache entry now also keeps the `SegmentData` of its segments
(`SearcherCacheEntry::resident_segments`), and `chunk_load_state` takes a segment from
there when the byte cache does not have it. The entry held the file bytes before, through
its `Index`; it now also keeps the document identities of its segments. The peak memory
of the measured search went down, from 872 MB to 402 MB, because no segment is loaded
twice. `SearcherCache::purge_segments` drops the entries of a rolled-back transaction as
before, so a segment that was never committed cannot come back.

With this change the first search reads 421.8 MB and each later search reads 3.7 MB;
21 searches for one word in one process took 1.24 s instead of 9.45 s (this number
includes the seek change above).

Keep this exception until an upstream open reuses the segments of a cached searcher, or
upstream no longer loads every segment before a search. The regression is
`fts_search_does_not_reload_segments_that_the_cached_searcher_holds` in
`tests/integration/index_method/mod.rs`: with a retained-bytes budget of one byte, a
second search over more than one segment reads no segment (without the change the count
of loaded segments goes from 6 to 12).

## Unit tests remove only their own database from the registry (2026-11-25)

Test-only backport of upstream `c7588f403` (2026-10-18, upstream issue #9575); no engine
code changes. The test helpers `MvccTestDbNoConn::restart_result` and
`force_close_for_artifact_tamper`, eight more tests in `core/mvcc/database/tests.rs` and
twelve in `core/multiprocess_tests.rs` called `DATABASE_MANAGER.lock().clear()`, which
empties the registry of open databases for every test in the process. When that ran
between two opens of one file in another test, the second open built a second `Database`
with its own `MvStore`. `attached_reader_does_not_pin_read_mark_until_checkpoint_gate_is_available`
failed this way in 3 of 3 runs of the `mvcc::` filter on 8 threads: its reader's
`ATTACH` did not see the writer's checkpoint lock and read a row instead of returning
Busy, and the unwind then failed the `dirty pages should be empty for read txn` assert in
`core/storage/pager.rs` and aborted the test process. The tests now call
`remove_file_from_database_registry(path)` (`#[cfg(test)]` in `core/database.rs`), which
removes only their own file. The conflict on cherry-pick was context only: upstream tests
that we do not have. Clearing the registry just before the reader's `ATTACH` makes the test
fail alone on one thread with the same two panics. With the backport, the `mvcc::` filter
passed 3 of 3 runs on 8 threads (519 tests), and `cargo test -p turso_core --lib` on 8
threads passed 2,523 tests.

Drop this entry at the first upstream sync that contains `c7588f403` (upstream main has it;
Turso 0.8.4 does not). On a sync before then, check that no new test in `core/` clears the
whole registry: `grep -rn "manager.clear()\|DATABASE_MANAGER.lock().clear" core` should
find only `clear_database_registry` (simulator feature). The check is
`cargo test -p turso_core --lib mvcc:: -- --test-threads 8`.

## MVCC commit scans its write set for schema rows once (2026-11-13)

`step_build_log_record` in `core/mvcc/database/mod.rs` builds a commit's log record in
batches of `MVCC_COMMIT_BATCH_SIZE` (1,024) write-set entries and yields between batches.
Upstream recomputes, at the start of every batch, which B-trees the transaction created
and dropped or removed from `sqlite_schema`: it reads every write-set entry to find
`sqlite_schema` rows. That made the step quadratic. A RomeDB Cloud big commit of 1,000,000
indexed rows (2,000,000 entries, two passes of about 1,950 batches) spent 103.6 s between
COMMIT and its log record, against 4.4 s for 300,000 rows.

The two sets are now computed on the first call and kept in
`BuildLogRecordCtx::schema_btree_changes` until the record is built. The yield point
`CommitYieldPoint::BuildLogRecordSchemaScan` marks each computation for tests. Both
passes and their yields are unchanged.

Keep this exception until upstream stops recomputing the schema sets on every batch. On a
sync, check that `step_build_log_record` still reads `schema_btree_changes` and that a new
upstream use of the write set at the top of the step does not scan it again. The
regression is `test_build_log_record_scans_the_write_set_for_schema_rows_once` in
`core/mvcc/database/tests.rs` (6 scans without the change, 1 with it), with
`test_build_log_record_yields_for_large_write_set` unchanged.

## MVCC log-byte budget (2026-11-12)

RomeDB Cloud caps the MVCC logical log of one commit at 1 MiB. Upstream has no way to
see that a transaction is too big before it commits: Cloud only finds out in `log_tx`,
after the commit has its timestamp, and must then fence and restart the session. The
execution meter now counts an estimate of the logical-log bytes of the rows a statement
writes and can stop the statement before COMMIT.

`core/execution_meter.rs` adds `ExecutionLimits::max_log_bytes` and the snapshot fields
`log_bytes` and `log_bytes_budget_exhausted`. `op_insert`, `op_delete`, `op_idx_insert`
and `op_idx_delete` in `core/vdbe/execute.rs` call `ProgramState::record_log_write` in
`core/vdbe/mod.rs` after each row they write through an MVCC cursor (`is_mvcc()`). The
estimate for one row is 10 bytes plus the key and the record: the rowid varint and the
record for a table insert, the rowid varint for a table delete, and the index key record
for an index insert or delete. When the connection writes portable logical changes (RomeDB
Cloud sets a commit tag, which turns them on), a table delete also adds the length of the
extension that the commit writes with it: the primary key record and the rowid, built by
`portable_delete_extension_len` in `core/mvcc/portable_logical.rs` with the same encoder as
`portable_delete_op_extension_for_row_version`. For a document, whose primary key is the
record id, this is about 100 bytes. Writes to temporary tables (for example the rowid list
of an UPDATE that changes the index it scans, or RETURNING rows) and to databases
without MVCC are not counted. When the estimate passes the limit, the meter marks the
budget as spent and the statement stops with `LimboError::Interrupt`, like the mutation
budget. It is an ordinary statement error, before COMMIT: an autocommit statement rolls
back, an explicit transaction stays open for the caller to roll back, and the connection
stays usable. Without a meter, or with `max_log_bytes` set to `None`, nothing
changes. The counter keeps the bytes of rolled-back work and of rows written more than
once in one transaction, so it can be larger than the commit. It does not count the
frame header, trailer and transaction metadata of the commit (a few hundred bytes), nor
the identity record that a portable `sqlite_schema` delete carries.

In an explicit MVCC transaction, a statement that writes without a statement savepoint
(for example `UPDATE t SET v = v + 1` with no constraint to check) keeps the rows it wrote
before the interrupt until ROLLBACK, and a COMMIT fails with `cannot commit - an unfinished
write statement was abandoned` and rolls the transaction back. This is the existing
behavior for any interrupted writer, the mutation budget too. Callers roll back; RomeDB's
`write_metered` already undoes the statement through its savepoint.

Keep this exception until upstream can limit the logical-log size of a transaction
before its commit. On a sync, check that the four opcodes still call
`record_log_write` after the cursor write, and that the estimate still covers the op
format written by `serialize_op_entry` in
`core/mvcc/persistent_storage/logical_log/serializer.rs`. The regressions are
`log_byte_budget_interrupts_update_before_commit`,
`log_byte_budget_not_reached_commits_normally`,
`log_byte_estimate_is_close_to_logical_log_growth`,
`log_bytes_skip_temporary_tables_of_update` and `log_bytes_stay_zero_without_mvcc` in
`core/mvcc/database/tests.rs`, and
`log_byte_budget_rolls_back_mvcc_writes_and_keeps_caller_transaction` and
`document_log_byte_estimate_covers_logical_log_growth` in
`romedb/tests/tests/metered_writes.rs`.

## MVCC exact seeks over shadowed B-tree rows (2026-11-12)

On an MVCC file, a B-tree row or index entry is shadowed when a newer version of it is in
memory, after an update or a delete that is not checkpointed yet. A seek that reached a
shadowed B-tree row moved on, and kept moving while rows were shadowed. After an update of
every row, each lookup read the rest of the table, so a statement with one lookup per row
became quadratic. With the debug CLI, `UPDATE items SET price = price + 1` over 5,000 rows
with an index on `price` took 89.6 s after an earlier update of those rows and 3.9 s
without one, and inserting 1,500 rows that reuse `UNIQUE` values the rows had just changed
took 33.9 s. Cloud folds only at about 4 MiB of log, so such rows are common there.

Two changes in `SeekBtreeState` of `MvccLazyCursor::seek_btree_and_set_peek` in
`core/mvcc/cursor.rs`:

- An exact rowid seek stops at its row. This is upstream `d94a7d320` and its follow-up
  `4813f6096`, merged upstream on 2026-11-04 after our 0.8.3 base, in one commit. Our
  `query_btree_version_is_valid` returns `bool`, not `Result`, so the backport has no `?`
  there.
- Ours: an exact index seek (`eq_only` with `SeekKey::IndexKey`) moves the B-tree one entry
  at a time in `AdvanceBTree`, and `CheckRow` ends it at the first entry whose key differs
  from the seek key (`past_equal_index_keys`). It still steps over shadowed entries that
  have the seek key, because a key prefix can match several entries. UNIQUE checks
  (`NoConflict`), `IdxDelete` and foreign key checks use these seeks.

After both: the update above took 4.0 s, and the 1,500 inserts 1.26 s (3,000 inserts went
from over 150 s to 2.68 s).

Not changed: a range seek still walks every shadowed entry, in `_advance_btree_forward`,
which has upstream's FIXME about it. An equality lookup on an index that is not UNIQUE is a
`SeekGE` without `eq_only` and an `IdxGT`, so after every indexed value changed,
`SELECT count(*) FROM items a JOIN items b ON b.price = a.price` over 1,500 rows took 41 s.
A checkpoint ends it (0.24 s after `PRAGMA wal_checkpoint(TRUNCATE)`). Upstream main
`f0f47f6f7` (2026-11-12) has the same walk.

Drop the backport at the first upstream sync that contains `2c837d49a`. Keep our index seek
change until upstream stops exact index seeks at the end of their key; it is a candidate
for an upstream PR. The regressions are `test_exact_rowid_seek_over_shadowed_btree_rows`
(upstream's) and `test_unique_check_over_shadowed_btree_index_entries` in
`core/mvcc/database/tests.rs`. Without our change the first insert of the second test took
158 B-tree steps; with it, every insert takes at most 8.

## FTS typo words (2026-11-11)

Upstream FTS reads `databse~1` as the words `databse` and `1`, because the lenient grammar
keeps `~1` inside a word. `core/index_method/fts/prefix.rs` now treats a word that ends in
`~1` or `~2` (`typo_word`) as a typo query, built by `Expander` like a prefix. The word is
analyzed with the index's analyzer; its length without the stemmer sets the distance
(`allowed_typos`: 1 from 4 characters, 2 from 8). `FuzzyTermQuery::automaton` streams each
segment's term dictionary for the words within the distance, with a swap of two
neighboring characters counted as one edit, and the 64 in the most documents are kept.
The word itself is a plain `TermQuery`. Each other word is a `TermQuery` in a `BoostQuery`
of one half times the IDF of the most common of all the words over its own IDF, so all
of them score as equally rare and a nearby word scores half of what the word would. A
word with no `~1` or `~2` builds as before. No new dependency: `FuzzyTermQuery` and its
Levenshtein automaton are part of Tantivy.

Keep this exception until upstream FTS scores typo matches with BM25. The regression is
`fts_typo_words_match_nearby_words_and_score_below_the_word` in
`tests/integration/index_method/mod.rs`, and the typo test in
`romedb/tests/tests/fulltext.rs`.

## FTS filter columns (2026-11-11)

Upstream FTS indexes every column as analyzed text, so a search cannot keep only the
documents with one `locale` before it picks its best hits. `core/index_method/fts/mod.rs`
now accepts the WITH key `filters`, a comma-separated list of index columns. Those columns
are indexed whole with Tantivy's `raw` tokenizer and no positions, are left out of the
query parser's default fields, and cannot have a weight; at least one column must stay a
text column. In `core/index_method/fts/prefix.rs` a query term on a filter column
(`lang:en`, `lang:"en-US"` or `lang: IN [en vi]`) becomes a `TermQuery` or `TermSetQuery`
inside a `ConstScoreQuery` with score 0, so it matches whole values and adds nothing to a
document's score. A prefix or a phrase slop on a filter column rejects. A query with such
a term is built by `Expander` like a prefix query; a query with neither still goes to the
parser whole. `FTS_MAX_QUERY_BYTES` is now public, because RomeDB adds the filter terms to
the query and checks the length. An index without the key has the same schema as before.

Keep this exception until upstream FTS can filter on whole values without scoring them.
On a sync, check that filter columns stay out of the parser's default fields. The
regressions are `fts_filter_columns_match_whole_values_and_keep_scores` and
`fts_with_clause_rejects_bad_filters` in `tests/integration/index_method/mod.rs`, and the
two filter tests in `romedb/tests/tests/fulltext.rs`.

## FTS folding and stemming (2026-11-09)

Upstream FTS accepts only a tokenizer name, so an index cannot fold accents or stem
words. `core/index_method/fts/mod.rs` now accepts two more WITH keys: `fold` (0 or 1;
`default`, `simple` and `whitespace` tokenizers) and `stemmer` (one of the 18 lowercase
language names in `analysis::STEMMER_LANGUAGES`; `default` tokenizer only). The new
`Analyzer` in `core/index_method/fts/analysis.rs` validates them and builds the tokenizer,
then `AsciiFoldingFilter`, then Tantivy's `Stemmer`, and registers that analyzer under
its own name, such as `default+fold+stem-english`; the schema's text fields use that name.
An index without the keys uses the same tokenizer names and analyzers as before.
`analyze_text` now takes an `Analyzer` instead of a tokenizer name and ngram window. The
`stemmer` feature of Tantivy is on by default, so `frostem` was already a dependency; no
new dependency and no storage change.

Stemming changes the prefix patch below. A stored stem stemmed again can change
(`agreed` is stored as `agre`, and `agre` stems to `agr`), so `prefix.rs` no longer
rewrites a prefix into words for the query parser to analyze. When a query has a
one-word prefix, it builds the query itself: clauses as `BooleanQuery`, boosts as
`BoostQuery`, each expanded word as a `TermQuery` per field with the field's weight, and
every other leaf through the query parser alone. A query without a prefix still goes to
the parser whole. On a stemmed index a prefix is analyzed without the stemmer and
matches stored words that start with it or with its stem; with no match, it uses the
longest stored word that the prefix starts with, of at least half its characters.

Keep this exception until upstream FTS offers folding and stemming. On a sync, check that
the schema's tokenizer name still comes from `Analyzer::name` and that `register_tokenizers`
registers it. The regressions are `fts_with_clause_folds_accents_and_stems_words`,
`fts_with_clause_rejects_bad_fold_and_stemmer` and
`fts_single_word_prefix_on_a_stemmed_index_matches_the_stored_stems` in
`tests/integration/index_method/mod.rs`, `folding_and_stemming_keep_offsets_and_positions`
in `romedb/tests/tests/fts_analysis_hook.rs`, and the two `fold`/`stemmer` tests in
`romedb/tests/tests/fulltext.rs`.

## FTS single-word prefixes (2026-11-09)

Tantivy 0.27's query parser has no expansion for a one-word prefix. It reads `hel*` as
the word `hel`, so the query found nothing, and `"hel"*` failed with
`PhrasePrefixRequiresAtLeastTwoTerms`. `core/index_method/fts/prefix.rs` now parses the
query with Tantivy's lenient grammar, as `parse_query_lenient` did, and replaces each
one-word prefix in the tree before `build_query_from_user_input_ast_lenient` builds the
query. The prefix is analyzed with the field's tokenizer; each segment's term dictionary
gives the words that start with it; the 64 in the most documents (`MAX_PREFIX_TERMS`)
become an OR of plain words, so each scores with BM25. Since the folding and stemming
patch above, those words are built as term queries instead of being given back to the
parser. An analyzed prefix shorter than
`MIN_PREFIX_CHARS` (2) is an error, a prefix that analyzes to two or more words becomes a
phrase prefix, and an ngram index reads `hel*` as `hel`. A query without such a prefix
builds the same query as before. The only call site is `query_start` in
`core/index_method/fts/mod.rs`. No storage change, no new dependency.

Keep this exception until upstream Tantivy or Turso expands a one-word prefix with
BM25 scores. On a sync, check that `query_start` still builds the query through
`prefix::Expander::parse_query`. The regressions are the four
`fts_single_word_prefix_*` tests in `tests/integration/index_method/mod.rs` and
`a_prefix_finds_the_words_that_start_with_it` in `romedb/tests/tests/fulltext.rs`.

## VACUUM INTO in batches (2026-11-06)

`VACUUM INTO` built its copy as one transaction, and on an MVCC source as one MVCC
transaction. Its memory grew with the database, and a commit read spilled pages back, so
a file export stopped at about 1.3 GB. The copy is disposable until the command succeeds,
so it does not need to be one transaction. `VacuumTargetBuildConfig` gains two fields, both
off for in-place `VACUUM`:

- `commit_in_batches` commits and checkpoints the target every 50,000 rows or 64 MiB, and
  after each index and each post-data object. A custom index method backfills its whole
  index in one statement, so that step is still one transaction.
- `convert_to_mvcc` builds an MVCC source's copy as plain WAL pages, as in-place `VACUUM`
  already does, and turns it into MVCC in `FinalizeTargetHeader`. It must stay before the
  header is written, because bootstrapping the metadata table moves the schema cookie.

Because a partial copy is now a valid database, `cleanup_op_vacuum_into` removes the output
file and its side files after a failure. `VACUUM INTO` refuses a path that exists, so it
only ever removes a file it created.

Keep this exception until upstream builds `VACUUM INTO` without one large transaction. On a
sync, check that `vacuum_target_build_step` still has the phases that commit, and that
in-place `VACUUM` still passes both fields as false. The regressions are
`test_vacuum_into_commits_in_batches` in
`tests/integration/query_processing/test_vacuum_into_mvcc.rs`, in both journal modes,
`test_cleanup_vacuum_into_removes_a_partial_output` in `core/vdbe/execute.rs`, and
`test_vacuum_into_preserves_fts_index` and `test_vacuum_into_preserves_custom_index_method`
in `tests/integration/query_processing/test_vacuum.rs`.

## VACUUM INTO tables without rows (2026-11-04)

A file export can leave tables empty so that sign-in tokens never reach a copy that
is handed to someone else. Deleting rows from a finished copy does not work: the
values stay in freed pages. `Connection::set_vacuum_into_tables_without_rows` names
tables that `VACUUM INTO` creates but does not fill, so their rows are never read.
It adds one field to `Connection`, one to `VacuumTargetBuildConfig`, and a skip at
`StartCopyTable` in `core/vdbe/vacuum.rs`. An empty set changes nothing, and in-place
`VACUUM` always passes an empty set. Keep this exception until upstream can skip
tables in `VACUUM INTO`. On a sync, check that `vacuum_target_build_step` still
copies each table in one place. The regressions are
`test_vacuum_into_leaves_named_tables_empty` in
`tests/integration/query_processing/test_vacuum_into_mvcc.rs` and
`emptied_tables_reach_no_part_of_the_file` in `romedb/tests/tests/file_export.rs`.

## MVCC savepoint commit resume (2026-11-02)

Found while making MVCC the only embedded journal mode. `RELEASE` of the savepoint
that opened a transaction commits it. On MVCC files the commit that passes the
automatic checkpoint threshold (about 4 MB of log) waits on checkpoint I/O; the VM
then runs the `RELEASE` instruction again, which looked up the already released
savepoint and failed with `no such savepoint`, although the data was committed.
Every RomeDB atomic request opens its outer scope with a savepoint, so an embedded
MVCC file failed and fenced itself at its first automatic checkpoint (native repro:
batch 84 of 200 with a 4,152,026-byte log; WAL files and `BEGIN`/`COMMIT` were not
affected). `romedb serve` commits with `COMMIT` and Cloud disables automatic
checkpoints, so neither was exposed. The patch makes `SavepointOp::Release` resume
a commit already in progress through `op_auto_commit`, the same re-entry rule
`AutoCommit` uses. Upstream main `36da5b2e4` (2026-11-02) has the same release code.
Both regressions below fail without the patch and pass with it; the core
`savepoint` filter (13) and `mvcc` filter (300) pass.

## FTS analyzer inspection (2026-10-02)

The 2.2.0 roadmap authorizes engine changes needed for missing RomeQL features.
The reviewed additive hook extracts tokenizer registration from
`core/index_method/fts/mod.rs` into `core/index_method/fts/analysis.rs` and exports
a streaming visitor shared with real index registration. No storage change or
new dependency. [Design and evidence](proposals/fts-analyzer-inspection.md).
`fts_analysis_hook` passes three tests and existing `fulltext` passes eight.
Retain token/case/Unicode/long-token/ngram boundaries, early-stop, native-query
and reopen regressions. Remove this exception when upstream provides an
equivalent shared visitor and these tests pass without the extraction.

## Follow-up audit (2026-09-30)

Rechecked every `core/` deviation from 0.8.1 and fetched upstream main at
`36da5b2e435cb07bba3bed2c7e7eef236b6b2e64`. The two retired overrides remain
absent; all seven active exceptions still cover missing behavior. No additional
core patch can be removed based on this comparison. Historical proposal pages
now state their current retained/partial/retired status before their old review
records. Full file inventory, replacement criteria, future sync hazards and
fresh regression evidence are in the
follow-up audit.

## MVCC metering follow-up (2026-09-30)

Default-on Cloud qualification exposed an outdated assumption in the retained
execution-metering exception: MVCC cursors return a logical table ID from
`root_page()`, so physical root 1 cannot identify catalog mutations. The Insert
and Delete meter hooks now use the same compiler catalog identity as schema-read
attribution. DDL catalog writes consume no customer mutation budget; inserted,
copied and deleted customer rows still count. This adapts the existing approved
exception without changing upstream change counters or transaction lifecycle.
The regression is `mvcc_schema_writes_do_not_consume_customer_mutation_budgets`
in `schema_meter.rs`; final milestone validation is recorded in the follow-up
audit.

## Upstream sync: Turso 0.8.4 (2026-11-25)

Candidate upstream commit: `72eafab83fee6ad5876657c5861b1fc9e5a39ec1` (tag `v0.8.4`), a
patch release on the 0.8.3 line, not upstream `main`. The only merge conflict was
`Cargo.lock`. Upstream changed `core/statement.rs`, `core/translate/delete.rs`,
`core/translate/plan.rs`, `core/translate/stmt_journal.rs` and `core/translate/upsert.rs`.
RomeDB also changes `upsert.rs` (the `is_replace` field of the metered Delete), in a
different place; the merge kept both. 0.8.4 replaces no exception, so every patch stays.
Notes and evidence: [integration notes](turso-0.8.4.md).

| Existing exception | 0.8.4 decision | Evidence |
|---|---|---|
| Trigger interruption | Keep | `op_program` is unchanged. |
| Scalar read errors | Keep | `core/vdbe/execute.rs` is unchanged by 0.8.4. |
| Checkpoint WAL barrier companion | Keep | No upstream change under `core/storage/`. |
| Named-savepoint cancellation recovery | Keep | The savepoint code is unchanged. The new `Statement::rollback_autocommit_txn` only splits the existing rollback out of `reprepare`. |
| FTS backing integrity, savepoint cursor pins, analyzer inspection | Keep | No upstream change under `core/index_method/`. |
| FTS single-word prefixes, folding and stemming, filter columns, typo words | Keep | Same files unchanged. |
| Execution counters and budgets | Keep, checked | A DELETE with an `ON DELETE` action now collects its row IDs first. New `turso_084` regression: a cascading DELETE of 2 parents and 4 children counts 6 mutations, and a budget of 5 rolls back all of it, in WAL and MVCC modes. |
| MVCC savepoint commit resume | Keep | `SavepointOp::Release` is unchanged. |
| VACUUM INTO tables without rows, VACUUM INTO in batches | Keep | `core/vdbe/vacuum.rs` is unchanged. |
| MVCC exact seeks over shadowed B-tree rows | Keep both parts | Upstream `2c837d49a` is not in 0.8.4, so the rowid seek backport stays too. `core/mvcc/` is unchanged. |
| MVCC log-byte budget, MVCC commit schema scan once | Keep | `core/mvcc/` and the insert and delete opcodes are unchanged. |

New on this sync: the test-only backport of upstream `c7588f403` (first entry above),
which is not in 0.8.4 and fixes a flaky core unit test. Results of the combined checks
are in the [integration notes](turso-0.8.4.md#checks).

Not taken: the whole-table DELETE fast path (`58f350a90`) is still only on upstream
`main`. The hazard recorded below still applies to the sync that takes 0.9.0.

## Upstream sync: Turso 0.8.3 (2026-10-20)

Candidate upstream commit: `607bff9fd0e547a25a97b3bf06e83bcc5d99d53c` (tag `v0.8.3`).
The merge had no conflicts. Upstream changed seven files that RomeDB also
changes (`Cargo.toml`, `Cargo.lock`, `core/connection.rs`,
`core/translate/emitter/update.rs`, `core/translate/sequence.rs`,
`core/vdbe/execute.rs`, `core/vdbe/mod.rs`), always in different places from
the local patches. 0.8.3 replaces no exception, so every patch stays. Notes and
evidence: [integration notes](turso-0.8.3.md), checklist.

| Existing exception | 0.8.3 decision | Evidence |
|---|---|---|
| Trigger interruption | Keep | `op_program` in 0.8.3 still joins `Interrupt` with `Busy`. Native trigger suite: 98 passed. |
| Scalar read errors | Keep | The only upstream `execute.rs` change is in `op_journal_mode_inner`. Native external API suite: 14 passed. |
| Checkpoint WAL barrier companion | Keep | No upstream change under `core/storage/`. `checkpoint_barrier` 5 and `checkpoint_crash_atomicity` 2 passed; first FULL commit 1 passed. |
| Named-savepoint cancellation recovery | Keep | Upstream adds `end_abandoned_mvcc_commit` near, but not in, the savepoint code. Statement lifecycle 46 and savepoint filter 12 passed. |
| FTS backing integrity / root reclamation | Keep | No upstream change under `core/index_method/`. Native integrity suite: 36 passed. |
| FTS savepoint cursor pins | Keep | Same files unchanged. Native index-method suite: 131 passed. |
| FTS analyzer inspection | Keep | `fts_analysis_hook` 3 and `fulltext` 8 passed. |
| Execution counters and budgets | Keep, checked | Upstream adds compare opcodes and an `is_called` column read to the AUTOINCREMENT explicit-ID path and ends abandoned MVCC commits fully. New `turso_083` regression: an explicit-ID insert is still one customer mutation in WAL and MVCC modes. All metering suites pass with unchanged expectations (`profile` 4, `execution_meter` 14, `mutation_meter` 6, `schema_meter` 8, `index_method_meter` 4, nine `metered_*` suites 44). |

Not taken: the whole-table DELETE fast path (`58f350a90`) is not in 0.8.3. The
hazard recorded in the 2026-09-30 audit still applies to the next sync.

## Upstream sync: Turso 0.8.1 (2026-09-30)

Candidate upstream commit: `8549c16595d2faf1bdd6ee24aee0be8bfabb3d4a`.
This section supersedes the 0.7.2 retention decisions below for current source;
the prior release record remains historical evidence.

| Existing exception | 0.8.1 decision | Replacement or adaptation |
|---|---|---|
| Trigger interruption | Retain | Upstream still merges Interrupt with Busy in subprogram execution; preserve the distinction and saved subprogram state. |
| FTS cache isolation | Remove old patch, retain regression | Upstream replaces the monolithic FTS implementation with snapshot-aware segment/directory state. The old pager-identity patch no longer applies; public concurrent FTS snapshot tests pass. Native index-method suite: 131 passed, including the retained isolation regression. |
| First FULL WAL commit | Remove old patch, retain regression | Upstream prepared-frame/dirty-WAL `need_fsync` logic supplies the barrier. Native first-FULL regression passed; the raw sync probe also confirms the write barrier. |
| FTS backing integrity/root reclamation | Retain necessary remainder | Upstream supplies part of the backing-store lifecycle; local logical-count exclusion and DROP TABLE index ordering remain needed; native integrity suite: 36 passed. |
| Scalar read errors | Adapt | Preserve the read-only ExtensionError cleanup exception through the new VDBE dispatch/abort implementation. Native external API suite: 14 passed; scalar-error transaction probe passed. |
| Checkpoint WAL barrier | Retain pending-completion companion | Upstream supplies the main pre-backfill barrier and broader cleanup. Retain explicit failed-completion observation/retry and published automatic-commit cleanup. RomeDB checkpoint_barrier: 5 passed; checkpoint_crash_atomicity: 2 passed. |
| Named-savepoint cancellation recovery | Adapt | Keep named-frame prior-poison state and recovery after successful rollback in the new connection/savepoint implementation. Native statement lifecycle: 46 passed; savepoint integration filter: 12 passed. |
| Execution counters and budgets | Adapt | Attach meters in both normal and explain dispatch paths; preserve completed cursor visits, cooperative budget interruption, mutation/schema classification and incremental Count. New window-generated ephemeral deletes exclude logical mutations. Full scoped metering/profile suites passed. |

New approved exception: [FTS savepoint cursor pins](proposals/turso-081-fts-savepoint.md).
The user approved its focused patch on 2026-09-30. Backing cursors register only
after allocation in a stable Box; rollback invalidates them before truncating
new pages. Existing fulltext suite: 8 passed; new public 0.8.1 suite: 6 passed.
The exact isolated patch and its safety invariant are in the review record.
Broader current-source regression results are tracked in the
upgrade checklist; pending checks are not release evidence.

## Release review: 2026-09-25

Owner: RomeDB maintainers. Review this register on every release and upstream
sync; keep source links and run the named regressions before changing a patch.
Inspected upstream main at
[`64b8ef5742fc18937f9c89806c81e3f6475dc7a3`](https://github.com/tursodatabase/turso/commit/64b8ef5742fc18937f9c89806c81e3f6475dc7a3)
(0.8.0-pre.13). No upstream merge is part of the current 2.1 candidate.

- **First FULL commit:** upstream
  [`fa8aeccfcf50feb715801a76478336dca72935fa`](https://github.com/tursodatabase/turso/commit/fa8aeccfcf50feb715801a76478336dca72935fa)
  checks prepared frames as well as WAL dirtiness before FULL sync, matching the
  central requirement of our patch. This is a concrete removal candidate on a
  future sync; the RomeDB regression has not been run against that upstream
  replacement, and the existing pinned base still needs its local fix.
- **FTS backing storage:** upstream
  [`7e485be941a53b0fbf6d7f132c111787ca3814ce`](https://github.com/tursodatabase/turso/commit/7e485be941a53b0fbf6d7f132c111787ca3814ce)
  contains backing-index integrity/lifecycle changes. Recheck physical-corruption
  detection, root reclamation and upgrade/restore on an actual sync candidate;
  source inspection alone does not establish all our required behaviors.
- **Trigger interruption:** the inspected upstream `op_program` still combines
  `StepResult::Interrupt | StepResult::Busy` into Busy. Retain the local patch.
- **FTS cache isolation and scalar read errors:** upstream FTS and VDBE structures
  have changed substantially. No behaviorally equivalent replacement has been
  qualified. Retain both on the pinned base and test during a future sync.

The review also found a separate upstream NORMAL-mode checkpoint durability fix,
[`cc26d08508cbe045472fa3015e2bce4a389b5e06`](https://github.com/tursodatabase/turso/commit/cc26d08508cbe045472fa3015e2bce4a389b5e06).
The pinned build reproduces its power-loss defect. A separately reviewed
[approved backport](proposals/checkpoint-wal-sync.md) also handles failed-sync
retry and automatic-checkpoint completion on this pin. The user approved its
exact six-file patch on 2026-09-25, and shared core now includes that patch.
Integrated acceptance is recorded separately. It is not the
first-FULL-commit exception and must not be silently included in it.

| Exception / local commit | Required behavior and regression | When to update or remove |
|---|---|---|
| Trigger interruption `ded389aea` | `OpProgram` preserves interruption versus contention; keep the RomeDB after-write trigger cancellation regression and affected native trigger suite. Review. | Upstream propagates Interrupt correctly through subprograms, with saved state and unchanged Busy handling. |
| FTS cache isolation `fb246a8e4` | `test_fts_cache_preserves_connection_snapshots`: no uncommitted membership/score leaks; existing reader snapshot survives writer commit. [Review](proposals/fts-cache-snapshot.md). | Upstream directory caching is scoped to the owning pager or otherwise proves equivalent isolation and rollback behavior. |
| First FULL commit WAL sync `fe2ccd404` | Native first-commit sync probe and FULL/NORMAL/OFF controls. The historical browser flush-fault matrix is supporting evidence, not a current gate. [Review](proposals/wal-first-commit-sync.md). | Upstream flushes prepared frames before publishing/acknowledging FULL commits, including the first commit. |
| FTS backing storage `12109384a` | `test_fts_backing_storage_integrity`, `test_drop_table_frees_backing_and_ordinary_indexes`, `test_fts_backing_storage_physical_corruption`; upgrade/restore rehearsal. [Review](proposals/fts-integrity.md). | Upstream excludes backing trees only from inappropriate logical counts, retains physical checks, and reclaims all backing roots on teardown/rollback. Existing orphan pages still need separate handling. |
| Scalar read errors `f26014f04` | `scalar_read_error_preserves_transactions_and_named_savepoints`, RomeDB user-function tests and Node cancellation/transaction tests. [Review](proposals/udf-error-transaction.md). | Upstream read-only extension failures preserve caller transactions, savepoints and changes(), while autocommit cleanup and writer rollback controls pass. |
| Checkpoint WAL barrier `5f4133d73` | `checkpoint_barrier` and `checkpoint_crash_atomicity`: NORMAL backfill follows successful WAL sync; failed returned/immediate/deferred completions cannot skip the barrier; automatic failures preserve published writes; FULL recovery preserves acknowledged writes. [Review](proposals/checkpoint-wal-sync.md). | Upstream includes the barrier from `cc26d08508cbe045472fa3015e2bce4a389b5e06` and equivalent pending-completion, retry and automatic-checkpoint cleanup. Retain all regressions and recheck checkpoint/VACUUM callers before removing the local companion. |
| Named-savepoint cancellation recovery `3ae0065e5` | `cancelled_plain_native_writes_undo_rows_and_preserve_caller_work` plus five core lifecycle regressions: rollback restores the selected prior poison state, allowing COMMIT/root RELEASE after canceled rows are undone; pre-existing poison and unrecovered abandonment still reject commit. [Review](proposals/cancellation-savepoint-poison.md). | Upstream restores transaction safety state after successful named-savepoint rollback, including prior poison, nested/same-name boundaries and mirrored rollback. Remove only when the frontend, lifecycle and savepoint regressions pass without this local patch. |
| MVCC savepoint commit resume (2026-11-02) | A resumed `RELEASE` that is committing finishes the commit instead of releasing again. Regressions: core `mvcc::test_named_savepoint_release_resumes_commit_after_auto_checkpoint` and `romedb-tests --test transactions atomic_requests_on_mvcc_files_survive_automatic_checkpoints`. | Upstream resumes `SavepointOp::Release` commits from `ProgramState::commit_state` and both regressions pass without the local patch. |
| Execution counters and budgets (2026-09-26, approved Cloud 0.3.0 dependency) | Successful rowid/index seeks, initial index-method positioning after completed query_start, and executed deferred table reads count exactly once; missing rows do not count. `index_method_meter` covers first/subsequent/empty FTS results, deferred payload reads, managed materialization, sticky limits and queued I/O; extension-internal traversal remains unqualified. Optional retained per-execution physical-work counters, VM-step budgets and read budgets with bounded overshoot; metered Count advances incrementally; HashBuild does not duplicate its source cursor visit; read/mutation-budget interrupts use cooperative cleanup to preserve caller transactions. Retained ordinary row mutation events distinguish replacement deletions, exclude CDC maintenance and survive rollback; active writers prevent scope replacement. Maintenance views share all work/budgets while suppressing only logical mutation events. Opt-in schema visits and an independent schema budget preserve default all-row counters; `schema_meter` qualifies DDL source/schema separation, rollback and queued I/O. `romedb-tests --test profile --test execution_meter --test mutation_meter --test schema_meter` includes failure, rollback, boundaries and queued I/O. [Review](proposals/execution-metering.md). | Upstream includes equivalent completed-position counters and retained execution/budget APIs, and all listed regressions pass without these patches. Known gap: reads inside an index-method extension's own traversal (FTS, ANN) have no qualification test, so their count may be incomplete. Cloud bills rows read and written from these counters and accepts that gap. |

The canceled-write recovery fix was separately approved on 2026-09-25 after the
first optimized package matrix exposed stale poison at COMMIT/root RELEASE.
The inspected upstream revision still lacks the named-frame state; no equivalent
upstream replacement has been qualified.

## Retired exception: WASI FTS

The user removed browser support from active V2 development. Commit `ae6777a17`
reverts `2ef619c07` in isolation, restoring the ten core files to their prior state.
Frontend WASI feature wiring, the browser package and its build/probe code are
also removed. This exception is **not active** and must not be reapplied on an
upstream sync. The reviewed patches remain historical evidence for any separately
requested future browser work.

## Upstream sync checklist

- [ ] Record the exact proposed upstream SHA and inspect its source, changes and
  issues/PRs for each exception. Add verified issue/PR URLs here when available.
- [ ] Compare behavior, not just patch text. Record per entry: retain, adapt, or
  remove; upstream evidence; candidate commit; and regression results.
- [ ] On an isolated sync branch, drop a local exception only after its regression
  passes using the upstream replacement. A patch conflict is not proof of a fix.
- [ ] If upstream is only partially equivalent, retain the necessary portion and
  document its revised scope. Materially new core behavior needs separate review.
- [ ] Run the affected upstream tests and combined RomeDB acceptance. For storage
  changes include native upgrade/restore and fault checks. Browser/WASI checks
  are outside the active native scope.
- [ ] Update this register, UPSTREAM.md, proposal status and release provenance in
  the sync commit. Preserve the regression even when the local patch is removed.

The scalar-error patch and retired WASI patch remain byte-for-byte available
in their review files. Their SHA-256 values are respectively
`953e88426f9c5e5ea52a3f41251c7e64bc0b2bb06c70557f58ff596454c68b0a`
and `b6771224bade4381592906cbc16962add85819f1881e56860bc02a10a992d881`.
The frontend WASI wiring patch is
`68adbabbe59c6c2b6b160aa3b12f046e8af17bef2aad6f790d1bddb9b9efa0a1`.

## Interrupt checks of a reset statement (2026-12-28)

`ProgramState::reset` starts the countdown to the next interrupt check again. Without it, a statement
that is reset and run again continues the countdown of its last run, so a progress handler or a
deadline that was set in between is first consulted up to 256 instructions late. RomeDB keeps
compiled statements between calls and needs a reused statement to act like a new one. Regressions:
core `a_reset_statement_consults_a_new_progress_handler_from_its_first_step` and frontend
`interrupted_fetch_profiles_preserve_prior_work_and_retry_counters`. Remove when upstream resets
`check_countdown` and `check_interval` and both regressions pass.

## Two conformance tests that differ by SQLite version (2026-12-27)

`correlated-exists-inequality-expression-errors` fails for two JSON expressions when our own test
runner compares with the SQLite 3.54.1 of `rusqlite` 0.41. That version turns `EXISTS` into a join
and does not evaluate the bad expression. RomeDB gives the error, as SQLite 3.45.1 does. The
reference version of the engine is 3.50.4, so the engine needs no change.
