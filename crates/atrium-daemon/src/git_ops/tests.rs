//! What can't be arranged through the socket.
use super::*;

#[test]
fn previews_are_bounded_and_the_used_ones_go_first() {
    let state = State::default();
    let start = Instant::now();
    let id = |n: usize| PreviewId(format!("pv_{n:016x}"));
    let add = |n: usize| {
        let preview = Preview {
            expires: start + Duration::from_secs(n as u64),
            used: n == 5,
            worktree: WorktreeId("wt_0000000000000001".into()),
            spec: Spec::Push(PushSpec {
                branch: "b".into(),
                commit: "c".into(),
                remote: "origin".into(),
                url: "u".into(),
                dest_ref: "refs/heads/b".into(),
                remote_tip: None,
                commits: None,
            }),
        };
        state.add_preview(id(n), preview);
    };
    let has = |n: usize| locked(&state.previews).contains_key(&id(n));
    (0..MAX_PREVIEWS).for_each(add);
    assert!(has(0) && has(5));
    add(MAX_PREVIEWS);
    assert!(has(0) && !has(5), "the used one");
    add(MAX_PREVIEWS + 1);
    assert!(!has(0) && has(1), "then the oldest");
    assert_eq!(locked(&state.previews).len(), MAX_PREVIEWS);
}
