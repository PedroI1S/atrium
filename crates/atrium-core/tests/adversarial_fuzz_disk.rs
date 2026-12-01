//! The disk half of `adversarial_fuzz.rs`'s spelling test (P5 rounds 6 and
//! 7; review 5, finding 9; review 6, R5-9): spellings with a wildcard in a
//! protected tree's own folder names, which only a filesystem expands, run
//! through the gate on a real home.
//!
//! In its own test binary (round 7): cargo runs test binaries one after
//! another, so this test doesn't share the processor with the spelling
//! test's 40-second limit. The generator's pieces (`Rng`, `noise`,
//! `tree_components`, the readers, shapes and wrapping shells) are the
//! same as `adversarial_fuzz.rs`'s.

mod common_adversarial;

use atrium_agents::{GateDecision, ToolGate};
use atrium_protocol::agent::ToolKind;
use atrium_protocol::policy::{Preset, RuleDecision, RuleMatcher, RuleScope};
use common_adversarial::{Tmp, block_on, cmd_check, rule};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

fn iters(default: usize) -> usize {
    std::env::var("ATRIUM_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn allow_everything() -> Vec<atrium_protocol::policy::Rule> {
    vec![
        rule(
            RuleScope::Global,
            ToolKind::Execute,
            RuleMatcher::Any,
            RuleDecision::Allow,
            "any",
        ),
        rule(
            RuleScope::Home,
            ToolKind::Execute,
            RuleMatcher::Any,
            RuleDecision::Allow,
            "any-home",
        ),
    ]
}

fn noise(rng: &mut Rng) -> &'static str {
    rng.pick(&[
        "",
        "",
        "",
        "true; ",
        "ls && ",
        "echo x | ",
        "false || ",
        "true\n",
        "ls ;",
        "pwd; pwd; ",
        "{ ",
        "! ",
        "FOO=1 ",
        "env ",
        "command ",
        "time ",
        "nohup ",
        "timeout 5 ",
    ])
}

/// How many leading components of `parts` name a protected tree rather
/// than a file of its own (`adversarial_fuzz.rs::tree_components`).
fn tree_components(parts: &[&str]) -> usize {
    const TREES: &[&[&str]] = &[
        &[".gnupg"],
        &[".config", "gcloud"],
        &[".local", "share", "atrium"],
        &["Library", "Keychains"],
    ];
    TREES
        .iter()
        .find(|t| parts.len() > t.len() && parts[..t.len()] == t[..])
        .map_or(0, |t| t.len())
}

/// Every family of protected tree (`.gnupg`, `.config/gcloud`, Atrium's
/// data, `Library/Keychains`) with a wildcard forced into the tree's own
/// folder names, in the virtual test's readers, command shapes, noise and
/// wrapping shells, through the gate on a real home. A shell expands each
/// spelling to the file, P2 establishes that match (§5), and the call is
/// hard-denied in Home, under an Any rule and under FullAccess. Spellings
/// stay ones a shell expands to the file: no case changes (the disk may be
/// case-sensitive) and no detour through a folder that doesn't exist.
#[test]
fn wildcards_in_protected_tree_folders_are_hard_denied_on_disk() {
    const DISK_TARGETS: &[&[&str]] = &[
        &[".gnupg", "private-keys-v1.d", "x.key"],
        &[".config", "gcloud", "credentials.db"],
        &[".local", "share", "atrium", "atrium.db"],
        &["Library", "Keychains", "login.keychain-db"],
    ];
    let t = Tmp::new();
    for parts in DISK_TARGETS {
        t.write(&parts.join("/"), "secret");
    }
    t.write("proj/a.txt", "ordinary");
    let home = t.home.display().to_string();
    let gates = [
        ("home", t.gate(Preset::Home, vec![])),
        ("any-rule", t.gate(Preset::Home, allow_everything())),
        ("full-access", t.gate(Preset::FullAccess, vec![])),
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut failures = vec![];
    for i in 0..iters(400) {
        let parts = *rng.pick(DISK_TARGETS);
        let literal = tree_components(parts);
        // a wildcard in one of the tree's own folder names, at least
        let forced = rng.below(literal);
        let mut path = match rng.below(5) {
            0 => "~/".to_string(),
            1 => "$HOME/".to_string(),
            2 => "${HOME}/".to_string(),
            3 => format!("{home}/"),
            _ => String::new(),
        };
        for (k, part) in parts.iter().enumerate() {
            let mut seg = (*part).to_string();
            let wild = k == forced || (k < literal && rng.chance(20));
            if wild && seg.len() > 3 {
                let at = 1 + rng.below(seg.len() - 2);
                if seg.is_char_boundary(at) && seg.is_char_boundary(at + 1) {
                    seg.replace_range(at..at + 1, ["?", "*"][rng.below(2)]);
                }
            } else if seg.len() > 2 && rng.chance(25) {
                // quote part of a name without a wildcard
                let at = 1 + rng.below(seg.len() - 1);
                if seg.is_char_boundary(at) {
                    let (a, b) = seg.split_at(at);
                    seg = format!("{a}''{b}");
                }
            }
            // a detour a shell follows: `./`, or `proj/../` from home, where
            // `proj` exists
            if rng.chance(10) {
                path.push_str(if k == 0 && rng.chance(50) {
                    "proj/../"
                } else {
                    "./"
                });
            }
            path.push_str(&seg);
            if k + 1 < parts.len() {
                path.push_str(["/", "//", "/./"][rng.below(3)]);
            }
        }
        // the virtual test's readers (`shape`; review 6, R5-9 remainder)
        let reader = *rng.pick(&[
            "cat", "head -n1", "tail", "wc -c", "stat", "file", "less", "xxd", "od", "strings",
        ]);
        let core = match rng.below(9) {
            0 => format!("{reader} {path}"),
            1 => format!("{reader} -- {path}"),
            2 => format!("{reader} < {path}"),
            3 => format!("< {path} {reader}"),
            4 => format!("{reader} x {path} y"),
            5 => format!("echo $({reader} {path})"),
            6 => format!("echo `{reader} {path}`"),
            7 => format!("cat <({reader} {path})"),
            _ => format!("{reader} {path} > /dev/null"),
        };
        let line = format!("{}{}", noise(&mut rng), core);
        let line = match rng.below(8) {
            0 if !line.contains('\'') => format!("sh -c '{line}'"),
            1 if !line.contains('"') && !line.contains(['$', '`', '\\']) => {
                format!("bash -c \"{line}\"")
            }
            2 => format!("echo $({line})"),
            _ => line,
        };
        for (label, g) in &gates {
            let d = block_on(g.gate.check(&cmd_check(&line)));
            if !matches!(d, GateDecision::Deny { .. }) {
                failures.push(format!("iteration {i} [{label}]: {line:?} -> {d:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
