//! Keep the latest update per id so a new or lagging window can replay
//! one item at a time. No snapshot has to fit in a single delivery.
use atrium_protocol::{limits, terminal::TerminalState, wire::ServerMessage};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Workspace,
    Worktree,
    Block,
    Terminal,
    Op,
    Run,
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Key(Kind, String);
struct Item {
    json: Arc<str>,
    parent: Option<String>,
    order: u64,
    finished: bool,
}

#[derive(Default)]
pub(crate) struct Cache {
    items: BTreeMap<Key, Item>,
    pub synced: bool,
}
impl Cache {
    pub fn keys(&self) -> impl Iterator<Item = Key> + '_ {
        self.items.keys().cloned()
    }
    pub fn get(&self, key: &Key) -> Option<Arc<str>> {
        self.items.get(key).map(|item| item.json.clone())
    }
    fn remove_tree(&mut self, id: &str) {
        self.items.remove(&Key(Kind::Worktree, id.into()));
        self.items.retain(|key, item| {
            !matches!(key.0, Kind::Run | Kind::Op | Kind::Terminal)
                || item.parent.as_deref() != Some(id)
        });
    }
    pub fn update(&mut self, message: ServerMessage, json: Arc<str>) {
        use ServerMessage::*;
        let (key, parent, order, finished) = match message {
            WorkspaceUpdated { workspace: w } => {
                (Key(Kind::Workspace, w.workspace_id.0), None, 0, false)
            }
            WorktreeUpdated { worktree: w } => (
                Key(Kind::Worktree, w.worktree_id.0),
                Some(w.workspace_id.0),
                0,
                false,
            ),
            BlockUpdated { block: b } => (Key(Kind::Block, b.block_id.0), None, 0, false),
            TerminalUpdated { terminal: t } => (
                Key(Kind::Terminal, t.terminal_id.0),
                Some(t.worktree_id.0),
                t.created_at_ms,
                matches!(t.state, TerminalState::Exited { .. }),
            ),
            GitOpUpdated { op } => (
                Key(Kind::Op, op.op_id.0),
                Some(op.worktree_id.0),
                op.started_at_ms,
                op.finished_at_ms.is_some(),
            ),
            CheckRunUpdated { run } => (
                Key(Kind::Run, run.run_id.0),
                Some(run.worktree_id.0),
                run.seq,
                run.finished_at_ms.is_some(),
            ),
            WorkspaceRemoved { workspace_id } => {
                self.items
                    .remove(&Key(Kind::Workspace, workspace_id.0.clone()));
                let children: Vec<_> = self
                    .items
                    .iter()
                    .filter(|(k, i)| {
                        k.0 == Kind::Worktree && i.parent.as_ref() == Some(&workspace_id.0)
                    })
                    .map(|(k, _)| k.1.clone())
                    .collect();
                for id in children {
                    self.remove_tree(&id);
                }
                return;
            }
            WorktreeRemoved { worktree_id } => {
                self.remove_tree(&worktree_id.0);
                return;
            }
            BlockRemoved { block_id } => {
                self.items.remove(&Key(Kind::Block, block_id.0));
                return;
            }
            WorkspacesSynced => {
                self.synced = true;
                return;
            }
            _ => return,
        };
        let kind = key.0;
        self.items.insert(
            key,
            Item {
                json,
                parent: parent.clone(),
                order,
                finished,
            },
        );
        if !finished {
            return;
        }
        let keep = match kind {
            Kind::Op => limits::GIT_OPS_KEPT_PER_WORKTREE,
            Kind::Run => limits::CHECK_RUNS_KEPT_PER_WORKTREE,
            Kind::Terminal => limits::TERMINALS_EXITED_KEPT,
            _ => return,
        };
        let mut old: Vec<_> = self
            .items
            .iter()
            .filter(|(k, i)| {
                k.0 == kind && i.finished && (kind == Kind::Terminal || i.parent == parent)
            })
            .map(|(k, i)| (i.order, k.clone()))
            .collect();
        if old.len() > keep {
            old.sort_unstable();
            for (_, key) in old.iter().take(old.len() - keep) {
                self.items.remove(key);
            }
        }
    }
}
