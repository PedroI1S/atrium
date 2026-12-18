//! Observation times of reasoning blocks (contract `docs/contracts/m2-stage1.md`
//! §3.4, CR-27).
//!
//! A block starts at the first record that names it and ends at the record that
//! completes it, or at the turn's or session's end. Both times are the ones the
//! adapter gave with those records; nothing here reads a clock. An unknown time
//! stays unknown: it is never guessed and never written as 0.

/// The reasoning blocks that were named and are not completed, each with the
/// time it was first named, in naming order.
#[derive(Debug, Default)]
pub(crate) struct OpenBlocks(Vec<(String, u64)>);

impl OpenBlocks {
    /// A record at `at_ms` names the block; only the first one counts.
    pub(crate) fn start(&mut self, id: &str, at_ms: u64) {
        if !self.0.iter().any(|(open, _)| open == id) {
            self.0.push((id.to_owned(), at_ms));
        }
    }

    /// Completes a block and returns how long it lasted. `None` when no earlier
    /// record named it, or the completing record's time is unknown.
    pub(crate) fn take(&mut self, id: &str, at_ms: Option<u64>) -> Option<u64> {
        let i = self.0.iter().position(|(open, _)| open == id)?;
        let (_, started) = self.0.remove(i);
        at_ms.map(|at| at.saturating_sub(started))
    }

    /// Completes every block that is still open, in naming order. Without a
    /// time for the end there is nothing to report, and all are forgotten.
    pub(crate) fn drain(&mut self, at_ms: Option<u64>) -> Vec<(String, u64)> {
        std::mem::take(&mut self.0)
            .into_iter()
            .filter_map(|(id, started)| at_ms.map(|at| (id, at.saturating_sub(started))))
            .collect()
    }
}
