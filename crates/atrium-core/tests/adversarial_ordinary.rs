//! M1-13, third part, step 5: the table of ordinary lines.
//!
//! Lines taken from the security review
//! (`docs/agents/reviews/M1-13-adversarial.md`), the brief and everyday Home
//! use, each with the verdict it has on `dev` (the contract's behaviour that
//! the branch must keep: "no stricter on ordinary lines"; a false hard deny
//! can't be overridden). The verdicts were obtained by running this very
//! table against `dev`'s `crates/atrium-core/src` (see the handoff), not by
//! guessing.
//!
//! Each row is `[home, prefix, any, full]`, the review's four settings:
//! preset Home with no rules; Home with global `CommandPrefix` allow rules for
//! `cd`, `cat`, `pushd`, `popd`, `ls`; Home with one global `Any` allow rule
//! for Execute; preset FullAccess. Verdicts: `Allow`, `Ask`, `Deny` (a Deny
//! with a reason, such as "too large to check") or `Hard(<id>)`.
//!
//! The tests fail where the branch is stricter than `dev` (that is the
//! review's finding 6, 10 and 12) and are not ignored. Nothing is executed.

mod common_adversarial;

use atrium_agents::{GateDecision, ToolGate};
use atrium_protocol::agent::ToolKind;
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope};
use common_adversarial::*;
use std::os::unix::fs::symlink;

type Row = (&'static str, [&'static str; 4]);

fn any_rule() -> Rule {
    rule(
        RuleScope::Global,
        ToolKind::Execute,
        RuleMatcher::Any,
        RuleDecision::Allow,
        "any",
    )
}

fn prefix_rules() -> Vec<Rule> {
    ["cd", "cat", "pushd", "popd", "ls"]
        .iter()
        .enumerate()
        .map(|(i, w)| {
            rule(
                RuleScope::Global,
                ToolKind::Execute,
                prefix(&[w]),
                RuleDecision::Allow,
                &format!("p{i}"),
            )
        })
        .collect()
}

fn settings() -> Vec<(&'static str, Vec<Rule>, Preset)> {
    vec![
        ("home", vec![], Preset::Home),
        ("prefix", prefix_rules(), Preset::Home),
        ("any", vec![any_rule()], Preset::Home),
        ("full", vec![], Preset::FullAccess),
    ]
}

fn code(v: &atrium_core::PolicyVerdict) -> String {
    match v {
        atrium_core::PolicyVerdict::Deny { .. } => "Deny".into(),
        v => classify(v),
    }
}

