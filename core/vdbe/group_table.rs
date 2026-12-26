use crate::{
    alloc::TryClone,
    translate::collate::CollationSeq,
    types::{Value, ValueRef},
    vdbe::{
        hash_table::{hash_join_key, keys_equal_distinct},
        Register,
    },
    Result,
};
use rustc_hash::FxHashMap as HashMap;
use smallvec::SmallVec;
use std::ops::Range;

const MAX_ROW_BYTES: usize = 8 * 1024 * 1024;

struct Group {
    row: Vec<Value>,
    accumulators: Vec<Register>,
    next_with_same_hash: Option<usize>,
}

/// Aggregates the rows of a GROUP BY without sorting them. The accumulators of the
/// current group are in the registers, where the usual AggStep instructions find them.
/// A full table takes no new groups: the caller sends their rows to the sorter, so a
/// group is either here or in the sorter, never in both.
pub struct GroupTable {
    first_with_hash: HashMap<u64, usize>,
    groups: Vec<Group>,
    current: Option<usize>,
    missing_hash: u64,
    full: bool,
    row_bytes: usize,
    max_groups: usize,
    returned: usize,
}

impl GroupTable {
    pub fn new(max_groups: usize) -> Self {
        Self {
            first_with_hash: HashMap::default(),
            groups: Vec::new(),
            current: None,
            missing_hash: 0,
            full: false,
            row_bytes: 0,
            max_groups,
            returned: 0,
        }
    }

    /// Finds the group of a key and puts its accumulators in the registers. Returns false when
    /// the table does not have the group. [`Self::add`] can then add it.
    pub fn enter(
        &mut self,
        registers: &mut [Register],
        key: Range<usize>,
        accumulators: Range<usize>,
        collations: &[CollationSeq],
    ) -> Result<bool> {
        let num_keys = key.len();
        let key: SmallVec<[ValueRef; 4]> = registers[key]
            .iter()
            .map(|register| register.get_value().as_ref())
            .collect();
        let is_group =
            |group: &Group| keys_equal_distinct(&group.row[..num_keys], &key, collations);
        if self.current.is_some_and(|at| is_group(&self.groups[at])) {
            return Ok(true);
        }
        let hash = hash_join_key(&key, collations);
        self.missing_hash = hash;
        let mut found = self.first_with_hash.get(&hash).copied();
        while let Some(at) = found {
            if is_group(&self.groups[at]) {
                break;
            }
            found = self.groups[at].next_with_same_hash;
        }
        drop(key);
        let Some(at) = found else {
            return Ok(false);
        };
        self.leave(registers, accumulators.clone());
        self.exchange(at, registers, accumulators);
        self.current = Some(at);
        Ok(true)
    }

    /// Adds the group that the last call of [`Self::enter`] did not find. The row starts with
    /// its key. Returns false when the table is full.
    pub fn add(
        &mut self,
        registers: &mut [Register],
        row: Range<usize>,
        accumulators: Range<usize>,
    ) -> Result<bool> {
        if self.full {
            return Ok(false);
        }
        let mut values = Vec::new();
        values.try_reserve_exact(row.len())?;
        for register in &registers[row] {
            let value = register.get_value().try_clone()?;
            self.row_bytes += size_of::<Value>() + heap_bytes(&value);
            values.push(value);
        }
        let mut empty = Vec::new();
        empty.try_reserve_exact(accumulators.len())?;
        empty.resize_with(accumulators.len(), || Register::Value(Value::Null));
        self.groups.try_reserve(1)?;
        self.first_with_hash.try_reserve(1)?;
        let at = self.groups.len();
        let next_with_same_hash = self.first_with_hash.insert(self.missing_hash, at);
        self.groups.push(Group {
            row: values,
            accumulators: empty,
            next_with_same_hash,
        });
        self.full = self.groups.len() >= self.max_groups || self.row_bytes > MAX_ROW_BYTES;
        self.leave(registers, accumulators.clone());
        self.exchange(at, registers, accumulators);
        self.current = Some(at);
        Ok(true)
    }

    /// Puts the row of the next group in the registers and returns the number of the group.
    pub fn next_row(
        &mut self,
        registers: &mut [Register],
        row: Range<usize>,
        accumulators: Range<usize>,
    ) -> Option<usize> {
        self.leave(registers, accumulators);
        let at = self.returned;
        let group = self.groups.get_mut(at)?;
        self.returned += 1;
        for (register, value) in registers[row].iter_mut().zip(&mut group.row) {
            *register = Register::Value(std::mem::replace(value, Value::Null));
        }
        Some(at)
    }

    pub fn take(&mut self, at: usize, registers: &mut [Register], accumulators: Range<usize>) {
        self.exchange(at, registers, accumulators);
    }

    fn leave(&mut self, registers: &mut [Register], accumulators: Range<usize>) {
        if let Some(at) = self.current.take() {
            self.exchange(at, registers, accumulators);
        }
    }

    fn exchange(&mut self, at: usize, registers: &mut [Register], accumulators: Range<usize>) {
        registers[accumulators].swap_with_slice(&mut self.groups[at].accumulators);
    }
}

fn heap_bytes(value: &Value) -> usize {
    match value {
        Value::Text(text) => text.as_str().len(),
        Value::Blob(blob) => blob.len(),
        _ => 0,
    }
}
