//! Dense HNSW indexes persisted in the engine transaction, with bounded redo logs.
use crate::{
    canonical, quote, text, Collection, Connection, Document, EngineValue, Error, Index, IndexKind,
    QueryResult, Result, Value,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use usearch::{Index as Graph, IndexOptions, MetricKind, ScalarKind};

const FORMAT: &str = "usearch-2.26.2-f32-v1";
const FORMAT_F16: &str = "usearch-2.26.2-f16-v1";
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct VectorIndexOptions {
    pub dimensions: usize,
    pub metric: String,
    pub quantization: String,
}
impl Default for VectorIndexOptions {
    fn default() -> Self {
        Self {
            dimensions: 0,
            metric: "cosine".into(),
            quantization: "f32".into(),
        }
    }
}
const CHECKPOINT_EVENTS: usize = 1024;
/// How many near vectors a search keeps while it walks the graph. More find more of the
/// true nearest ones and take longer.
const CANDIDATES: usize = 512;
/// Vectors that one thread adds before the others join. The first vectors decide how well
/// the rest of the graph is connected.
const FIRST_NODES: usize = 1024;
/// Vectors that each thread adds between two checks for an interrupt.
const NODES_PER_THREAD: usize = 128;
const MAX_BUILD_THREADS: usize = 8;
/// Times that lost vectors are added again before the graph is built by one thread.
const MAX_REPAIRS: usize = 8;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub dimensions: usize,
    pub metric: String,
    pub format: String,
}
fn invalid(message: &str) -> Error {
    Error::Validation(format!("vector index: {message}"))
}
fn stored(message: &str) -> Error {
    Error::Storage(format!("vector index: {message}"))
}
pub(crate) fn native(error: impl std::fmt::Display) -> Error {
    stored(&error.to_string())
}
fn integer(value: &EngineValue) -> Result<i64> {
    match value {
        EngineValue::Numeric(turso_core::Numeric::Integer(n)) => Ok(*n),
        _ => Err(stored("expected integer")),
    }
}
fn string(value: &EngineValue) -> Result<String> {
    match value {
        EngineValue::Text(t) => Ok(t.as_str().into()),
        _ => Err(stored("expected generation token")),
    }
}
impl Config {
    pub(crate) fn compressed(&self) -> bool {
        self.format == FORMAT_F16
    }
    pub(crate) fn quantization(&self) -> &'static str {
        if self.compressed() {
            "f16"
        } else {
            "f32"
        }
    }
    /// How many of the candidates, nearest first, need their stored vectors. The distances of
    /// a full-precision graph are off by rounding only, so a candidate farther than the last
    /// result by more than that cannot replace it.
    fn candidates_that_can_be_results(&self, distances: &[f32], limit: usize) -> usize {
        const ROUNDING: f32 = 1e-4;
        let last_result = limit.checked_sub(1).and_then(|at| distances.get(at));
        match (self.scalar_kind(), last_result) {
            (ScalarKind::F32, Some(last)) => {
                let farthest = last + ROUNDING * (1.0 + last.abs());
                distances.partition_point(|distance| *distance <= farthest)
            }
            _ => distances.len(),
        }
    }
    fn scalar_kind(&self) -> ScalarKind {
        if self.compressed() {
            ScalarKind::F16
        } else {
            ScalarKind::F32
        }
    }
    fn validate(&self) -> Result<()> {
        if !(1..=4096).contains(&self.dimensions)
            || !matches!(self.metric.as_str(), "cosine" | "l2")
            || !matches!(self.format.as_str(), FORMAT | FORMAT_F16)
        {
            return Err(invalid(
                "dimensions must be 1..4096, metric cosine or l2, and format supported",
            ));
        }
        Ok(())
    }
    fn graph(&self) -> Result<Graph> {
        self.validate()?;
        Graph::new(&IndexOptions {
            dimensions: self.dimensions,
            metric: if self.metric == "cosine" {
                MetricKind::Cos
            } else {
                MetricKind::L2sq
            },
            quantization: self.scalar_kind(),
            connectivity: 32,
            expansion_add: 200,
            expansion_search: CANDIDATES,
            multi: false,
        })
        .map_err(native)
    }
    fn raw_components(&self, value: &Value) -> Result<Vec<f32>> {
        let Value::Vector(bytes) = value else {
            return Err(invalid("expected vector32 value"));
        };
        if crate::vectors::dimensions(bytes)? != self.dimensions {
            return Err(invalid("dimension mismatch"));
        }
        let bytes = if bytes.len() % 2 == 1 && bytes.last() == Some(&1) {
            &bytes[..bytes.len() - 1]
        } else {
            bytes.as_slice()
        };
        if bytes.len() != self.dimensions * 4 {
            return Err(invalid("only vector32 encoding is supported by this index"));
        }
        let values: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().expect("component width")))
            .collect();
        Ok(values)
    }
    fn components(&self, value: &Value) -> Result<Vec<f32>> {
        let values = self.raw_components(value)?;
        if self.metric == "cosine" {
            let norm = values
                .iter()
                .map(|x| (*x as f64).powi(2))
                .sum::<f64>()
                .sqrt();
            if norm == 0.0 {
                return Err(invalid("cosine vectors must have nonzero norm"));
            }
            Ok(values
                .into_iter()
                .map(|x| (x as f64 / norm) as f32)
                .collect())
        } else {
            if values.iter().any(|x| x.abs() > 1e15) {
                return Err(invalid("l2 components must have magnitude at most 1e15"));
            }
            if self.compressed() && values.iter().any(|x| x.abs() > 65504.0) {
                return Err(invalid(
                    "f16 l2 components must have magnitude at most 65504",
                ));
            }
            Ok(values)
        }
    }
}
impl Index {
    fn config(&self) -> Result<&Config> {
        self.vector
            .as_ref()
            .ok_or_else(|| stored("missing configuration"))
    }
    pub(crate) fn validate_vector_config(&self, collection: &Collection) -> Result<()> {
        match (&self.kind, &self.vector) {
            (IndexKind::Vector, Some(config)) if !self.unique => {
                config.validate()?;
                for field in &collection.fields {
                    if field.path == self.path
                        && !matches!(field.kind, crate::FieldType::Vector(n) if n==config.dimensions)
                    {
                        return Err(invalid("field dimension disagrees with index"));
                    }
                }
                Ok(())
            }
            (IndexKind::Vector, _) => Err(invalid("invalid vector definition")),
            (_, None) => Ok(()),
            _ => Err(invalid("vector configuration on another index kind")),
        }
    }
    pub(crate) fn vector_keys(&self, value: &Value) -> Result<Vec<EngineValue>> {
        if matches!(value, Value::Null) {
            return Ok(vec![EngineValue::Null]);
        }
        self.config()?.components(value)?;
        Ok(vec![EngineValue::Blob(value.encode()?)])
    }
    pub(crate) fn ann_state(&self) -> String {
        format!("{}_ann_state", self.storage)
    }
    pub(crate) fn ann_log(&self) -> String {
        format!("{}_ann_log", self.storage)
    }
    pub(crate) fn ann_state_ddl(&self) -> String {
        format!("CREATE TABLE {} (slot INTEGER PRIMARY KEY CHECK(slot=1), generation TEXT NOT NULL, graph BLOB NOT NULL, digest BLOB NOT NULL CHECK(length(digest)=32))",quote(&self.ann_state()))
    }
    pub(crate) fn ann_log_ddl(&self) -> String {
        format!("CREATE TABLE {} (seq INTEGER PRIMARY KEY, token TEXT NOT NULL, node INTEGER NOT NULL CHECK(node>0), value BLOB)",quote(&self.ann_log()))
    }
}
pub(crate) struct Cache {
    config: Config,
    storage: String,
    generation: String,
    seq: i64,
    token: String,
    graph: Graph,
}
fn reserve_one(graph: &Graph) -> Result<()> {
    if graph.capacity() <= graph.size() {
        let capacity = graph
            .size()
            .checked_add(1)
            .and_then(usize::checked_next_power_of_two)
            .ok_or_else(|| Error::Limit("vector index capacity overflow".into()))?;
        graph
            .reserve_capacity_and_threads(capacity, 1)
            .map_err(native)?;
    }
    Ok(())
}
fn snapshot(graph: &Graph) -> Result<Vec<u8>> {
    let mut bytes = vec![0; graph.serialized_length()];
    graph.save_to_buffer(&mut bytes).map_err(native)?;
    Ok(bytes)
}
fn build_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |threads| threads.get().min(MAX_BUILD_THREADS))
}
/// Adds distinct nodes from several threads. The graph locks the nodes that it changes.
/// Vectors that are added at the same moment do not see each other, and similar ones can end
/// up without a link to them: call [`reach_every_node`] after the last ones. Neighbors in a
/// table are often similar, so they are added in another order.
fn add_together(
    graph: &Graph,
    mut nodes: Vec<(u64, Vec<f32>)>,
    threads: usize,
    boundary: impl Fn() -> Result<()>,
) -> Result<()> {
    if threads > 1 {
        nodes.sort_by_cached_key(|(node, _)| Sha256::digest(node.to_le_bytes()));
    }
    let add = |nodes: &[(u64, Vec<f32>)]| {
        nodes
            .iter()
            .try_for_each(|(node, values)| graph.add(*node, values).map_err(native))
    };
    for nodes in nodes.chunks(threads * NODES_PER_THREAD) {
        boundary()?;
        let (first, others) = nodes.split_at(NODES_PER_THREAD.min(nodes.len()));
        std::thread::scope(|scope| {
            let others: Vec<_> = others
                .chunks(NODES_PER_THREAD)
                .map(|nodes| scope.spawn(move || add(nodes)))
                .collect();
            let mut result = add(first);
            for other in others {
                let added = other
                    .join()
                    .unwrap_or_else(|_| Err(stored("a build thread stopped")));
                result = result.and(added);
            }
            result
        })?;
    }
    Ok(())
}
/// Makes sure that a search can get to each of `nodes`, which are all nodes of the graph.
fn reach_every_node(
    config: &Config,
    graph: Graph,
    nodes: &[u64],
    boundary: impl Fn() -> Result<()>,
) -> Result<Graph> {
    let mut values = vec![0f32; config.dimensions];
    for _ in 0..MAX_REPAIRS {
        boundary()?;
        let lost = lost_nodes(&graph, nodes)?;
        if lost.is_empty() {
            return Ok(graph);
        }
        for node in lost {
            boundary()?;
            graph.get(node, &mut values).map_err(native)?;
            graph.remove(node).map_err(native)?;
            graph.add(node, &values).map_err(native)?;
        }
    }
    build_again(config, &graph, nodes, boundary)
}
/// The nodes that at least one of three searches cannot get to. The searches accept no node,
/// so each goes on until it has seen all that it can get to.
fn lost_nodes(graph: &Graph, nodes: &[u64]) -> Result<BTreeSet<u64>> {
    let mut lost = BTreeSet::new();
    let mut values = vec![0f32; graph.dimensions()];
    let starts = [nodes.first(), nodes.get(nodes.len() / 2), nodes.last()];
    for start in starts.into_iter().flatten() {
        graph.get(*start, &mut values).map_err(native)?;
        let unseen = RefCell::new(nodes.iter().copied().collect::<HashSet<u64>>());
        graph
            .filtered_search(&values, 1, |node| {
                unseen.borrow_mut().remove(&node);
                false
            })
            .map_err(native)?;
        lost.extend(unseen.into_inner());
    }
    Ok(lost)
}
/// The same nodes in a graph that one thread builds.
fn build_again(
    config: &Config,
    graph: &Graph,
    nodes: &[u64],
    boundary: impl Fn() -> Result<()>,
) -> Result<Graph> {
    let mut values = vec![0f32; config.dimensions];
    let mut rebuilt = config.graph()?;
    crate::ann_distance::use_wide_registers(&mut rebuilt)?;
    rebuilt
        .reserve_capacity_and_threads(nodes.len().max(1), 1)
        .map_err(native)?;
    for node in nodes {
        boundary()?;
        graph.get(*node, &mut values).map_err(native)?;
        rebuilt.add(*node, &values).map_err(native)?;
    }
    Ok(rebuilt)
}
impl Connection {
    pub(crate) fn discard_ann_cache(&self, index: &Index) -> Result<()> {
        let mut cache = self
            .ann_cache
            .lock()
            .map_err(|_| stored("cache mutex poisoned"))?;
        if cache.as_ref().is_some_and(|c| c.storage == index.storage) {
            *cache = None;
        }
        Ok(())
    }
    fn ann_boundary(&self) -> Result<()> {
        if self.engine.is_interrupted() || self.engine.should_interrupt_for_progress(0, 1000) {
            return Err(Error::Engine(turso_core::LimboError::Interrupt));
        }
        Ok(())
    }
    pub(crate) fn ann_generation(&self, index: &Index) -> Result<String> {
        let rows = self.run(
            &format!(
                "SELECT generation FROM {} WHERE slot=1",
                quote(&index.ann_state())
            ),
            &[],
        )?;
        match rows.as_slice() {
            [row] if row.len() == 1 => string(&row[0]),
            _ => Err(stored("missing graph state")),
        }
    }
    fn with_ann_graph<T>(
        &self,
        index: &Index,
        operation: impl FnOnce(&Graph) -> Result<T>,
    ) -> Result<T> {
        let generation = self.ann_generation(index)?;
        let mut slot = self
            .ann_cache
            .lock()
            .map_err(|_| stored("cache mutex poisoned"))?;
        let mut cache = slot.take();
        // A sequence number can be reused after rollback. Its random token must
        // also match, and checkpoints have their own transactionally stored token.
        let compatible = if let Some(c) = &cache {
            c.storage == index.storage
                && c.config == *index.config()?
                && c.generation == generation
                && (c.seq == 0 || {
                    let rows = self.run(
                        &format!("SELECT token FROM {} WHERE seq=?1", quote(&index.ann_log())),
                        &[EngineValue::from_i64(c.seq)],
                    )?;
                    matches!(rows.as_slice(), [row] if row.len()==1 && string(&row[0])?==c.token)
                })
        } else {
            false
        };
        if !compatible {
            let rows = self.run(
                &format!(
                    "SELECT graph,digest FROM {} WHERE slot=1",
                    quote(&index.ann_state())
                ),
                &[],
            )?;
            let Some(EngineValue::Blob(bytes)) = rows.first().and_then(|r| r.first()) else {
                return Err(stored("missing graph bytes"));
            };
            if !matches!(rows[0].get(1), Some(EngineValue::Blob(digest)) if digest.as_slice()==Sha256::digest(bytes).as_slice())
            {
                return Err(stored("graph checksum mismatch"));
            }
            let mut graph = index.config()?.graph()?;
            graph.load_from_buffer(bytes).map_err(native)?;
            if graph.dimensions() != index.config()?.dimensions
                || graph.scalar_kind() != index.config()?.scalar_kind()
                || graph.multi()
                || graph.metric_kind()
                    != if index.config()?.metric == "cosine" {
                        MetricKind::Cos
                    } else {
                        MetricKind::L2sq
                    }
            {
                return Err(stored("graph metadata mismatch"));
            }
            crate::ann_distance::use_wide_registers(&mut graph)?;
            graph
                .reserve_capacity_and_threads(graph.capacity(), 1)
                .map_err(native)?;
            graph.change_expansion_add(200);
            cache = Some(Cache {
                config: index.config()?.clone(),
                storage: index.storage.clone(),
                generation,
                seq: 0,
                token: String::new(),
                graph,
            });
        }
        let mut cache = cache.expect("initialized graph");
        let events = self.run(
            &format!(
                "SELECT seq,token,node,value FROM {} WHERE seq>?1 ORDER BY seq LIMIT 1025",
                quote(&index.ann_log())
            ),
            &[EngineValue::from_i64(cache.seq)],
        )?;
        if events.len() > CHECKPOINT_EVENTS {
            return Err(stored("redo log exceeds checkpoint bound"));
        }
        for row in events {
            self.ann_boundary()?;
            let [seq, token, node, value] = row.as_slice() else {
                return Err(stored("invalid redo event"));
            };
            let node = integer(node)?;
            if node <= 0 {
                return Err(stored("invalid graph node"));
            }
            cache.graph.remove(node as u64).map_err(native)?;
            match value {
                EngineValue::Null => {}
                EngineValue::Blob(bytes) => {
                    let value = Value::decode(bytes)?;
                    let values = index.config()?.components(&value)?;
                    reserve_one(&cache.graph)?;
                    cache.graph.add(node as u64, &values).map_err(native)?;
                }
                _ => return Err(stored("invalid redo value")),
            }
            cache.seq = integer(seq)?;
            cache.token = string(token)?;
        }
        self.ann_boundary()?;
        let result = operation(&cache.graph)?;
        self.ann_boundary()?;
        *slot = Some(cache);
        Ok(result)
    }
    fn ann_append(&self, index: &Index, node: i64, value: EngineValue) -> Result<()> {
        self.run_index_maintenance(
            &format!(
                "INSERT INTO {} (token,node,value) VALUES (uuid7_str(),?1,?2)",
                quote(&index.ann_log())
            ),
            &[EngineValue::from_i64(node), value],
        )?;
        let rows = self.run_index_maintenance(
            &format!("SELECT count(*) FROM {}", quote(&index.ann_log())),
            &[],
        )?;
        if integer(&rows[0][0])? as usize >= CHECKPOINT_EVENTS {
            let bytes = self.with_ann_graph(index, |graph| {
                graph.compact().map_err(native)?;
                snapshot(graph)
            })?;
            self.run_index_maintenance(
                &format!(
                    "UPDATE {} SET generation=uuid7_str(),graph=?1,digest=?2 WHERE slot=1",
                    quote(&index.ann_state())
                ),
                &[
                    EngineValue::Blob(bytes.clone()),
                    EngineValue::Blob(Sha256::digest(&bytes).to_vec()),
                ],
            )?;
            self.run_index_maintenance(&format!("DELETE FROM {}", quote(&index.ann_log())), &[])?;
        }
        Ok(())
    }
    pub(crate) fn insert_vector_entry(&self, index: &Index, doc: &Document) -> Result<()> {
        let key = index.document_keys(doc)?.remove(0);
        let id = doc
            .get("id")
            .ok_or_else(|| stored("missing record id"))?
            .encode()?;
        let rows = self.run_index_maintenance(
            &format!(
                "INSERT INTO {} VALUES (?1,?2) RETURNING rowid",
                quote(&index.storage)
            ),
            &[key.clone(), EngineValue::Blob(id)],
        )?;
        if !matches!(key, EngineValue::Null) {
            self.ann_append(index, integer(&rows[0][0])?, key)?;
        }
        Ok(())
    }
    pub(crate) fn delete_vector_entry(&self, index: &Index, id: &EngineValue) -> Result<()> {
        let rows = self.run_index_maintenance(
            &format!(
                "DELETE FROM {} WHERE id=?1 RETURNING rowid,\"key\"",
                quote(&index.storage)
            ),
            std::slice::from_ref(id),
        )?;
        for row in rows {
            if !matches!(row[1], EngineValue::Null) {
                self.ann_append(index, integer(&row[0])?, EngineValue::Null)?;
            }
        }
        Ok(())
    }
    /// Create a dense float32 HNSW index. Metrics are `cosine` and Euclidean `l2`.
    pub fn create_vector_index(
        &self,
        table: &str,
        name: &str,
        path: Vec<String>,
        dimensions: usize,
        metric: &str,
        if_not_exists: bool,
    ) -> Result<()> {
        self.create_vector_index_with_options(
            table,
            name,
            path,
            VectorIndexOptions {
                dimensions,
                metric: metric.into(),
                ..Default::default()
            },
            if_not_exists,
        )
    }
    pub fn create_vector_index_with_options(
        &self,
        table: &str,
        name: &str,
        path: Vec<String>,
        options: VectorIndexOptions,
        if_not_exists: bool,
    ) -> Result<()> {
        crate::validate_path(&path)?;
        let name = canonical(name)?;
        let config = Config {
            dimensions: options.dimensions,
            metric: options.metric,
            format: match options.quantization.to_ascii_lowercase().as_str() {
                "f32" => FORMAT,
                "f16" => FORMAT_F16,
                _ => return Err(invalid("quantization must be f32 or f16")),
            }
            .into(),
        };
        config.validate()?;
        let index = Index {
            kind: IndexKind::Vector,
            name: name.clone(),
            path,
            unique: false,
            storage: format!(
                "__romedb_i_{}",
                name.as_bytes()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ),
            fulltext: None,
            vector: Some(config),
            scalar: None,
            spatial: None,
        };
        self.index_build(||{
            let mut collection=self.catalog(table)?;
            if let Some(old)=collection.indexes.iter().find(|i|i.name==name) {
                if if_not_exists && old.kind==index.kind && old.path==index.path && old.vector==index.vector {return Ok(());}
                return Err(Error::AlreadyExists(name.clone()));
            }
            if !self.run("SELECT name FROM sqlite_schema WHERE name=?1 COLLATE NOCASE UNION ALL SELECT name FROM __romedb_catalog WHERE name=?1",&[text(&name)])?.is_empty(){return Err(Error::AlreadyExists(name.clone()));}
            crate::catalog::compatible_index(&collection,&index.path,index.kind)?; index.validate_vector_config(&collection)?;
            self.build_vector_storage(&index, &collection, None)?;
            collection.indexes.push(index.clone()); self.save_catalog(&collection)
        })
    }
    pub(crate) fn build_vector_storage(
        &self,
        index: &Index,
        collection: &Collection,
        budget: Option<&mut crate::budget::ResultBudget>,
    ) -> Result<()> {
        for ddl in [
            index.table_ddl(),
            index.index_ddl(),
            index.ann_state_ddl(),
            index.ann_log_ddl(),
        ] {
            self.run(&ddl, &[])?;
        }
        let mut graph = index.config()?.graph()?;
        crate::ann_distance::use_wide_registers(&mut graph)?;
        let threads = build_threads();
        let count = self.run(
            &format!("SELECT count(*) FROM {}", quote(&collection.storage)),
            &[],
        )?;
        graph
            .reserve_capacity_and_threads((integer(&count[0][0])? as usize).max(1), threads)
            .map_err(native)?;
        let mut added = Vec::new();
        self.document_batches(collection, crate::INDEX_BUILD_ROWS, budget, |documents| {
            let mut nodes = Vec::with_capacity(documents.len());
            for doc in documents {
                self.ann_boundary()?;
                let key = index.document_keys(doc)?.remove(0);
                let id = doc
                    .get("id")
                    .ok_or_else(|| stored("missing id"))?
                    .encode()?;
                let rows = self.run_index_maintenance(
                    &format!(
                        "INSERT INTO {} VALUES (?1,?2) RETURNING rowid",
                        quote(&index.storage)
                    ),
                    &[key, EngineValue::Blob(id)],
                )?;
                if let Some(value) = crate::path_value(doc, &index.path)? {
                    if !matches!(value, Value::Null) {
                        let values = index.config()?.components(value)?;
                        nodes.push((integer(&rows[0][0])? as u64, values));
                    }
                }
            }
            let threads = if graph.size() < FIRST_NODES {
                1
            } else {
                threads
            };
            added.extend(nodes.iter().map(|(node, _)| *node));
            add_together(&graph, nodes, threads, || self.ann_boundary())
        })?;
        let graph = reach_every_node(index.config()?, graph, &added, || self.ann_boundary())?;
        let bytes = snapshot(&graph)?;
        let digest = Sha256::digest(&bytes).to_vec();
        self.run_index_maintenance(
            &format!(
                "INSERT INTO {} VALUES (1,uuid7_str(),?1,?2)",
                quote(&index.ann_state())
            ),
            &[EngineValue::Blob(bytes), EngineValue::Blob(digest)],
        )?;
        Ok(())
    }
    pub(crate) fn audit_vector_index(&self, index: &Index) -> Result<()> {
        *self
            .ann_cache
            .lock()
            .map_err(|_| stored("cache mutex poisoned"))? = None;
        self.with_ann_graph(index, |graph| {
            let rows = self.run(
                &format!(
                    "SELECT rowid,\"key\" FROM {} WHERE \"key\" IS NOT NULL",
                    quote(&index.storage)
                ),
                &[],
            )?;
            if rows.len() != graph.size() {
                return Err(stored("graph cardinality mismatch"));
            }
            for row in rows {
                self.ann_boundary()?;
                let [node, EngineValue::Blob(value)] = row.as_slice() else {
                    return Err(stored("invalid graph entry"));
                };
                let mut expected = index.config()?.components(&Value::decode(value)?)?;
                if index.config()?.compressed() {
                    for component in &mut expected {
                        *component = half::f16::from_f32(*component).to_f32();
                    }
                }
                let mut actual = vec![0f32; expected.len()];
                if graph
                    .get(integer(node)? as u64, &mut actual)
                    .map_err(native)?
                    != 1
                    || actual != expected
                {
                    return Err(stored("stale or missing graph entry"));
                }
            }
            Ok(())
        })
    }
    pub(crate) fn vector_search_sql(
        &self,
        name: &Value,
        query: &Value,
        limit: &Value,
        filter: Option<&Value>,
        candidates: Option<&Value>,
    ) -> Result<String> {
        let Value::String(name) = name else {
            return Err(invalid("index name must be a string"));
        };
        let limit = match limit {
            Value::Integer(n) => *n as f64,
            Value::Number(n) => *n,
            _ => return Err(invalid("limit must be integer")),
        };
        if !(0.0..=10_000.0).contains(&limit) || limit.fract() != 0.0 {
            return Err(invalid("limit must be 0..10000"));
        }
        let candidates = match candidates {
            None => CANDIDATES,
            Some(Value::Integer(n @ 1..=10_000)) => *n as usize,
            Some(Value::Number(n)) if (1.0..=10_000.0).contains(n) && n.fract() == 0.0 => {
                *n as usize
            }
            Some(_) => return Err(invalid("candidates must be an integer from 1 to 10000")),
        };
        let hits = self.search_vectors_inner(
            name,
            query,
            limit as usize,
            filter.map(crate::search_filter::Input::Value),
            candidates,
        )?;
        let values = if hits.rows.is_empty() {
            "SELECT NULL,NULL WHERE 0".into()
        } else {
            let rows = hits
                .rows
                .into_iter()
                .map(|row| {
                    let [id, Value::Number(distance)] = row.as_slice() else {
                        return Err(stored("invalid ranked hit"));
                    };
                    Ok(format!(
                        "({},{distance:?})",
                        crate::blob_literal(&id.encode()?)
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            format!("VALUES {}", rows.join(","))
        };
        Ok(format!("WITH __romedb_ann_hnsw_hits(id,distance) AS MATERIALIZED ({values}) SELECT id,distance FROM __romedb_ann_hnsw_hits"))
    }
    /// Search an ANN index. Outer application filters apply after this ranked slice.
    /// Ties are stable within the approximate candidate set, not globally exact.
    pub fn search_vectors(&self, name: &str, query: &Value, limit: usize) -> Result<QueryResult> {
        self.search_vectors_inner(name, query, limit, None, CANDIDATES)
    }
    pub fn search_vectors_filtered(
        &self,
        name: &str,
        query: &Value,
        limit: usize,
        allowed: &[crate::Record],
    ) -> Result<QueryResult> {
        self.search_vectors_inner(
            name,
            query,
            limit,
            Some(crate::search_filter::Input::Records(allowed)),
            CANDIDATES,
        )
    }
    fn search_vectors_inner(
        &self,
        name: &str,
        query: &Value,
        limit: usize,
        filter: Option<crate::search_filter::Input<'_>>,
        candidates: usize,
    ) -> Result<QueryResult> {
        if limit > 10_000 {
            return Err(invalid("result limit exceeds 10000"));
        }
        let name = canonical(name)?;
        self.atomic(|| {
            let (table, index) = self
                .collections()?
                .into_iter()
                .find_map(|collection| {
                    collection
                        .indexes
                        .into_iter()
                        .find(|index| index.name == name)
                        .map(|index| (collection.name, index))
                })
                .ok_or_else(|| Error::NotFound(format!("vector index {name}")))?;
            if index.kind != IndexKind::Vector {
                return Err(invalid("search requires a vector index"));
            }
            let values = index.config()?.components(query)?;
            let original_query = index.config()?.raw_components(query)?;
            let query_length = original_query
                .iter()
                .map(|x| f64::from(*x).powi(2))
                .sum::<f64>()
                .sqrt();
            let filter = filter.map(|filter| filter.resolve(&table)).transpose()?;
            let allowed = filter
                .as_ref()
                .map(|filter| filter.nodes(self, &index))
                .transpose()?;
            let mut rows = Vec::new();
            if limit > 0 && allowed.as_ref().is_none_or(|nodes| !nodes.is_empty()) {
                let hits = self.with_ann_graph(&index, |graph| {
                    // The graph stays in memory for later searches, so each one sets this.
                    graph.change_expansion_search(candidates);
                    let most = if candidates < CANDIDATES {
                        candidates.max(limit)
                    } else {
                        usize::MAX
                    };
                    let count = limit.saturating_mul(4).min(most).min(graph.size());
                    match &allowed {
                        Some(allowed) => {
                            graph.filtered_search(&values, count, |node| allowed.contains(&node))
                        }
                        None => graph.search(&values, count),
                    }
                    .map_err(native)
                })?;
                let mut ordered = Vec::new();
                let candidates = index
                    .config()?
                    .candidates_that_can_be_results(&hits.distances, limit);
                for node in hits.keys.into_iter().take(candidates) {
                    // Candidate records are customer index reads, even though
                    // SQL lowering fetches them before the outer hit query runs.
                    // Graph loading/replay/traversal remain outside this meter.
                    let records = self.run_customer(
                        &format!(
                            "SELECT id,\"key\" FROM {} WHERE rowid=?1",
                            quote(&index.storage)
                        ),
                        &[EngineValue::from_i64(
                            i64::try_from(node).map_err(|_| stored("node overflow"))?,
                        )],
                    )?;
                    let [record] = records.as_slice() else {
                        return Err(stored("graph node has no record"));
                    };
                    let [EngineValue::Blob(id), EngineValue::Blob(vector)] = record.as_slice()
                    else {
                        return Err(stored("invalid graph record"));
                    };
                    let point = index.config()?.raw_components(&Value::decode(vector)?)?;
                    let distance = if index.config()?.metric == "cosine" {
                        let (mut dot, mut squares) = (0f64, 0f64);
                        for (a, b) in point.iter().zip(&original_query) {
                            let a = f64::from(*a);
                            dot += a * f64::from(*b);
                            squares += a * a;
                        }
                        let (na, nb) = (squares.sqrt(), query_length);
                        (1.0 - dot / (na * nb)).clamp(0.0, 2.0)
                    } else {
                        point
                            .iter()
                            .zip(&original_query)
                            .map(|(a, b)| (*a as f64 - *b as f64).powi(2))
                            .sum::<f64>()
                            .sqrt()
                    };
                    if !distance.is_finite() {
                        return Err(stored("non-finite candidate distance"));
                    }
                    ordered.push((distance, id.clone()));
                }
                ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                for (distance, id) in ordered.into_iter().take(limit) {
                    rows.push(vec![Value::decode(&id)?, Value::Number(distance)]);
                }
            }
            Ok(QueryResult {
                columns: vec!["id".into(), "distance".into()],
                rows,
                affected: 0,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_candidates_close_to_the_last_result_are_read_again() {
        let config = |format: &str| Config {
            dimensions: 2,
            metric: "cosine".into(),
            format: format.into(),
        };
        let distances = [0.1, 0.2, 0.3, 0.300_01, 0.31, 0.5];
        let full = config(FORMAT);
        for (limit, expected) in [(0, 6), (1, 1), (2, 2), (3, 4), (4, 4), (6, 6), (7, 6)] {
            assert_eq!(
                full.candidates_that_can_be_results(&distances, limit),
                expected,
                "{limit}"
            );
        }
        let half = config(FORMAT_F16);
        assert_eq!(half.candidates_that_can_be_results(&distances, 1), 6);
    }

    #[test]
    fn a_search_can_look_at_fewer_candidates_and_the_next_one_does_not() {
        const DIMENSIONS: usize = 32;
        let db = crate::Database::open(":memory:").unwrap();
        let connection = db.connect().unwrap();
        let empty = crate::Parameters::new();
        connection.execute("CREATE TABLE items", &empty).unwrap();
        let mut state = 7u64;
        let mut vector = || {
            (0..DIMENSIONS)
                .map(|_| {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    (state >> 40) as f32 / (1u64 << 24) as f32 - 0.5
                })
                .collect::<Vec<_>>()
        };
        connection.execute("BEGIN", &empty).unwrap();
        for id in 0..3000 {
            let params = crate::Parameters::from([
                ("$id".into(), Value::Integer(id)),
                ("$v".into(), Value::vector32(&vector()).unwrap()),
            ]);
            connection
                .execute(
                    "INSERT INTO items {id: type::record('items', $id), v: $v}",
                    &params,
                )
                .unwrap();
        }
        connection.execute("COMMIT", &empty).unwrap();
        connection
            .execute("CREATE SEARCH INDEX items_vec ON items(v) USING VECTOR WITH (dimensions = 32, metric = 'cosine')", &empty)
            .unwrap();
        let queries = (0..30)
            .map(|_| Value::vector32(&vector()).unwrap())
            .collect::<Vec<_>>();
        let search = |arguments: &str| {
            let sql = format!("SELECT id, distance FROM search::vector('items_vec', $v, 10{arguments}) ORDER BY distance, id");
            queries
                .iter()
                .map(|query| {
                    let params = crate::Parameters::from([("$v".into(), query.clone())]);
                    connection.execute(&sql, &params).unwrap().rows
                })
                .collect::<Vec<_>>()
        };
        let usual = search("");
        let few = search(", NULL, 10");
        assert!(few.iter().all(|rows| rows.len() == 10));
        let found_by_both = usual
            .iter()
            .zip(&few)
            .map(|(usual, few)| few.iter().filter(|row| usual.contains(row)).count())
            .sum::<usize>();
        assert!(
            (100..295).contains(&found_by_both),
            "10 candidates found {found_by_both} of 300"
        );
        assert_eq!(search(""), usual);
        assert_eq!(search(", NULL, 512"), usual);
    }
    #[test]
    fn graphs_built_by_one_or_more_threads_find_the_nearest_vectors() {
        const DIMENSIONS: usize = 24;
        let mut state = 88_172_645_463_325_252u64;
        let mut vector = || {
            let mut values: Vec<f32> = (0..DIMENSIONS)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 40) as f32 / (1u64 << 23) as f32 - 1.0
                })
                .collect();
            let length = values.iter().map(|x| x * x).sum::<f32>().sqrt();
            values.iter_mut().for_each(|x| *x /= length);
            values
        };
        let nodes: Vec<_> = (1..=1500u64).map(|node| (node, vector())).collect();
        let queries: Vec<_> = (0..20).map(|_| vector()).collect();
        let config = Config {
            dimensions: DIMENSIONS,
            metric: "cosine".into(),
            format: FORMAT.into(),
        };
        for threads in [1, 3, 8] {
            let mut graph = config.graph().unwrap();
            crate::ann_distance::use_wide_registers(&mut graph).unwrap();
            graph
                .reserve_capacity_and_threads(nodes.len(), threads)
                .unwrap();
            let all: Vec<_> = nodes.iter().map(|(node, _)| *node).collect();
            add_together(&graph, nodes.clone(), threads, || Ok(())).unwrap();
            let graph = reach_every_node(&config, graph, &all, || Ok(())).unwrap();
            assert_eq!(graph.size(), nodes.len());
            let mut found = 0;
            for query in &queries {
                let mut exact: Vec<_> = nodes
                    .iter()
                    .map(|(node, v)| {
                        let dot: f32 = v.iter().zip(query).map(|(a, b)| a * b).sum();
                        (1.0 - dot, *node)
                    })
                    .collect();
                exact.sort_by(|a, b| a.0.total_cmp(&b.0));
                let hits = graph.search(query, 10).unwrap().keys;
                found += exact[..10]
                    .iter()
                    .filter(|(_, node)| hits.contains(node))
                    .count();
            }
            assert!(found >= 198, "{threads} threads found {found} of 200");
            let again = nodes[..threads * NODES_PER_THREAD].to_vec();
            assert!(add_together(&graph, again, threads, || Ok(())).is_err());
        }
    }
    #[test]
    fn similar_vectors_added_at_the_same_moment_are_all_found() {
        let nodes: Vec<_> = (0..3000u16)
            .map(|n| (u64::from(n) + 1, vec![f32::from(n), 1.0]))
            .collect();
        let config = Config {
            dimensions: 2,
            metric: "l2".into(),
            format: FORMAT.into(),
        };
        let all: Vec<_> = nodes.iter().map(|(node, _)| *node).collect();
        for _ in 0..5 {
            let graph = config.graph().unwrap();
            graph.reserve_capacity_and_threads(nodes.len(), 8).unwrap();
            for nodes in nodes.chunks(1000) {
                add_together(&graph, nodes.to_vec(), 8, || Ok(())).unwrap();
            }
            let graph = reach_every_node(&config, graph, &all, || Ok(())).unwrap();
            assert_eq!(graph.size(), nodes.len());
            assert!(lost_nodes(&graph, &all).unwrap().is_empty());
            let found = graph.search(&[0.0, 1.0], nodes.len()).unwrap().keys;
            assert_eq!(found.len(), nodes.len());
        }
    }
    #[test]
    fn a_graph_can_be_built_again_from_its_own_vectors() {
        let config = Config {
            dimensions: 2,
            metric: "l2".into(),
            format: FORMAT.into(),
        };
        let graph = config.graph().unwrap();
        graph.reserve_capacity_and_threads(300, 1).unwrap();
        let nodes: Vec<u64> = (1..=300).collect();
        for node in &nodes {
            graph.add(*node, &[*node as f32, 1.0]).unwrap();
        }
        let again = build_again(&config, &graph, &nodes, || Ok(())).unwrap();
        assert_eq!(again.size(), 300);
        assert_eq!(again.search(&[7.2, 1.0], 2).unwrap().keys, [7, 8]);
        assert!(lost_nodes(&again, &nodes).unwrap().is_empty());
        assert!(build_again(&config, &graph, &nodes, || Err(stored("stop"))).is_err());
        let empty = config.graph().unwrap();
        assert!(reach_every_node(&config, empty, &[], || Ok(())).is_ok());
    }
    #[test]
    fn ann_metadata_checksum_and_graph_audit_reject_corruption() {
        let db = crate::Database::open(":memory:").unwrap();
        let c = db.connect().unwrap();
        c.execute(
            "INSERT INTO items {id:items:a,v:vector32('[1,0]')}",
            &Default::default(),
        )
        .unwrap();
        c.create_vector_index("items", "vec", vec!["v".into()], 2, "cosine", false)
            .unwrap();
        let collection = c.catalog("items").unwrap();
        let index = &collection.indexes[0];
        let metadata = serde_json::to_value(&collection).unwrap();
        for (path, value) in [
            ("/indexes/0/vector/format", serde_json::json!("unknown")),
            ("/indexes/0/vector/dimensions", serde_json::json!(0)),
            ("/indexes/0/unique", serde_json::json!(true)),
            ("/indexes/0/vector/metric", serde_json::json!("ip")),
        ] {
            let mut bad = metadata.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(crate::catalog::decode(&bad.to_string(), "items").is_err());
        }
        c.audit_vector_index(index).unwrap();
        c.run("SAVEPOINT corrupt", &[]).unwrap();
        c.run(
            &format!("UPDATE {} SET graph=x'010203'", quote(&index.ann_state())),
            &[],
        )
        .unwrap();
        assert!(c
            .audit_vector_index(index)
            .unwrap_err()
            .to_string()
            .contains("checksum"));
        c.run("ROLLBACK TO corrupt", &[]).unwrap();
        c.run("RELEASE corrupt", &[]).unwrap();
        c.audit_vector_index(index).unwrap();
        c.run(
            &format!("UPDATE {} SET \"key\"=?1", quote(&index.storage)),
            &[EngineValue::Blob(
                Value::vector32(&[0., 1.]).unwrap().encode().unwrap(),
            )],
        )
        .unwrap();
        assert!(c
            .audit_vector_index(index)
            .unwrap_err()
            .to_string()
            .contains("stale or missing"));
    }
    #[test]
    fn interrupted_ann_build_restores_prior_transaction_work() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let db = crate::Database::open(":memory:").unwrap();
        let c = db.connect().unwrap();
        c.execute("CREATE TABLE items", &Default::default())
            .unwrap();
        c.run("BEGIN", &[]).unwrap();
        for n in 0..100 {
            c.execute(
                &format!("INSERT INTO items {{v:vector32('[{n},1]')}}"),
                &Default::default(),
            )
            .unwrap();
        }
        let count = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        c.engine.set_progress_handler(
            1,
            Some(Box::new(move || seen.fetch_add(1, Ordering::SeqCst) == 100)),
        );
        let result = c.create_vector_index("items", "vec", vec!["v".into()], 2, "l2", false);
        c.engine.set_progress_handler(0, None);
        assert_eq!(result.unwrap_err().code(), "RDB_CANCELLED");
        assert!(count.load(Ordering::SeqCst) > 100);
        assert_eq!(
            c.documents(&c.catalog("items").unwrap()).unwrap().len(),
            100
        );
        assert!(c.catalog("items").unwrap().indexes.is_empty());
        c.validate_storage_schema().unwrap();
        c.create_vector_index("items", "vec", vec!["v".into()], 2, "l2", false)
            .unwrap();
        c.check_collection_integrity("items", Default::default())
            .unwrap();
        c.run("ROLLBACK", &[]).unwrap();
    }
}

#[cfg(test)]
mod topology_test {
    #[test]
    fn bulk_build_keeps_distinct_hnsw_levels() {
        let db = crate::Database::open(":memory:").unwrap();
        let c = db.connect().unwrap();
        c.execute("CREATE TABLE items", &Default::default())
            .unwrap();
        c.run("BEGIN", &[]).unwrap();
        for n in 0..256 {
            c.execute(
                &format!("INSERT INTO items {{v:vector32('[{n},1]')}}"),
                &Default::default(),
            )
            .unwrap();
        }
        c.create_vector_index("items", "vec", vec!["v".into()], 2, "l2", false)
            .unwrap();
        let index = c.catalog("items").unwrap().indexes.remove(0);
        c.with_ann_graph(&index, |graph| {
            assert_eq!(graph.stats_for_level(0).nodes, 256);
            let upper = graph.stats_for_level(1).nodes;
            assert!(
                upper > 0 && upper < 256,
                "upper layer must be a proper subset: {upper}"
            );
            Ok(())
        })
        .unwrap();
        c.run("COMMIT", &[]).unwrap();
    }
}

#[cfg(test)]
mod compressed_tests {
    use super::*;
    #[test]
    fn compressed_graph_coordinates_reduce_serialized_size() {
        let mut sizes = Vec::new();
        for format in [FORMAT, FORMAT_F16] {
            let config = Config {
                dimensions: 128,
                metric: "cosine".into(),
                format: format.into(),
            };
            let graph = config.graph().unwrap();
            graph.reserve(256).unwrap();
            for row in 0..256 {
                let vector = (0..128)
                    .map(|column| (((row * 131 + column * 17) % 1009) as f32 / 1009.0) - 0.5)
                    .collect::<Vec<_>>();
                graph
                    .add(
                        row as u64,
                        &config
                            .components(&Value::vector32(&vector).unwrap())
                            .unwrap(),
                    )
                    .unwrap();
            }
            sizes.push(snapshot(&graph).unwrap().len());
        }
        eprintln!("256 x 128 graph bytes: f32={}, f16={}", sizes[0], sizes[1]);
        assert!(sizes[1] + 256 * 128 < sizes[0], "{sizes:?}");
    }
    #[test]
    fn compressed_graph_identity_checks_cache_metadata_and_corruption() {
        let c = crate::Database::open(":memory:")
            .unwrap()
            .connect()
            .unwrap();
        c.execute(
            "INSERT INTO docs {id:docs:a,v:vector32('[1.0001,0.1234567]')}",
            &Default::default(),
        )
        .unwrap();
        c.execute("CREATE SEARCH INDEX compressed ON docs(v) USING VECTOR WITH(dimensions=2,metric='l2',quantization='f16')",&Default::default()).unwrap();
        let collection = c.catalog("docs").unwrap();
        assert_eq!(collection.version, 5);
        let index = collection.indexes[0].clone();
        c.audit_vector_index(&index).unwrap();
        let mut mismatched = index.clone();
        mismatched.vector.as_mut().unwrap().format = FORMAT.into();
        assert!(c.ann_cache.lock().unwrap().is_some());
        assert!(c
            .with_ann_graph(&mismatched, |_| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("graph metadata mismatch"));
        c.audit_vector_index(&index).unwrap();
        let metadata = serde_json::to_value(&collection).unwrap();
        for (path, value) in [
            ("/version", serde_json::json!(4)),
            (
                "/indexes/0/vector/format",
                serde_json::json!("usearch-2.26.2-f16-unknown"),
            ),
        ] {
            let mut changed = metadata.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert_eq!(
                crate::catalog::decode(&changed.to_string(), "docs")
                    .unwrap_err()
                    .code(),
                "RDB_STORAGE"
            );
        }
        c.run("SAVEPOINT corrupt", &[]).unwrap();
        c.run(
            &format!("UPDATE {} SET graph=x'010203'", quote(&index.ann_state())),
            &[],
        )
        .unwrap();
        c.discard_ann_cache(&index).unwrap();
        assert!(c
            .audit_vector_index(&index)
            .unwrap_err()
            .to_string()
            .contains("checksum"));
        c.run("ROLLBACK TO corrupt", &[]).unwrap();
        c.run("RELEASE corrupt", &[]).unwrap();
        c.audit_vector_index(&index).unwrap();
        c.run(
            &format!("UPDATE {} SET \"key\"=?1", quote(&index.storage)),
            &[EngineValue::Blob(
                Value::vector32(&[2.0, 1.0]).unwrap().encode().unwrap(),
            )],
        )
        .unwrap();
        assert!(c
            .audit_vector_index(&index)
            .unwrap_err()
            .to_string()
            .contains("stale or missing"));
    }
}