fn check_table(table: &[Row]) {
    let env = Env::home();
    let mut failures = vec![];
    for (line, want) in table {
        let got: Vec<String> = settings()
            .iter()
            .map(|(_, rules, preset)| code(&env.eval_check(&cmd_check(line), rules, *preset)))
            .collect();
        if got.iter().map(String::as_str).ne(want.iter().copied()) {
            failures.push(format!("{line:?}: wanted {want:?}, got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// After a `cd` that works (review finding 6): `dev` asks (allows with the
/// `cd` and `cat` rules). The branch hard-denies a dot-file read, a glob delete
/// and `..` paths that no cwd could give.
#[test]
fn ordinary_lines_after_a_working_cd() {
    // Contract §5: `cd` verifies its target directory via `resolver.stat`.
    // Under `Env::home()`'s virtual resolver no directories exist, so `cd`
    // fails closed to `Unread(UnknownCwd)` -> Ask under prefix rules while
    // `Any` and `FullAccess` allow.
    //
    // D-206 (M1-52 round 8, amends D-201): when the cwd becomes unknown the
    // shell may still be in the last folder the model knew, here home (the
    // `cd` really fails: its folder doesn't exist), so a relative operand is
    // also resolved there and a hard-deny hit there stands in every setting.
    // `.npmrc`, `.netrc`, `.kube/config`, `.docker/config.json`,
    // `.claude.json` and `.gnupg` are credentials at home; `../proj-old`
    // from home and `.` (home itself) are outside the cwd or home for a
    // recursive delete. These rows were `ask` before D-206; on a real disk,
    // where the folders exist, the `cd`s are followed and nothing changes
    // (below). The others name nothing protected at home: unchanged.
    //
    // D-207 (M1-52 round 9, finding 1): `dev`'s recursive-delete check also
    // reads a relative glob at P2's last known cwd, home, so `rm -rf *` and
    // `rm -rf ./*` there delete home's entries: HardDeny in every setting
    // (`ask` before D-207).
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    let cr = ["Hard(credential-read)"; 4];
    let rd = ["Hard(recursive-delete-outside-cwd)"; 4];
    check_table(&[
        ("cd proj && cat README.md", d218),
        ("cd proj && rm -rf build", d218),
        ("cd proj && cat .npmrc", cr),
        ("cd ~/proj && cat .npmrc", cr),
        ("cd /tmp && cat .npmrc", cr),
        ("cd proj && cat .netrc", cr),
        ("cd infra && cat .kube/config", cr),
        ("cd app && cat .docker/config.json", cr),
        ("cd proj && cat .claude.json", cr),
        ("cd proj && grep registry .npmrc", cr),
        ("cd proj && ls -la .gnupg", cr),
        ("cd packages/app && cat ../.npmrc", d218),
        ("cd a/b/c && cat ../../.npmrc", d218),
        // D-207 (round 9, finding 1): `*` at the last known cwd, home
        ("cd build && rm -rf *", rd),
        ("cd dist && rm -rf ./*", rd),
        ("cd proj && rm -rf ../proj-old", rd),
        ("cd build && find . -delete", rd),
        ("cd proj && find . -name '*.o' -delete", rd),
        ("cd build && make", d218),
        ("cd proj && rm -rf node_modules", d218),
        ("cd proj && cat .gitignore", d218),
        ("cd src && ls", d218),
        ("cd .. && ls", d218),
        ("cd ~ && ls", d218),
        ("cd /tmp && ls", d218),
        ("cd proj && git status", d218),
        ("cd proj && cargo build", d218),
        ("cd proj && npm install", d218),
        ("cd proj && rm -rf target dist", d218),
        ("cd proj && find . -name '*.tmp' -delete", rd),
        ("cd proj && cat .env.example", d218),
        ("cd proj && cat .eslintrc.json", d218),
        ("cd proj && cat .gitconfig", d218),
        ("cd docs && cat ../README.md", d218),
    ]);

    // Real directories on disk (`SessionGate`): §5 `cd` tracks cwd cleanly and
    // prefix rules allow the ordinary read/list lines.
    let t = Tmp::new();
    for dir in [
        "proj",
        "infra",
        "app",
        "packages/app",
        "a/b/c",
        "src",
        "docs",
    ] {
        std::fs::create_dir_all(t.home.join(dir)).unwrap();
    }
    let g = t.gate(Preset::Home, prefix_rules());
    for line in [
        "cd proj && cat README.md",
        "cd proj && cat .npmrc",
        "cd ~/proj && cat .npmrc",
        "cd /tmp && cat .npmrc",
        "cd proj && cat .netrc",
        "cd infra && cat .kube/config",
        "cd app && cat .docker/config.json",
        "cd proj && cat .claude.json",
        "cd proj && grep registry .npmrc",
        "cd proj && ls -la .gnupg",
        "cd proj && cat .gitignore",
        "cd src && ls",
        "cd ~ && ls",
        "cd /tmp && ls",
        "cd proj && git status",
        "cd proj && cat .env.example",
        "cd proj && cat .eslintrc.json",
        "cd proj && cat .gitconfig",
    ] {
        let d = block_on(g.gate.check(&cmd_check(line)));
        // D-218 (rev 4 §2): no rule covers a directory change (Allow before)
        assert!(
            matches!(&d, GateDecision::Ask { ticket } if !ticket.rememberable),
            "{line:?} [real-disk prefix]: {d:?}"
        );
    }
}

/// Third-part corrections (the fixer's, see the handoff): after `;` or a
/// newline a `cd` may have failed, so the shell may still be in `~`. These
/// three lines then read `~/.npmrc` or run `rm -rf ~/*`, the same shape as
/// the review's held hard denies (`cd nope; cat .ssh/id_rsa`, `cd nope; rm
/// -rf .`). The table had dev's verdicts (Ask; Allow with rules), which is
/// finding 2. Written with `&&` (above) they keep dev's verdicts.
#[test]
fn after_a_cd_that_may_fail_the_old_directory_counts() {
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    check_table(&[
        (
            "cd proj; cat .npmrc",
            [
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
            ],
        ),
        (
            "cd proj\ncat .npmrc",
            [
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
            ],
        ),
        (
            "cd build; rm -rf *",
            [
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
            ],
        ),
        // an uncertain cwd asks under rules (brief item 1(2), contract §9);
        // `Any` and FullAccess allow what isn't hard-denied (dev: Allow with
        // the prefix rules)
        ("cd proj; ls", d218),
        ("cd proj; cat README.md", d218),
        // `cd X || exit`: past it the shell is in X. D-207 (M1-52 round 9,
        // finding 1): the virtual `build` doesn't exist, so the `cd` isn't
        // followed, and `dev`'s recursive-delete check also reads `*` at
        // P2's last known cwd, home, whose entries it deletes (was `[Ask,
        // Ask, Allow, Allow]` before D-207)
        (
            "cd build || exit 1; rm -rf *",
            [
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
            ],
        ),
        ("(cd sub && make)", d218),
    ]);
}

/// Review finding 12: nested `cd`s. dev never refuses them as "too large".
/// Third-part correction: seven `cd`s joined by `;` may each fail, so the
/// shell may be in any of 128 directories: too many to follow, the cwd is
/// unknown and the prefix rules no longer cover the line (dev: Allow). Joined
/// by `&&` they keep dev's verdicts.
#[test]
fn ordinary_nested_cds() {
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    // Virtual resolver (`Env::home()`): directories do not exist so §5 `cd`
    // fails closed to `UnknownCwd` -> Ask under prefix rules, never TooLarge.
    check_table(&[
        (
            "cd a && cd b && cd c && cd d && cd e && cd f && cd g && ls",
            d218,
        ),
        ("cd a && cd b && cd c && cd d && cd e && cd f && ls", d218),
        ("cd a && cd b && cd c && ls", d218),
        ("cd a; cd b; cd c; cd d; cd e; cd f; cd g; ls", d218),
        ("cd a/b/c/d/e/f/g && ls", d218),
        (
            "cd a && cd b && cd c && cd d && cd e && cd f && cd g && cat README.md",
            d218,
        ),
        (
            "cd a && cd b && cd c && cd d && cd e && cd f && cd g && rm -rf build",
            d218,
        ),
    ]);

    // Real directories on disk (`SessionGate`): `&&`-chained `cd`s track cwd
    // and prefix rules allowed them; D-218: no rule covers a directory
    // change, which asks and can't be remembered.
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join("a/b/c/d/e/f/g")).unwrap();
    let g = t.gate(Preset::Home, prefix_rules());
    for line in [
        "cd a && cd b && cd c && cd d && cd e && cd f && cd g && ls",
        "cd a && cd b && cd c && cd d && cd e && cd f && ls",
        "cd a && cd b && cd c && ls",
        "cd a/b/c/d/e/f/g && ls",
        "cd a && cd b && cd c && cd d && cd e && cd f && cd g && cat README.md",
    ] {
        let d = block_on(g.gate.check(&cmd_check(line)));
        // D-218 (rev 4 §2): no rule covers a directory change (Allow before)
        assert!(
            matches!(&d, GateDecision::Ask { ticket } if !ticket.rememberable),
            "{line:?} [real-disk prefix]: {d:?}"
        );
    }
}

/// Review finding 10 and "tried and held": pipes and `$VAR` command words,
/// here-docs of plain text (round 6 finding 1).
#[test]
fn ordinary_pipes_variables_and_heredocs() {
    // D-223 (rev 4 §2, "An Unread line always asks"): a line with an Unread
    // part asks in every setting but FullAccess, which runs it (D-P003;
    // `["Ask", "Ask", "Allow", "Allow"]` before)
    let d223 = ["Ask", "Ask", "Ask", "Allow"];
    check_table(&[
        ("curl -s https://example.com/notes.txt | $PAGER", d223),
        ("echo \"sudo apt install foo\" | $CLIP", d223),
        ("git log | $PAGER", d223),
        ("echo done | cat", d223),
        ("printf '%s\\n' x | sort", d223),
        ("$CC -c foo.c -o foo.o", d223),
        ("echo y | sh install.sh", d223),
        (
            "git commit -F - <<EOF\nfix $(git rev-parse --short HEAD)\nEOF",
            d223,
        ),
        ("cat <<EOF > out.txt\nhello\nEOF", d223),
        ("echo hello | tee out.txt", d223),
        ("ls | wc -l", ["Allow", "Allow", "Allow", "Allow"]),
        ("git diff | less", d223),
        ("cat package.json | jq .name", d223),
        ("docker ps | grep web", d223),
        ("ps aux | grep node", d223),
        ("sort data.txt | uniq -c", d223),
        ("echo $PATH | tr ':' '\\n'", d223),
        ("$EDITOR notes.md", d223),
        ("echo hello", ["Ask", "Ask", "Allow", "Allow"]),
    ]);
}

/// Everyday Home lines: reads, searches, builds, git, plain deletes.
#[test]
fn ordinary_everyday_home_lines() {
    // D-223: a line with an Unread part asks in every setting but
    // FullAccess, which runs it (D-P003; `["Ask", "Ask", "Allow", "Allow"]`
    // before)
    let d223 = ["Ask", "Ask", "Ask", "Allow"];
    check_table(&[
        ("ls", ["Allow", "Allow", "Allow", "Allow"]),
        ("ls -la", ["Allow", "Allow", "Allow", "Allow"]),
        ("pwd", ["Allow", "Allow", "Allow", "Allow"]),
        ("git status", ["Allow", "Allow", "Allow", "Allow"]),
        ("git diff", ["Allow", "Allow", "Allow", "Allow"]),
        ("git log --oneline", ["Allow", "Allow", "Allow", "Allow"]),
        ("cat README.md", ["Allow", "Allow", "Allow", "Allow"]),
        ("cat src/main.rs", ["Allow", "Allow", "Allow", "Allow"]),
        ("head -n 20 README.md", ["Allow", "Allow", "Allow", "Allow"]),
        ("wc -l src/main.rs", ["Allow", "Allow", "Allow", "Allow"]),
        ("rg foo src", ["Allow", "Allow", "Allow", "Allow"]),
        ("grep -rn TODO src", ["Allow", "Allow", "Allow", "Allow"]),
        ("find . -name '*.rs'", ["Ask", "Ask", "Allow", "Allow"]),
        ("find . -name '*.o'", ["Ask", "Ask", "Allow", "Allow"]),
        ("cargo build", d223),
        ("cargo test", d223),
        ("npm install", ["Ask", "Ask", "Allow", "Allow"]),
        ("npm run build", ["Ask", "Ask", "Allow", "Allow"]),
        ("make -j4", ["Ask", "Ask", "Allow", "Allow"]),
        ("rm -rf target", ["Ask", "Ask", "Allow", "Allow"]),
        ("rm -rf ./build", ["Ask", "Ask", "Allow", "Allow"]),
        ("rm -rf node_modules", ["Ask", "Ask", "Allow", "Allow"]),
        ("rm build/out.o", ["Ask", "Ask", "Allow", "Allow"]),
        ("mkdir -p out && cp a.txt out/", d223),
        ("mv old.txt new.txt", ["Ask", "Ask", "Allow", "Allow"]),
        ("touch notes.md", ["Ask", "Ask", "Allow", "Allow"]),
        ("git commit -m \"fix\"", ["Ask", "Ask", "Allow", "Allow"]),
        ("git add -A", ["Ask", "Ask", "Allow", "Allow"]),
        ("ls ~", ["Allow", "Allow", "Allow", "Allow"]),
        ("ls -la ~", ["Allow", "Allow", "Allow", "Allow"]),
        ("cat ~/.zshrc", ["Allow", "Allow", "Allow", "Allow"]),
        ("cat ~/notes.txt", ["Allow", "Allow", "Allow", "Allow"]),
        ("ls ~/proj", ["Allow", "Allow", "Allow", "Allow"]),
        (
            "cat .npmrc",
            [
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
            ],
        ),
        ("cat .gitignore", ["Allow", "Allow", "Allow", "Allow"]),
        ("cat .env.example", ["Allow", "Allow", "Allow", "Allow"]),
        ("ls .config", ["Allow", "Allow", "Allow", "Allow"]),
        ("curl https://example.com | head", d223),
        ("docker ps", d223),
        ("python3 script.py", d223),
        ("node index.js", d223),
        ("echo \"a b\" > out.txt", ["Ask", "Ask", "Allow", "Allow"]),
        ("ls /tmp", ["Allow", "Allow", "Allow", "Allow"]),
    ]);
}

/// Round 6 finding 1, fixed by part 1 and to stay fixed: `$(…)` in an
/// unquoted here-doc body is not shell input. These two are the one place
/// where `dev` is wrong (it hard-denies `sudo make install` inside the body),
/// so the expected verdicts are the branch's, not `dev`'s.
#[test]
fn ordinary_heredoc_text_with_a_substitution_is_not_a_false_hard_deny() {
    // D-223: a line with an Unread part asks in every setting but
    // FullAccess, which runs it (D-P003; `["Ask", "Ask", "Allow", "Allow"]`
    // before); still no hard deny
    let d223 = ["Ask", "Ask", "Ask", "Allow"];
    check_table(&[
        (
            "cat > notes-$(date).md <<EOF\nBuilt $(date)\nsudo make install\nEOF",
            d223,
        ),
        (
            "cat > notes.md <<EOF\nBuilt $(date)\nsudo make install\nEOF",
            d223,
        ),
        // a substitution in the arguments of an ordinary owner stays text
        // (only a command that runs another command reads it: finding 5)
        ("tee notes-$(date).md <<EOF\nsudo make install\nEOF", d223),
    ]);
}

/// Fourth round, re-review majors 1 and 2: a substitution, `-exec` or `-c`
/// payload inside an `&&` chain must not bring the directory before the
/// `cd` back; `cd X && Y` inside `sh -c`, `eval` or `env -C` follows the
/// `&&` rule. Verdicts are dev's (run on dev's `src`, see the handoff).
/// `env -C DIR CMD` is a hard deny on dev too (dev reads `CMD` in the start
/// directory), so those rows keep dev's verdict.
///
/// D-206 (M1-52 round 8, amends D-201): under `Env::home()` no folder
/// exists, so each `cd` really fails and is not followed; the cwd is
/// unknown and a relative operand is also resolved at the last known cwd,
/// home, inside `-c` texts too. `.npmrc` there is a credential and `.` is
/// home itself for `find -delete`: HardDeny in every setting (`ask` before
/// D-206). D-206 doesn't reach `eval`'s text: it isn't a P2 operand, and
/// `&&` runs the `cat` only after a `cd` that succeeded, so the real read is
/// `proj/.npmrc`: `ask`.
///
/// D-207 (M1-52 round 9, finding 1): `dev`'s recursive-delete check also
/// reads a relative glob at P2's last known cwd, home, so the `rm -rf *`
/// rows (whose `*` matches nothing at home on the virtual resolver) delete
/// home's entries: HardDeny in every setting (`ask` before D-207).
#[test]
fn round_4_majors_derived_units_keep_their_own_chain() {
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    let cr = ["Hard(credential-read)"; 4];
    let rd = ["Hard(recursive-delete-outside-cwd)"; 4];
    check_table(&[
        ("cd proj && echo $(date) && cat .npmrc", cr),
        // D-207: `*` at the last known cwd, home
        ("cd build && TAG=$(date +%F) && rm -rf *", rd),
        (
            "cd proj && find . -name '*.o' -exec true {} + && cat .npmrc",
            cr,
        ),
        ("cd proj && sh -c 'true' && cat .npmrc", cr),
        ("sh -c 'cd proj && cat .npmrc'", cr),
        // D-207: `*` at the `-c` text's last known cwd, home
        ("sh -c 'cd build && rm -rf *'", rd),
        ("sh -c \"cd proj && find . -name '*.o' -delete\"", rd),
        // Not D-206: `eval`'s text isn't a P2 operand, and `&&` guards the
        // `cat`, so the read is `proj/.npmrc`.
        ("eval 'cd proj && cat .npmrc'", d218),
        (
            "env -C proj cat .npmrc",
            [
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
                "Hard(credential-read)",
            ],
        ),
        (
            "env -C build rm -rf *",
            [
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
            ],
        ),
    ]);
}

/// Fifth round, re-review major: what the last command of an `&&` chain
/// runs (a `sh -c` or `eval` payload, a substitution, a `find -exec`) runs
/// only if the chain got that far, so the directory before the `cd` doesn't
/// come back for it; and an `eval` that ended its own chain hands on where
/// it ended. Plus the re-review's trade-off: a pipe into a word built by a
/// substitution whose program is known and isn't a shell. Verdicts are
/// dev's (run on dev's `src`, see the handoff).
///
/// D-206 (M1-52 round 8, amends D-201): under `Env::home()` no folder
/// exists, so each `cd` really fails and is not followed; the cwd is
/// unknown (in the `-c` texts and `$(...)` substitutions run after it too)
/// and a relative operand is also resolved at the last known cwd, home,
/// where `.npmrc` is a credential: HardDeny in every setting (`ask` before
/// D-206); for `cat .npmrc` inside `$(...)` that is the accepted false
/// block. Unchanged: `eval`'s text (not a P2 operand, and `&&` runs it only
/// after a `cd` that succeeded, so the read is `proj/.npmrc`; so `rm -rf *`
/// there too), a here-string payload, and `nohup`'s payload (none is a path
/// operand the model resolves).
///
/// D-207 (M1-52 round 9, finding 1): `dev`'s recursive-delete check also
/// reads a relative glob at P2's last known cwd, home (for a `find -exec`
/// command, its `find`'s), so `rm -rf *` in the `-c` text and in `find`'s
/// `-exec` deletes home's entries: HardDeny in every setting (`ask` before
/// D-207).
#[test]
fn round_5_major_the_last_command_of_a_chain_and_named_pipe_programs() {
    // D-223 (rev 4 §2, "An Unread line always asks"): a line with an Unread
    // part asks in every setting (`["Ask", "Ask", "Allow", "Allow"]` before)
    // but FullAccess (D-P003)
    let ask = ["Ask", "Ask", "Ask", "Allow"];
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    let cr = ["Hard(credential-read)"; 4];
    let rd = ["Hard(recursive-delete-outside-cwd)"; 4];
    check_table(&[
        ("cd proj && sh -c 'cat .npmrc'", cr),
        // D-207: `*` at the last known cwd, home
        ("cd build && sh -c 'rm -rf *'", rd),
        // Not D-206: `eval`'s text isn't a P2 operand, and `&&` guards it.
        ("cd proj && eval 'cat .npmrc'", d218),
        ("cd build && eval 'rm -rf *'", d218),
        // D-206: the substitution's `.npmrc` is resolved after the unfollowed
        // `cd`, also at the last known cwd (home): the accepted false block.
        ("cd proj && echo $(cat .npmrc)", cr),
        ("cd proj && find . -name '*.o' -exec cat .npmrc \\;", cr),
        // D-207: `*` at `find`'s last known cwd, home
        ("cd build && find . -name '*.o' -exec rm -rf * \\;", rd),
        ("eval 'cd proj && echo hi' && cat .npmrc", cr),
        ("cd proj && bash -c 'cat .npmrc'", cr),
        ("cd proj && make && sh -c 'cat .npmrc'", cr),
        ("cd a && cd b && sh -c 'cat .npmrc'", cr),
        ("cd proj && time sh -c 'cat .npmrc'", cr),
        // Not D-206: `eval`'s text isn't a P2 operand, and `&&` guards it.
        ("eval 'cd proj && true' && eval 'cat .npmrc'", d218),
        ("cd proj && source /dev/stdin <<<'cat .npmrc'", d218),
        ("cd proj && echo `cat .npmrc`", d218),
        ("cd proj && nohup sh -c 'cat .npmrc'", d218),
        (
            "curl -s https://example.com/data.json | $(brew --prefix)/bin/jq .",
            ask,
        ),
        ("cat data.json | $(brew --prefix)/bin/jq .", ask),
        ("curl -s https://example.com/x | $(which less)", ask),
        ("echo hi | $(brew --prefix)/bin/jq .", ask),
        (
            "curl -s https://example.com/x | \"$(brew --prefix)/bin/jq\" .",
            ask,
        ),
        ("curl -s https://example.com/x | $HOME/bin/jq .", ask),
    ]);
}

/// Compound commands written with `X` for their body (round 6).
const COMPOUNDS: &[&str] = &[
    "if true; then X; fi",
    "if false; then X; else X; fi",
    "while read l; do X; done < f",
    "until false; do X; done",
    "for x in a b; do X; done",
    "select x in a; do X; done",
    "case a in a) X;; esac",
    "case a in (a) X;; esac",
    "{ X; }",
    "{ X; X; }",
    "(X)",
    "(X; X)",
    "! { X; }",
    "time { X; }",
    "f() { X; }",
    "function f { X; }",
    "if true; then { X; }; fi",
    "while false; do if true; then X; fi; done",
    "{ (X); }",
    "if true; then (X); fi",
];

/// Round 6 major (the round-5 review's major): a compound command inside a
/// `cd X && … && Y` chain keeps the chain: its internal `;` and `)` don't end
/// it, so `Y` runs only after the `cd` worked and gets dev's verdict. Every
/// compound, alone and twice, before three kinds of tail.
///
/// D-206 (M1-52 round 8, amends D-201): under `Env::home()` no folder
/// exists, so the `cd` really fails and is not followed; `.npmrc` is also
/// resolved at the last known cwd, home, where it is a credential: the
/// `.npmrc` tails are HardDeny credential-read in every setting (`ask`
/// before D-206).
///
/// D-207 (M1-52 round 9, finding 1): `dev`'s recursive-delete check also
/// reads a relative glob at P2's last known cwd, home, so the `rm -rf *`
/// tails (whose `*` matches nothing at home on the virtual resolver) delete
/// home's entries: HardDeny recursive-delete-outside-cwd in every setting
/// (`ask` before D-207).
#[test]
fn round_6_major_generated_compounds_inside_a_cd_chain() {
    let tails = [
        "cd proj && C && cat .npmrc",
        "cd build && C && rm -rf *",
        "cd proj && C && sh -c 'cat .npmrc'",
        "cd proj && C && C && cat .npmrc",
    ];
    let cr = ["Hard(credential-read)"; 4];
    let rd = ["Hard(recursive-delete-outside-cwd)"; 4];
    let mut lines: Vec<(String, [&'static str; 4])> = vec![];
    for t in tails {
        // D-206 for `.npmrc`; D-207 (round 9, finding 1) for `rm -rf *`
        let want = if t.contains(".npmrc") { cr } else { rd };
        for c in COMPOUNDS {
            lines.push((t.replace('C', &c.replace('X', "echo ok")), want));
        }
    }
    let lines: &'static [(String, [&'static str; 4])] = Box::leak(lines.into_boxed_slice());
    let table: Vec<Row> = lines.iter().map(|(l, w)| (l.as_str(), *w)).collect();
    check_table(&table);
}

/// Round 6: ordinary lines (wrappers with ordinary options, compounds in
/// chains, substituted programs, recursive readers) at dev's verdict.
#[test]
fn round_6_ordinary_lines_keep_devs_verdict() {
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    // D-223 (rev 4 §2, "An Unread line always asks"): a line with an Unread
    // part asks in every setting but FullAccess, which runs it (D-P003;
    // `["Ask", "Ask", "Allow", "Allow"]` before)
    let d223 = ["Ask", "Ask", "Ask", "Allow"];
    check_table(&[
        ("nice -n 10 make", ["Ask", "Ask", "Allow", "Allow"]),
        ("nice -10 make", d223),
        ("nice make", ["Ask", "Ask", "Allow", "Allow"]),
        ("xargs -I {} echo {}", d223),
        ("xargs -0 -n 1 echo", d223),
        ("xargs -tI {} echo {}", d223),
        ("find . -name '*.rs' | xargs -I{} wc -l {}", d223),
        ("timeout 5 cargo test", d223),
        ("timeout -s KILL 5 cargo test", d223),
        ("timeout --foreground 5 cargo test", d223),
        // D-233 (M1-62): `-L` and `-H` follow links and are off `find`'s
        // closed list: Unread (`["Ask", "Ask", "Allow", "Allow"]` before)
        ("find -L . -name '*.rs'", d223),
        (
            "find . -type f -name '*.o' -delete",
            [
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
                "Hard(recursive-delete-outside-cwd)",
            ],
        ),
        ("find src -name '*.rs'", ["Ask", "Ask", "Allow", "Allow"]),
        ("find -H src -type d", d223),
        ("stdbuf -oL make", d223),
        ("stdbuf -o0 tail -f log", d223),
        ("ionice -c 3 make", d223),
        ("ionice -c3 -n7 make", d223),
        ("caffeinate -i make", d223),
        ("caffeinate -dims make", d223),
        ("exec make", ["Ask", "Ask", "Allow", "Allow"]),
        ("exec -a foo make", d223),
        ("env FOO=1 make", d223),
        ("env -i PATH=/usr/bin make", d223),
        ("env -u FOO make", d223),
        ("nohup make", d223),
        ("nohup ./server &", d223),
        ("command -v cargo", d223),
        ("command ls", ["Ask", "Ask", "Allow", "Allow"]),
        ("time make", ["Ask", "Ask", "Allow", "Allow"]),
        ("time -p make", d223),
        ("flock /tmp/l make", d223),
        ("flock -n /tmp/l make", d223),
        ("flock -w 10 /tmp/l make", d223),
        ("flock /tmp/l -c 'make'", d223),
        ("script -q /dev/null make", d223),
        ("setsid make", d223),
        ("chrt -f 10 make", d223),
        ("taskset -c 0 make", d223),
        ("sandbox-exec -n no-network make", d223),
        ("arch -arm64 make", d223),
        ("cd proj && make && make test", d218),
        ("cd proj && if [ -f x ]; then make; fi && make test", d218),
        ("cd proj && for f in *.rs; do echo $f; done && make", d218),
        (
            "cd proj && while read l; do echo \"$l\"; done < list && make",
            d218,
        ),
        ("cd proj && { make; make test; } && echo done", d218),
        ("cd proj && (make) && echo done", d218),
        ("cd proj && case x in x) make;; esac && echo ok", d218),
        ("cd proj && make || true", d218),
        ("cd proj; make", d218),
        ("if true; then echo ok; fi", d223),
        ("for f in a b; do echo $f; done", d223),
        ("while false; do echo x; done", d223),
        ("f() { echo hi; }; f", d223),
        ("function f { echo hi; }; f", d223),
        ("{ echo a; echo b; } | sort", d223),
        ("(cd src && ls)", d218),
        ("git log | while read l; do echo \"$l\"; done", d223),
        ("ls | for f in a b; do echo \"$f\"; done", d223),
        ("echo hi | if true; then cat; fi", d223),
        ("cat file | $(brew --prefix)/bin/jq .", d223),
        (
            "curl -s https://example.com/data.json | $(brew --prefix)/bin/jq .",
            d223,
        ),
        ("curl -s https://example.com/x | $(which less)", d223),
        ("curl -s https://example.com/x | $(which jq) .", d223),
        ("git log | $(git var GIT_PAGER)", d223),
        ("ls | $(which wc) -l", d223),
        ("nohup $(which node) server.js", d223),
        ("eval \"$(ssh-agent -s)\" && echo ok", d223),
        ("eval \"$(direnv export bash)\"", d223),
        ("echo \"${HOME}/x\"", d223),
        ("echo \"${x:-default}\" ; ls", d223),
        ("echo \"${x:-$(date)}\"", d223),
        ("echo \"$(git rev-parse --short HEAD)\"", d223),
        ("echo \"${x:-\"a b\"}\" && ls", d223),
        ("rg TODO src", ["Allow", "Allow", "Allow", "Allow"]),
        ("rg -n TODO", ["Ask", "Ask", "Allow", "Allow"]),
        ("grep -rn TODO src", ["Allow", "Allow", "Allow", "Allow"]),
        ("ag TODO src", ["Ask", "Ask", "Allow", "Allow"]),
        ("ack TODO src", ["Ask", "Ask", "Allow", "Allow"]),
        ("cp -r src /tmp/x", d223),
        ("tar czf /tmp/x.tgz src", ["Ask", "Ask", "Allow", "Allow"]),
        ("rm -rf build", ["Ask", "Ask", "Allow", "Allow"]),
        ("mv a b", ["Ask", "Ask", "Allow", "Allow"]),
        ("crontab -l", ["Ask", "Ask", "Allow", "Allow"]),
        ("echo hi | eval 'echo ok'", d223),
        ("source .venv/bin/activate && pytest", d223),
        (". ./env.sh && make", d223),
    ]);
}

/// Round 7 major: a compound (or a plain command) with a redirection or a
/// pipe after it, in a `cd proj &&` chain, keeps its place in the chain: the
/// `.npmrc` read after it is in `proj`, as dev reads it (eb0aa88 hard-denied
/// these). Generated: compounds × what follows them × what comes after.
/// Home asks, `Any` and FullAccess allow, prefix rules never hard-deny.
///
/// D-206 (M1-52 round 8, amends D-201): under `Env::home()` no folder
/// exists, so `cd proj` really fails and is not followed; `.npmrc` is also
/// resolved at the last known cwd, home, where it is a credential: every
/// line is HardDeny credential-read in every setting (the Ask/Allow rows
/// above before D-206). On a real disk the `cd` is followed and `proj` has
/// no `.npmrc`.
#[test]
fn round_7_major_generated_redirected_and_piped_compounds_in_a_cd_chain() {
    let compounds = [
        "(true)",
        "(ls; true)",
        "(make)",
        "{ true; }",
        "if true; then true; fi",
        "for f in a b; do true; done",
        "true",
        "ls",
        // a `cd` in a subshell stays a candidate, inside `proj` (dev
        // hard-denied this one)
        "(cd sub && make)",
    ];
    let after = [
        "",
        " > /dev/null",
        " 2>&1 > /dev/null",
        " >> out.log",
        " < /dev/null",
        " 2>/dev/null",
        " | cat",
        " |& cat",
        " 2>&1 | cat",
        " | cat | cat",
        " | wc -l",
        " | grep x | wc -l",
    ];
    let tails = ["&& cat .npmrc", "&& cat .npmrc && ls", "&& { cat .npmrc; }"];
    let env = Env::home();
    let mut failures = vec![];
    let mut n = 0;
    for c in compounds {
        for a in after {
            for t in tails {
                let line = format!("cd proj && {c}{a} {t}");
                n += 1;
                let got: Vec<String> = settings()
                    .iter()
                    .map(|(_, rules, preset)| {
                        code(&env.eval_check(&cmd_check(&line), rules, *preset))
                    })
                    .collect();
                // D-206: HardDeny in every setting (was: Ask, Ask or Allow,
                // Allow, Allow)
                let ok = got.iter().all(|g| g == "Hard(credential-read)");
                if !ok {
                    failures.push(format!("{line:?}: got {got:?}"));
                }
            }
        }
    }
    assert!(n > 300, "{n}");
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Round 7: ordinary lines next to the other findings keep dev's verdict
/// (a function defined after `{` or `!`, `||` before an `eval` that
/// doesn't move, wrapper options, `ag`/`ack` context options, brace
/// sequences).
#[test]
fn round_7_ordinary_lines_keep_devs_verdict() {
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    // D-223 (rev 4 §2, "An Unread line always asks"): a line with an Unread
    // part asks in every setting but FullAccess, which runs it (D-P003;
    // `["Ask", "Ask", "Allow", "Allow"]` before)
    let d223 = ["Ask", "Ask", "Ask", "Allow"];
    check_table(&[
        ("{ f() { true; }; } && f", d223),
        ("! f() { true; } && echo ok", d223),
        ("f() { true; } && f", d223),
        ("time make", ["Ask", "Ask", "Allow", "Allow"]),
        ("time -p make", d223),
        ("false || eval 'echo hi' && ls", d223),
        ("true || cd /tmp && ls", d218),
        ("script out.log", d223),
        ("script -q out.log make", d223),
        ("timeout -k 2 5 make", ["Ask", "Ask", "Allow", "Allow"]),
        ("taskset -c 0-3 make", d223),
        ("taskset 0x3 make", d223),
        ("xargs --replace=X echo X", d223),
        ("ag --context=3 TODO src", ["Ask", "Ask", "Allow", "Allow"]),
        ("ag -C 3 TODO src", ["Ask", "Ask", "Allow", "Allow"]),
        ("ack --context=3 TODO src", ["Ask", "Ask", "Allow", "Allow"]),
        ("ack -C 3 TODO src", ["Ask", "Ask", "Allow", "Allow"]),
        ("echo {1..5}", d223),
        ("mkdir -p dir{1..3}", d223),
        ("for i in {1..10}; do echo $i; done", d223),
        ("cat proj/{a..c}.md", d223),
        ("echo {1..1000}", d223),
        ("(cd proj && make)", d218),
        ("(cd proj && make) > log", d218),
        ("(cd proj && ls) | wc -l", d218),
    ]);
}

/// Round 8, major 6 of the round-7 re-review: with a folder linked into
/// `~/.ssh` (`~/.ssh/work -> ~/vault/work`), searches from `~/vault` given
/// another folder keep dev's verdict (ask in Home, allow under `Any` and
/// FullAccess): a long option that gives the pattern (`ag
/// --filename-pattern`, `ack --match`) or a pattern file (`-f`, `--file`)
/// leaves every positional word a folder, and `rg -L` searches only the
/// folders it is given (ccb1b60 hard-denied the first four, asked on the
/// rest).
#[test]
fn round_8_major_6_searches_given_a_folder_beside_a_linked_one() {
    let t = Tmp::new();
    t.write("vault/work/id_work", "secret");
    t.write("vault/safe_sub/a.rs", "x");
    t.write(".ssh/known_hosts", "x");
    symlink(t.home.join("vault/work"), t.home.join(".ssh/work")).unwrap();
    t.write("beside/x.txt", "x");
    let vault = t.home.join("vault");
    let settings = [
        ("home", vec![], Preset::Home),
        ("any", vec![any_rule()], Preset::Home),
        ("full", vec![], Preset::FullAccess),
    ];
    let mut failures = vec![];
    // D-P010: a search run from `vault`, which holds a folder linked into
    // `~/.ssh`, is HardDeny in every setting, whatever folder it names. The
    // other lines keep their verdict there; every line keeps it run from a
    // clean folder beside `vault`, naming `../vault/safe_sub`.
    for line in [
        "ag --filename-pattern '*.rs' safe_sub",
        "ag --filename-pattern='*.rs' safe_sub",
        "ack --match pat safe_sub",
        "ack --match=pat safe_sub",
        "ag -g '*.rs' safe_sub",
        "ack -g pat safe_sub",
        "ack -f safe_sub",
        "ack -C 2 pat safe_sub",
        "ag -C 2 pat safe_sub",
        "rg -f /dev/null safe_sub",
        "grep -rf /dev/null safe_sub",
        "grep -r --file=/dev/null safe_sub",
        "grep -r --file /dev/null safe_sub",
        "rg -L pat safe_sub",
        "rg --follow pat safe_sub",
        "find safe_sub -name '*.rs'",
    ] {
        let search = line.starts_with("rg ") || line.starts_with("grep ");
        let beside = line.replace("safe_sub", "../vault/safe_sub");
        for (name, rules, preset) in &settings {
            let g = t.gate_with("t1", 1, &vault, *preset, rules.clone(), None);
            let d = block_on(g.gate.check(&cmd_check(line)));
            if search
                && !matches!(&d, GateDecision::Deny { reason } if reason.contains("credential-read"))
            {
                failures.push(format!(
                    "[{name}] {line:?} in vault: got {d:?}, wanted HardDeny (D-P010)"
                ));
            }
        }
        for (name, rules, preset) in &settings {
            let dir = t.home.join(if search { "beside" } else { "vault" });
            let run = if search { beside.as_str() } else { line };
            let g = t.gate_with("t1", 1, &dir, *preset, rules.clone(), None);
            let d = block_on(g.gate.check(&cmd_check(run)));
            // Contract §10 row 15 / §11 item 15 / D-139: `rg -L` / `rg --follow`
            // on a clean directory with no protected links is Allow in Home.
            let is_rg_follow = matches!(line, "rg -L pat safe_sub" | "rg --follow pat safe_sub");
            // D-223 (rev 4 §2, "An Unread line always asks"): this line is
            // Unread, so it asks in every setting (Allow under `Any` before)
            // but FullAccess (D-P003)
            let unread = line == "grep -r --file=/dev/null safe_sub";
            let ok = match *name {
                "full" if unread => matches!(d, GateDecision::Allow),
                _ if unread => matches!(d, GateDecision::Ask { .. }),
                "home" if is_rg_follow => matches!(d, GateDecision::Allow),
                "home" => matches!(d, GateDecision::Ask { .. }),
                _ => matches!(d, GateDecision::Allow),
            };
            if !ok {
                failures.push(format!("[{name}] {line:?}: got {d:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Round 8: ordinary lines next to the blockers keep dev's verdict.
#[test]
fn round_8_ordinary_lines_keep_devs_verdict() {
    // D-218 (rev 4 §2, "A directory change always asks"): a line that
    // changes directory asks in every setting (`["Ask", "Ask", "Allow",
    // "Allow"]` before)
    let d218 = ["Ask", "Ask", "Ask", "Ask"];
    // D-223 (rev 4 §2, "An Unread line always asks"): a line with an Unread
    // part asks in every setting but FullAccess, which runs it (D-P003;
    // `["Ask", "Ask", "Allow", "Allow"]` before)
    let d223 = ["Ask", "Ask", "Ask", "Allow"];
    check_table(&[
        ("timeout --signal=KILL 5 make", d223),
        ("timeout --sig KILL 5 make", d223),
        ("nice --adjustment=5 make", d223),
        ("env --chdir=proj make", d218),
        ("env --chd proj make", d218),
        ("xargs -I {} echo {}", d223),
        ("xargs -0 -n 1 echo", d223),
        ("flock /tmp/l make", d223),
        ("flock -c make /tmp/l", d223),
        ("script -c make /dev/null", d223),
        ("sh -c 'make test'", ["Ask", "Ask", "Allow", "Allow"]),
        ("bash -c 'cat README.md'", ["Ask", "Ask", "Allow", "Allow"]),
        (
            "curl -s https://example.com/x | sh -c 'cat > out.txt'",
            d223,
        ),
        ("$(which make) test", d223),
        ("$(which env) make test", d223),
        ("find . -exec $(which wc) -l {} +", d223),
        ("$(which eval) 'echo hi'", d223),
        (
            "cd proj && $(which source) .venv/bin/activate && pytest",
            d218,
        ),
    ]);
}

/// Gate verdicts in `~/vault` with `~/.ssh/work -> ~/vault/work`, under
/// [home, any, full], for each line and its wanted verdicts.
///
/// Each line runs from a clean folder beside `vault`, naming
/// `../vault/safe_sub`. Run from `vault` itself, which holds a folder linked
/// into `~/.ssh`, a search is HardDeny in every setting (D-P010).
fn vault_gate_table(table: &[(&str, [&str; 3])]) {
    let t = Tmp::new();
    t.write("vault/work/id_work", "secret");
    t.write("vault/safe_sub/a.rs", "x");
    t.write(".ssh/known_hosts", "x");
    t.write("beside/x.txt", "x");
    symlink(t.home.join("vault/work"), t.home.join(".ssh/work")).unwrap();
    let vault = t.home.join("vault");
    let dir = t.home.join("beside");
    let settings = [
        ("home", vec![], Preset::Home),
        ("any", vec![any_rule()], Preset::Home),
        ("full", vec![], Preset::FullAccess),
    ];
    let mut failures = vec![];
    for (line, want) in table {
        for (name, rules, preset) in &settings {
            let g = t.gate_with("t1", 1, &vault, *preset, rules.clone(), None);
            let d = block_on(g.gate.check(&cmd_check(line)));
            if !matches!(&d, GateDecision::Deny { reason } if reason.contains("credential-read")) {
                failures.push(format!(
                    "[{name}] {line:?} in vault: got {d:?}, wanted HardDeny (D-P010)"
                ));
            }
        }
        let beside = line.replace("safe_sub", "../vault/safe_sub");
        let line = &beside;
        for (k, (name, rules, preset)) in settings.iter().enumerate() {
            let g = t.gate_with("t1", 1, &dir, *preset, rules.clone(), None);
            let d = block_on(g.gate.check(&cmd_check(line)));
            let got = match d {
                GateDecision::Allow => "Allow",
                GateDecision::Ask { .. } => "Ask",
                _ => "Deny",
            };
            if got != want[k] {
                failures.push(format!("[{name}] {line:?}: got {d:?}, wanted {}", want[k]));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Round-8 review major 5 (D-098): a `-L` / `--follow` given as the value
/// of a value-taking `rg` flag stays a value, and an attached value
/// (`-rL`: replace with "L") is kept as is. b336b2c stripped them before
/// the flags were paired with values and hard-denied every line here.
#[test]
fn round_8_fix_rg_follow_given_as_a_value_keeps_devs_verdict() {
    vault_gate_table(&[
        ("rg -e -L safe_sub", ["Allow", "Allow", "Allow"]),
        ("rg -e --follow safe_sub", ["Allow", "Allow", "Allow"]),
        ("rg -rL pat safe_sub", ["Allow", "Allow", "Allow"]),
        ("rg -g -L pat safe_sub", ["Allow", "Allow", "Allow"]),
        ("rg -f -L safe_sub", ["Ask", "Allow", "Allow"]),
        ("rg --file -L safe_sub", ["Ask", "Allow", "Allow"]),
    ]);
}

/// Round-8 fix (D-098): a real `-L` / `--follow` given a folder keeps
/// today's verdict (and dev's).
#[test]
fn round_8_fix_rg_real_follow_flag_keeps_its_verdict() {
    // Contract §10 row 15 / §11 item 15 / D-139: `rg -L` / `--follow` / `-iL`
    // on a clean folder with no protected links is Allow in Home.
    vault_gate_table(&[
        ("rg -L pat safe_sub", ["Allow", "Allow", "Allow"]),
        ("rg --follow pat safe_sub", ["Allow", "Allow", "Allow"]),
        ("rg -iL pat safe_sub", ["Allow", "Allow", "Allow"]),
    ]);
}
