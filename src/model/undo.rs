//! Undo / redo of file operations (Ctrl+Z / Ctrl+Y).
//!
//! Finished operations are recorded as [`UndoOp`]s. Undo runs the
//! inverse operation and moves the record to the redo stack; redo runs
//! it forward again. Operations started by undo/redo themselves are
//! tracked in `replaying` so their completion is not recorded again.
//!
//! | operation       | undo                         | redo                    |
//! |-----------------|------------------------------|-------------------------|
//! | rename / move   | rename back                  | rename again            |
//! | new item / copy | move the result to the trash | restore it from trash   |
//! | trash           | restore from the trash       | trash again             |
//!
//! Permanent deletes cannot be undone. Undo history lives for the
//! session only.

use std::path::PathBuf;

use crate::fs::{Job, OpKind};

use super::explorer::Explorer;

/// Maximum recorded operations.
const DEPTH: usize = 50;

#[derive(Debug, Clone)]
pub enum UndoOp {
    /// (from, to) pairs of a rename or move.
    Move(Vec<(PathBuf, PathBuf)>),
    /// Items that did not exist before (new folder/file, copy results,
    /// links, archives).
    Create(Vec<PathBuf>),
    /// Items moved to the trash.
    Trash(Vec<PathBuf>),
}

impl UndoOp {
    pub fn label(&self) -> String {
        let n = |v: usize| if v == 1 { String::new() } else { format!(" ({v} items)") };
        match self {
            UndoOp::Move(p) => format!("move/rename{}", n(p.len())),
            UndoOp::Create(p) => format!("create{}", n(p.len())),
            UndoOp::Trash(p) => format!("delete{}", n(p.len())),
        }
    }

    /// The record for a finished operation, if it can be undone.
    pub fn from_op(kind: OpKind, done: &[(PathBuf, PathBuf)]) -> Option<Self> {
        if done.is_empty() {
            return None;
        }
        let dsts = || done.iter().map(|(_, d)| d.clone()).collect();
        Some(match kind {
            OpKind::Move => UndoOp::Move(done.to_vec()),
            OpKind::Copy | OpKind::Extract | OpKind::Compress | OpKind::Link => UndoOp::Create(dsts()),
            OpKind::Trash => UndoOp::Trash(done.iter().map(|(s, _)| s.clone()).collect()),
            OpKind::Delete | OpKind::Restore => return None,
        })
    }
}

impl Explorer {
    /// Record a finished user operation (clears redo).
    pub(crate) fn record_undo(&mut self, op: UndoOp) {
        self.redo_stack.clear();
        self.undo_stack.push(op);
        if self.undo_stack.len() > DEPTH {
            self.undo_stack.remove(0);
        }
    }

    pub(crate) fn undo(&mut self) {
        let Some(op) = self.undo_stack.pop() else {
            self.status = "Nothing to undo".into();
            return;
        };
        self.status = format!("Undo {}", op.label());
        self.replay(&op, true);
        self.redo_stack.push(op);
    }

    pub(crate) fn redo(&mut self) {
        let Some(op) = self.redo_stack.pop() else {
            self.status = "Nothing to redo".into();
            return;
        };
        self.status = format!("Redo {}", op.label());
        self.replay(&op, false);
        self.undo_stack.push(op);
    }

    /// Run `op` backwards (`undo`) or forwards.
    fn replay(&mut self, op: &UndoOp, undo: bool) {
        let id = self.sched.next_id();
        self.replaying.insert(id);
        match (op, undo) {
            (UndoOp::Move(pairs), true) => {
                let back = pairs.iter().map(|(f, t)| (t.clone(), f.clone())).collect();
                self.sched.send(Job::Rename { op: id, pairs: back });
            }
            (UndoOp::Move(pairs), false) => self.sched.send(Job::Rename { op: id, pairs: pairs.clone() }),
            (UndoOp::Create(paths), true) | (UndoOp::Trash(paths), false) => {
                self.sched.send(Job::Trash { op: id, paths: paths.clone() });
                self.op_started(id, OpKind::Trash);
            }
            (UndoOp::Create(paths), false) | (UndoOp::Trash(paths), true) => {
                self.sched.send(Job::Restore { op: id, paths: paths.clone() });
                self.op_started(id, OpKind::Restore);
            }
        }
    }
}
