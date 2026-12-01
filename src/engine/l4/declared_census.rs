//! ENG-163 byte census (`aldump --declared-refs-bytes`): the heap bytes and
//! allocations of the declared-reference rows per holder, by walk (each string
//! and slice at its length, recursed; allocator overhead excluded). A buffer
//! counts once, in the first holder that reaches it; a later holder reaching it
//! counts its rows as shared. A measurement tool, not a product path.
#![doc(hidden)]

use std::collections::HashSet;

use al_syntax::ir::{DeclaredFieldRef, RefTarget};

use crate::program::model::role::Role;
use crate::program::model::workspace::{Model, ModelDeclRows, ModelDeclaredRefs};

/// One holder's figures.
#[derive(Debug, Default, Clone)]
pub struct Bucket {
    pub holder: &'static str,
    pub rows: usize,
    /// Rows whose buffer an earlier holder already counted.
    pub shared_rows: usize,
    pub bytes: usize,
    pub allocs: usize,
}

#[derive(Debug, Default)]
pub struct DeclCensus {
    seen: HashSet<usize>,
    pub buckets: Vec<Bucket>,
}

impl DeclCensus {
    fn bucket(&mut self, holder: &'static str) -> &mut Bucket {
        let i = match self.buckets.iter().position(|b| b.holder == holder) {
            Some(i) => i,
            None => {
                self.buckets.push(Bucket {
                    holder,
                    ..Bucket::default()
                });
                self.buckets.len() - 1
            }
        };
        &mut self.buckets[i]
    }

    /// One object's IR rows (an `Arc<[_]>`: its header and slice).
    pub fn ir(&mut self, holder: &'static str, rows: &[DeclaredFieldRef]) {
        if rows.is_empty() {
            return;
        }
        let mut h = Heap::default();
        let fresh = self.seen.insert(rows.as_ptr() as usize);
        if fresh {
            h.add(2 * size_of::<usize>() + size_of_val(rows));
            for r in rows {
                h.row(r);
            }
        }
        let b = self.bucket(holder);
        if fresh {
            b.rows += rows.len();
        } else {
            b.shared_rows += rows.len();
        }
        b.bytes += h.0;
        b.allocs += h.1;
    }

    /// One object's model rows: its own box, then the shared rows (counted once).
    pub fn model(&mut self, holder: &'static str, d: &ModelDeclaredRefs) {
        let mut h = Heap::default();
        h.add(size_of::<ModelDeclaredRefs>());
        let rows: &ModelDeclRows = &d.rows;
        let rows_fresh = self.seen.insert(std::ptr::from_ref(rows) as usize);
        if rows_fresh {
            h.add(2 * size_of::<usize>() + size_of::<ModelDeclRows>());
            h.add(size_of_val(&*rows.anchors));
            h.add(size_of_val(&*rows.var_tables));
            for (_, t) in rows.var_tables.iter() {
                h.add(size_of_val(&**t));
                for x in t.iter().flatten() {
                    h.add(x.len());
                }
            }
            h.add(size_of_val(&*rows.host_tables));
            for t in rows.host_tables.iter() {
                h.add(t.len());
            }
        }
        let refs_fresh = self.seen.insert(rows.refs.as_ptr() as usize);
        if refs_fresh {
            h.add(2 * size_of::<usize>() + size_of_val(&*rows.refs));
            for r in rows.refs.iter() {
                h.row(r);
            }
        }
        let b = self.bucket(holder);
        if refs_fresh {
            b.rows += rows.len();
        } else {
            b.shared_rows += rows.len();
        }
        b.bytes += h.0;
        b.allocs += h.1;
    }
}

#[derive(Default)]
struct Heap(usize, usize);

impl Heap {
    fn add(&mut self, bytes: usize) {
        if bytes > 0 {
            self.0 += bytes;
            self.1 += 1;
        }
    }

    fn strs(&mut self, v: &[Box<str>]) {
        self.add(size_of_val(v));
        for x in v {
            self.add(x.len());
        }
    }

    fn row(&mut self, r: &DeclaredFieldRef) {
        self.add(r.holder.len());
        match &r.target {
            RefTarget::Host { field, .. } => self.add(field.len()),
            RefTarget::Dotted { segments } => self.strs(segments),
            RefTarget::InTarget { segments, field } => {
                self.strs(segments);
                self.add(field.len());
            }
            RefTarget::Variable { var, field } => {
                self.add(var.len());
                self.add(field.len());
            }
            RefTarget::LinkedPage { pages, field } => {
                self.strs(pages);
                self.add(field.len());
            }
            RefTarget::Unread { text } => self.add(text.len()),
        }
        if let Some(c) = &r.detail.condition {
            self.add(c.len());
        }
    }
}

/// The model's holders. A model that did not declare the declared references
/// holds none, which must not read as zero bytes: it panics (Fable r22).
pub fn census_model(model: &Model, c: &mut DeclCensus) {
    super::declared_refs::assert_built(model);
    for o in &model.workspace.objects {
        if let Some(d) = o.declared_refs.as_deref() {
            let holder = match model.object_role(o) {
                Role::Primary => "model (workspace objects)",
                Role::Dependency => "model (dependency objects)",
            };
            c.model(holder, d);
        }
    }
}
