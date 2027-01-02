//! Ordering refs by the `--sort` keys.
//!
//! The sort is our own because git's order does not come from one consistent
//! comparison. A key on a date with a format compares timestamps until an
//! object of the kind that has the date was read, and the formatted texts from
//! the next comparison on, so the result depends on which refs are compared,
//! and in what order. The standard library's sorts promise neither, and may
//! panic on such a comparison. Refs are read only as comparisons need them,
//! which also decides the broken object that is reported, if any is.
//!
//! It is a top-down merge sort: the left half, half the length rounded down,
//! is sorted before the right one, and the left ref comes first on a tie.

use std::cmp::Ordering;

use super::atom::Atom;
use super::{
    FieldError,
    Fields,
    Value,
};

/// One `--sort` key.
#[derive(Debug, Clone, Copy)]
pub struct SortKey {
    pub(super) field: usize,
    pub(super) descending: bool,
}

/// The outcome of a sort of refs given by their indices.
pub struct Sorted {
    pub order: Vec<usize>,
    /// The values of each ref a comparison read, by its index.
    pub values: Vec<Option<Vec<Value>>>,
}

struct Sorter<'a, F> {
    fields: &'a Fields,
    keys: &'a [SortKey],
    load: F,
    values: Vec<Option<Vec<Value>>>,
    /// For each field, whether it is now compared by its text.
    as_text: Vec<bool>,
}

impl Fields {
    /// Sorts `count` refs, listed in name order, by `keys`, the last of which
    /// counts most. `load` gives a ref's values.
    ///
    /// # Errors
    ///
    /// Returns the first error of `load`.
    pub fn sort(
        &self,
        keys: &[SortKey],
        count: usize,
        load: impl FnMut(usize) -> Result<Vec<Value>, FieldError>,
    ) -> Result<Sorted, FieldError> {
        let mut sorter = Sorter {
            fields: self,
            keys,
            load,
            values: (0..count).map(|_| None).collect(),
            as_text: vec![false; self.atoms.len()],
        };
        let mut order: Vec<usize> = (0..count).collect();
        sorter.merge_sort(&mut order, &mut Vec::new())?;
        Ok(Sorted {
            order,
            values: sorter.values,
        })
    }
}

impl<F: FnMut(usize) -> Result<Vec<Value>, FieldError>> Sorter<'_, F> {
    fn merge_sort(&mut self, refs: &mut [usize], left: &mut Vec<usize>) -> Result<(), FieldError> {
        if refs.len() < 2 {
            return Ok(());
        }
        let half = refs.len() / 2;
        self.merge_sort(&mut refs[..half], left)?;
        self.merge_sort(&mut refs[half..], left)?;
        left.clear();
        left.extend_from_slice(&refs[..half]);
        let (mut taken, mut right, mut at) = (0, half, 0);
        while taken < left.len() && right < refs.len() {
            if self.compare(left[taken], refs[right])?.is_le() {
                refs[at] = left[taken];
                taken += 1;
            } else {
                refs[at] = refs[right];
                right += 1;
            }
            at += 1;
        }
        // What is left of the right half is already in place.
        let rest = &left[taken..];
        refs[at..at + rest.len()].copy_from_slice(rest);
        Ok(())
    }

    fn read(&mut self, index: usize) -> Result<(), FieldError> {
        if self.values[index].is_some() {
            return Ok(());
        }
        let values = (self.load)(index)?;
        for (as_text, value) in self.as_text.iter_mut().zip(&values) {
            *as_text |= value.by_text;
        }
        self.values[index] = Some(values);
        Ok(())
    }

    fn compare(&mut self, a: usize, b: usize) -> Result<Ordering, FieldError> {
        let keys = self.keys;
        for key in keys.iter().rev() {
            // How to compare is settled before these refs are read.
            let as_text = self.as_text.get(key.field) == Some(&true);
            self.read(a)?;
            self.read(b)?;
            let value = |index: usize| self.values[index].as_ref()?.get(key.field);
            let (Some(a), Some(b)) = (value(a), value(b)) else {
                continue;
            };
            let numeric = !as_text
                && self
                    .fields
                    .atoms
                    .get(key.field)
                    .is_some_and(Atom::is_numeric);
            let order = if numeric {
                a.number.cmp(&b.number)
            } else {
                a.text.cmp(&b.text)
            };
            if order.is_ne() {
                return Ok(if key.descending {
                    order.reverse()
                } else {
                    order
                });
            }
        }
        Ok(Ordering::Equal)
    }
}
