//! Normative tool table for policy engine rev 4 (contract §6, annex; D-141).
//!
//! Per D-141, the table contains **only** the six row kinds the contract needs:
//! 1. [`ToolRowKind::HomeReadOnly`]: tools and `git` subcommands in
//!    `HOME_READONLY_COMMANDS` (without a search flag table). Uses
//!    `AnyExceptForbidden` mirroring `dev`'s `forbidden_flag` matching (short
//!    clusters and long abbreviations of `>= 3` chars including `--`). Every
//!    word is a candidate `Path` with `ReadWrite` access (no operand
//!    relaxations), and a forbidden flag **only** removes Home eligibility.
//! 2. [`ToolRowKind::Search`]: `rg` and the `grep` family (`grep`, `egrep`,
//!    `fgrep`, `zgrep`, `ggrep`, `rgrep`). Keeps `dev`'s flag tables, the
//!    pattern operand (§11 item 9), modeled filter dialects and case rules,
//!    unsupported filters as `Unread`, and recursion / link-following flags
//!    with the §11 item 15 toggle (`ALLOW_HOME_FOLLOWED_SEARCH`).
//! 3. [`ToolRowKind::Wrapper`] and [`ToolRowKind::NestedShell`]: §4's closed
//!    wrappers (`command`, `exec`, `nice`, `timeout`, `time`, `env`) and nested
//!    shells (`sh`, `bash`, `dash`).
//! 4. [`ToolRowKind::CodeRunner`]: always `Unread`, naming its inline-code
//!    location or pinned program (`Unread (program)`, §11 item 8), with
//!    `code_runner_no_pin` per §7 / §11 item 4.
//! 5. [`ToolRowKind::ConditionalRunner`]: unknown-tool treatment unless a
//!    listed trigger fires (`find`, `git`, `sed`), making the unit `Unread`
//!    (or pinned `Unread (program)` for `sed -f`/`--file`). Triggers are data;
//!    no flag arities or operand roles on these rows.
//! 6. [`ToolRowKind::DerivedDestinationWriter`]: `cp` (`-R`/`-r`/`-a`), `mv`,
//!    `rsync`, `tar` (`-x`), `unzip`, `git clone`, `git checkout`. When
//!    triggered, the writer itself is `Unread(DerivedDestinations)` (§11
//!    item 10) while every word stays a candidate `Path` (`ReadWrite`). Without
//!    a trigger, the unit gets unknown-tool treatment.
//!
//! **Every other tool** (including [`UNKNOWN_BY_DESIGN`]) is an **unknown tool**
//! (§4): every word is a candidate `Path` for hard-deny, store, and
//! self-protection checks (`ReadWrite`), the unit is a possible writer (§5),
//! and it is never Home-eligible. Tools/constructs in [`OUTSIDE_MODEL`] (non-§4
//! shells, non-§4 wrappers, shell reserved words, `pushd`/`popd`) always make
//! their unit `Unread`.
//!
//! Not wired into `SessionGate` until P5; parsing argv against this table is
//! P3's job (`v4/tools.rs`).

#![allow(dead_code)]

use std::fmt::Write as _;

use atrium_protocol::policy::Recursion;

use super::model::{FilterDialect, LinkPolicy, UnreadReason, ValueRole, WrapperKind};

// ---------------------------------------------------------------------------
// Schema types for the normative tool table (§6, D-141)
// ---------------------------------------------------------------------------

/// Platforms on which a tool entry applies (contract §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Platforms {
    Linux,
    MacOs,
    Both,
}

impl Platforms {
    const fn label(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::MacOs => "macOS",
            Self::Both => "Linux, macOS",
        }
    }
}

/// Ordered effect toggle applied left-to-right across a unit's flags, where the
/// last matching flag wins (e.g. `rg --glob-case-insensitive
/// --no-glob-case-insensitive`, `grep -R -r`; contract §5, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum FlagToggle {
    /// Flag leaves this effect unchanged.
    #[default]
    Unchanged,
    /// Flag enables this effect (overriding any earlier `Disable`).
    Enable,
    /// Flag disables this effect (overriding any earlier `Enable`).
    Disable,
}

impl FlagToggle {
    /// Applies this toggle to a running boolean state (last non-`Unchanged`
    /// flag wins).
    pub(crate) const fn apply(self, current: bool) -> bool {
        match self {
            Self::Unchanged => current,
            Self::Enable => true,
            Self::Disable => false,
        }
    }
}

/// Whether a listed flag on a `Search`, `Wrapper`, or `NestedShell` row is
/// boolean or takes a single required value (contract §4, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FlagKind {
    /// Takes 0 arguments.
    Bool,
    /// Takes 1 required argument with the given [`ValueRole`].
    Value(ValueRole),
    /// Takes an optional value, attached only (`--color[=WHEN]`): never the
    /// next word (M2S1-06 round 7, finding 2).
    Optional,
}

/// Case-sensitivity rule for a modeled search filter flag (contract §5, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FilterCase {
    /// Always case-sensitive (e.g. `grep --include`).
    AlwaysSensitive,
    /// Always case-insensitive regardless of global toggles (e.g. `rg --iglob`).
    AlwaysInsensitive,
    /// Follows the final value of the unit's global filter case-insensitivity
    /// toggle (`FlagEffects::filter_case_insensitive`, last toggle wins; e.g.
    /// `rg -g`/`--glob` governed by `--glob-case-insensitive` /
    /// `--no-glob-case-insensitive`).
    FollowGlobalToggle,
}

/// Modeled search filter specification attached to a flag (contract §5, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FilterSpec {
    pub(crate) dialect: FilterDialect,
    pub(crate) case: FilterCase,
}

/// Precise `UnreadReason` triggered by a listed search flag whose effect is
/// intentionally outside the rev 4 model (contract §5, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FlagUnread {
    /// Unsupported filter, exclusion, depth/size limit, or filter dialect →
    /// `UnreadReason::UnsupportedFilterForm` (§5).
    FilterForm,
    /// Other real flag effect outside the model (`grep -d`/`--directories`) →
    /// `UnreadReason::UnsupportedFlagEffect` (§5, §6).
    FlagEffect,
}

impl FlagUnread {
    pub(crate) fn into_unread_reason(self, tool: &str, flag: &str) -> UnreadReason {
        match self {
            Self::FilterForm => UnreadReason::UnsupportedFilterForm,
            Self::FlagEffect => UnreadReason::UnsupportedFlagEffect {
                tool: tool.to_string(),
                flag: flag.to_string(),
            },
        }
    }
}

/// Semantic effects triggered when a listed flag on a `Search`, `Wrapper`, or
/// `NestedShell` row is present (contract §4, §5, §6).
///
/// Toggle fields are applied left-to-right as flags appear in argv so a later
/// disabling flag overrides an earlier enabling flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct FlagEffects {
    /// Ordered toggle for recursive traversal (`Enable` / `Disable`; last wins).
    pub(crate) recursive: FlagToggle,
    /// Ordered toggle for following symlinks at root operands (last wins).
    pub(crate) follows_links_at_root: FlagToggle,
    /// Ordered toggle for following symlinks below traversed roots (last wins).
    pub(crate) follows_links_below_root: FlagToggle,
    /// Flag supplies the search pattern (or disables a positional pattern,
    /// e.g. `rg -e`/`-f`/`--files`/`--type-list`, `grep -e`/`-f`).
    pub(crate) provides_pattern: bool,
    /// Modeled search filter dialect and case rule (`rg -g`/`--glob`/`--iglob`,
    /// `grep --include`).
    pub(crate) filter: Option<FilterSpec>,
    /// Global toggle for filter case-insensitivity (`rg --glob-case-insensitive`
    /// / `--no-glob-case-insensitive`; last toggle wins and applies to every
    /// `FilterCase::FollowGlobalToggle` filter on the unit).
    pub(crate) filter_case_insensitive: FlagToggle,
    /// Flag supplies inline code (`sh`/`bash`/`dash` `-c SCRIPT`).
    pub(crate) runs_code: bool,
    /// Flag has an effect outside the model, making the unit `Unread`.
    pub(crate) unread: Option<FlagUnread>,
}

impl FlagEffects {
    const EMPTY: Self = Self {
        recursive: FlagToggle::Unchanged,
        follows_links_at_root: FlagToggle::Unchanged,
        follows_links_below_root: FlagToggle::Unchanged,
        provides_pattern: false,
        filter: None,
        filter_case_insensitive: FlagToggle::Unchanged,
        runs_code: false,
        unread: None,
    };

    /// Returns `true` iff at least one modeled effect or `unread` trigger is
    /// stated on this `FlagEffects`.
    pub(crate) const fn has_any_effect(self) -> bool {
        !matches!(self.recursive, FlagToggle::Unchanged)
            || !matches!(self.follows_links_at_root, FlagToggle::Unchanged)
            || !matches!(self.follows_links_below_root, FlagToggle::Unchanged)
            || self.provides_pattern
            || self.filter.is_some()
            || !matches!(self.filter_case_insensitive, FlagToggle::Unchanged)
            || self.runs_code
            || self.unread.is_some()
    }
}

/// Explicit policy-effect declaration on every [`FlagSpec`] (contract §6, Rule A).
///
/// Every flag in a `Search`, `Wrapper`, or `NestedShell` flag table must either
/// state at least one effect in `Applied(FlagEffects)` or explicitly declare
/// `None { reason }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Flag has no policy-relevant effect, with a short reviewable explanation.
    None { reason: &'static str },
    /// Flag triggers one or more explicit effects in [`FlagEffects`].
    Applied(FlagEffects),
}

/// One flag listed on a `Search`, `Wrapper`, or `NestedShell` row (contract §4, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FlagSpec {
    pub(crate) short: Option<char>,
    /// Long option name without leading `--`.
    pub(crate) long: Option<&'static str>,
    pub(crate) kind: FlagKind,
    pub(crate) effect: Effect,
}

impl FlagSpec {
    /// Returns the flag's [`FlagEffects`] (`FlagEffects::EMPTY` when
    /// `Effect::None`).
    pub(crate) const fn effects(&self) -> FlagEffects {
        match self.effect {
            Effect::None { .. } => FlagEffects::EMPTY,
            Effect::Applied(e) => e,
        }
    }
}

/// Which argv words an Allow rule must name to cover `Unread (program)`
/// (contract §4, §7, §11 item 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgramPin {
    /// Rule must name `[tool, subcommand]` (e.g. `["cargo", "test"]`).
    CommandAndSubcommand,
    /// Rule must name `[tool, operand0]` or `[tool, subcommand, operand0]`
    /// (e.g. `["python", "build.py"]`, `["sh", "x.sh"]`, `["pipx", "run", "pkg"]`).
    FirstOperand,
    /// Rule must name the program-file flag and its value (e.g.
    /// `["sed", "-f", "edit.sed"]`, `["awk", "-f", "prog.awk"]`).
    FlagValue,
}

/// Single-line switch controlling whether Home auto-allow permits followed-link
/// searches (`rg -L`, `grep -R`) when the bounded link walk stays within budget
/// and reaches no protected path (§10 row 15; §11 item 15, D-139).
pub(crate) const ALLOW_HOME_FOLLOWED_SEARCH: bool = true;

/// Home read-only eligibility mirrored verbatim from
/// `atrium_protocol::policy::HOME_READONLY_COMMANDS` (contract §6).
///
/// Home eligibility matches on the command word **as written** (`cat`
/// qualifies; `/bin/cat` and `CAT` do not). `forbidden` and `only` restrict
/// **Home read-only eligibility only** (`home_readonly_eligible = false`, so
/// Home asks as on `dev`); they never by themselves make the unit `Unread`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HomeReadOnlySpec {
    pub(crate) prefix: &'static [&'static str],
    /// Flags that disqualify the unit from Home read-only auto-allow only.
    pub(crate) forbidden: &'static [&'static str],
    /// When `Some`, Home read-only auto-allow permits only these exact args
    /// (e.g. `git branch` listing flags).
    pub(crate) only: Option<&'static [&'static str]>,
    pub(crate) recursion: Recursion,
    /// Whether followed-symlink searches (`rg -L`, `grep -R`) are eligible for
    /// Home Allow when the link walk is within budget (§10 row 15; §11 item
    /// 15, D-139).
    pub(crate) allow_followed_search: bool,
}

// ---------------------------------------------------------------------------
// Six D-141 row-kind payloads (each holds only the fields its kind needs)
// ---------------------------------------------------------------------------

/// Payload for [`ToolRowKind::HomeReadOnly`] and
/// [`SubcommandKind::HomeReadOnly`] (D-141 kind 1).
///
/// `AnyExceptForbidden` with `dev`'s `forbidden_flag` matching mirrored
/// exactly. Every word is a candidate `Path` (`ReadWrite`, no operand
/// relaxations), and a forbidden flag only removes Home eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HomeReadOnlyRow {
    pub(crate) home_readonly: HomeReadOnlySpec,
    /// `true` on `git log`/`diff`/`show` for CR-12 committed-credential
    /// name-selection checks (§6).
    pub(crate) git_selects_by_name: bool,
    /// `true` on `git` read subcommands that accept pathspecs (`status`,
    /// `log`, `diff`, `show`, `ls-files`), where active wildcard pathspecs
    /// become `Unread(GitWildcardPathspec)` (§6, §11 item 10).
    pub(crate) git_wildcard_pathspec: bool,
}

/// Whether a [`SearchRow`] searches recursively by default or with flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchRecursion {
    /// Always recursive (`rg`, `rgrep`).
    Always,
    /// Recursive when a `recursive: Enable` flag (`-r`, `-R`, `-d`) is active
    /// (`grep`, `egrep`, `fgrep`, `zgrep`, `ggrep`).
    WithFlag,
}

/// Payload for [`ToolRowKind::Search`] (D-141 kind 2): `rg` and the `grep`
/// family.
///
/// Positional `[0]` is `ValueRole::Pattern` unless a `provides_pattern` flag
/// (`-e`, `-f`, `--files`, `--type-list`) is present; remaining positional
/// operands and `-f`/`--file` values are `ValueRole::Path` (`Read`). Any flag
/// absent from `flags` makes the unit `Unread(UnknownFlag)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SearchRow {
    pub(crate) flags: &'static [FlagSpec],
    pub(crate) filter_dialect: FilterDialect,
    pub(crate) recursive: SearchRecursion,
    pub(crate) links: LinkPolicy,
    pub(crate) home_readonly: Option<HomeReadOnlySpec>,
}

/// Payload for [`ToolRowKind::Wrapper`] (D-141 kind 3a): §4's 6 closed wrapper
/// forms. Any unlisted flag or form makes the unit `Unread`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WrapperRow {
    pub(crate) wrapper: WrapperKind,
    pub(crate) flags: &'static [FlagSpec],
    /// Whether bare `--` is permitted before the wrapped command (`command [--]`).
    pub(crate) allows_double_dash: bool,
    /// Required wrapper-owned positional operands before the wrapped command
    /// (`timeout`: `[ValueRole::Text]` for duration `D`).
    pub(crate) positional_operands: &'static [ValueRole],
}

/// Payload for [`ToolRowKind::NestedShell`] (D-141 kind 3b): `sh`, `bash`,
/// `dash` in §4's closed `-c SCRIPT` form (plus pinnable script file `sh x.sh`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NestedShellRow {
    pub(crate) flags: &'static [FlagSpec],
    /// Program-pinning condition for a script file (`sh x.sh` →
    /// `Unread (program)`; §4, §7, §11 item 8).
    pub(crate) script_pin: ProgramPin,
    /// Bare shell prefix (`["sh"]`, `["bash"]`, `["dash"]`) is Invalid at
    /// creation (§7, §11 item 4).
    pub(crate) code_runner_no_pin: bool,
}

/// Where inline code appears on a [`CodeRunnerRow`] (contract §4, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineCodeSpec {
    /// No inline-code form (program file or project build only, e.g. `source`,
    /// `.`, `npx`, `cargo`, `pipx`).
    None,
    /// Inline code is passed via one of these value-taking flags (e.g.
    /// `python -c`/`-m`, `node -e`/`--eval`/`-p`/`--print`, `perl -e`/`-E`,
    /// `ruby -e`).
    Flags(&'static [&'static str]),
    /// Inline code is in positional operand `index` (e.g. `awk`'s `[0]`,
    /// unless a program-file flag like `-f`/`--file` is present).
    Operand(usize),
    /// Inline code / command to execute spans positional operands starting at
    /// `start` (`0` for `eval`/`xargs`/`parallel`/`nsenter`/..., `1` after
    /// target/host for `ssh`/`docker`/`kubectl`/...).
    OperandsFrom(usize),
}

/// Program-file or project-build pinning specification on a [`CodeRunnerRow`]
/// (`Unread (program)`, §4, §7, §11 item 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProgramPinSpec {
    pub(crate) pin: ProgramPin,
    /// Flag spelling(s) that supply the pinned program file when
    /// `pin == ProgramPin::FlagValue` (e.g. `awk -f`/`--file`). Empty for
    /// positional/subcommand pins.
    pub(crate) flags: &'static [&'static str],
}

/// Payload for [`ToolRowKind::CodeRunner`] and [`SubcommandKind::CodeRunner`]
/// (D-141 kind 4): always `Unread`.
///
/// `inline_code` and `program_pin` locate inline code or a pinned program file
/// without relaxing candidate-path hard-deny/store checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CodeRunnerRow {
    pub(crate) inline_code: InlineCodeSpec,
    pub(crate) program_pin: Option<ProgramPinSpec>,
    /// `true` if an Allow prefix ending at this tool/subcommand is Invalid at
    /// creation (§7, §11 item 4).
    pub(crate) code_runner_no_pin: bool,
    /// Subcommands for multi-subcommand code runners (`cargo`, `pipx`).
    pub(crate) subcommands: &'static [SubcommandSpec],
}

/// One data-only trigger on a [`ConditionalRunnerRow`] (D-141 kind 5).
///
/// Triggers carry no flag arities and no operand roles; P3 applies them
/// (matching flag triggers against exact, `--flag=value`, and short-flag
/// cluster / attached-value forms as appropriate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunnerTrigger {
    /// Presence of this flag makes the unit `Unread(CodeRunnerInlineCode)`
    /// (e.g. `find`: `-exec`/`-execdir`/`-ok`/`-okdir`; `git`: `-c`,
    /// `--config-env`, `--exec-path`).
    Flag(&'static str),
    /// This subcommand unconditionally makes the unit
    /// `Unread(CodeRunnerInlineCode)` (e.g. `git merge-index`,
    /// `git filter-branch`).
    Subcommand(&'static str),
    /// This subcommand + subarg makes the unit `Unread(CodeRunnerInlineCode)`
    /// (e.g. `git bisect run`, `git submodule foreach`).
    SubcommandWithSubarg {
        subcommand: &'static str,
        subarg: &'static str,
    },
    /// This subcommand + flag makes the unit `Unread(CodeRunnerInlineCode)`
    /// (e.g. `git rebase -x`/`--exec`, `git difftool`/`mergetool`
    /// `-x`/`--tool-cmd`, `git diff --ext-diff`, `git push`
    /// `--receive-pack`/`--exec`).
    SubcommandWithFlag {
        subcommand: &'static str,
        flag: &'static str,
    },
    /// An inline script containing any of these single-letter commands makes
    /// the unit `Unread(CodeRunnerInlineCode)` (e.g. `sed`: `e`, `w`, `r`).
    ScriptCommands(&'static [char]),
    /// A flag naming a program file makes the unit pinnable
    /// `Unread (program)` (§11 item 8; e.g. `sed -f`/`--file`).
    ProgramFileFlag { flag: &'static str, pin: ProgramPin },
}

/// Payload for [`ToolRowKind::ConditionalRunner`] (D-141 kind 5): `find`,
/// `git`, `sed`.
///
/// Without a matching trigger (or modeled subcommand on `git`), the unit
/// receives unknown-tool treatment (every word a candidate `Path` with
/// `ReadWrite` access, possible writer, never Home-eligible).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConditionalRunnerRow {
    pub(crate) triggers: &'static [RunnerTrigger],
    /// `true` if an Allow prefix ending at `[tool]` is Invalid at creation
    /// (§7, §11 item 4).
    pub(crate) code_runner_no_pin: bool,
    /// Modeled subcommands (`git`: the 7 `HomeReadOnly` subcommands and 2
    /// `DerivedDestinationWriter` subcommands).
    pub(crate) subcommands: &'static [SubcommandSpec],
}

/// Trigger condition for a [`DerivedDestinationWriterRow`] (D-141 kind 6; §5,
/// §11 item 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DerivedDestinationTrigger {
    /// Unconditionally writes to derived destinations (`rsync`, `unzip`,
    /// `git clone`, `git checkout`).
    Always,
    /// Writes to derived destinations when any source operand resolves to a
    /// directory (`mv` of a directory; P2 resolves against `PathResolver`, §5).
    WhenSourceIsDir,
    /// Writes to derived destinations when any listed flag is present (short
    /// flags inside clusters, exact/prefixed long options, and for `tar`
    /// old-style bundled key letters such as `tar xf`). Without a trigger
    /// flag (plain `cp a b`, `tar -c`), the unit receives unknown-tool
    /// treatment.
    Flags(&'static [&'static str]),
}

/// Payload for [`ToolRowKind::DerivedDestinationWriter`] and
/// [`SubcommandKind::DerivedDestinationWriter`] (D-141 kind 6).
///
/// Every word remains a candidate `Path` (`ReadWrite`), so a destination hit
/// stands; when triggered, the writer itself is `Unread(DerivedDestinations)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DerivedDestinationWriterRow {
    pub(crate) trigger: DerivedDestinationTrigger,
}

/// Row kind for a subcommand in [`SubcommandSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubcommandKind {
    HomeReadOnly(HomeReadOnlyRow),
    CodeRunner(CodeRunnerRow),
    DerivedDestinationWriter(DerivedDestinationWriterRow),
}

impl SubcommandKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::HomeReadOnly(_) => "HomeReadOnly",
            Self::CodeRunner(_) => "CodeRunner",
            Self::DerivedDestinationWriter(_) => "DerivedDestinationWriter",
        }
    }
}

/// Normative row for a subcommand of a multi-subcommand tool (`git`, `cargo`,
/// `pipx`; contract §6, D-141).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubcommandSpec {
    pub(crate) name: &'static str,
    pub(crate) kind: SubcommandKind,
    /// Contract §11 item(s) when this row changes `dev`'s default behaviour.
    pub(crate) changes_default: Option<&'static str>,
}

impl SubcommandSpec {
    pub(crate) const fn home_readonly(&self) -> Option<HomeReadOnlySpec> {
        match self.kind {
            SubcommandKind::HomeReadOnly(r) => Some(r.home_readonly),
            SubcommandKind::CodeRunner(_) | SubcommandKind::DerivedDestinationWriter(_) => None,
        }
    }

    pub(crate) const fn code_runner_no_pin(&self) -> bool {
        match self.kind {
            SubcommandKind::CodeRunner(r) => r.code_runner_no_pin,
            SubcommandKind::HomeReadOnly(_) | SubcommandKind::DerivedDestinationWriter(_) => false,
        }
    }
}

/// D-141 row kind enum for [`ToolSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolRowKind {
    HomeReadOnly(HomeReadOnlyRow),
    Search(SearchRow),
    Wrapper(WrapperRow),
    NestedShell(NestedShellRow),
    CodeRunner(CodeRunnerRow),
    ConditionalRunner(ConditionalRunnerRow),
    DerivedDestinationWriter(DerivedDestinationWriterRow),
}

impl ToolRowKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::HomeReadOnly(_) => "HomeReadOnly",
            Self::Search(_) => "Search",
            Self::Wrapper(_) => "Wrapper",
            Self::NestedShell(_) => "NestedShell",
            Self::CodeRunner(_) => "CodeRunner",
            Self::ConditionalRunner(_) => "ConditionalRunner",
            Self::DerivedDestinationWriter(_) => "DerivedDestinationWriter",
        }
    }
}

/// Normative row for one tool in §6's table (contract §6, D-141).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToolSpec {
    /// Folded (Unicode lowercase + CR-19) tool name.
    pub(crate) name: &'static str,
    pub(crate) platforms: Platforms,
    /// D-141 row kind and kind-specific fields.
    pub(crate) kind: ToolRowKind,
    /// Contract §11 item(s) when this row changes `dev`'s default behaviour.
    pub(crate) changes_default: Option<&'static str>,
}

impl ToolSpec {
    /// Returns this row's listed flag table (`Search`, `Wrapper`,
    /// `NestedShell`), or `&[]` for kinds that have no flag table.
    pub(crate) const fn flags(&self) -> &'static [FlagSpec] {
        match self.kind {
            ToolRowKind::Search(r) => r.flags,
            ToolRowKind::Wrapper(r) => r.flags,
            ToolRowKind::NestedShell(r) => r.flags,
            ToolRowKind::HomeReadOnly(_)
            | ToolRowKind::CodeRunner(_)
            | ToolRowKind::ConditionalRunner(_)
            | ToolRowKind::DerivedDestinationWriter(_) => &[],
        }
    }

    /// Returns this row's subcommand table (`git`, `cargo`, `pipx`), or `&[]`.
    pub(crate) const fn subcommands(&self) -> &'static [SubcommandSpec] {
        match self.kind {
            ToolRowKind::CodeRunner(r) => r.subcommands,
            ToolRowKind::ConditionalRunner(r) => r.subcommands,
            ToolRowKind::HomeReadOnly(_)
            | ToolRowKind::Search(_)
            | ToolRowKind::Wrapper(_)
            | ToolRowKind::NestedShell(_)
            | ToolRowKind::DerivedDestinationWriter(_) => &[],
        }
    }

    /// Returns the §4 [`WrapperKind`] if this row is a `Wrapper`.
    pub(crate) const fn wrapper(&self) -> Option<WrapperKind> {
        match self.kind {
            ToolRowKind::Wrapper(r) => Some(r.wrapper),
            _ => None,
        }
    }

    /// Returns `true` iff this row is a modeled §4 nested shell.
    pub(crate) const fn is_nested_shell(&self) -> bool {
        matches!(self.kind, ToolRowKind::NestedShell(_))
    }

    /// Returns this row's [`HomeReadOnlySpec`], if any.
    pub(crate) const fn home_readonly(&self) -> Option<HomeReadOnlySpec> {
        match self.kind {
            ToolRowKind::HomeReadOnly(r) => Some(r.home_readonly),
            ToolRowKind::Search(r) => r.home_readonly,
            _ => None,
        }
    }

    /// Returns `true` iff an Allow prefix ending at `[name]` is Invalid at
    /// creation (§7, §11 item 4).
    pub(crate) const fn code_runner_no_pin(&self) -> bool {
        match self.kind {
            ToolRowKind::NestedShell(r) => r.code_runner_no_pin,
            ToolRowKind::CodeRunner(r) => r.code_runner_no_pin,
            ToolRowKind::ConditionalRunner(r) => r.code_runner_no_pin,
            _ => false,
        }
    }
}

/// Tool or reserved word known to `dev` that the rev 4 model deliberately
/// leaves outside the model, making its unit `Unread` (contract §3, §4, §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutsideModelEntry {
    pub(crate) name: &'static str,
    pub(crate) platforms: Platforms,
    /// Whether an Allow prefix ending at `[name]` is also Invalid at creation
    /// (§7).
    pub(crate) code_runner_no_pin: bool,
    pub(crate) reason: &'static str,
    pub(crate) contract_section: &'static str,
    pub(crate) changes_default: Option<&'static str>,
}

/// Tool listed in `dev` (`WRITERS`, `READERS`, `DOWNLOADERS`, `PRIV`) that
/// D-141 deliberately omits from [`TOOLS`] so it receives §4's unknown-tool
/// treatment (every word a candidate `Path` with `ReadWrite` access, possible
/// writer, never Home-eligible).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnknownByDesignEntry {
    pub(crate) name: &'static str,
    pub(crate) dev_list: &'static str,
    pub(crate) reason: &'static str,
}

// ---------------------------------------------------------------------------
// Git credential name guards mirrored from `engine.rs` (`GIT_CRED_*`, §6)
// ---------------------------------------------------------------------------

pub(crate) const GIT_CRED_SUFFIXES: &[&str] = &[
    ".aws/credentials",
    ".docker/config.json",
    ".kube/config",
    ".config/gh/hosts.yml",
    ".claude/.credentials.json",
    ".codex/auth.json",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".config/git/credentials",
    ".azure/accesstokens.json",
];

pub(crate) const GIT_CRED_NAMES: &[&str] = &[
    ".netrc",
    ".git-credentials",
    ".npmrc",
    ".claude.json",
    ".pypirc",
    ".pgpass",
    ".vault-token",
    ".env",
    ".bash_history",
    ".zsh_history",
    ".zhistory",
    ".sh_history",
    ".ksh_history",
    ".history",
    "fish_history",
    "accesstokens.json",
];

pub(crate) const GIT_CRED_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".config/gcloud",
    ".gemini",
    ".aws/sso/cache",
    ".zsh_sessions",
    ".bash_sessions",
    "library/keychains",
];

// ---------------------------------------------------------------------------
// Helper constructors for static table definitions
// ---------------------------------------------------------------------------

const fn bool_none_s(short: char, reason: &'static str) -> FlagSpec {
    FlagSpec {
        short: Some(short),
        long: None,
        kind: FlagKind::Bool,
        effect: Effect::None { reason },
    }
}

const fn bool_none_l(long: &'static str, reason: &'static str) -> FlagSpec {
    FlagSpec {
        short: None,
        long: Some(long),
        kind: FlagKind::Bool,
        effect: Effect::None { reason },
    }
}

const fn bool_none_sl(short: char, long: &'static str, reason: &'static str) -> FlagSpec {
    FlagSpec {
        short: Some(short),
        long: Some(long),
        kind: FlagKind::Bool,
        effect: Effect::None { reason },
    }
}

const fn bool_e(short: Option<char>, long: Option<&'static str>, effects: FlagEffects) -> FlagSpec {
    FlagSpec {
        short,
        long,
        kind: FlagKind::Bool,
        effect: Effect::Applied(effects),
    }
}

const fn val_none_s(short: char, role: ValueRole, reason: &'static str) -> FlagSpec {
    FlagSpec {
        short: Some(short),
        long: None,
        kind: FlagKind::Value(role),
        effect: Effect::None { reason },
    }
}

const fn opt_none_l(long: &'static str, reason: &'static str) -> FlagSpec {
    FlagSpec {
        short: None,
        long: Some(long),
        kind: FlagKind::Optional,
        effect: Effect::None { reason },
    }
}

const fn val_none_l(long: &'static str, role: ValueRole, reason: &'static str) -> FlagSpec {
    FlagSpec {
        short: None,
        long: Some(long),
        kind: FlagKind::Value(role),
        effect: Effect::None { reason },
    }
}

const fn val_none_sl(
    short: char,
    long: &'static str,
    role: ValueRole,
    reason: &'static str,
) -> FlagSpec {
    FlagSpec {
        short: Some(short),
        long: Some(long),
        kind: FlagKind::Value(role),
        effect: Effect::None { reason },
    }
}

const fn val_e(
    short: Option<char>,
    long: Option<&'static str>,
    role: ValueRole,
    effects: FlagEffects,
) -> FlagSpec {
    FlagSpec {
        short,
        long,
        kind: FlagKind::Value(role),
        effect: Effect::Applied(effects),
    }
}

const fn val_unread(
    short: Option<char>,
    long: Option<&'static str>,
    role: ValueRole,
    unread: FlagUnread,
) -> FlagSpec {
    FlagSpec {
        short,
        long,
        kind: FlagKind::Value(role),
        effect: Effect::Applied(FlagEffects {
            unread: Some(unread),
            ..FlagEffects::EMPTY
        }),
    }
}

const LINKS_ROOT_ONLY: LinkPolicy = LinkPolicy {
    at_root: true,
    below_root: false,
};

const GIT_FORBIDDEN: &[&str] = &[
    "--output",
    "--ext-diff",
    "--exec-path",
    "--config-env",
    "-c",
];

const fn home_ro_tool(
    name: &'static str,
    prefix: &'static [&'static str],
    forbidden: &'static [&'static str],
) -> ToolSpec {
    ToolSpec {
        name,
        platforms: Platforms::Both,
        kind: ToolRowKind::HomeReadOnly(HomeReadOnlyRow {
            home_readonly: HomeReadOnlySpec {
                prefix,
                forbidden,
                only: None,
                recursion: Recursion::Never,
                allow_followed_search: false,
            },
            git_selects_by_name: false,
            git_wildcard_pathspec: false,
        }),
        changes_default: None,
    }
}

const fn home_git_sub(
    name: &'static str,
    prefix: &'static [&'static str],
    only: Option<&'static [&'static str]>,
    git_selects_by_name: bool,
    git_wildcard_pathspec: bool,
    changes_default: Option<&'static str>,
) -> SubcommandSpec {
    SubcommandSpec {
        name,
        kind: SubcommandKind::HomeReadOnly(HomeReadOnlyRow {
            home_readonly: HomeReadOnlySpec {
                prefix,
                forbidden: GIT_FORBIDDEN,
                only,
                recursion: Recursion::Never,
                allow_followed_search: false,
            },
            git_selects_by_name,
            git_wildcard_pathspec,
        }),
        changes_default,
    }
}

const fn direct_code_runner(name: &'static str, platforms: Platforms) -> ToolSpec {
    ToolSpec {
        name,
        platforms,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::OperandsFrom(0),
            program_pin: None,
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 4"),
    }
}

const fn target_then_code_runner(name: &'static str, platforms: Platforms) -> ToolSpec {
    ToolSpec {
        name,
        platforms,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::OperandsFrom(1),
            program_pin: None,
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 4"),
    }
}

const fn interpreter_code_runner(
    name: &'static str,
    inline_flags: &'static [&'static str],
) -> ToolSpec {
    ToolSpec {
        name,
        platforms: Platforms::Both,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::Flags(inline_flags),
            program_pin: Some(ProgramPinSpec {
                pin: ProgramPin::FirstOperand,
                flags: &[],
            }),
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 4; §11 item 8"),
    }
}

const fn awk_code_runner(name: &'static str) -> ToolSpec {
    ToolSpec {
        name,
        platforms: Platforms::Both,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::Operand(0),
            program_pin: Some(ProgramPinSpec {
                pin: ProgramPin::FlagValue,
                flags: &["-f", "--file"],
            }),
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 4; §11 item 8"),
    }
}

const fn program_only_code_runner(name: &'static str) -> ToolSpec {
    ToolSpec {
        name,
        platforms: Platforms::Both,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::None,
            program_pin: Some(ProgramPinSpec {
                pin: ProgramPin::FirstOperand,
                flags: &[],
            }),
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 4; §11 item 8"),
    }
}

const fn grep_sibling(name: &'static str, recursive: SearchRecursion) -> ToolSpec {
    ToolSpec {
        name,
        platforms: Platforms::Both,
        kind: ToolRowKind::Search(SearchRow {
            flags: GREP_FLAGS,
            filter_dialect: FilterDialect::GrepInclude,
            recursive,
            links: LINKS_ROOT_ONLY,
            home_readonly: None,
        }),
        changes_default: Some("§11 item 2; §11 item 9"),
    }
}

// ---------------------------------------------------------------------------
// Faithfully copied flag tables (`Search`, `Wrapper`, `NestedShell` only)
// ---------------------------------------------------------------------------

/// `rg` flags copied from `engine::RG_BOOL_S`, `RG_VAL_S`, `RG_BOOL_L`,
/// `RG_VAL_L`, plus `-L`/`--follow` and `-f`/`--file` from `gate.rs`.
const RG_FLAGS: &[FlagSpec] = &[
    // Paired short + long booleans
    bool_none_sl('i', "ignore-case", "content match case-insensitivity only"),
    bool_none_sl('S', "smart-case", "content match smart-case only"),
    bool_none_sl('s', "case-sensitive", "content match case-sensitivity only"),
    bool_none_sl('n', "line-number", "output formatting: print line numbers"),
    bool_none_sl(
        'N',
        "no-line-number",
        "output formatting: omit line numbers",
    ),
    bool_none_sl('H', "with-filename", "output formatting: print filename"),
    bool_none_sl('I', "no-filename", "output formatting: omit filename"),
    bool_none_sl(
        'l',
        "files-with-matches",
        "output formatting: print matching filenames only",
    ),
    bool_none_sl('c', "count", "output formatting: print match count"),
    bool_none_sl(
        'o',
        "only-matching",
        "output formatting: print matched text only",
    ),
    bool_none_sl('v', "invert-match", "content match inversion only"),
    bool_none_sl('w', "word-regexp", "content match word boundaries only"),
    bool_none_sl('x', "line-regexp", "content match whole lines only"),
    bool_none_sl(
        'u',
        "unrestricted",
        "disables default ignore/hidden skipping; model checks all entries",
    ),
    bool_none_sl('a', "text", "treat binary files as text during match"),
    bool_none_sl('U', "multiline", "multiline content match only"),
    bool_none_sl('F', "fixed-strings", "literal content match only"),
    bool_none_sl('P', "pcre2", "PCRE2 content regex engine only"),
    bool_none_sl('q', "quiet", "suppress output"),
    bool_none_sl('0', "null", "output formatting: NUL filename separator"),
    bool_none_sl('p', "pretty", "output formatting: pretty display"),
    bool_none_sl('b', "byte-offset", "output formatting: print byte offset"),
    bool_e(
        Some('L'),
        Some("follow"),
        FlagEffects {
            follows_links_at_root: FlagToggle::Enable,
            follows_links_below_root: FlagToggle::Enable,
            ..FlagEffects::EMPTY
        },
    ),
    // Long-only booleans
    bool_none_l(
        "hidden",
        "searches dotfiles; model already checks all entries",
    ),
    bool_none_l(
        "no-ignore",
        "disables ignore files; model already checks all entries",
    ),
    bool_none_l(
        "no-ignore-vcs",
        "disables VCS ignore files; model already checks all entries",
    ),
    bool_none_l(
        "no-ignore-dot",
        "disables .ignore files; model already checks all entries",
    ),
    bool_none_l(
        "no-ignore-parent",
        "disables parent ignore files; model already checks all entries",
    ),
    bool_none_l(
        "no-ignore-global",
        "disables global ignore files; model already checks all entries",
    ),
    bool_none_l(
        "no-ignore-files",
        "disables --ignore-file entries; model already checks all entries",
    ),
    bool_none_l("no-messages", "suppress error messages"),
    bool_none_l("no-heading", "output formatting: omit file headings"),
    bool_none_l("heading", "output formatting: print file headings"),
    bool_none_l(
        "count-matches",
        "output formatting: print total match count",
    ),
    bool_none_l(
        "files-without-match",
        "output formatting: print non-matching filenames",
    ),
    bool_none_l("multiline-dotall", "multiline regex dotall mode only"),
    bool_none_l("binary", "search binary files for content matches"),
    bool_e(
        None,
        Some("files"),
        FlagEffects {
            provides_pattern: true,
            ..FlagEffects::EMPTY
        },
    ),
    bool_e(
        None,
        Some("type-list"),
        FlagEffects {
            provides_pattern: true,
            ..FlagEffects::EMPTY
        },
    ),
    bool_none_l("json", "output formatting: JSON lines"),
    bool_none_l("column", "output formatting: print column number"),
    bool_none_l("no-column", "output formatting: omit column number"),
    bool_none_l("vimgrep", "output formatting: vimgrep format"),
    bool_none_l("trim", "output formatting: trim leading whitespace"),
    bool_none_l("stats", "output formatting: print search statistics"),
    bool_none_l("no-config", "ignore ripgrep config file"),
    bool_none_l("version", "print version and exit"),
    bool_none_l("help", "print help and exit"),
    bool_none_l("no-pcre2", "disable PCRE2 content regex engine"),
    bool_none_l("crlf", "CRLF line terminator handling only"),
    bool_none_l("include-zero", "output formatting: include zero counts"),
    bool_e(
        None,
        Some("glob-case-insensitive"),
        FlagEffects {
            filter_case_insensitive: FlagToggle::Enable,
            ..FlagEffects::EMPTY
        },
    ),
    bool_e(
        None,
        Some("no-glob-case-insensitive"),
        FlagEffects {
            filter_case_insensitive: FlagToggle::Disable,
            ..FlagEffects::EMPTY
        },
    ),
    // Paired short + long value flags
    val_e(
        Some('e'),
        Some("regexp"),
        ValueRole::Pattern,
        FlagEffects {
            provides_pattern: true,
            ..FlagEffects::EMPTY
        },
    ),
    val_e(
        Some('g'),
        Some("glob"),
        ValueRole::Pattern,
        FlagEffects {
            filter: Some(FilterSpec {
                dialect: FilterDialect::RgGlob,
                case: FilterCase::FollowGlobalToggle,
            }),
            ..FlagEffects::EMPTY
        },
    ),
    val_e(
        None,
        Some("iglob"),
        ValueRole::Pattern,
        FlagEffects {
            filter: Some(FilterSpec {
                dialect: FilterDialect::RgGlob,
                case: FilterCase::AlwaysInsensitive,
            }),
            ..FlagEffects::EMPTY
        },
    ),
    val_e(
        Some('f'),
        Some("file"),
        ValueRole::Path,
        FlagEffects {
            provides_pattern: true,
            ..FlagEffects::EMPTY
        },
    ),
    // Unsupported file-type / depth / size filters (§5, Rule A)
    val_unread(
        Some('t'),
        Some("type"),
        ValueRole::Pattern,
        FlagUnread::FilterForm,
    ),
    val_unread(
        Some('T'),
        Some("type-not"),
        ValueRole::Pattern,
        FlagUnread::FilterForm,
    ),
    val_none_sl(
        'm',
        "max-count",
        ValueRole::Text,
        "limits matches printed per file",
    ),
    val_none_sl(
        'A',
        "after-context",
        ValueRole::Text,
        "prints trailing context lines",
    ),
    val_none_sl(
        'B',
        "before-context",
        ValueRole::Text,
        "prints leading context lines",
    ),
    val_none_sl(
        'C',
        "context",
        ValueRole::Text,
        "prints surrounding context lines",
    ),
    val_unread(
        Some('d'),
        Some("max-depth"),
        ValueRole::Text,
        FlagUnread::FilterForm,
    ),
    val_unread(
        None,
        Some("maxdepth"),
        ValueRole::Text,
        FlagUnread::FilterForm,
    ),
    val_none_sl('j', "threads", ValueRole::Text, "sets worker thread count"),
    val_none_sl(
        'M',
        "max-columns",
        ValueRole::Text,
        "truncates long output lines",
    ),
    val_none_sl(
        'E',
        "encoding",
        ValueRole::Text,
        "selects text decoding for content match",
    ),
    val_none_sl(
        'r',
        "replace",
        ValueRole::Text,
        "formats matched output text",
    ),
    // Long-only value flags
    val_none_l("colors", ValueRole::Text, "output color specification"),
    val_none_l("color", ValueRole::Text, "output color mode"),
    val_none_l("sort", ValueRole::Text, "sorts output order"),
    val_none_l("sortr", ValueRole::Text, "reverse-sorts output order"),
    val_unread(
        None,
        Some("max-filesize"),
        ValueRole::Text,
        FlagUnread::FilterForm,
    ),
    val_none_l(
        "path-separator",
        ValueRole::Text,
        "output path display separator only",
    ),
    val_none_l("engine", ValueRole::Text, "selects regex engine"),
    val_none_l(
        "context-separator",
        ValueRole::Text,
        "output context separator string",
    ),
    val_unread(
        None,
        Some("type-add"),
        ValueRole::Pattern,
        FlagUnread::FilterForm,
    ),
    val_unread(
        None,
        Some("type-clear"),
        ValueRole::Pattern,
        FlagUnread::FilterForm,
    ),
    val_none_l(
        "field-context-separator",
        ValueRole::Text,
        "output field separator string",
    ),
    val_none_l(
        "field-match-separator",
        ValueRole::Text,
        "output field separator string",
    ),
    val_none_l("dfa-size-limit", ValueRole::Text, "regex DFA memory limit"),
    val_none_l(
        "regex-size-limit",
        ValueRole::Text,
        "regex compilation memory limit",
    ),
];

/// `grep` / `egrep` / `fgrep` / `zgrep` / `ggrep` / `rgrep` flags copied from
/// `engine::GREP_BOOL_S`, `GREP_VAL_S`, `GREP_BOOL_L`, `GREP_VAL_L`, plus
/// `-f`/`--file` from `gate.rs`.
const GREP_FLAGS: &[FlagSpec] = &[
    // Paired short + long booleans
    bool_none_sl('i', "ignore-case", "content match case-insensitivity only"),
    bool_none_l("no-ignore-case", "content match case-sensitivity only"),
    bool_none_sl('v', "invert-match", "content match inversion only"),
    bool_none_sl('n', "line-number", "output formatting: print line numbers"),
    bool_none_sl('c', "count", "output formatting: print match count"),
    bool_none_sl(
        'l',
        "files-with-matches",
        "output formatting: print matching filenames only",
    ),
    bool_none_sl(
        'L',
        "files-without-match",
        "output formatting: print non-matching filenames",
    ),
    bool_none_sl(
        'o',
        "only-matching",
        "output formatting: print matched text only",
    ),
    bool_none_sl('q', "quiet", "suppress output"),
    bool_none_l("silent", "suppress output"),
    bool_none_sl('s', "no-messages", "suppress error messages"),
    bool_none_sl('w', "word-regexp", "content match word boundaries only"),
    bool_none_sl('x', "line-regexp", "content match whole lines only"),
    bool_none_sl('h', "no-filename", "output formatting: omit filename"),
    bool_none_sl('H', "with-filename", "output formatting: print filename"),
    bool_none_sl('E', "extended-regexp", "ERE content regex dialect only"),
    bool_none_sl('F', "fixed-strings", "literal content match only"),
    bool_none_sl('G', "basic-regexp", "BRE content regex dialect only"),
    bool_none_sl('P', "perl-regexp", "PCRE content regex dialect only"),
    bool_none_sl('a', "text", "treat binary files as text during match"),
    bool_none_sl('z', "null-data", "NUL-delimited input lines only"),
    bool_none_sl('Z', "null", "output formatting: NUL filename separator"),
    bool_none_sl('b', "byte-offset", "output formatting: print byte offset"),
    bool_none_sl('T', "initial-tab", "output formatting: align tab"),
    bool_e(
        Some('r'),
        Some("recursive"),
        FlagEffects {
            recursive: FlagToggle::Enable,
            follows_links_below_root: FlagToggle::Disable,
            ..FlagEffects::EMPTY
        },
    ),
    bool_e(
        Some('R'),
        Some("dereference-recursive"),
        FlagEffects {
            recursive: FlagToggle::Enable,
            follows_links_at_root: FlagToggle::Enable,
            follows_links_below_root: FlagToggle::Enable,
            ..FlagEffects::EMPTY
        },
    ),
    bool_none_l(
        "no-group-separator",
        "output formatting: omit context group separator",
    ),
    // Short-only booleans from GREP_BOOL_S
    bool_none_s('I', "skip binary files in content match only"),
    bool_none_s('U', "binary CR handling on MS-DOS/Windows only"),
    bool_none_s('y', "obsolete alias for -i ignore-case"),
    bool_none_s('0', "digit context-line count shorthand"),
    bool_none_s('1', "digit context-line count shorthand"),
    bool_none_s('2', "digit context-line count shorthand"),
    bool_none_s('3', "digit context-line count shorthand"),
    bool_none_s('4', "digit context-line count shorthand"),
    bool_none_s('5', "digit context-line count shorthand"),
    bool_none_s('6', "digit context-line count shorthand"),
    bool_none_s('7', "digit context-line count shorthand"),
    bool_none_s('8', "digit context-line count shorthand"),
    bool_none_s('9', "digit context-line count shorthand"),
    // Value flags
    val_e(
        Some('e'),
        Some("regexp"),
        ValueRole::Pattern,
        FlagEffects {
            provides_pattern: true,
            ..FlagEffects::EMPTY
        },
    ),
    val_e(
        Some('f'),
        Some("file"),
        ValueRole::Path,
        FlagEffects {
            provides_pattern: true,
            ..FlagEffects::EMPTY
        },
    ),
    val_none_sl(
        'm',
        "max-count",
        ValueRole::Text,
        "limits matches printed per file",
    ),
    val_none_sl(
        'A',
        "after-context",
        ValueRole::Text,
        "prints trailing context lines",
    ),
    val_none_sl(
        'B',
        "before-context",
        ValueRole::Text,
        "prints leading context lines",
    ),
    val_none_sl(
        'C',
        "context",
        ValueRole::Text,
        "prints surrounding context lines",
    ),
    val_e(
        Some('d'),
        Some("directories"),
        ValueRole::Text,
        FlagEffects {
            recursive: FlagToggle::Enable,
            unread: Some(FlagUnread::FlagEffect),
            ..FlagEffects::EMPTY
        },
    ),
    val_none_sl(
        'D',
        "devices",
        ValueRole::Text,
        "device/FIFO handling only; does not change file or directory selection",
    ),
    val_e(
        None,
        Some("include"),
        ValueRole::Pattern,
        FlagEffects {
            filter: Some(FilterSpec {
                dialect: FilterDialect::GrepInclude,
                case: FilterCase::AlwaysSensitive,
            }),
            ..FlagEffects::EMPTY
        },
    ),
    // Unsupported grep filters (§5, Rule A)
    val_unread(
        None,
        Some("exclude"),
        ValueRole::Pattern,
        FlagUnread::FilterForm,
    ),
    val_unread(
        None,
        Some("exclude-dir"),
        ValueRole::Pattern,
        FlagUnread::FilterForm,
    ),
    val_none_l("label", ValueRole::Text, "stdin display label in output"),
    // GNU and BSD `grep` take `--color[=WHEN]`: a bare `--color` leaves
    // the next word a file (`grep -e x --color sub/key`)
    opt_none_l("color", "output color mode"),
    opt_none_l("colour", "output color mode"),
    val_none_l(
        "binary-files",
        ValueRole::Text,
        "binary file content match mode only",
    ),
    val_none_l(
        "group-separator",
        ValueRole::Text,
        "output context group separator string",
    ),
];

/// Modeled nested-shell flags (§4: `-e`, `-u`, `-x`, `-c SCRIPT`).
const MODELED_SHELL_FLAGS: &[FlagSpec] = &[
    bool_none_s('e', "shell errexit option; allowed before -c (§4)"),
    bool_none_s('u', "shell nounset option; allowed before -c (§4)"),
    bool_none_s('x', "shell xtrace option; allowed before -c (§4)"),
    val_e(
        Some('c'),
        None,
        ValueRole::Code,
        FlagEffects {
            runs_code: true,
            ..FlagEffects::EMPTY
        },
    ),
];

/// `nice` flags (§4: `nice`, `nice -n N`).
const NICE_FLAGS: &[FlagSpec] = &[val_none_s(
    'n',
    ValueRole::Text,
    "scheduling priority increment; allowed wrapper option (§4)",
)];

/// `timeout` flags (§4: `timeout [-s SIG] [-k D] D`).
const TIMEOUT_FLAGS: &[FlagSpec] = &[
    val_none_s(
        's',
        ValueRole::Text,
        "termination signal name/number; allowed wrapper option (§4)",
    ),
    val_none_s(
        'k',
        ValueRole::Text,
        "kill-after duration; allowed wrapper option (§4)",
    ),
];

// ---------------------------------------------------------------------------
// Subcommand tables (`git`, `cargo`, `pipx`)
// ---------------------------------------------------------------------------

const GIT_SUBCOMMANDS: &[SubcommandSpec] = &[
    // Home read-only git subcommands (the exact 7 in HOME_READONLY_COMMANDS).
    // No operand relaxations: every word is a candidate Path (ReadWrite), so
    // `git diff --no-index a b` checks both `a` and `b` as paths.
    home_git_sub(
        "status",
        &["git", "status"],
        None,
        false,
        true,
        Some("§11 item 10"),
    ),
    home_git_sub(
        "log",
        &["git", "log"],
        None,
        true,
        true,
        Some("§11 item 10"),
    ),
    home_git_sub(
        "diff",
        &["git", "diff"],
        None,
        true,
        true,
        Some("§11 item 10"),
    ),
    home_git_sub(
        "show",
        &["git", "show"],
        None,
        true,
        true,
        Some("§11 item 10"),
    ),
    home_git_sub(
        "branch",
        &["git", "branch"],
        Some(&[
            "-a",
            "--all",
            "-r",
            "--remotes",
            "-v",
            "-vv",
            "--verbose",
            "--list",
            "-l",
            "--show-current",
        ]),
        false,
        false,
        None,
    ),
    home_git_sub("rev-parse", &["git", "rev-parse"], None, false, false, None),
    home_git_sub(
        "ls-files",
        &["git", "ls-files"],
        None,
        false,
        true,
        Some("§11 item 10"),
    ),
    // Derived-destination writers (§5, §11 item 10)
    SubcommandSpec {
        name: "clone",
        kind: SubcommandKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
            trigger: DerivedDestinationTrigger::Always,
        }),
        changes_default: Some("§11 item 10"),
    },
    SubcommandSpec {
        name: "checkout",
        kind: SubcommandKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
            trigger: DerivedDestinationTrigger::Always,
        }),
        changes_default: Some("§11 item 10"),
    },
];

const fn cargo_build_subcommand(name: &'static str) -> SubcommandSpec {
    SubcommandSpec {
        name,
        kind: SubcommandKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::None,
            program_pin: Some(ProgramPinSpec {
                pin: ProgramPin::CommandAndSubcommand,
                flags: &[],
            }),
            code_runner_no_pin: false,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 8"),
    }
}

const CARGO_SUBCOMMANDS: &[SubcommandSpec] = &[
    cargo_build_subcommand("test"),
    cargo_build_subcommand("build"),
    cargo_build_subcommand("run"),
    cargo_build_subcommand("check"),
    cargo_build_subcommand("bench"),
    cargo_build_subcommand("doc"),
    cargo_build_subcommand("clippy"),
];

const PIPX_SUBCOMMANDS: &[SubcommandSpec] = &[SubcommandSpec {
    name: "run",
    kind: SubcommandKind::CodeRunner(CodeRunnerRow {
        inline_code: InlineCodeSpec::None,
        program_pin: Some(ProgramPinSpec {
            pin: ProgramPin::FirstOperand,
            flags: &[],
        }),
        code_runner_no_pin: true,
        subcommands: &[],
    }),
    changes_default: Some("§11 item 4; §11 item 8"),
}];

// ---------------------------------------------------------------------------
// Conditional-runner trigger lists (data only; P3 applies them)
// ---------------------------------------------------------------------------

const FIND_TRIGGERS: &[RunnerTrigger] = &[
    RunnerTrigger::Flag("-exec"),
    RunnerTrigger::Flag("-execdir"),
    RunnerTrigger::Flag("-ok"),
    RunnerTrigger::Flag("-okdir"),
];

const GIT_TRIGGERS: &[RunnerTrigger] = &[
    RunnerTrigger::Flag("-c"),
    RunnerTrigger::Flag("--config-env"),
    RunnerTrigger::Flag("--exec-path"),
    RunnerTrigger::Subcommand("merge-index"),
    RunnerTrigger::Subcommand("filter-branch"),
    RunnerTrigger::SubcommandWithSubarg {
        subcommand: "bisect",
        subarg: "run",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "rebase",
        flag: "-x",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "rebase",
        flag: "--exec",
    },
    RunnerTrigger::SubcommandWithSubarg {
        subcommand: "submodule",
        subarg: "foreach",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "difftool",
        flag: "-x",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "difftool",
        flag: "--tool-cmd",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "mergetool",
        flag: "-x",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "mergetool",
        flag: "--tool-cmd",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "diff",
        flag: "--ext-diff",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "push",
        flag: "--receive-pack",
    },
    RunnerTrigger::SubcommandWithFlag {
        subcommand: "push",
        flag: "--exec",
    },
];

const SED_TRIGGERS: &[RunnerTrigger] = &[
    RunnerTrigger::ScriptCommands(&['e', 'w', 'r']),
    RunnerTrigger::ProgramFileFlag {
        flag: "-f",
        pin: ProgramPin::FlagValue,
    },
    RunnerTrigger::ProgramFileFlag {
        flag: "--file",
        pin: ProgramPin::FlagValue,
    },
];

// ---------------------------------------------------------------------------
// Normative tool table (§6, D-141)
// ---------------------------------------------------------------------------

pub(crate) const TOOLS: &[ToolSpec] = &[
    // --- 1. Home read-only tools (`HOME_READONLY_COMMANDS` minus `rg`/`grep`/`git *`) ---
    home_ro_tool("ls", &["ls"], &[]),
    home_ro_tool("pwd", &["pwd"], &[]),
    home_ro_tool("cat", &["cat"], &[]),
    home_ro_tool("head", &["head"], &[]),
    home_ro_tool("tail", &["tail"], &[]),
    home_ro_tool("wc", &["wc"], &[]),
    home_ro_tool(
        "file",
        &["file"],
        &[
            "-C",
            "--compile",
            "-m",
            "--magic-file",
            "-f",
            "--files-from",
        ],
    ),
    home_ro_tool("stat", &["stat"], &[]),
    home_ro_tool("du", &["du"], &[]),
    home_ro_tool("df", &["df"], &[]),
    home_ro_tool("which", &["which"], &[]),
    home_ro_tool("uname", &["uname"], &[]),
    home_ro_tool("date", &["date"], &["-s", "--set", "-f", "--file"]),
    home_ro_tool("whoami", &["whoami"], &[]),
    home_ro_tool("tree", &["tree"], &["-o", "--output", "-R"]),
    // --- 2. Search tools (`rg` and the `grep` family) ---
    ToolSpec {
        name: "rg",
        platforms: Platforms::Both,
        kind: ToolRowKind::Search(SearchRow {
            flags: RG_FLAGS,
            filter_dialect: FilterDialect::RgGlob,
            recursive: SearchRecursion::Always,
            links: LINKS_ROOT_ONLY,
            home_readonly: Some(HomeReadOnlySpec {
                prefix: &["rg"],
                forbidden: &[
                    "--pre",
                    "--pre-glob",
                    "-z",
                    "--search-zip",
                    "--hostname-bin",
                    "-f",
                    "--file",
                ],
                only: None,
                recursion: Recursion::Always,
                allow_followed_search: ALLOW_HOME_FOLLOWED_SEARCH,
            }),
        }),
        changes_default: Some("§11 item 2; §11 item 9; §11 item 15"),
    },
    ToolSpec {
        name: "grep",
        platforms: Platforms::Both,
        kind: ToolRowKind::Search(SearchRow {
            flags: GREP_FLAGS,
            filter_dialect: FilterDialect::GrepInclude,
            recursive: SearchRecursion::WithFlag,
            links: LINKS_ROOT_ONLY,
            home_readonly: Some(HomeReadOnlySpec {
                prefix: &["grep"],
                forbidden: &["-f", "--file"],
                only: None,
                recursion: Recursion::WithFlags(&[
                    "-r",
                    "-R",
                    "--recursive",
                    "--dereference-recursive",
                    "-d",
                    "--directories",
                ]),
                allow_followed_search: ALLOW_HOME_FOLLOWED_SEARCH,
            }),
        }),
        changes_default: Some("§11 item 2; §11 item 9; §11 item 15"),
    },
    grep_sibling("egrep", SearchRecursion::WithFlag),
    grep_sibling("fgrep", SearchRecursion::WithFlag),
    grep_sibling("zgrep", SearchRecursion::WithFlag),
    grep_sibling("ggrep", SearchRecursion::WithFlag),
    grep_sibling("rgrep", SearchRecursion::Always),
    // --- 3a. Wrappers (§4 exact closed forms) ---
    ToolSpec {
        name: "command",
        platforms: Platforms::Both,
        kind: ToolRowKind::Wrapper(WrapperRow {
            wrapper: WrapperKind::Command,
            flags: &[],
            allows_double_dash: true,
            positional_operands: &[],
        }),
        changes_default: Some("§11 item 10"),
    },
    ToolSpec {
        name: "exec",
        platforms: Platforms::Both,
        kind: ToolRowKind::Wrapper(WrapperRow {
            wrapper: WrapperKind::Exec,
            flags: &[],
            allows_double_dash: false,
            positional_operands: &[],
        }),
        changes_default: Some("§11 item 10"),
    },
    ToolSpec {
        name: "nice",
        platforms: Platforms::Both,
        kind: ToolRowKind::Wrapper(WrapperRow {
            wrapper: WrapperKind::Nice,
            flags: NICE_FLAGS,
            allows_double_dash: false,
            positional_operands: &[],
        }),
        changes_default: Some("§11 item 9; §11 item 10"),
    },
    ToolSpec {
        name: "timeout",
        platforms: Platforms::Both,
        kind: ToolRowKind::Wrapper(WrapperRow {
            wrapper: WrapperKind::Timeout,
            flags: TIMEOUT_FLAGS,
            allows_double_dash: false,
            positional_operands: &[ValueRole::Text],
        }),
        changes_default: Some("§11 item 9; §11 item 10"),
    },
    ToolSpec {
        name: "time",
        platforms: Platforms::Both,
        kind: ToolRowKind::Wrapper(WrapperRow {
            wrapper: WrapperKind::Time,
            flags: &[],
            allows_double_dash: false,
            positional_operands: &[],
        }),
        changes_default: Some("§11 item 10"),
    },
    ToolSpec {
        name: "env",
        platforms: Platforms::Both,
        kind: ToolRowKind::Wrapper(WrapperRow {
            wrapper: WrapperKind::Env,
            flags: &[],
            allows_double_dash: false,
            positional_operands: &[],
        }),
        changes_default: Some("§11 item 2; §11 item 10"),
    },
    // --- 3b. Nested shells (§4 exact closed forms + script-file Unread (program)) ---
    ToolSpec {
        name: "sh",
        platforms: Platforms::Both,
        kind: ToolRowKind::NestedShell(NestedShellRow {
            flags: MODELED_SHELL_FLAGS,
            script_pin: ProgramPin::FirstOperand,
            code_runner_no_pin: true,
        }),
        changes_default: Some("§11 item 2; §11 item 4; §11 item 8"),
    },
    ToolSpec {
        name: "bash",
        platforms: Platforms::Both,
        kind: ToolRowKind::NestedShell(NestedShellRow {
            flags: MODELED_SHELL_FLAGS,
            script_pin: ProgramPin::FirstOperand,
            code_runner_no_pin: true,
        }),
        changes_default: Some("§11 item 2; §11 item 4; §11 item 8"),
    },
    ToolSpec {
        name: "dash",
        platforms: Platforms::Both,
        kind: ToolRowKind::NestedShell(NestedShellRow {
            flags: MODELED_SHELL_FLAGS,
            script_pin: ProgramPin::FirstOperand,
            code_runner_no_pin: true,
        }),
        changes_default: Some("§11 item 2; §11 item 4; §11 item 8"),
    },
    // --- 4. Code runners (§4, §7: always Unread; inline code or pinned program) ---
    awk_code_runner("awk"),
    awk_code_runner("gawk"),
    awk_code_runner("mawk"),
    interpreter_code_runner("perl", &["-e", "-E"]),
    interpreter_code_runner("python", &["-c", "-m"]),
    interpreter_code_runner("python3", &["-c", "-m"]),
    interpreter_code_runner("node", &["-e", "--eval", "-p", "--print"]),
    interpreter_code_runner("ruby", &["-e"]),
    direct_code_runner("eval", Platforms::Both),
    direct_code_runner("xargs", Platforms::Both),
    program_only_code_runner("source"),
    program_only_code_runner("."),
    program_only_code_runner("npx"),
    ToolSpec {
        name: "cargo",
        platforms: Platforms::Both,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::None,
            program_pin: Some(ProgramPinSpec {
                pin: ProgramPin::CommandAndSubcommand,
                flags: &[],
            }),
            code_runner_no_pin: true,
            subcommands: CARGO_SUBCOMMANDS,
        }),
        changes_default: Some("§11 item 4; §11 item 8"),
    },
    ToolSpec {
        name: "pipx",
        platforms: Platforms::Both,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::None,
            program_pin: None,
            code_runner_no_pin: true,
            subcommands: PIPX_SUBCOMMANDS,
        }),
        changes_default: Some("§11 item 4"),
    },
    // `shell::COMMAND_RUNNERS` (all 29 entries)
    target_then_code_runner("ssh", Platforms::Both),
    target_then_code_runner("mosh", Platforms::Both),
    target_then_code_runner("autossh", Platforms::Both),
    direct_code_runner("nsenter", Platforms::Linux),
    direct_code_runner("unshare", Platforms::Linux),
    target_then_code_runner("docker", Platforms::Both),
    target_then_code_runner("podman", Platforms::Both),
    target_then_code_runner("nerdctl", Platforms::Both),
    target_then_code_runner("kubectl", Platforms::Both),
    target_then_code_runner("oc", Platforms::Both),
    target_then_code_runner("lxc", Platforms::Both),
    target_then_code_runner("incus", Platforms::Both),
    target_then_code_runner("machinectl", Platforms::Linux),
    direct_code_runner("systemd-run", Platforms::Linux),
    direct_code_runner("systemd-nspawn", Platforms::Linux),
    direct_code_runner("firejail", Platforms::Linux),
    direct_code_runner("bwrap", Platforms::Linux),
    direct_code_runner("flatpak-spawn", Platforms::Linux),
    target_then_code_runner("toolbox", Platforms::Both),
    target_then_code_runner("distrobox", Platforms::Both),
    target_then_code_runner("distrobox-enter", Platforms::Both),
    target_then_code_runner("multipass", Platforms::Both),
    target_then_code_runner("vagrant", Platforms::Both),
    target_then_code_runner("limactl", Platforms::Both),
    target_then_code_runner("colima", Platforms::Both),
    // Also in `deny::PRIV` (always HardDeny `privilege-escalation` on dev and rev 4)
    ToolSpec {
        name: "su",
        platforms: Platforms::Both,
        kind: ToolRowKind::CodeRunner(CodeRunnerRow {
            inline_code: InlineCodeSpec::OperandsFrom(0),
            program_pin: None,
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: None,
    },
    target_then_code_runner("runuser", Platforms::Linux),
    direct_code_runner("setpriv", Platforms::Linux),
    direct_code_runner("parallel", Platforms::Both),
    // --- 5. Conditional runners (`find`, `git`, `sed`) ---
    ToolSpec {
        name: "find",
        platforms: Platforms::Both,
        kind: ToolRowKind::ConditionalRunner(ConditionalRunnerRow {
            triggers: FIND_TRIGGERS,
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 4"),
    },
    ToolSpec {
        name: "git",
        platforms: Platforms::Both,
        kind: ToolRowKind::ConditionalRunner(ConditionalRunnerRow {
            triggers: GIT_TRIGGERS,
            code_runner_no_pin: true,
            subcommands: GIT_SUBCOMMANDS,
        }),
        changes_default: Some("§11 item 4"),
    },
    ToolSpec {
        name: "sed",
        platforms: Platforms::Both,
        kind: ToolRowKind::ConditionalRunner(ConditionalRunnerRow {
            triggers: SED_TRIGGERS,
            code_runner_no_pin: true,
            subcommands: &[],
        }),
        changes_default: Some("§11 item 4; §11 item 8"),
    },
    // --- 6. Derived-destination writers (§5, §11 item 10; plus `git clone`/`checkout`) ---
    ToolSpec {
        name: "cp",
        platforms: Platforms::Both,
        kind: ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
            trigger: DerivedDestinationTrigger::Flags(&[
                "-R",
                "-r",
                "-a",
                "--recursive",
                "--archive",
            ]),
        }),
        changes_default: Some("§11 item 10"),
    },
    ToolSpec {
        name: "mv",
        platforms: Platforms::Both,
        kind: ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
            trigger: DerivedDestinationTrigger::WhenSourceIsDir,
        }),
        changes_default: Some("§11 item 10"),
    },
    ToolSpec {
        name: "rsync",
        platforms: Platforms::Both,
        kind: ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
            trigger: DerivedDestinationTrigger::Always,
        }),
        changes_default: Some("§11 item 10"),
    },
    ToolSpec {
        name: "tar",
        platforms: Platforms::Both,
        kind: ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
            trigger: DerivedDestinationTrigger::Flags(&["-x", "--extract", "--get"]),
        }),
        changes_default: Some("§11 item 10"),
    },
    ToolSpec {
        name: "unzip",
        platforms: Platforms::Both,
        kind: ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
            trigger: DerivedDestinationTrigger::Always,
        }),
        changes_default: Some("§11 item 10"),
    },
];

// ---------------------------------------------------------------------------
// Explicit OUTSIDE_MODEL list: shells, wrappers, reserved words, pushd/popd
// ---------------------------------------------------------------------------

const fn outside_wrapper(name: &'static str, platforms: Platforms) -> OutsideModelEntry {
    OutsideModelEntry {
        name,
        platforms,
        code_runner_no_pin: true,
        reason: "Wrapper outside §4's closed list; makes the unit Unread",
        contract_section: "§4",
        changes_default: Some("§11 item 4; §11 item 10"),
    }
}

const fn outside_shell(name: &'static str) -> OutsideModelEntry {
    OutsideModelEntry {
        name,
        platforms: Platforms::Both,
        code_runner_no_pin: true,
        reason: "Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread",
        contract_section: "§4",
        changes_default: Some("§11 item 4"),
    }
}

const fn outside_reserved(name: &'static str) -> OutsideModelEntry {
    OutsideModelEntry {
        name,
        platforms: Platforms::Both,
        code_runner_no_pin: false,
        reason: "Shell reserved word or compound construct outside §3's simple-command model",
        contract_section: "§3",
        changes_default: None,
    }
}

/// A program that controls the service manager, which loads `atriumd`'s
/// configuration (D-238): Unread, and an Allow prefix rule naming it covers it.
const fn outside_manager_control(name: &'static str, platforms: Platforms) -> OutsideModelEntry {
    OutsideModelEntry {
        name,
        platforms,
        code_runner_no_pin: false,
        reason: MANAGER_CONTROL_REASON,
        contract_section: "§2",
        changes_default: None,
    }
}

const MANAGER_CONTROL_REASON: &str =
    "Controls the service manager, which loads atriumd's configuration (D-238)";

/// Whether `entry` is one of the service-manager controls (D-238).
pub(crate) fn is_manager_control(entry: &OutsideModelEntry) -> bool {
    entry.reason == MANAGER_CONTROL_REASON
}

/// Every name starting `dbus-` (D-238), matched by prefix in
/// [`lookup_outside_model`].
const DBUS_PREFIXED: OutsideModelEntry = outside_manager_control("dbus-*", Platforms::Both);

pub(crate) const OUTSIDE_MODEL: &[OutsideModelEntry] = &[
    // Service-manager controls (D-238)
    outside_manager_control("systemctl", Platforms::Linux),
    outside_manager_control("systemd-run", Platforms::Linux),
    outside_manager_control("busctl", Platforms::Linux),
    outside_manager_control("dbus-send", Platforms::Both),
    outside_manager_control("gdbus", Platforms::Both),
    outside_manager_control("qdbus", Platforms::Both),
    outside_manager_control("launchctl", Platforms::MacOs),
    // Shells in `shell::SHELLS` other than sh/bash/dash (§4)
    OutsideModelEntry {
        name: "zsh",
        platforms: Platforms::Both,
        code_runner_no_pin: true,
        reason: "zsh glob qualifiers and `=cmd` run code; outside §4's nested-shell model",
        contract_section: "§4",
        changes_default: Some("§11 item 4"),
    },
    outside_shell("ksh"),
    outside_shell("fish"),
    outside_shell("ash"),
    outside_shell("csh"),
    outside_shell("tcsh"),
    outside_shell("mksh"),
    outside_shell("yash"),
    outside_shell("rbash"),
    outside_shell("posh"),
    outside_shell("elvish"),
    outside_shell("xonsh"),
    // Wrappers in `shell.rs` outside §4's closed list of 6
    outside_wrapper("nohup", Platforms::Both),
    outside_wrapper("builtin", Platforms::Both),
    outside_wrapper("busybox", Platforms::Linux),
    outside_wrapper("toybox", Platforms::Linux),
    outside_wrapper("setsid", Platforms::Linux),
    outside_wrapper("unbuffer", Platforms::Both),
    outside_wrapper("caffeinate", Platforms::MacOs),
    outside_wrapper("sandbox-exec", Platforms::MacOs),
    outside_wrapper("chroot", Platforms::Both),
    outside_wrapper("ionice", Platforms::Linux),
    outside_wrapper("stdbuf", Platforms::Both),
    outside_wrapper("chrt", Platforms::Linux),
    outside_wrapper("taskset", Platforms::Linux),
    outside_wrapper("flock", Platforms::Linux),
    outside_wrapper("script", Platforms::Both),
    outside_wrapper("arch", Platforms::MacOs),
    // Reserved words in `shell::RESERVED` (§3)
    outside_reserved("if"),
    outside_reserved("then"),
    outside_reserved("else"),
    outside_reserved("elif"),
    outside_reserved("fi"),
    outside_reserved("for"),
    outside_reserved("while"),
    outside_reserved("until"),
    outside_reserved("do"),
    outside_reserved("done"),
    outside_reserved("case"),
    outside_reserved("esac"),
    outside_reserved("function"),
    outside_reserved("select"),
    outside_reserved("{"),
    outside_reserved("}"),
    outside_reserved("!"),
    outside_reserved("[["),
    outside_reserved("coproc"),
    // Directory-stack builtins outside §5's `cd` model (`words::READERS`)
    OutsideModelEntry {
        name: "pushd",
        platforms: Platforms::Both,
        code_runner_no_pin: false,
        reason: "Mutates shell directory stack; makes cwd unknown (§5)",
        contract_section: "§5",
        changes_default: None,
    },
    OutsideModelEntry {
        name: "popd",
        platforms: Platforms::Both,
        code_runner_no_pin: false,
        reason: "Mutates shell directory stack; makes cwd unknown (§5)",
        contract_section: "§5",
        changes_default: None,
    },
];

// ---------------------------------------------------------------------------
// Explicit UNKNOWN_BY_DESIGN list (D-141: tools `dev` lists that become §4
// unknown tools — every word a ReadWrite candidate path, possible writer,
// never Home-eligible)
// ---------------------------------------------------------------------------

const fn unknown_tool(
    name: &'static str,
    dev_list: &'static str,
    reason: &'static str,
) -> UnknownByDesignEntry {
    UnknownByDesignEntry {
        name,
        dev_list,
        reason,
    }
}

pub(crate) const UNKNOWN_BY_DESIGN: &[UnknownByDesignEntry] = &[
    // `words::WRITERS` not in `DerivedDestinationWriter` (18)
    unknown_tool(
        "rm",
        "words::WRITERS",
        "Not Home-eligible; recursive delete checked by hard-deny pass, otherwise unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "tee",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "touch",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "chmod",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "chown",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "chgrp",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "ln",
        "words::WRITERS",
        "Every word checked as ReadWrite candidate path (as on dev), so protected link targets remain hits (§4, §6)",
    ),
    unknown_tool(
        "truncate",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "install",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "mkdir",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "rmdir",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "unlink",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "shred",
        "words::WRITERS",
        "Writer with no derived destinations or code triggers; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "patch",
        "words::WRITERS",
        "Removed per D-141; unknown-tool treatment (possible writer, every word a ReadWrite candidate path)",
    ),
    unknown_tool(
        "ed",
        "words::WRITERS",
        "Removed per D-141; never Home-eligible, possible writer, every word a ReadWrite candidate path",
    ),
    unknown_tool(
        "ex",
        "words::WRITERS",
        "Removed per D-141; never Home-eligible, possible writer, every word a ReadWrite candidate path",
    ),
    unknown_tool(
        "wipefs",
        "words::WRITERS",
        "Checked by destructive-disk hard-deny pass; otherwise unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "blkdiscard",
        "words::WRITERS",
        "Checked by destructive-disk hard-deny pass; otherwise unknown-tool treatment (§4)",
    ),
    // `words::READERS` outside HomeReadOnly / Search / CodeRunner / ConditionalRunner / OUTSIDE_MODEL (44)
    unknown_tool(
        "less",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "more",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "ag",
        "words::READERS",
        "Outside rg/grep search family with no modeled filter dialect; unknown-tool treatment (D-141)",
    ),
    unknown_tool(
        "ack",
        "words::READERS",
        "Outside rg/grep search family with no modeled filter dialect; unknown-tool treatment (D-141)",
    ),
    unknown_tool(
        "diff",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "cmp",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "md5",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "md5sum",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "shasum",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "sha1sum",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "sha256sum",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "echo",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "printf",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "whereis",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "type",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "readlink",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "realpath",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "basename",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "dirname",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "test",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "[",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "sort",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "uniq",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "cut",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "tr",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "nl",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "od",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "xxd",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "hexdump",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "strings",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "bat",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "jq",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "column",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "fold",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "expand",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "true",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "false",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "id",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "cd",
        "words::READERS",
        "Handled directly by P2's §5 cwd tracker, not a D-141 tool-table row",
    ),
    unknown_tool(
        "open",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "spctl",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "mdls",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "mdfind",
        "words::READERS",
        "Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "codesign",
        "words::READERS",
        "Removed per D-141; not in HOME_READONLY_COMMANDS, unknown-tool treatment (§4)",
    ),
    // `deny::DOWNLOADERS` (3)
    unknown_tool(
        "curl",
        "deny::DOWNLOADERS",
        "Checked by pipe-to-shell hard-deny pass; otherwise unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "wget",
        "deny::DOWNLOADERS",
        "Checked by pipe-to-shell hard-deny pass; otherwise unknown-tool treatment (§4)",
    ),
    unknown_tool(
        "fetch",
        "deny::DOWNLOADERS",
        "Checked by pipe-to-shell hard-deny pass; otherwise unknown-tool treatment (§4)",
    ),
    // `deny::PRIV` other than `su` (which is also in `shell::COMMAND_RUNNERS`) (5)
    unknown_tool(
        "sudo",
        "deny::PRIV",
        "Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise",
    ),
    unknown_tool(
        "sudoedit",
        "deny::PRIV",
        "Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise",
    ),
    unknown_tool(
        "doas",
        "deny::PRIV",
        "Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise",
    ),
    unknown_tool(
        "pkexec",
        "deny::PRIV",
        "Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise",
    ),
    unknown_tool(
        "run0",
        "deny::PRIV",
        "Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise",
    ),
];

// ---------------------------------------------------------------------------
// Tree readers and base-folder options (M1-59; M1 gate round 2, Neon
// findings 1 and 3)
// ---------------------------------------------------------------------------

/// When a [`TreeReaderRow`] tool reads its path operands as whole trees
/// (§5 "Recursive reads").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeReadTrigger {
    /// Always (`tar`, `bsdtar`, `gtar`, `rsync`, and `diff`, which compares
    /// the files of directory operands without `-r` too: M1-59 round 2,
    /// finding 2).
    Always,
    /// When one of these options is present, as D-230's option reading
    /// finds it (`cp -r`, `zip -r`).
    Flags(&'static [&'static str]),
}

/// Whether a [`TreeReaderRow`] tool follows symbolic links below its roots
/// (§5 "Followed links"). A root given on the command line is always
/// resolved through its links (§5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeLinkFollow {
    /// Only when one of these options is present, as D-230's option
    /// reading finds it (`tar -h`, `cp -L`, `rsync -L`/`--copy-links`/`-k`).
    WithFlags(&'static [&'static str]),
    /// By default, unless D-230's reading proves one of these options is
    /// given as an option (not as another option's value, not after `--`)
    /// and finds no unlisted option (`zip -y`/`--symlinks`, `diff
    /// --no-dereference`; M1-59 round 2, finding 2: the match that read
    /// `diff -x --no-dereference` or `zip -n.py` as the option failed open).
    UnlessProven(&'static [&'static str]),
}

/// A tool that reads whole trees: archivers, copiers and `diff -r` (Neon
/// M1 gate round 2, finding 3). The unit's path operands are recursive
/// roots, so P2's S8 protected-root policy, followed-link walk and
/// hard-link walk run on them (§5); a root that is home, an ancestor of
/// home or `~/.config` is Unread for these readers (they read hidden files
/// in full, unlike a search). Every other property of the tool stays as its
/// row (or the unknown-tool treatment) gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeReaderRow {
    /// Folded tool name.
    pub(crate) name: &'static str,
    pub(crate) reads: TreeReadTrigger,
    pub(crate) follows: TreeLinkFollow,
}

/// `tar`'s link-following options (`-h`/`--dereference`; `-L` is bsdtar's
/// spelling, and `tar` is bsdtar on macOS).
const TAR_FOLLOW: &[&str] = &["-h", "-L", "--dereference"];

pub(crate) const TREE_READERS: &[TreeReaderRow] = &[
    TreeReaderRow {
        name: "tar",
        reads: TreeReadTrigger::Always,
        follows: TreeLinkFollow::WithFlags(TAR_FOLLOW),
    },
    TreeReaderRow {
        name: "bsdtar",
        reads: TreeReadTrigger::Always,
        follows: TreeLinkFollow::WithFlags(TAR_FOLLOW),
    },
    TreeReaderRow {
        name: "gtar",
        reads: TreeReadTrigger::Always,
        follows: TreeLinkFollow::WithFlags(TAR_FOLLOW),
    },
    TreeReaderRow {
        name: "zip",
        reads: TreeReadTrigger::Flags(&["-r", "--recurse-paths"]),
        follows: TreeLinkFollow::UnlessProven(&["-y", "--symlinks"]),
    },
    TreeReaderRow {
        name: "cp",
        reads: TreeReadTrigger::Flags(&["-r", "-R", "-a", "--recursive", "--archive"]),
        // macOS's `cp -r` follows every link below the root (round 4,
        // finding 4); GNU's and busybox's `-r` is `-R`
        follows: TreeLinkFollow::WithFlags(&["-L", "--dereference", "-r"]),
    },
    TreeReaderRow {
        name: "rsync",
        reads: TreeReadTrigger::Always,
        follows: TreeLinkFollow::WithFlags(&[
            "-L",
            "-k",
            "--copy-links",
            "--copy-dirlinks",
            "--copy-unsafe-links",
        ]),
    },
    TreeReaderRow {
        name: "diff",
        reads: TreeReadTrigger::Always,
        follows: TreeLinkFollow::UnlessProven(&["--no-dereference"]),
    },
];

/// `git`'s option that writes its output to a file (`--output=<file>` or
/// `--output <file>`): the file is a path written to (§5), resolved where
/// git runs; with a base-folder option the unit is already Unread.
pub(crate) const GIT_OUTPUT_FLAG: &str = "--output";

/// `git diff --no-index` compares two paths outside any repository, reading
/// directory operands as trees (Neon finding 1).
pub(crate) const GIT_NO_INDEX_FLAG: &str = "--no-index";

/// Looks up a [`TreeReaderRow`] by its folded tool name.
pub(crate) fn lookup_tree_reader(folded_name: &str) -> Option<&'static TreeReaderRow> {
    TREE_READERS.iter().find(|r| r.name == folded_name)
}

// ---------------------------------------------------------------------------
// D-230: the closed lists of modeled options (M1-59 round 2)
// ---------------------------------------------------------------------------

/// What the value of a modeled option is (D-230).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptValue {
    /// Not a path (a pattern, number, name, format, …).
    Text,
    /// A path the tool reads (`du -X`, `diff -X`, `patch -i`).
    Read,
    /// A path the tool writes (`sort -o`, `patch -o`, `tree -o`,
    /// `git diff --output`).
    Write,
    /// A path read or written depending on the mode (`tar -f`).
    ReadWrite,
    /// A destination folder written into (`cp -t`, `unzip -d`).
    Dest,
    /// A folder the tool moves to before resolving its operands (`tar -C`,
    /// `patch -d`, `git -C`, `--git-dir`, `--work-tree`): the unit is
    /// `Unread(UnsupportedBaseDirChange)` (§5, §6).
    BaseDir,
}

/// How a modeled option takes a value (D-230).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptArg {
    /// No value.
    Bool,
    /// A value: the rest of a short cluster, `--name=value`, or else the
    /// next word.
    Required(OptValue),
    /// An optional value, only attached (`-M50%`, `--stat=80`).
    Optional(OptValue),
    /// Modeled, but its effect is not followed (`zip -R` walks the cwd
    /// with patterns): the unit is `Unread(UnsupportedFlagEffect)`.
    Unread,
    /// Takes a value as `Required` does, but its effect is not followed
    /// (D-231: not inert, so not listed as trusted): the unit is
    /// `Unread(UnsupportedFlagEffect)`. Only its arity is used, so the words
    /// after it are read right (`git -c k=v push`), and a written value is
    /// still a write (`tree -o /dev/sda` is `disk-wipe`).
    UnreadValue(OptValue),
    /// An optional value that some versions take only attached or after
    /// `=`, and others take from the next word too (`git push
    /// --recurse-submodules`: `PARSE_OPT_OPTARG` in older git, a required
    /// value in git 2.56; M1 gate round 3, Neon finding 7). Read as
    /// `Optional`, the unit `Unread(UnsupportedFlagEffect)`, and the word
    /// after a bare one is read both ways (`UnitOptions::doubt_next`).
    UnreadOptional(OptValue),
}

/// When a tool with a closed option list writes files whose names come from
/// data, not from its argv (D-233, contract §5): the unit is then
/// `Unread(DerivedDestinations)`, while its explicit operands' checks still
/// run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DerivedByOptions {
    /// Never (its files are named on the line).
    Never,
    /// Always (`patch`: the files a patch names; M1 gate round 3, Neon
    /// finding 1).
    Always,
    /// Unless one of these options is given (`wget` names its file after
    /// the URL unless `-O`/`--output-document` names it, or `--spider`
    /// writes none).
    UnlessAny(&'static [&'static str]),
}

/// One modeled option: its short letter, its long name (without `--`), or
/// both (D-230).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModeledOpt {
    pub(crate) short: Option<char>,
    pub(crate) long: Option<&'static str>,
    pub(crate) arg: OptArg,
}

impl ModeledOpt {
    /// Whether this option is `flag` (`-x` or `--name`).
    pub(crate) fn is(&self, flag: &str) -> bool {
        if let Some(l) = flag.strip_prefix("--") {
            self.long == Some(l)
        } else if let Some(s) = flag.strip_prefix('-') {
            let mut cs = s.chars();
            matches!((cs.next(), cs.next()), (Some(c), None) if self.short == Some(c))
        } else {
            false
        }
    }
}

/// A tool's closed list of modeled options (D-230): any option not on it,
/// or a long-name abbreviation that is not unique among its listed long
/// options, makes the unit Unread.
///
/// D-231 (M1-59 round 3): a listed option is **portable** (the same arity
/// and meaning in every implementation Atrium can meet: GNU, BSD/macOS,
/// busybox, Info-ZIP; an implementation that rejects it runs nothing) and
/// **inert** (it runs no code, follows no link, reads no file list, and
/// names a path only as its `OptValue` says). Anything else is left out
/// (Unread: a non-rememberable Ask), or listed `Unread`/`UnreadValue` when
/// its arity is needed to read the words after it. The lists of the tools
/// with more than one implementation take long names whole
/// (`long_prefixes: false`): which option an abbreviation names depends on
/// the implementation's own list (`bsdtar --mod` is
/// `--modification-time`, GNU's is `--mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModeledOptions {
    /// The folded tool names the list is for (empty for `git`'s lists,
    /// which `GIT_GLOBAL_OPTIONS` and `GIT_SUB_ROWS` name).
    pub(crate) names: &'static [&'static str],
    pub(crate) opts: &'static [ModeledOpt],
    /// More options of the same list, read after `opts` (a list shared by
    /// several: `git log` and `git show` take `git diff`'s options too).
    pub(crate) more: &'static [ModeledOpt],
    /// Short options may be clustered (`-czf`); otherwise a short option is
    /// one letter, with an attached value only when it takes one.
    pub(crate) clusters: bool,
    /// Long names may be abbreviated to a unique prefix (GNU
    /// `getopt_long`, git's parse-options); `git`'s global options may not.
    pub(crate) long_prefixes: bool,
    /// With `long_prefixes`, only `more`'s names may be abbreviated: `git
    /// log` matches its revision options whole and hands any other word to
    /// the diff options' parse-options, which take prefixes (`git log
    /// --ext` is `--ext-diff`, never `--extended-regexp`: M1 gate round 3,
    /// Neon finding 5).
    pub(crate) prefixes_in_more_only: bool,
    /// `argv[1]` may be an old-style key bundle without `-` (`tar cfC a.tar
    /// dir x`): its letters are short options, and the value letters take
    /// the following words in order.
    pub(crate) key_bundle: bool,
    /// A short option that takes a value takes the next word even inside a
    /// cluster, and the letters after it are more options (`tree`'s own
    /// parser: `tree -Lo 1 out` is `-L 1 -o out`); never an attached value.
    /// A cluster with a value letter before its last is Unread (M1-59 round
    /// 4, finding 1).
    pub(crate) values_follow: bool,
    /// Options whose presence makes the tool write its operands or an
    /// archive (`tar -c`/`-r`/`-u`/`-A`), for `dev`'s known writers.
    pub(crate) creates: &'static [&'static str],
    /// When the tool writes files named by data (D-233).
    pub(crate) derived: DerivedByOptions,
}

impl ModeledOptions {
    /// Every listed option: `opts`, then `more`.
    pub(crate) fn all(&self) -> impl Iterator<Item = &'static ModeledOpt> + use<> {
        let (a, b): (&'static [ModeledOpt], &'static [ModeledOpt]) = (self.opts, self.more);
        a.iter().chain(b.iter())
    }

    /// How many options are listed.
    pub(crate) fn len(&self) -> usize {
        self.opts.len() + self.more.len()
    }
}

/// The defaults of a tool's list: clusters, whole long names (D-231), no
/// key bundle, values attached or in the next word, nothing derived.
const TOOL: ModeledOptions = ModeledOptions {
    names: &[],
    opts: &[],
    more: &[],
    clusters: true,
    long_prefixes: false,
    prefixes_in_more_only: false,
    key_bundle: false,
    values_follow: false,
    creates: &[],
    derived: DerivedByOptions::Never,
};

/// The defaults of a `git` subcommand's list (git's parse-options: clusters
/// and unique abbreviations).
const GIT_SUB: ModeledOptions = ModeledOptions {
    long_prefixes: true,
    ..TOOL
};

const fn sb(c: char) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: None,
        arg: OptArg::Bool,
    }
}
const fn lb(l: &'static str) -> ModeledOpt {
    ModeledOpt {
        short: None,
        long: Some(l),
        arg: OptArg::Bool,
    }
}
const fn bb(c: char, l: &'static str) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: Some(l),
        arg: OptArg::Bool,
    }
}
const fn sv(c: char, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: None,
        arg: OptArg::Required(v),
    }
}
const fn lv(l: &'static str, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: None,
        long: Some(l),
        arg: OptArg::Required(v),
    }
}
const fn bv(c: char, l: &'static str, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: Some(l),
        arg: OptArg::Required(v),
    }
}
const fn so(c: char, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: None,
        arg: OptArg::Optional(v),
    }
}
const fn lo(l: &'static str, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: None,
        long: Some(l),
        arg: OptArg::Optional(v),
    }
}
const fn bu(c: char, l: &'static str) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: Some(l),
        arg: OptArg::Unread,
    }
}
const fn lu(l: &'static str) -> ModeledOpt {
    ModeledOpt {
        short: None,
        long: Some(l),
        arg: OptArg::Unread,
    }
}
const fn sx(c: char, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: None,
        arg: OptArg::UnreadValue(v),
    }
}
const fn lx(l: &'static str, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: None,
        long: Some(l),
        arg: OptArg::UnreadValue(v),
    }
}
const fn lou(l: &'static str, v: OptValue) -> ModeledOpt {
    ModeledOpt {
        short: None,
        long: Some(l),
        arg: OptArg::UnreadOptional(v),
    }
}
const fn su(c: char) -> ModeledOpt {
    ModeledOpt {
        short: Some(c),
        long: None,
        arg: OptArg::Unread,
    }
}
/// The ten digits as options without a value (`head -5`, `git log -3`,
/// `zip -9`).
const DIGITS: [ModeledOpt; 10] = [
    sb('0'),
    sb('1'),
    sb('2'),
    sb('3'),
    sb('4'),
    sb('5'),
    sb('6'),
    sb('7'),
    sb('8'),
    sb('9'),
];

use OptValue::{BaseDir, Dest, Read as RdP, ReadWrite as RwP, Text as Tx, Write as WrP};

/// `tar`, `bsdtar`, `gtar` (D-231: GNU tar, libarchive's `bsdtar`, which
/// is macOS's `/usr/bin/tar`, and busybox). Only the letters the three
/// read alike, and long names they share or that only GNU has (the others
/// reject them). Left out, among others: `-W` (bsdtar: any long option),
/// `-H` (GNU: a format; bsdtar: follow links), `-h`/`-L`/`--dereference`
/// (follow links), `-n`, `-l`, `-o`, `-q`, `-I`, `-s` (their meanings
/// differ), `-T`/`--files-from`, `--use-compress-program`, `-F`,
/// `--checkpoint-action`, `--to-command`, `-g`, `-N`/`--newer`/`--mtime`
/// (may name a file), `-A`, `-d`, `-i`, `-V`, `-P` (keeps `/` and `..` in
/// the names extracted), `-U` (bsdtar: also unlinks links in the way), `-w`,
/// `-B`, `-Z`, `-a` and the rest (round 4, finding 3, and the audit).
/// Extraction (`-x`) is `tar`'s row, which `bsdtar` and `gtar` share
/// (`v4::tools`): `Unread(DerivedDestinations)`.
const TAR_OPTS: &[ModeledOpt] = &[
    bb('c', "create"),
    bb('r', "append"),
    bb('t', "list"),
    bb('u', "update"),
    bb('x', "extract"),
    lb("delete"),
    bb('z', "gzip"),
    bb('j', "bzip2"),
    bb('J', "xz"),
    bb('v', "verbose"),
    bb('k', "keep-old-files"),
    lb("keep-newer-files"),
    sb('m'),
    bb('p', "preserve-permissions"),
    lb("same-owner"),
    lb("no-same-owner"),
    lb("numeric-owner"),
    bb('O', "to-stdout"),
    lb("no-recursion"),
    lb("one-file-system"),
    lb("exclude-vcs"),
    lb("help"),
    lb("version"),
    bv('f', "file", RwP),
    bv('C', "directory", BaseDir),
    sv('b', Tx),
    bv('X', "exclude-from", RdP),
    lv("exclude", Tx),
    lv("format", Tx),
    lv("strip-components", Tx),
];

/// `zip` (Info-ZIP, also macOS's). Info-ZIP has options of two letters
/// (`-lf <log>`, `-tt <date>`, `-db`, `-sf`, `-nw`, `-DF`, `-FS`, …) that
/// win over a cluster of single letters, so only letters that start none
/// of them are listed, and no two listed letters spell one (D-231). Left
/// out, among others: `-l`, `-t`, `-d`, `-s`, `-n`, `-j` (`-jj`), `-D`,
/// `-F`, `-T` (runs a test command), `-x`/`-i` (`-x@<file>` reads a list),
/// `-@`, `-m`, `-u`, `-f`, `-g`, `-e`, `-v`, `-R` (walks the cwd by
/// patterns).
const ZIP_OPTS: &[ModeledOpt] = &[
    bb('r', "recurse-paths"),
    bb('q', "quiet"),
    lb("junk-paths"),
    bb('y', "symlinks"),
    bb('X', "no-extra"),
    sb('0'),
    sb('1'),
    sb('2'),
    sb('3'),
    sb('4'),
    sb('5'),
    sb('6'),
    sb('7'),
    sb('8'),
    sb('9'),
];

/// `unzip` (Info-ZIP and busybox; always `Unread(DerivedDestinations)`
/// too). Left out, among others: `-x` (takes every word after it), `-Z`
/// (zipinfo's options from then on), `-P`, and the letters busybox lacks.
const UNZIP_OPTS: &[ModeledOpt] = &[
    sb('l'),
    sb('t'),
    sb('v'),
    sb('q'),
    sb('o'),
    sb('n'),
    sb('j'),
    sb('p'),
    sv('d', Dest),
];

/// `diff` (GNU, the BSDs' and busybox, which share these letters). Left
/// out: `-l`/`--paginate` (runs `pr`), `--from-file`, `--to-file`, `-Z`,
/// `--color`, `--palette`, the `--*-format` options, and every other
/// option.
const DIFF_OPTS: &[ModeledOpt] = &[
    bb('a', "text"),
    bb('b', "ignore-space-change"),
    bb('B', "ignore-blank-lines"),
    sb('c'),
    bb('d', "minimal"),
    bb('e', "ed"),
    bb('E', "ignore-tab-expansion"),
    bb('i', "ignore-case"),
    bb('n', "rcs"),
    bb('N', "new-file"),
    bb('p', "show-c-function"),
    bb('q', "brief"),
    bb('r', "recursive"),
    bb('s', "report-identical-files"),
    bb('t', "expand-tabs"),
    bb('T', "initial-tab"),
    sb('u'),
    bb('w', "ignore-all-space"),
    bb('y', "side-by-side"),
    lb("normal"),
    lb("left-column"),
    lb("suppress-common-lines"),
    lb("suppress-blank-empty"),
    lb("no-dereference"),
    lb("unidirectional-new-file"),
    lb("ignore-file-name-case"),
    lb("no-ignore-file-name-case"),
    lb("strip-trailing-cr"),
    lb("speed-large-files"),
    lb("help"),
    lb("version"),
    lo("context", Tx),
    lo("unified", Tx),
    sv('C', Tx),
    sv('U', Tx),
    bv('D', "ifdef", Tx),
    bv('F', "show-function-line", Tx),
    bv('I', "ignore-matching-lines", Tx),
    bv('L', "label", Tx),
    bv('S', "starting-file", Tx),
    bv('W', "width", Tx),
    bv('x', "exclude", Tx),
    bv('X', "exclude-from", RdP),
    lv("tabsize", Tx),
    lv("horizon-lines", Tx),
];

/// `du` (GNU, BSD, busybox). Left out: `-H`, `-L`, `-D`, `--dereference*`
/// (follow links), `--files0-from`, BSD's `-I`, `-S`, `-B`, `--time`,
/// `--time-style`, and every other option.
const DU_OPTS: &[ModeledOpt] = &[
    bb('a', "all"),
    lb("apparent-size"),
    bb('b', "bytes"),
    bb('c', "total"),
    bb('h', "human-readable"),
    lb("si"),
    lb("inodes"),
    sb('k'),
    sb('m'),
    bb('l', "count-links"),
    bb('P', "no-dereference"),
    bb('0', "null"),
    bb('s', "summarize"),
    bb('x', "one-file-system"),
    sb('g'),
    lb("help"),
    lb("version"),
    bv('d', "max-depth", Tx),
    bv('t', "threshold", Tx),
    lv("exclude", Tx),
    bv('X', "exclude-from", RdP),
];

/// `wc`. Not listed: `--files0-from`, and every other option. `--total`
/// takes a value (round 4, finding 5).
const WC_OPTS: &[ModeledOpt] = &[
    bb('c', "bytes"),
    bb('m', "chars"),
    bb('l', "lines"),
    bb('L', "max-line-length"),
    bb('w', "words"),
    lb("help"),
    lb("version"),
    lv("total", Tx),
];

/// `cp` (GNU, BSD/macOS, busybox). Left out: `-H`, `-L`,
/// `--dereference`, `--keep-directory-symlink` (follow links),
/// `--copy-contents` (reads devices and FIFOs), `-c` (GNU: a context;
/// macOS: clone), `--parents` (writes `DEST/SRC`), `-b`, `--backup`,
/// `-S`/`--suffix` (rename the file replaced to a name the line does not
/// hold: round 4, finding 2), `-Z`, `--context`, `-s`/`--symbolic-link`
/// (makes links whose relative targets read against the link's folder: M1
/// gate round 3, Neon finding 2), and every other option.
/// `-r` follows links below the root on macOS: `TREE_READERS`. Into a
/// folder, `cp` writes `<dest>/<basename(src)>`: P2 resolves that name
/// (`v4::paths::command`, finding 2).
const CP_OPTS: &[ModeledOpt] = &[
    bb('a', "archive"),
    lb("attributes-only"),
    sb('d'),
    bb('f', "force"),
    bb('i', "interactive"),
    bb('l', "link"),
    bb('n', "no-clobber"),
    bb('P', "no-dereference"),
    sb('p'),
    bb('R', "recursive"),
    sb('r'),
    lb("remove-destination"),
    lb("strip-trailing-slashes"),
    bb('T', "no-target-directory"),
    sb('u'),
    bb('v', "verbose"),
    bb('x', "one-file-system"),
    lb("debug"),
    lb("help"),
    lb("version"),
    lo("preserve", Tx),
    lo("reflink", Tx),
    lo("update", Tx),
    lv("no-preserve", Tx),
    lv("sparse", Tx),
    bv('t', "target-directory", Dest),
];

/// `mv` (GNU, BSD/macOS, busybox). Left out: `-b`, `--backup`,
/// `-S`/`--suffix` (round 4, finding 2), `--exchange`, `-Z`, `--context`,
/// and every other option.
const MV_OPTS: &[ModeledOpt] = &[
    bb('f', "force"),
    bb('i', "interactive"),
    bb('n', "no-clobber"),
    lb("no-copy"),
    lb("strip-trailing-slashes"),
    bb('T', "no-target-directory"),
    sb('u'),
    bb('v', "verbose"),
    lb("debug"),
    lb("help"),
    lb("version"),
    lo("update", Tx),
    bv('t', "target-directory", Dest),
];

/// `ln` (GNU, BSD/macOS, busybox). Left out: `-L`/`--logical` (follows
/// links), `-F` (GNU: link folders; BSD: remove a folder in the way), `-d`,
/// `-b`, `--backup`, `-S`/`--suffix` (round 4, finding 2), and every other
/// option. `-r`/`--relative` rewrites the target relative to the link's
/// folder: listed `Unread` (M1 gate round 3, Neon finding 2). A relative
/// target of `-s` is read against the link's folder by P2 and `dev`.
const LN_OPTS: &[ModeledOpt] = &[
    bb('f', "force"),
    bb('i', "interactive"),
    bb('n', "no-dereference"),
    bb('P', "physical"),
    bu('r', "relative"),
    bb('s', "symbolic"),
    bb('T', "no-target-directory"),
    bb('v', "verbose"),
    sb('h'),
    lb("help"),
    lb("version"),
    bv('t', "target-directory", Dest),
];

/// `install` (GNU, BSD/macOS, busybox). Left out: `-s`/`--strip` and
/// `--strip-program` (run a program), `-S` (BSD: safe copy; GNU: a
/// suffix), `-D` (BSD: a destdir), `-T` (BSD: tags), `-f` (BSD: flags),
/// `-M`, `-B`, `-b`, `--backup`, `--suffix` (round 4, finding 2), `-Z`,
/// `--context`, `--preserve-context`, and every other option.
const INSTALL_OPTS: &[ModeledOpt] = &[
    bb('C', "compare"),
    sb('c'),
    bb('d', "directory"),
    bb('p', "preserve-timestamps"),
    lb("no-target-directory"),
    bb('v', "verbose"),
    lb("debug"),
    lb("help"),
    lb("version"),
    bv('g', "group", Tx),
    bv('m', "mode", Tx),
    bv('o', "owner", Tx),
    bv('t', "target-directory", Dest),
];

/// `sort` (GNU and BSD). Not listed: `--files0-from`,
/// `--compress-program` (runs a program), and every other option.
const SORT_OPTS: &[ModeledOpt] = &[
    bb('b', "ignore-leading-blanks"),
    bb('d', "dictionary-order"),
    bb('f', "ignore-case"),
    bb('g', "general-numeric-sort"),
    bb('h', "human-numeric-sort"),
    bb('i', "ignore-nonprinting"),
    bb('M', "month-sort"),
    bb('n', "numeric-sort"),
    bb('R', "random-sort"),
    bb('r', "reverse"),
    bb('V', "version-sort"),
    sb('c'),
    sb('C'),
    bb('m', "merge"),
    bb('s', "stable"),
    bb('u', "unique"),
    bb('z', "zero-terminated"),
    lb("debug"),
    lb("help"),
    lb("version"),
    lo("check", Tx),
    bv('k', "key", Tx),
    bv('t', "field-separator", Tx),
    bv('o', "output", WrP),
    bv('S', "buffer-size", Tx),
    bv('T', "temporary-directory", WrP),
    lv("sort", Tx),
    lv("batch-size", Tx),
    lv("parallel", Tx),
    lv("random-source", RdP),
];

/// `patch` (GNU, BSD/macOS, busybox). `-d`/`--directory` moves the folder:
/// Unread. Left out: `-e`/`--ed` (runs `ed`), `-g`/`--get` (runs a
/// version-control checkout), `--follow-symlinks` (writes through links),
/// `-b`/`--backup`, `--backup-if-mismatch`, `-B`/`--prefix`,
/// `-Y`/`--basename-prefix`, `-z`/`--suffix`, `-V`/`--version-control`
/// (back up to a name the line does not hold: round 4, finding 2),
/// `--merge`, `--binary`, `--quoting-style`, `--reject-format`,
/// `--read-only`, and every other option.
const PATCH_OPTS: &[ModeledOpt] = &[
    lb("no-backup-if-mismatch"),
    bb('c', "context"),
    lb("dry-run"),
    bb('E', "remove-empty-files"),
    bb('f', "force"),
    bb('l', "ignore-whitespace"),
    bb('n', "normal"),
    bb('N', "forward"),
    bb('R', "reverse"),
    bb('s', "quiet"),
    lb("silent"),
    bb('t', "batch"),
    bb('T', "set-time"),
    bb('Z', "set-utc"),
    bb('u', "unified"),
    lb("verbose"),
    lb("posix"),
    lb("help"),
    bb('v', "version"),
    bv('d', "directory", BaseDir),
    bv('D', "ifdef", Tx),
    bv('F', "fuzz", Tx),
    bv('i', "input", RdP),
    bv('o', "output", WrP),
    bv('p', "strip", Tx),
    bv('r', "reject-file", WrP),
];

/// `rsync` (and macOS's `openrsync`, which rejects what it lacks; always
/// `Unread(DerivedDestinations)` too). Left out: `-L`, `-k`, `-K`,
/// `--copy-links`, `--copy-unsafe-links`, `--copy-dirlinks`,
/// `--keep-dirlinks` (follow links), `-e`/`--rsh`, `--rsync-path`,
/// `--files-from`, `-f`/`--filter`, `--remove-source-files`, `-R`/
/// `--relative` (writes `DEST/SRC`), `-b`/`--backup`, `--suffix`,
/// `--backup-dir`, `--inplace`, `--append`, `-T`/`--temp-dir`,
/// `--partial-dir`, `--link-dest`, `--compare-dest`, `--copy-dest` (a
/// relative one is relative to the destination), `-E`, `-A`, `-X`, the
/// `--delete-*` variants (round 4 audit), and every other option.
const RSYNC_OPTS: &[ModeledOpt] = &[
    bb('v', "verbose"),
    bb('q', "quiet"),
    bb('c', "checksum"),
    bb('a', "archive"),
    bb('r', "recursive"),
    bb('u', "update"),
    bb('l', "links"),
    lb("safe-links"),
    bb('H', "hard-links"),
    bb('p', "perms"),
    bb('o', "owner"),
    bb('g', "group"),
    sb('D'),
    lb("devices"),
    lb("specials"),
    bb('t', "times"),
    bb('O', "omit-dir-times"),
    bb('n', "dry-run"),
    bb('W', "whole-file"),
    bb('x', "one-file-system"),
    lb("existing"),
    lb("ignore-existing"),
    lb("delete"),
    bb('m', "prune-empty-dirs"),
    lb("numeric-ids"),
    bb('I', "ignore-times"),
    lb("size-only"),
    bb('z', "compress"),
    lb("stats"),
    bb('h', "human-readable"),
    lb("progress"),
    lb("partial"),
    sb('P'),
    bb('i', "itemize-changes"),
    bb('S', "sparse"),
    lb("mkpath"),
    lb("no-perms"),
    lb("no-owner"),
    lb("no-group"),
    lb("no-times"),
    lb("no-links"),
    lb("help"),
    bb('V', "version"),
    lv("exclude", Tx),
    lv("include", Tx),
    lv("exclude-from", RdP),
    lv("include-from", RdP),
    lv("chmod", Tx),
    lv("max-size", Tx),
    lv("min-size", Tx),
    lv("bwlimit", Tx),
    lv("timeout", Tx),
    lv("compress-level", Tx),
    lv("info", Tx),
    lv("debug", Tx),
    lv("out-format", Tx),
    lv("log-file", WrP),
];

/// `tree` (Steve Baker's, on Linux and Homebrew; the only one). Left out
/// (D-231): `-l` (follows links), `-R` and `-H` (write a page in each
/// folder), `--fromfile` (reads a list), and every other option.
/// `-o`/`--output` writes its file: listed `UnreadValue`, so the unit is
/// Unread and the file is still a write (`tree -o /dev/sda` is
/// `disk-wipe`). tree's parser gives a value letter the next word even in a
/// cluster (`values_follow`: round 4, finding 1).
const TREE_OPTS: &[ModeledOpt] = &[
    sx('o', WrP),
    lx("output", WrP),
    sb('a'),
    sb('d'),
    sb('f'),
    sb('i'),
    sb('x'),
    sb('p'),
    sb('s'),
    sb('h'),
    sb('u'),
    sb('g'),
    sb('D'),
    sb('F'),
    sb('q'),
    sb('N'),
    sb('Q'),
    sb('C'),
    sb('n'),
    sb('A'),
    sb('S'),
    sb('J'),
    sb('v'),
    sb('t'),
    sb('r'),
    sb('c'),
    sb('U'),
    lb("help"),
    lb("version"),
    lb("noreport"),
    lb("inodes"),
    lb("device"),
    lb("dirsfirst"),
    lb("prune"),
    lb("matchdirs"),
    lb("ignore-case"),
    lb("du"),
    lb("si"),
    sv('L', Tx),
    sv('P', Tx),
    sv('I', Tx),
    sv('T', Tx),
    lv("charset", Tx),
    lv("filelimit", Tx),
    lv("timefmt", Tx),
    lv("sort", Tx),
];

// D-233 (M1 gate round 3): the closed lists of the other `TOOLS` rows and
// of `curl`/`wget`. The rule is D-231's: portable (GNU coreutils, BSD/macOS,
// busybox; an implementation that rejects an option runs nothing) and inert
// (runs no code, follows no link, reads no file list, names a path only as
// its `OptValue` says). Long names are taken whole (`long_prefixes:
// false`): BSD and busybox take none, GNU's abbreviations depend on its own
// list.

/// `ls`. Left out: `-L`, `-H`, `--dereference*` (follow links), and the
/// letters whose meaning or arity differ between GNU and BSD: `-B`, `-D`,
/// `-G`, `-I`, `-N`, `-O`, `-P`, `-T`, `-U`, `-W`, `-X`, `-Z`, `-e`, `-g`,
/// `-o`, `-v`, `-w`; `--context`, `--dired`, and every other option.
const LS_OPTS: &[ModeledOpt] = &[
    bb('a', "all"),
    bb('A', "almost-all"),
    bb('b', "escape"),
    sb('C'),
    sb('c'),
    bb('d', "directory"),
    sb('f'),
    sb('F'),
    bb('h', "human-readable"),
    bb('i', "inode"),
    bb('k', "kibibytes"),
    sb('l'),
    sb('m'),
    bb('n', "numeric-uid-gid"),
    bb('p', "file-type"),
    bb('q', "hide-control-chars"),
    bb('R', "recursive"),
    bb('r', "reverse"),
    bb('S', "size"),
    sb('s'),
    sb('t'),
    sb('u'),
    sb('x'),
    sb('1'),
    lb("author"),
    lb("full-time"),
    lb("group-directories-first"),
    lb("ignore-backups"),
    lb("literal"),
    lb("show-control-chars"),
    lb("si"),
    lb("zero"),
    lb("help"),
    lb("version"),
    lo("classify", Tx),
    lo("color", Tx),
    lo("hyperlink", Tx),
    lv("block-size", Tx),
    lv("format", Tx),
    lv("hide", Tx),
    lv("ignore", Tx),
    lv("indicator-style", Tx),
    lv("quoting-style", Tx),
    lv("sort", Tx),
    lv("tabsize", Tx),
    lv("time", Tx),
    lv("time-style", Tx),
    lv("width", Tx),
];

/// `pwd` (the shells' and coreutils'): `-L`, `-P`.
const PWD_OPTS: &[ModeledOpt] = &[sb('L'), sb('P'), lb("help"), lb("version")];

/// `cat`. Left out: BSD's `-l` (locks the output), and every other option.
const CAT_OPTS: &[ModeledOpt] = &[
    bb('A', "show-all"),
    bb('b', "number-nonblank"),
    sb('e'),
    bb('E', "show-ends"),
    bb('n', "number"),
    bb('s', "squeeze-blank"),
    sb('t'),
    bb('T', "show-tabs"),
    sb('u'),
    bb('v', "show-nonprinting"),
    lb("help"),
    lb("version"),
];

/// `head`. `-5` is `-n 5`.
const HEAD_OPTS: &[ModeledOpt] = &[
    bv('n', "lines", Tx),
    bv('c', "bytes", Tx),
    bb('q', "quiet"),
    lb("silent"),
    bb('v', "verbose"),
    bb('z', "zero-terminated"),
    lb("help"),
    lb("version"),
];

/// `tail`. Left out: `-F`, `--follow`, `--retry`, `--pid`, `-s` (BSD has
/// none of `-s`'s arity), `-r`, and every other option.
const TAIL_OPTS: &[ModeledOpt] = &[
    bv('n', "lines", Tx),
    bv('c', "bytes", Tx),
    sb('f'),
    bb('q', "quiet"),
    lb("silent"),
    bb('v', "verbose"),
    bb('z', "zero-terminated"),
    lb("help"),
    lb("version"),
];

/// `file`. Left out: `-C`/`--compile` (writes a magic file),
/// `-m`/`--magic-file` and `-f`/`--files-from` (read a file or a list),
/// `-L`/`--dereference` (follows links), `-z`/`-Z` (decompress, maybe with
/// a program), `-s` (reads devices), `-i` (GNU: MIME; macOS: skip
/// regular files), and every other option.
const FILE_OPTS: &[ModeledOpt] = &[
    bb('b', "brief"),
    bb('h', "no-dereference"),
    bb('k', "keep-going"),
    lb("mime"),
    lb("mime-type"),
    lb("mime-encoding"),
    lb("help"),
    lb("version"),
];

/// `stat`. Left out: `-L`/`--dereference` (follows links), `-f` (GNU: the
/// file system; BSD: a format), `-t` (GNU: terse; BSD: a time format), `-x`,
/// `-n`, `-r`, `-s`, and every other option.
const STAT_OPTS: &[ModeledOpt] = &[
    sv('c', Tx),
    lv("format", Tx),
    lv("printf", Tx),
    lb("terse"),
    lb("file-system"),
    lb("help"),
    lb("version"),
];

/// `df`. Left out: `-T` (GNU: print types; BSD: a type list), `-x`, `-m`,
/// `-g`, `-b`, `-n`, and every other option.
const DF_OPTS: &[ModeledOpt] = &[
    bb('a', "all"),
    bb('h', "human-readable"),
    sb('H'),
    lb("si"),
    bb('i', "inodes"),
    sb('k'),
    bb('l', "local"),
    bb('P', "portability"),
    lb("print-type"),
    lb("total"),
    lb("sync"),
    lb("no-sync"),
    lb("help"),
    lb("version"),
    bv('t', "type", Tx),
    lv("exclude-type", Tx),
    lv("block-size", Tx),
    lo("output", Tx),
];

/// `which`. Left out: `-s` and every GNU `which` option (`--read-alias`,
/// `--read-functions` read their input as shell code).
const WHICH_OPTS: &[ModeledOpt] = &[sb('a')];

/// `uname`.
const UNAME_OPTS: &[ModeledOpt] = &[
    bb('a', "all"),
    bb('s', "kernel-name"),
    bb('n', "nodename"),
    bb('r', "kernel-release"),
    bb('v', "kernel-version"),
    bb('m', "machine"),
    bb('p', "processor"),
    bb('i', "hardware-platform"),
    bb('o', "operating-system"),
    lb("help"),
    lb("version"),
];

/// `date`. Left out: `-s`/`--set` (sets the clock), `-f`/`--file` (reads
/// a file of dates; BSD: an input format), `-r`/`--reference` (GNU: a file;
/// BSD: seconds), `-d` (GNU: a date; BSD: sets the kernel's DST), `-v`,
/// `-n`, and every other option. `--date` is GNU's only.
const DATE_OPTS: &[ModeledOpt] = &[
    bb('u', "utc"),
    lb("universal"),
    bb('R', "rfc-email"),
    sb('j'),
    so('I', Tx),
    lo("iso-8601", Tx),
    lv("rfc-3339", Tx),
    lv("date", Tx),
    lb("debug"),
    lb("help"),
    lb("version"),
];

/// `whoami`.
const WHOAMI_OPTS: &[ModeledOpt] = &[lb("help"), lb("version")];

/// `curl` (one implementation; long names whole, as curl takes them).
/// `-o`, `--output`, `-D`, `-c`, `--trace`, `--trace-ascii` and `--stderr`
/// write their file: `dev`'s known writers check a device among them (M1
/// gate round 3, Neon finding 6). `-O`/`--remote-name` names the file after
/// the URL: listed `Unread`. Left out: `-K`/`--config` (reads options from
/// a file), `-n`/`--netrc*` (read `~/.netrc`), `-d`/`--data`,
/// `--data-binary`, `--data-urlencode`, `--json`, `-F`/`--form`,
/// `-H`/`--header`, `-w`/`--write-out`, `-b`/`--cookie` (an `@file` or a
/// plain name reads a file), `-T`/`--upload-file`, `-J`,
/// `--remote-name-all`, `--output-dir`, `--create-dirs`, `-E`/`--cert`,
/// `--key`, `--cacert`, `--capath`, `--url` (`@file` reads a URL list and
/// names each file after its URL, curl 8.13; M1-62 round 2, finding 3), and
/// every other option. A `file:` URL operand (or a globbed scheme) is
/// Unread (`trees.rs::curl_local_url`).
const CURL_OPTS: &[ModeledOpt] = &[
    bb('s', "silent"),
    bb('S', "show-error"),
    bb('L', "location"),
    bb('f', "fail"),
    lb("fail-with-body"),
    lb("fail-early"),
    bb('I', "head"),
    bb('i', "include"),
    bb('k', "insecure"),
    bb('v', "verbose"),
    bb('#', "progress-bar"),
    lb("no-progress-meter"),
    lb("compressed"),
    bb('g', "globoff"),
    bb('G', "get"),
    bb('N', "no-buffer"),
    bb('4', "ipv4"),
    bb('6', "ipv6"),
    lb("http1.1"),
    lb("http2"),
    bb('R', "remote-time"),
    lb("path-as-is"),
    lb("retry-connrefused"),
    lb("retry-all-errors"),
    lb("ssl-reqd"),
    lb("help"),
    bb('V', "version"),
    bu('O', "remote-name"),
    bv('X', "request", Tx),
    bv('A', "user-agent", Tx),
    bv('e', "referer", Tx),
    bv('m', "max-time", Tx),
    lv("connect-timeout", Tx),
    lv("retry", Tx),
    lv("retry-delay", Tx),
    lv("retry-max-time", Tx),
    bv('r', "range", Tx),
    lv("limit-rate", Tx),
    bv('x', "proxy", Tx),
    bv('u', "user", Tx),
    lv("data-raw", Tx),
    lv("form-string", Tx),
    bv('o', "output", WrP),
    bv('D', "dump-header", WrP),
    bv('c', "cookie-jar", WrP),
    lv("trace", WrP),
    lv("trace-ascii", WrP),
    lv("stderr", WrP),
];

/// `wget` (GNU's and busybox's; long names whole). Without
/// `-O`/`--output-document` (or `--spider`) it names its file after the URL:
/// `Unread(DerivedDestinations)`. `-O` writes its file, `-o`/`-a` the log:
/// `dev`'s known writers check a device among them (M1 gate round 3, Neon
/// finding 6). `-n` takes its letter (`-nv`, `-nc`, `-nd`, `-nH`, `-np`).
/// Left out: `-e`/`--execute` (runs a wgetrc command), `--config`, `-i`
/// (reads a URL list), `-r`, `-m`, `-p`, `-k`, `-x`, `-N`, `-P`, `-b`
/// (background, writes `wget-log`), `-B`, `-F`, `-E`, `-l`, `-A`, `-R`,
/// `-D`, `--content-disposition`, `--trust-server-names`, `--post-file`,
/// `--body-file`, and every other option.
const WGET_OPTS: &[ModeledOpt] = &[
    bb('q', "quiet"),
    bb('v', "verbose"),
    lb("no-verbose"),
    sv('n', Tx),
    bb('c', "continue"),
    lb("spider"),
    bb('S', "server-response"),
    lb("no-check-certificate"),
    lb("https-only"),
    bb('4', "inet4-only"),
    bb('6', "inet6-only"),
    lb("show-progress"),
    lb("no-config"),
    bb('h', "help"),
    bb('V', "version"),
    bv('O', "output-document", WrP),
    bv('o', "output-file", WrP),
    bv('a', "append-output", WrP),
    bv('t', "tries", Tx),
    bv('T', "timeout", Tx),
    bv('U', "user-agent", Tx),
    bv('w', "wait", Tx),
    lv("header", Tx),
    lv("post-data", Tx),
    lv("body-data", Tx),
    lv("method", Tx),
    lv("limit-rate", Tx),
    lv("max-redirect", Tx),
    lv("progress", Tx),
    lv("user", Tx),
    lv("password", Tx),
];

/// D-230's tools and their closed option lists (D-233: every `TOOLS` row
/// with options of its own, `curl` and `wget`).
pub(crate) const MODELED_OPTIONS: &[ModeledOptions] = &[
    ModeledOptions {
        names: &["tar", "bsdtar", "gtar"],
        opts: TAR_OPTS,
        key_bundle: true,
        // `--delete` rewrites the archive in place (round 3, finding 7)
        creates: &["-c", "-r", "-u", "--delete"],
        ..TOOL
    },
    ModeledOptions {
        names: &["zip"],
        opts: ZIP_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["unzip"],
        opts: UNZIP_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["diff"],
        opts: DIFF_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["du"],
        opts: DU_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["wc"],
        opts: WC_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["cp"],
        opts: CP_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["mv"],
        opts: MV_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["ln"],
        opts: LN_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["install"],
        opts: INSTALL_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["sort"],
        opts: SORT_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["patch"],
        opts: PATCH_OPTS,
        // the files a patch names (M1 gate round 3, Neon finding 1)
        derived: DerivedByOptions::Always,
        ..TOOL
    },
    ModeledOptions {
        names: &["rsync"],
        opts: RSYNC_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["tree"],
        opts: TREE_OPTS,
        values_follow: true,
        ..TOOL
    },
    ModeledOptions {
        names: &["ls"],
        opts: LS_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["pwd"],
        opts: PWD_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["cat"],
        opts: CAT_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["head"],
        opts: HEAD_OPTS,
        more: &DIGITS,
        ..TOOL
    },
    ModeledOptions {
        names: &["tail"],
        opts: TAIL_OPTS,
        more: &DIGITS,
        ..TOOL
    },
    ModeledOptions {
        names: &["file"],
        opts: FILE_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["stat"],
        opts: STAT_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["df"],
        opts: DF_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["which"],
        opts: WHICH_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["uname"],
        opts: UNAME_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["date"],
        opts: DATE_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["whoami"],
        opts: WHOAMI_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["curl"],
        opts: CURL_OPTS,
        ..TOOL
    },
    ModeledOptions {
        names: &["wget"],
        opts: WGET_OPTS,
        derived: DerivedByOptions::UnlessAny(&["-O", "--output-document", "--spider"]),
        ..TOOL
    },
];

/// `git`'s global options (before the subcommand). git takes them whole: no
/// clusters, no abbreviations. `-c`, `--config-env` and `--exec-path` are
/// also code-runner triggers (`GIT_TRIGGERS`). Left out (round 4 audit):
/// `-p`/`--paginate` (runs the pager), `-h`/`--help` (runs `git help`, which
/// may run a man viewer), `--bare` (reads the cwd as a repository).
pub(crate) const GIT_GLOBAL_OPTIONS: ModeledOptions = ModeledOptions {
    names: &[],
    opts: &[
        bb('P', "no-pager"),
        bb('v', "version"),
        lb("no-replace-objects"),
        lb("no-lazy-fetch"),
        lb("literal-pathspecs"),
        lb("glob-pathspecs"),
        lb("noglob-pathspecs"),
        lb("icase-pathspecs"),
        lb("no-optional-locks"),
        lb("no-advice"),
        lb("html-path"),
        lb("man-path"),
        lb("info-path"),
        // D-231: these set what git runs, so they are not inert: the unit
        // is Unread, and only their arity is used (`git -c k=v push`)
        lu("exec-path"),
        sx('c', Tx),
        lx("config-env", Tx),
        sv('C', BaseDir),
        lv("git-dir", BaseDir),
        lv("work-tree", BaseDir),
        lv("super-prefix", BaseDir),
        lv("namespace", Tx),
        // round 5: git.c reads `--list-cmds=<group>` only (`skip_prefix`),
        // never the next word; `--exec-path[=path]` likewise (above). The
        // others with a value take `=` or the next word.
        lo("list-cmds", Tx),
        // round 4 audit: picks the attributes that select drivers; listed
        // for its arity only (Unread), so `force_push` still finds the
        // subcommand after it
        lx("attr-source", Tx),
    ],
    clusters: false,
    ..TOOL
};

/// `git diff`'s options. Left out: `--ext-diff` (a code-runner trigger
/// too), `--textconv` and `--submodule` (run drivers, read other
/// repositories), and every other option. `-U` takes its number attached
/// only (round 3, finding 4).
pub(crate) const GIT_DIFF_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_DIFF_OPTS,
    ..GIT_SUB
};

const GIT_DIFF_OPTS: &[ModeledOpt] = &[
    bb('p', "patch"),
    sb('u'),
    bb('s', "no-patch"),
    lb("raw"),
    lb("patch-with-raw"),
    lb("patch-with-stat"),
    lb("minimal"),
    lb("patience"),
    lb("histogram"),
    lb("numstat"),
    lb("shortstat"),
    lb("summary"),
    lb("compact-summary"),
    lb("cumulative"),
    lb("name-only"),
    lb("name-status"),
    sb('z'),
    lb("full-index"),
    lb("binary"),
    bb('a', "text"),
    lb("ignore-cr-at-eol"),
    lb("ignore-space-at-eol"),
    bb('b', "ignore-space-change"),
    bb('w', "ignore-all-space"),
    lb("ignore-blank-lines"),
    bb('W', "function-context"),
    lb("exit-code"),
    lb("quiet"),
    lb("no-ext-diff"),
    lb("no-textconv"),
    lb("check"),
    lb("no-renames"),
    lb("rename-empty"),
    lb("no-rename-empty"),
    bb('D', "irreversible-delete"),
    lb("find-copies-harder"),
    lb("pickaxe-all"),
    lb("pickaxe-regex"),
    lb("no-prefix"),
    lb("default-prefix"),
    lb("ita-invisible-in-index"),
    lb("ita-visible-in-index"),
    lb("cached"),
    lb("staged"),
    lb("merge-base"),
    lb("no-index"),
    lb("indent-heuristic"),
    lb("no-indent-heuristic"),
    lb("no-color"),
    lb("no-color-moved"),
    lb("no-stat"),
    lb("combined-all-paths"),
    bb('R', "reverse"),
    bb('1', "base"),
    bb('2', "ours"),
    bb('3', "theirs"),
    sb('0'),
    lo("stat", Tx),
    lo("unified", Tx),
    lo("word-diff", Tx),
    lo("color", Tx),
    lo("color-words", Tx),
    lo("color-moved", Tx),
    lo("relative", Tx),
    lo("abbrev", Tx),
    lo("ignore-submodules", Tx),
    lo("dirstat", Tx),
    ModeledOpt {
        short: Some('M'),
        long: Some("find-renames"),
        arg: OptArg::Optional(Tx),
    },
    ModeledOpt {
        short: Some('C'),
        long: Some("find-copies"),
        arg: OptArg::Optional(Tx),
    },
    ModeledOpt {
        short: Some('B'),
        long: Some("break-rewrites"),
        arg: OptArg::Optional(Tx),
    },
    so('X', Tx),
    so('U', Tx),
    sv('G', Tx),
    sv('S', Tx),
    sv('O', RdP),
    sv('l', Tx),
    bv('I', "ignore-matching-lines", Tx),
    lv("diff-algorithm", Tx),
    lv("word-diff-regex", Tx),
    lv("color-moved-ws", Tx),
    lv("src-prefix", Tx),
    lv("dst-prefix", Tx),
    lv("line-prefix", Tx),
    lv("diff-filter", Tx),
    lv("output", WrP),
    lv("output-indicator-new", Tx),
    lv("output-indicator-old", Tx),
    lv("output-indicator-context", Tx),
    lv("inter-hunk-context", Tx),
    lv("stat-width", Tx),
    lv("stat-name-width", Tx),
    lv("stat-count", Tx),
    lv("stat-graph-width", Tx),
    lv("anchored", Tx),
    lv("rotate-to", Tx),
    lv("skip-to", Tx),
];

/// `git push`'s options. Left out: `--receive-pack`, `--exec`, `--signed`
/// (runs the signing program), and every other option.
/// `--recurse-submodules` pushes the submodules too: listed for its arity
/// only (Unread; round 4 audit), so `force_push` reads the words after it.
/// Its value is `PARSE_OPT_OPTARG` (`=` only) in older git and the next
/// word in git 2.56: read both ways (M1 gate round 3, Neon finding 7).
pub(crate) const GIT_PUSH_OPTIONS: ModeledOptions = ModeledOptions {
    opts: &[
        lb("all"),
        lb("branches"),
        lb("mirror"),
        lb("tags"),
        lb("follow-tags"),
        lb("no-follow-tags"),
        lb("atomic"),
        lb("no-atomic"),
        bb('n', "dry-run"),
        lb("porcelain"),
        bb('d', "delete"),
        lb("prune"),
        bb('f', "force"),
        lb("no-force-with-lease"),
        lb("force-if-includes"),
        lb("no-force-if-includes"),
        bb('u', "set-upstream"),
        lb("thin"),
        lb("no-thin"),
        bb('q', "quiet"),
        bb('v', "verbose"),
        lb("progress"),
        lb("no-progress"),
        lb("no-recurse-submodules"),
        lb("verify"),
        lb("no-verify"),
        lb("no-signed"),
        bb('4', "ipv4"),
        bb('6', "ipv6"),
        lo("force-with-lease", Tx),
        lv("repo", Tx),
        lou("recurse-submodules", Tx),
        bv('o', "push-option", Tx),
    ],
    ..GIT_SUB
};

// D-233 (M1 gate round 3): every `git` subcommand has a row in
// `GIT_SUB_ROWS`, or is `Unread(OutsideToolModel)`. A row's list is closed
// as D-231's are. Hooks, the pager, the editor and the filters and drivers
// that git's config names run from the config, not from the line, as
// `push`'s pre-push hook does: they are outside the line's model, as on
// `dev` @ `e4df8b6`. Each `=`-only (`lo`) value below was checked against
// git 2.56.1 (`git <sub> --opt word` reads `word` as an operand).

/// `git status`. Left out: `--pathspec-from-file` (reads a list), and
/// every other option.
const GIT_STATUS_OPTS: &[ModeledOpt] = &[
    bb('s', "short"),
    bb('b', "branch"),
    lb("show-stash"),
    lb("long"),
    bb('v', "verbose"),
    sb('z'),
    lb("ahead-behind"),
    lb("no-ahead-behind"),
    lb("renames"),
    lb("no-renames"),
    lb("no-column"),
    lo("porcelain", Tx),
    so('u', Tx),
    lo("untracked-files", Tx),
    lo("ignored", Tx),
    lo("ignore-submodules", Tx),
    lo("column", Tx),
    lo("find-renames", Tx),
];

/// `git log` and `git show`: the revision options, then `git diff`'s
/// (`more`). Left out: `--ext-diff`, `--textconv` (run the drivers the
/// config names: M1 gate round 3, Neon finding 5), `--show-signature` (runs
/// the verifying program), `--alternate-refs` (runs
/// `core.alternateRefsCommand`; M1-62 round 2, finding 5), `--stdin`,
/// `--bisect`, `--diff-merges`, `--exclude-hidden`, `--encoding`, `--glob`,
/// `--exclude`, and every other option. `-<n>` is `-n <n>`. A
/// `--pretty`/`--format` value that runs `gpg.program` (`%G…`, or a name
/// that may be a configured alias) is Unread
/// (`trees.rs::git_format_runs_command`).
const GIT_LOG_OPTS: &[ModeledOpt] = &[
    lb("oneline"),
    lb("all"),
    lb("reflog"),
    lb("first-parent"),
    lb("merges"),
    lb("no-merges"),
    lb("do-walk"),
    lb("topo-order"),
    lb("date-order"),
    lb("author-date-order"),
    lb("reverse"),
    lb("graph"),
    lb("no-decorate"),
    lb("clear-decorations"),
    lb("source"),
    lb("abbrev-commit"),
    lb("no-abbrev-commit"),
    lb("full-history"),
    lb("simplify-merges"),
    lb("simplify-by-decoration"),
    lb("dense"),
    lb("sparse"),
    lb("boundary"),
    lb("left-right"),
    lb("left-only"),
    lb("right-only"),
    lb("cherry"),
    lb("cherry-mark"),
    lb("cherry-pick"),
    lb("parents"),
    lb("children"),
    lb("relative-date"),
    lb("log-size"),
    lb("follow"),
    bb('i', "regexp-ignore-case"),
    bb('E', "extended-regexp"),
    bb('F', "fixed-strings"),
    bb('P', "perl-regexp"),
    lb("basic-regexp"),
    lb("invert-grep"),
    lb("all-match"),
    lb("remove-empty"),
    lb("no-min-parents"),
    lb("no-max-parents"),
    lb("use-mailmap"),
    lb("no-use-mailmap"),
    lb("mailmap"),
    lb("no-mailmap"),
    lb("no-expand-tabs"),
    lb("no-notes"),
    lb("standard-notes"),
    lb("no-standard-notes"),
    lb("full-diff"),
    lb("no-diff-merges"),
    lb("remerge-diff"),
    sb('m'),
    sb('c'),
    lb("cc"),
    lb("dd"),
    sb('t'),
    sb('r'),
    lb("root"),
    lb("not"),
    lb("ignore-missing"),
    lb("in-commit-order"),
    lb("show-pulls"),
    lb("single-worktree"),
    bb('g', "walk-reflogs"),
    sb('4'),
    sb('5'),
    sb('6'),
    sb('7'),
    sb('8'),
    sb('9'),
    lo("pretty", Tx),
    lo("format", Tx),
    lo("branches", Tx),
    lo("tags", Tx),
    lo("remotes", Tx),
    lo("no-walk", Tx),
    lo("decorate", Tx),
    lo("ancestry-path", Tx),
    lo("expand-tabs", Tx),
    lo("notes", Tx),
    lo("show-notes", Tx),
    lo("show-linear-break", Tx),
    lo("min-parents", Tx),
    lo("max-parents", Tx),
    sv('n', Tx),
    // a line range or function of a file in the history (`1,20:f`,
    // `:main:f`): read from the repository, never opened in the work tree
    sv('L', Tx),
    lv("max-count", Tx),
    lv("skip", Tx),
    lv("since", Tx),
    lv("after", Tx),
    lv("until", Tx),
    lv("before", Tx),
    lv("max-age", Tx),
    lv("min-age", Tx),
    lv("author", Tx),
    lv("committer", Tx),
    lv("grep", Tx),
    lv("date", Tx),
    lv("decorate-refs", Tx),
    lv("decorate-refs-exclude", Tx),
];

/// `git branch`. Left out: `--edit-description` (runs the editor),
/// `--recurse-submodules`, and every other option. A `--format`/`--sort`
/// value naming the `signature` atom (runs `gpg.program`) is Unread
/// (`trees.rs::git_format_runs_command`; M1-62 round 2).
const GIT_BRANCH_OPTS: &[ModeledOpt] = &[
    bb('a', "all"),
    bb('r', "remotes"),
    bb('v', "verbose"),
    bb('l', "list"),
    lb("show-current"),
    bb('q', "quiet"),
    bb('i', "ignore-case"),
    lb("omit-empty"),
    lb("no-color"),
    lb("no-column"),
    lb("no-abbrev"),
    sb('d'),
    sb('D'),
    lb("delete"),
    sb('m'),
    sb('M'),
    lb("move"),
    sb('c'),
    sb('C'),
    lb("copy"),
    bb('f', "force"),
    lb("no-track"),
    lb("unset-upstream"),
    lb("create-reflog"),
    lo("color", Tx),
    lo("column", Tx),
    lo("abbrev", Tx),
    so('t', Tx),
    lo("track", Tx),
    lv("contains", Tx),
    lv("no-contains", Tx),
    lv("merged", Tx),
    lv("no-merged", Tx),
    lv("points-at", Tx),
    lv("sort", Tx),
    lv("format", Tx),
    bv('u', "set-upstream-to", Tx),
];

/// `git rev-parse` (its own parser: whole names, no clusters). Left out:
/// `--parseopt`, `--sq-quote` (read the rest as data), `--resolve-git-dir`,
/// `--prefix` (reads the paths after it from another folder; M1-62 round
/// 2), and every other option.
const GIT_REV_PARSE_OPTS: &[ModeledOpt] = &[
    lb("show-toplevel"),
    lb("show-prefix"),
    lb("show-cdup"),
    lb("git-dir"),
    lb("git-common-dir"),
    lb("absolute-git-dir"),
    lb("is-inside-work-tree"),
    lb("is-inside-git-dir"),
    lb("is-bare-repository"),
    lb("is-shallow-repository"),
    lb("show-superproject-working-tree"),
    lb("shared-index-path"),
    lb("local-env-vars"),
    lb("verify"),
    bb('q', "quiet"),
    lb("symbolic"),
    lb("symbolic-full-name"),
    lb("all"),
    lb("sq"),
    lb("not"),
    lb("revs-only"),
    lb("no-revs"),
    lb("flags"),
    lb("no-flags"),
    lo("short", Tx),
    lo("abbrev-ref", Tx),
    lo("branches", Tx),
    lo("tags", Tx),
    lo("remotes", Tx),
    lo("path-format", Tx),
    lo("since", Tx),
    lo("after", Tx),
    lo("until", Tx),
    lo("before", Tx),
    lo("disambiguate", Tx),
    lo("show-object-format", Tx),
    lv("default", Tx),
    lv("git-path", Tx),
];

/// `git ls-files`. Left out: `--recurse-submodules`; `-X`/`--exclude-from`
/// (read at the top of the work tree, not the cwd) and
/// `--exclude-per-directory` (a file read in every folder visited; M1-62
/// round 2, finding 4); and every other option.
const GIT_LS_FILES_OPTS: &[ModeledOpt] = &[
    bb('c', "cached"),
    bb('d', "deleted"),
    bb('m', "modified"),
    bb('o', "others"),
    bb('i', "ignored"),
    bb('s', "stage"),
    bb('u', "unmerged"),
    bb('k', "killed"),
    sb('z'),
    sb('t'),
    sb('v'),
    sb('f'),
    lb("directory"),
    lb("no-empty-directory"),
    lb("eol"),
    lb("deduplicate"),
    lb("exclude-standard"),
    lb("error-unmatch"),
    lb("full-name"),
    lb("debug"),
    lb("sparse"),
    lb("resolve-undo"),
    lo("abbrev", Tx),
    bv('x', "exclude", Tx),
    lv("with-tree", Tx),
    lv("format", Tx),
];

/// `git cat-file` (CR-12 reads its object names). Left out: `--textconv`,
/// `--filters` (run drivers), `--follow-symlinks`, and every other option.
const GIT_CAT_FILE_OPTS: &[ModeledOpt] = &[
    sb('t'),
    sb('s'),
    sb('e'),
    sb('p'),
    sb('Z'),
    lb("batch-all-objects"),
    lb("buffer"),
    lb("unordered"),
    lb("allow-unknown-type"),
    lb("use-mailmap"),
    lb("no-use-mailmap"),
    lb("mailmap"),
    lb("no-mailmap"),
    lo("batch", Tx),
    lo("batch-check", Tx),
    lo("batch-command", Tx),
];

/// `git add`. Left out: `-i`/`--interactive`, `-p`/`--patch`, `-e`/`--edit`
/// (run the editor or a prompt loop), `--pathspec-from-file` (reads a
/// list), `--renormalize` (runs the configured clean filters on every
/// tracked file; M1-62 round 2), and every other option.
const GIT_ADD_OPTS: &[ModeledOpt] = &[
    bb('n', "dry-run"),
    bb('v', "verbose"),
    bb('f', "force"),
    bb('u', "update"),
    bb('A', "all"),
    lb("no-all"),
    lb("ignore-removal"),
    lb("no-ignore-removal"),
    bb('N', "intent-to-add"),
    lb("refresh"),
    lb("ignore-errors"),
    lb("ignore-missing"),
    lb("sparse"),
    lv("chmod", Tx),
];

/// `git commit`. `-F` reads its message file. Left out: `-e`/`--edit`,
/// `-c`/`--reedit-message`, `-t`/`--template`, `--fixup` (`amend:` and
/// `reword:`), `--squash` (run the editor; M1-62 round 2),
/// `-p`/`--patch`, `--interactive`, `-S`/`--gpg-sign` (runs the signing
/// program), `--pathspec-from-file`, `--trailer` (runs
/// `trailer.<key>.cmd` from the config; M1-62 round 2), and every other
/// option.
const GIT_COMMIT_OPTS: &[ModeledOpt] = &[
    bb('a', "all"),
    lb("reset-author"),
    lb("short"),
    lb("branch"),
    lb("porcelain"),
    lb("long"),
    bb('z', "null"),
    bb('s', "signoff"),
    lb("no-signoff"),
    bb('n', "no-verify"),
    lb("verify"),
    lb("allow-empty"),
    lb("allow-empty-message"),
    lb("no-edit"),
    lb("amend"),
    lb("no-post-rewrite"),
    bb('i', "include"),
    bb('o', "only"),
    bb('v', "verbose"),
    bb('q', "quiet"),
    lb("dry-run"),
    lb("status"),
    lb("no-status"),
    lb("no-gpg-sign"),
    so('u', Tx),
    lo("untracked-files", Tx),
    bv('m', "message", Tx),
    bv('F', "file", RdP),
    bv('C', "reuse-message", Tx),
    lv("cleanup", Tx),
    lv("author", Tx),
    lv("date", Tx),
];

/// `git fetch`. Left out: `--upload-pack` (runs a program),
/// `--recurse-submodules`, `--recurse-submodules-default`,
/// `-u`/`--update-head-ok`, `--auto-maintenance`/`--auto-gc` (run
/// maintenance), and every other option.
const GIT_FETCH_OPTS: &[ModeledOpt] = &[
    lb("all"),
    bb('a', "append"),
    lb("atomic"),
    lb("unshallow"),
    lb("update-shallow"),
    bb('f', "force"),
    bb('k', "keep"),
    lb("multiple"),
    lb("prefetch"),
    bb('p', "prune"),
    bb('P', "prune-tags"),
    bb('n', "no-tags"),
    bb('t', "tags"),
    lb("refetch"),
    lb("no-recurse-submodules"),
    lb("set-upstream"),
    bb('q', "quiet"),
    bb('v', "verbose"),
    lb("progress"),
    lb("no-progress"),
    bb('4', "ipv4"),
    bb('6', "ipv6"),
    lb("dry-run"),
    lb("porcelain"),
    lb("write-fetch-head"),
    lb("no-write-fetch-head"),
    lb("negotiate-only"),
    lb("show-forced-updates"),
    lb("no-show-forced-updates"),
    lv("depth", Tx),
    lv("deepen", Tx),
    lv("shallow-since", Tx),
    lv("shallow-exclude", Tx),
    lv("refmap", Tx),
    bv('j', "jobs", Tx),
    lv("negotiation-tip", Tx),
    lv("filter", Tx),
    bv('o', "server-option", Tx),
];

/// `git grep`: reads its path operands, or the cwd, as trees (M1 gate
/// round 3, Neon finding 3; `v4::tools::trees`). Left out:
/// `-O`/`--open-files-in-pager` (runs a pager program), `--textconv` (runs
/// drivers), `--recurse-submodules`, `-f`/`--file` (reads patterns from a
/// file), and every other option. `-<n>` is `-C <n>`.
const GIT_GREP_OPTS: &[ModeledOpt] = &[
    lb("cached"),
    lb("no-index"),
    lb("untracked"),
    lb("no-exclude-standard"),
    lb("exclude-standard"),
    bb('a', "text"),
    lb("no-textconv"),
    bb('i', "ignore-case"),
    sb('I'),
    bb('w', "word-regexp"),
    bb('v', "invert-match"),
    sb('h'),
    sb('H'),
    lb("full-name"),
    bb('E', "extended-regexp"),
    bb('G', "basic-regexp"),
    bb('F', "fixed-strings"),
    bb('P', "perl-regexp"),
    bb('n', "line-number"),
    lb("column"),
    bb('l', "files-with-matches"),
    lb("name-only"),
    bb('L', "files-without-match"),
    bb('z', "null"),
    bb('o', "only-matching"),
    bb('c', "count"),
    lb("no-color"),
    lb("break"),
    lb("heading"),
    bb('p', "show-function"),
    bb('W', "function-context"),
    bb('q', "quiet"),
    lb("all-match"),
    lb("and"),
    lb("or"),
    lb("not"),
    bb('r', "recursive"),
    lb("no-recursive"),
    lo("color", Tx),
    sv('e', Tx),
    lv("max-depth", Tx),
    bv('m', "max-count", Tx),
    lv("threads", Tx),
    bv('A', "after-context", Tx),
    bv('B', "before-context", Tx),
    bv('C', "context", Tx),
];

/// `git archive`. `-o`/`--output` writes its file (M1 gate round 3, Neon
/// finding 6), `--add-file` reads one (at the cwd). Left out: `--remote`
/// and `--exec` (run a program, read another repository), `--format` (a
/// name other than `tar` may select `tar.<name>.command`, a shell command
/// from the config; M1-62 round 2, finding 5: an `-o` name's extension
/// selects it too, `trees.rs::archive_configured_output`), and every other
/// option.
const GIT_ARCHIVE_OPTS: &[ModeledOpt] = &[
    bb('l', "list"),
    bb('v', "verbose"),
    lb("worktree-attributes"),
    lv("prefix", Tx),
    bv('o', "output", WrP),
    lv("add-file", RdP),
    lv("add-virtual-file", Tx),
    lv("mtime", Tx),
];

const GIT_STATUS_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_STATUS_OPTS,
    ..GIT_SUB
};
const GIT_LOG_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_LOG_OPTS,
    more: GIT_DIFF_OPTS,
    prefixes_in_more_only: true,
    ..GIT_SUB
};
const GIT_BRANCH_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_BRANCH_OPTS,
    ..GIT_SUB
};
const GIT_REV_PARSE_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_REV_PARSE_OPTS,
    clusters: false,
    long_prefixes: false,
    ..GIT_SUB
};
const GIT_LS_FILES_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_LS_FILES_OPTS,
    ..GIT_SUB
};
const GIT_CAT_FILE_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_CAT_FILE_OPTS,
    ..GIT_SUB
};
const GIT_ADD_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_ADD_OPTS,
    ..GIT_SUB
};
const GIT_COMMIT_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_COMMIT_OPTS,
    ..GIT_SUB
};
const GIT_FETCH_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_FETCH_OPTS,
    ..GIT_SUB
};
const GIT_GREP_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_GREP_OPTS,
    more: &DIGITS,
    ..GIT_SUB
};
const GIT_ARCHIVE_OPTIONS: ModeledOptions = ModeledOptions {
    opts: GIT_ARCHIVE_OPTS,
    more: &DIGITS,
    ..GIT_SUB
};

/// How a `git` subcommand with a row is read (D-233).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitSubModel {
    /// Its closed option list.
    Options(&'static ModeledOptions),
    /// Its options read by its list, and its path operands (or the cwd)
    /// read as trees, the root through its links (`git grep`: M1 gate round
    /// 3, Neon finding 3).
    TreeReader(&'static ModeledOptions),
    /// It writes files named by the repository's or a patch's data (M1
    /// gate round 3, Neon finding 1): `Unread(DerivedDestinations)`.
    Derived,
}

/// One `git` subcommand's row (D-233).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GitSubRow {
    pub(crate) name: &'static str,
    pub(crate) model: GitSubModel,
}

/// D-233's `git` subcommands. Any other is `Unread(OutsideToolModel)`.
pub(crate) const GIT_SUB_ROWS: &[GitSubRow] = &[
    GitSubRow {
        name: "status",
        model: GitSubModel::Options(&GIT_STATUS_OPTIONS),
    },
    GitSubRow {
        name: "log",
        model: GitSubModel::Options(&GIT_LOG_OPTIONS),
    },
    GitSubRow {
        name: "show",
        model: GitSubModel::Options(&GIT_LOG_OPTIONS),
    },
    GitSubRow {
        name: "diff",
        model: GitSubModel::Options(&GIT_DIFF_OPTIONS),
    },
    GitSubRow {
        name: "branch",
        model: GitSubModel::Options(&GIT_BRANCH_OPTIONS),
    },
    GitSubRow {
        name: "rev-parse",
        model: GitSubModel::Options(&GIT_REV_PARSE_OPTIONS),
    },
    GitSubRow {
        name: "ls-files",
        model: GitSubModel::Options(&GIT_LS_FILES_OPTIONS),
    },
    GitSubRow {
        name: "cat-file",
        model: GitSubModel::Options(&GIT_CAT_FILE_OPTIONS),
    },
    GitSubRow {
        name: "push",
        model: GitSubModel::Options(&GIT_PUSH_OPTIONS),
    },
    GitSubRow {
        name: "add",
        model: GitSubModel::Options(&GIT_ADD_OPTIONS),
    },
    GitSubRow {
        name: "commit",
        model: GitSubModel::Options(&GIT_COMMIT_OPTIONS),
    },
    GitSubRow {
        name: "fetch",
        model: GitSubModel::Options(&GIT_FETCH_OPTIONS),
    },
    GitSubRow {
        name: "archive",
        model: GitSubModel::Options(&GIT_ARCHIVE_OPTIONS),
    },
    GitSubRow {
        name: "grep",
        model: GitSubModel::TreeReader(&GIT_GREP_OPTIONS),
    },
    GitSubRow {
        name: "apply",
        model: GitSubModel::Derived,
    },
    GitSubRow {
        name: "am",
        model: GitSubModel::Derived,
    },
    GitSubRow {
        name: "restore",
        model: GitSubModel::Derived,
    },
    GitSubRow {
        name: "switch",
        model: GitSubModel::Derived,
    },
    GitSubRow {
        name: "checkout",
        model: GitSubModel::Derived,
    },
    GitSubRow {
        name: "worktree",
        model: GitSubModel::Derived,
    },
    GitSubRow {
        name: "clone",
        model: GitSubModel::Derived,
    },
];

/// Looks up a `git` subcommand's row by name, ASCII-case-insensitively, as
/// the program names are (D-231): on a case-insensitive file system `git
/// DIFF` may run `git-diff`.
pub(crate) fn lookup_git_sub(name: &[u8]) -> Option<&'static GitSubRow> {
    GIT_SUB_ROWS
        .iter()
        .find(|r| name.eq_ignore_ascii_case(r.name.as_bytes()))
}

/// `find`'s leading options and primaries (D-233; GNU, BSD/macOS and
/// busybox): how many words each takes, and whether a value is a path it
/// reads. Anything else is `Unread`. `-delete` deletes below the roots,
/// which are checked as written (every `find` word is `ReadWrite`) and by
/// `dev`'s recursive-delete check (`find_delete`), as before D-233. Left
/// out: `-H`, `-L`, `-follow` (follow links), `-fprint`, `-fprint0`,
/// `-fprintf`, `-fls` (write a file), `-newerXY` (`Y` says whether the value is a file), `-xtype`
/// (stats link targets), `-context`, BSD's `-E`, `-X`, `-d`, `-s`, `-x`,
/// `-f`; `-exec`, `-execdir`, `-ok`, `-okdir` are code-runner triggers
/// (`FIND_TRIGGERS`).
pub(crate) const FIND_PRIMARIES: &[(&str, FindArg)] = &[
    ("-P", FindArg::None),
    ("!", FindArg::None),
    ("(", FindArg::None),
    (")", FindArg::None),
    (",", FindArg::None),
    ("-not", FindArg::None),
    ("-a", FindArg::None),
    ("-and", FindArg::None),
    ("-o", FindArg::None),
    ("-or", FindArg::None),
    ("-delete", FindArg::None),
    ("-print", FindArg::None),
    ("-print0", FindArg::None),
    ("-prune", FindArg::None),
    ("-depth", FindArg::None),
    ("-true", FindArg::None),
    ("-false", FindArg::None),
    ("-empty", FindArg::None),
    ("-ls", FindArg::None),
    ("-quit", FindArg::None),
    ("-xdev", FindArg::None),
    ("-mount", FindArg::None),
    ("-nouser", FindArg::None),
    ("-nogroup", FindArg::None),
    ("-readable", FindArg::None),
    ("-writable", FindArg::None),
    ("-executable", FindArg::None),
    ("-noleaf", FindArg::None),
    ("-daystart", FindArg::None),
    ("-ignore_readdir_race", FindArg::None),
    ("-noignore_readdir_race", FindArg::None),
    ("-help", FindArg::None),
    ("--help", FindArg::None),
    ("-version", FindArg::None),
    ("--version", FindArg::None),
    ("-name", FindArg::Text),
    ("-iname", FindArg::Text),
    ("-path", FindArg::Text),
    ("-ipath", FindArg::Text),
    ("-wholename", FindArg::Text),
    ("-iwholename", FindArg::Text),
    ("-regex", FindArg::Text),
    ("-iregex", FindArg::Text),
    ("-regextype", FindArg::Text),
    ("-lname", FindArg::Text),
    ("-ilname", FindArg::Text),
    ("-type", FindArg::Text),
    ("-perm", FindArg::Text),
    ("-user", FindArg::Text),
    ("-group", FindArg::Text),
    ("-uid", FindArg::Text),
    ("-gid", FindArg::Text),
    ("-size", FindArg::Text),
    ("-mtime", FindArg::Text),
    ("-atime", FindArg::Text),
    ("-ctime", FindArg::Text),
    ("-mmin", FindArg::Text),
    ("-amin", FindArg::Text),
    ("-cmin", FindArg::Text),
    ("-used", FindArg::Text),
    ("-maxdepth", FindArg::Text),
    ("-mindepth", FindArg::Text),
    ("-links", FindArg::Text),
    ("-inum", FindArg::Text),
    ("-fstype", FindArg::Text),
    ("-printf", FindArg::Text),
    ("-newer", FindArg::Read),
    ("-anewer", FindArg::Read),
    ("-cnewer", FindArg::Read),
    ("-samefile", FindArg::Read),
];

/// What a `find` primary takes (`FIND_PRIMARIES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindArg {
    None,
    /// A word that is not a path.
    Text,
    /// A path whose metadata it reads.
    Read,
}

/// Looks up D-230's option list of a tool by its name, ASCII-case-
/// insensitively (D-231) (not `git`, whose lists depend on the position:
/// `GIT_GLOBAL_OPTIONS` and the subcommands').
pub(crate) fn lookup_modeled_options(folded_name: &str) -> Option<&'static ModeledOptions> {
    MODELED_OPTIONS
        .iter()
        .find(|m| m.names.iter().any(|n| n.eq_ignore_ascii_case(folded_name)))
}

// ---------------------------------------------------------------------------
// Plain table-read accessors (signatures frozen for P1/P2; argv parsing is P3)
// ---------------------------------------------------------------------------

/// Looks up a tool row by its CR-19 folded command name.
pub(crate) fn lookup(folded_name: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|t| t.name == folded_name)
}

/// Looks up an explicit `OUTSIDE_MODEL` entry by its folded name.
pub(crate) fn lookup_outside_model(folded_name: &str) -> Option<&'static OutsideModelEntry> {
    OUTSIDE_MODEL
        .iter()
        .find(|e| e.name == folded_name)
        .or_else(|| folded_name.starts_with("dbus-").then_some(&DBUS_PREFIXED))
}

/// Looks up an explicit `UNKNOWN_BY_DESIGN` entry by its folded name.
pub(crate) fn lookup_unknown_by_design(folded_name: &str) -> Option<&'static UnknownByDesignEntry> {
    UNKNOWN_BY_DESIGN.iter().find(|e| e.name == folded_name)
}

/// Looks up a subcommand row on `tool` by exact subcommand name.
pub(crate) fn subcommand(tool: &'static ToolSpec, name: &str) -> Option<&'static SubcommandSpec> {
    tool.subcommands().iter().find(|s| s.name == name)
}

/// Looks up a short flag in `flags`.
pub(crate) fn flag_short(flags: &'static [FlagSpec], short: char) -> Option<&'static FlagSpec> {
    flags.iter().find(|f| f.short == Some(short))
}

/// Looks up a long flag (without leading `--`) in `flags`.
pub(crate) fn flag_long(flags: &'static [FlagSpec], long: &str) -> Option<&'static FlagSpec> {
    flags.iter().find(|f| f.long == Some(long))
}

/// Checks whether a single flag token matches any entry in `forbidden`,
/// mirroring `dev`'s `engine::forbidden_flag` (`engine.rs:249`) exactly:
/// - short flags match anywhere inside a short-flag cluster (`-xo` matches `-o`);
/// - long options match exact names or prefixes of length `>= 3` including `--`
///   (so `--o`, `--ou`, `--out`, and `--out=x` all match `--output`).
pub(crate) fn is_forbidden_flag(forbidden: &[&str], token: &str) -> bool {
    if token == "--" {
        return false;
    }
    if let Some(rest) = token.strip_prefix("--") {
        let name_part = rest.split('=').next().unwrap_or(rest);
        if name_part.is_empty() {
            return false;
        }
        forbidden.iter().any(|&f| {
            f.strip_prefix("--")
                .is_some_and(|l| l == name_part || l.starts_with(name_part))
        })
    } else if let Some(cluster) = token.strip_prefix('-')
        && !cluster.is_empty()
    {
        cluster.chars().any(|c| {
            forbidden
                .iter()
                .any(|&f| f.len() == 2 && !f.starts_with("--") && f.chars().nth(1) == Some(c))
        })
    } else {
        false
    }
}

/// Looks up a single flag token (`"-x"` or `"--name"`) in `flags`.
pub(crate) fn flag(flags: &'static [FlagSpec], token: &str) -> Option<&'static FlagSpec> {
    if let Some(long) = token.strip_prefix("--") {
        if long.is_empty() {
            return None;
        }
        flag_long(flags, long)
    } else if let Some(short_str) = token.strip_prefix('-') {
        let mut chars = short_str.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => flag_short(flags, c),
            _ => None,
        }
    } else {
        None
    }
}

/// Looks up a single flag token against `tool`'s flag table (`Search`,
/// `Wrapper`, `NestedShell`; returns `None` on kinds without a flag table).
pub(crate) fn flag_for_tool(tool: &'static ToolSpec, token: &str) -> Option<&'static FlagSpec> {
    flag(tool.flags(), token)
}

pub(crate) const fn all_tools() -> &'static [ToolSpec] {
    TOOLS
}

pub(crate) const fn outside_model() -> &'static [OutsideModelEntry] {
    OUTSIDE_MODEL
}

pub(crate) const fn unknown_by_design() -> &'static [UnknownByDesignEntry] {
    UNKNOWN_BY_DESIGN
}

// ---------------------------------------------------------------------------
// Deterministic Markdown renderer for `docs/contracts/m1-policy-rev4-tools.md`
// ---------------------------------------------------------------------------

fn fmt_role(role: ValueRole) -> &'static str {
    match role {
        ValueRole::Path => "Path",
        ValueRole::Pattern => "Pattern",
        ValueRole::ArchiveMember => "ArchiveMember",
        ValueRole::Ref => "Ref",
        ValueRole::Text => "Text",
        ValueRole::DestinationRoot => "DestinationRoot",
        ValueRole::Code => "Code",
        ValueRole::ProgramFile => "ProgramFile",
    }
}

fn fmt_flag_effects(effect: Effect, include_none_reason: bool) -> String {
    let effects = match effect {
        Effect::None { reason } => {
            return if include_none_reason {
                format!("none ({reason})")
            } else {
                String::new()
            };
        }
        Effect::Applied(e) => e,
    };
    let mut eff = Vec::new();
    match effects.recursive {
        FlagToggle::Unchanged => {}
        FlagToggle::Enable => eff.push("recursive:+".to_string()),
        FlagToggle::Disable => eff.push("recursive:-".to_string()),
    }
    if effects.follows_links_at_root != FlagToggle::Unchanged
        || effects.follows_links_below_root != FlagToggle::Unchanged
    {
        let sym = |t: FlagToggle| match t {
            FlagToggle::Unchanged => "=",
            FlagToggle::Enable => "+",
            FlagToggle::Disable => "-",
        };
        eff.push(format!(
            "links(root={}, below={})",
            sym(effects.follows_links_at_root),
            sym(effects.follows_links_below_root)
        ));
    }
    if effects.provides_pattern {
        eff.push("provides-pattern".to_string());
    }
    if let Some(spec) = effects.filter {
        let case = match spec.case {
            FilterCase::AlwaysSensitive => "sensitive",
            FilterCase::AlwaysInsensitive => "insensitive",
            FilterCase::FollowGlobalToggle => "global-toggle",
        };
        eff.push(format!("filter({:?}, {case})", spec.dialect));
    }
    match effects.filter_case_insensitive {
        FlagToggle::Unchanged => {}
        FlagToggle::Enable => eff.push("filter-ci:+".to_string()),
        FlagToggle::Disable => eff.push("filter-ci:-".to_string()),
    }
    if effects.runs_code {
        eff.push("runs-code".to_string());
    }
    if let Some(unread) = effects.unread {
        eff.push(format!("unread({unread:?})"));
    }
    eff.join("; ")
}

fn fmt_flags_inline(flags: &[FlagSpec]) -> String {
    if flags.is_empty() {
        return "none (any flag → Unread)".to_string();
    }
    if flags.len() > 12 {
        let bool_n = flags
            .iter()
            .filter(|f| matches!(f.kind, FlagKind::Bool))
            .count();
        let val_n = flags.len() - bool_n;
        return format!(
            "{} listed flags ({bool_n} bool, {val_n} value; see flag table below)",
            flags.len()
        );
    }
    flags
        .iter()
        .map(|f| {
            let name = match (f.short, f.long) {
                (Some(s), Some(l)) => format!("-{s}/--{l}"),
                (Some(s), None) => format!("-{s}"),
                (None, Some(l)) => format!("--{l}"),
                (None, None) => String::new(),
            };
            let base = match f.kind {
                FlagKind::Bool => format!("`{name}`"),
                FlagKind::Value(r) => format!("`{name}` ({})", fmt_role(r)),
                FlagKind::Optional => format!("`{name}[=…]`"),
            };
            let eff = fmt_flag_effects(f.effect, false);
            if eff.is_empty() {
                base
            } else {
                format!("{base} [{eff}]")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn fmt_home_spec(h: HomeReadOnlySpec) -> String {
    let mut s = String::from("Yes");
    if !h.forbidden.is_empty() {
        let _ = write!(s, " (forbids {})", h.forbidden.join(", "));
    }
    if let Some(only) = h.only {
        let _ = write!(s, " (only {})", only.join(", "));
    }
    match h.recursion {
        Recursion::Never => {}
        Recursion::Always => s.push_str(" [recursive]"),
        Recursion::WithFlags(_) => s.push_str(" [recursive w/ flags]"),
    }
    if h.allow_followed_search {
        s.push_str(" [allows followed search (§11 item 15)]");
    }
    s
}

fn fmt_inline_code(spec: InlineCodeSpec) -> String {
    match spec {
        InlineCodeSpec::None => "—".to_string(),
        InlineCodeSpec::Flags(fs) => fs
            .iter()
            .map(|f| format!("`{f}`"))
            .collect::<Vec<_>>()
            .join(", "),
        InlineCodeSpec::Operand(idx) => format!("operand `[{idx}]`"),
        InlineCodeSpec::OperandsFrom(start) => format!("operands `[{start}..]`"),
    }
}

fn fmt_program_pin(spec: Option<ProgramPinSpec>) -> String {
    let Some(p) = spec else {
        return "—".to_string();
    };
    if p.flags.is_empty() {
        format!("{:?}", p.pin)
    } else {
        let fs = p
            .flags
            .iter()
            .map(|f| format!("`{f}`"))
            .collect::<Vec<_>>()
            .join("/");
        format!("{:?} ({fs})", p.pin)
    }
}

fn fmt_runner_trigger(t: RunnerTrigger) -> String {
    match t {
        RunnerTrigger::Flag(f) => format!("flag `{f}`"),
        RunnerTrigger::Subcommand(s) => format!("subcommand `{s}`"),
        RunnerTrigger::SubcommandWithSubarg { subcommand, subarg } => {
            format!("`{subcommand} {subarg}`")
        }
        RunnerTrigger::SubcommandWithFlag { subcommand, flag } => {
            format!("`{subcommand} {flag}`")
        }
        RunnerTrigger::ScriptCommands(cmds) => {
            let list = cmds
                .iter()
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("script commands {list}")
        }
        RunnerTrigger::ProgramFileFlag { flag, pin } => {
            format!("program file `{flag}` (pin: `{pin:?}`)")
        }
    }
}

fn fmt_derived_trigger(trigger: DerivedDestinationTrigger) -> String {
    match trigger {
        DerivedDestinationTrigger::Always => "always".to_string(),
        DerivedDestinationTrigger::WhenSourceIsDir => "when source is a directory".to_string(),
        DerivedDestinationTrigger::Flags(fs) => fs
            .iter()
            .map(|f| format!("`{f}`"))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn fmt_opt_value(v: OptValue) -> &'static str {
    match v {
        OptValue::Text => "Text",
        OptValue::Read => "Read path",
        OptValue::Write => "Write path",
        OptValue::ReadWrite => "ReadWrite path",
        OptValue::Dest => "Dest folder",
        OptValue::BaseDir => "BaseDir (Unread)",
    }
}

fn fmt_opt_arg(a: OptArg) -> String {
    match a {
        OptArg::Bool => "flag".to_string(),
        OptArg::Required(v) => format!("value: {}", fmt_opt_value(v)),
        OptArg::Optional(v) => format!(
            "optional value, attached or after `=` only: {}",
            fmt_opt_value(v)
        ),
        OptArg::Unread => "listed, makes the unit Unread".to_string(),
        OptArg::UnreadValue(v) => format!("value: {}; makes the unit Unread", fmt_opt_value(v)),
        OptArg::UnreadOptional(v) => format!(
            "optional value ({}): with a value the unit is Unread; bare, the next word may be its value",
            fmt_opt_value(v)
        ),
    }
}

fn fmt_opt_name(o: &ModeledOpt) -> (String, String) {
    (
        o.short.map_or_else(|| "—".into(), |c| format!("`-{c}`")),
        o.long.map_or_else(|| "—".into(), |l| format!("`--{l}`")),
    )
}

fn fmt_derived_by_options(d: DerivedByOptions) -> String {
    match d {
        DerivedByOptions::Never => "—".to_string(),
        DerivedByOptions::Always => "always".to_string(),
        DerivedByOptions::UnlessAny(fs) => format!(
            "unless {}",
            fs.iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// One closed option list: its reading rules, then one line per option.
fn write_option_list(out: &mut String, heading: &str, spec: &ModeledOptions) {
    let _ = writeln!(out, "\n### {heading} ({} listed options)\n", spec.len());
    let mut rules = vec![
        if spec.clusters {
            "short options cluster"
        } else {
            "no clusters"
        },
        if spec.long_prefixes && spec.prefixes_in_more_only {
            "long names whole, except the diff options (prefixes, as git takes them)"
        } else if spec.long_prefixes {
            "long names by unique prefix (as git takes them)"
        } else {
            "long names whole"
        },
    ];
    if spec.key_bundle {
        rules.push("old-style key bundle");
    }
    if spec.values_follow {
        rules.push("each value letter takes the next word");
    }
    let _ = write!(out, "Reading: {}.", rules.join("; "));
    if !spec.creates.is_empty() {
        let _ = write!(
            out,
            " Writes its archive with: {}.",
            spec.creates
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if spec.derived != DerivedByOptions::Never {
        let _ = write!(
            out,
            " `DerivedDestinations`: {}.",
            fmt_derived_by_options(spec.derived)
        );
    }
    out.push_str(" Any other option is Unread.\n\n");
    out.push_str("| Short | Long | Takes |\n");
    out.push_str("|---|---|---|\n");
    for o in spec.all() {
        let (short, long) = fmt_opt_name(o);
        let _ = writeln!(out, "| {short} | {long} | {} |", fmt_opt_arg(o.arg));
    }
}

/// D-230, D-231 and D-233: every closed option list, `git`'s subcommand
/// rows and `find`'s primaries.
fn write_closed_lists(out: &mut String) {
    out.push_str("\n## 7. Closed option lists (D-230, D-231, D-233)\n\n");
    out.push_str(
        "Every program row has a closed list of portable, inert options (D-231): an option \
         that is not listed (or that a list marks Unread) makes its unit `Unread`, a \
         non-rememberable Ask in every setting but FullAccess (D-223, D-P003). P3, P2 and \
         `dev` read the same lists (`v4/tools/options.rs`). The `Search`, `Wrapper` and `NestedShell` rows keep their \
         flag tables (below); a `CodeRunner` is always `Unread`.\n",
    );
    for spec in MODELED_OPTIONS {
        let heading = spec
            .names
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(" / ");
        write_option_list(out, &heading, spec);
    }

    out.push_str("\n### `git`\n\n");
    out.push_str(
        "**A `git` subcommand without a row below is Unread (`OutsideToolModel`).** The \
         global options come first; the subcommand is the first operand after them, matched \
         ASCII-case-insensitively. A `Derived` subcommand is `Unread(DerivedDestinations)`; a \
         `TreeReader` reads its operands (or the cwd) recursively, following links at the root.\n\n",
    );
    out.push_str("| Subcommand | Model | Option list |\n");
    out.push_str("|---|---|---|\n");
    let mut lists: Vec<(&'static str, &'static ModeledOptions)> = Vec::new();
    for row in GIT_SUB_ROWS {
        let (model, spec) = match row.model {
            GitSubModel::Options(s) => ("options", Some(s)),
            GitSubModel::TreeReader(s) => ("tree reader", Some(s)),
            GitSubModel::Derived => ("`Unread(DerivedDestinations)`", None),
        };
        let list = match spec {
            Some(s) => match lists.iter().find(|(_, l)| std::ptr::eq(*l, s)) {
                Some((first, _)) => format!("`git {first}`'s"),
                None => {
                    lists.push((row.name, s));
                    format!("`git {}` below", row.name)
                }
            },
            None => "—".to_string(),
        };
        let _ = writeln!(out, "| `{}` | {model} | {list} |", row.name);
    }
    write_option_list(out, "`git` global options", &GIT_GLOBAL_OPTIONS);
    for (name, spec) in lists {
        write_option_list(out, &format!("`git {name}`"), spec);
    }

    out.push_str("\n### `find` primaries\n\n");
    out.push_str(
        "Every word after the roots is a listed primary, the value of one, or an operator; \
         any other word is Unread (`-H`, `-L` and `-follow` follow links). `-exec`, \
         `-execdir`, `-ok` and `-okdir` stay `ConditionalRunner` triggers.\n\n",
    );
    out.push_str("| Primary | Takes |\n");
    out.push_str("|---|---|\n");
    for (p, arg) in FIND_PRIMARIES {
        let takes = match arg {
            FindArg::None => "nothing",
            FindArg::Text => "a value: Text",
            FindArg::Read => "a value: Read path",
        };
        let _ = writeln!(out, "| `{p}` | {takes} |");
    }
}

/// D-233: every way a command becomes `Unread(DerivedDestinations)`.
fn write_derived_destinations(out: &mut String) {
    out.push_str("\n## 8. `DerivedDestinations` (D-233; M1 gate round 3, findings 1, 2 and 6)\n\n");
    out.push_str(
        "A command that writes files whose names come from data (a patch, a URL, an archive) \
         is `Unread(DerivedDestinations)`: a non-rememberable Ask in every setting but \
         FullAccess (D-223, D-P003). HardDeny checks on its explicit operands and values still run.\n\n",
    );
    out.push_str("| Command | When |\n");
    out.push_str("|---|---|\n");
    // `git` subcommands already listed by a `TOOLS` row
    let mut git_listed: Vec<&'static str> = Vec::new();
    for t in TOOLS {
        if let ToolRowKind::DerivedDestinationWriter(r) = t.kind {
            let _ = writeln!(out, "| `{}` | {} |", t.name, fmt_derived_trigger(r.trigger));
        }
        for s in t.subcommands() {
            if let SubcommandKind::DerivedDestinationWriter(r) = s.kind {
                if t.name == "git" {
                    git_listed.push(s.name);
                }
                let _ = writeln!(
                    out,
                    "| `{} {}` | {} |",
                    t.name,
                    s.name,
                    fmt_derived_trigger(r.trigger)
                );
            }
        }
    }
    for spec in MODELED_OPTIONS {
        if spec.derived != DerivedByOptions::Never {
            let _ = writeln!(
                out,
                "| `{}` | {} |",
                spec.names.join("` / `"),
                fmt_derived_by_options(spec.derived)
            );
        }
    }
    out.push_str(
        "| `curl` | `-O`/`--remote-name` (listed Unread), or an `-o`/`--output` value holding `#` (a URL-glob template) without `-g`/`--globoff` |\n",
    );
    for row in GIT_SUB_ROWS {
        if row.model == GitSubModel::Derived && !git_listed.contains(&row.name) {
            let _ = writeln!(out, "| `git {}` | always |", row.name);
        }
    }
    out.push_str(
        "\n`cp`/`install` into a folder and `ln -s` are not `DerivedDestinations` when the name \
         can be read: P2 and `dev` resolve each `<folder>/<basename(source)>` as a Write \
         (`cp`, `install`), and each relative `ln -s` target against the link's folder. The \
         folder is the `-t` value, else the last operand when there are more than two \
         operands, it ends in `/`, or it is (or may be) a folder. A glob in the folder or a \
         source, or a source without a base name, makes the unit `Unread(DerivedDestinations)`; \
         `ln -r`/`--relative` is listed Unread.\n",
    );
}

fn write_flag_table(out: &mut String, heading: &str, flags: &[FlagSpec]) {
    let _ = writeln!(out, "\n### `{heading}` ({} listed flags)\n", flags.len());
    out.push_str("| Short | Long | Kind | Effects |\n");
    out.push_str("|---|---|---|---|\n");
    for f in flags {
        let short = f.short.map_or_else(|| "—".into(), |c| format!("`-{c}`"));
        let long = f.long.map_or_else(|| "—".into(), |l| format!("`--{l}`"));
        let kind = match f.kind {
            FlagKind::Bool => "Bool".into(),
            FlagKind::Value(r) => format!("Value({})", fmt_role(r)),
            FlagKind::Optional => "Optional".into(),
        };
        let eff = fmt_flag_effects(f.effect, true);
        let eff_str = if eff.is_empty() {
            "—".to_string()
        } else {
            eff
        };
        let _ = writeln!(out, "| {short} | {long} | {kind} | {eff_str} |");
    }
}

/// Renders the entire normative tool table as deterministic Markdown for
/// review in `docs/contracts/m1-policy-rev4-tools.md`.
pub(crate) fn render_markdown() -> String {
    let mut out = String::new();
    out.push_str("# Policy engine rev 4: normative tool table (annex to §6, D-141)\n\n");
    out.push_str(
        "Generated from `crates/atrium-core/src/policy/tools.rs`. Do not edit by hand; \
         regenerate with `env UPDATE_TOOL_TABLE=1 cargo test -p atrium-core tools`.\n\n",
    );
    out.push_str(
        "**D-141 structure — six row kinds plus unknown-tool fallback (§4, §6):**\n\
         - **`HomeReadOnly`:** tools and `git` subcommands in `HOME_READONLY_COMMANDS` (without a search flag table). \
           Uses `AnyExceptForbidden` mirroring `dev`'s `forbidden_flag` matching (short clusters and long abbreviations \
           of `>= 3` chars including `--`). Every word is a candidate `Path` (`ReadWrite`, no operand relaxations), and \
           a forbidden flag **only** removes Home read-only eligibility (never makes the unit `Unread` on its own).\n\
         - **`Search`:** `rg` and the `grep` family, keeping `dev`'s flag tables (listed flags only), the pattern \
           operand (§11 item 9), modeled filter dialects and case rules, unsupported filters as `Unread`, and recursion \
           / link-following flags with the §11 item 15 toggle.\n\
         - **`Wrapper` and `NestedShell`:** §4's closed wrapper forms and `sh`/`bash`/`dash` nested shells.\n\
         - **`CodeRunner`:** always `Unread`, naming its inline-code location or pinned program (`Unread (program)`, \
           §11 item 8), with `code_runner_no_pin` per §7 / §11 item 4.\n\
         - **`ConditionalRunner`:** unknown-tool treatment unless a listed trigger fires (`find`, `git`, `sed`), \
           making the unit `Unread` (or pinnable `Unread (program)` for `sed -f`/`--file`). Under D-233 `find` and `git` \
           also have closed lists (§7): an unlisted primary, option or `git` subcommand is `Unread`.\n\
         - **`DerivedDestinationWriter`:** `cp` (`-R`/`-r`/`-a`), `mv`, `rsync`, `tar` (`-x`), `unzip`, `git clone`, \
           `git checkout`. When triggered, the writer itself is `Unread(DerivedDestinations)` (§11 item 10) while every \
           word stays a candidate `Path` (`ReadWrite`). Without a trigger, the unit receives unknown-tool treatment. \
           D-233 adds `patch`, `wget`, `curl -O`, `git apply`/`am`/`restore`/`switch`/`worktree` (§8).\n\
         - **Closed option lists (D-230, D-231, D-233):** every program row's options are listed (§7); anything \
           else makes the unit `Unread`.\n\
         - **Every other tool** (including **Unknown tools by design** below) is an **unknown tool** (§4): every word \
           is a candidate `Path` (`ReadWrite`) for hard-deny, store, and self-protection checks, the unit is a possible \
           writer (§5), and it is never Home-eligible.\n\
         - **Outside the model (`OUTSIDE_MODEL`):** non-§4 shells, non-§4 wrappers, shell reserved words, and \
           `pushd`/`popd` always make their unit `Unread`.\n\n",
    );

    // 1. HomeReadOnly
    out.push_str("## 1. `HomeReadOnly` rows\n\n");
    out.push_str(
        "| Command | Kind | Platforms | Forbidden flags (Home only) | Only args (Home only) | Git checks | Changes default (§11) |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|\n");
    for t in TOOLS {
        if let ToolRowKind::HomeReadOnly(r) = t.kind {
            let forb = if r.home_readonly.forbidden.is_empty() {
                "—".to_string()
            } else {
                r.home_readonly
                    .forbidden
                    .iter()
                    .map(|f| format!("`{f}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let only = r.home_readonly.only.map_or_else(
                || "—".to_string(),
                |o| {
                    o.iter()
                        .map(|a| format!("`{a}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            );
            let _ = writeln!(
                out,
                "| `{}` | `HomeReadOnly` | {} | {forb} | {only} | — | {} |",
                t.name,
                t.platforms.label(),
                t.changes_default.unwrap_or("—"),
            );
        }
        for s in t.subcommands() {
            if let SubcommandKind::HomeReadOnly(r) = s.kind {
                let forb = if r.home_readonly.forbidden.is_empty() {
                    "—".to_string()
                } else {
                    r.home_readonly
                        .forbidden
                        .iter()
                        .map(|f| format!("`{f}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let only = r.home_readonly.only.map_or_else(
                    || "—".to_string(),
                    |o| {
                        o.iter()
                            .map(|a| format!("`{a}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                );
                let mut checks = Vec::new();
                if r.git_selects_by_name {
                    checks.push("CR-12 git-cred-select");
                }
                if r.git_wildcard_pathspec {
                    checks.push("wildcard pathspec → Unread");
                }
                let checks_str = if checks.is_empty() {
                    "—".to_string()
                } else {
                    checks.join("; ")
                };
                let _ = writeln!(
                    out,
                    "| `{} {}` | `HomeReadOnly` | {} | {forb} | {only} | {checks_str} | {} |",
                    t.name,
                    s.name,
                    t.platforms.label(),
                    s.changes_default.unwrap_or("—"),
                );
            }
        }
    }

    // 2. Search
    out.push_str("\n## 2. `Search` rows\n\n");
    out.push_str(
        "| Tool | Kind | Platforms | Flags | Filter dialect | Recursion | Default links | Home read-only | Changes default (§11) |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|---|---|\n");
    for t in TOOLS {
        if let ToolRowKind::Search(r) = t.kind {
            let rec = match r.recursive {
                SearchRecursion::Always => "always",
                SearchRecursion::WithFlag => "with flags (`-r`/`-R`/`-d`)",
            };
            let links = format!(
                "root={}, below={}",
                if r.links.at_root { "Y" } else { "N" },
                if r.links.below_root { "Y" } else { "N" }
            );
            let home = r
                .home_readonly
                .map_or_else(|| "No".to_string(), fmt_home_spec);
            let _ = writeln!(
                out,
                "| `{}` | `Search` | {} | {} | `{:?}` | {rec} | {links} | {home} | {} |",
                t.name,
                t.platforms.label(),
                fmt_flags_inline(r.flags),
                r.filter_dialect,
                t.changes_default.unwrap_or("—"),
            );
        }
    }

    // 3. Wrapper & NestedShell
    out.push_str("\n## 3. `Wrapper` and `NestedShell` rows\n\n");
    out.push_str("### `Wrapper` (§4)\n\n");
    out.push_str(
        "| Tool | Kind | Platforms | Wrapper | Allowed flags | `--` allowed | Wrapper operands | Changes default (§11) |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|---|\n");
    for t in TOOLS {
        if let ToolRowKind::Wrapper(r) = t.kind {
            let ops = if r.positional_operands.is_empty() {
                "—".to_string()
            } else {
                r.positional_operands
                    .iter()
                    .enumerate()
                    .map(|(i, role)| format!("[{i}] {}", fmt_role(*role)))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let _ = writeln!(
                out,
                "| `{}` | `Wrapper` | {} | `{:?}` | {} | {} | {ops} | {} |",
                t.name,
                t.platforms.label(),
                r.wrapper,
                fmt_flags_inline(r.flags),
                if r.allows_double_dash { "Yes" } else { "No" },
                t.changes_default.unwrap_or("—"),
            );
        }
    }

    out.push_str("\n### `NestedShell` (§4)\n\n");
    out.push_str(
        "| Tool | Kind | Platforms | Allowed flags | Script pin (§11 item 8) | Unpinned prefix invalid (§11 item 4) | Changes default (§11) |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|\n");
    for t in TOOLS {
        if let ToolRowKind::NestedShell(r) = t.kind {
            let _ = writeln!(
                out,
                "| `{}` | `NestedShell` | {} | {} | `{:?}` | {} | {} |",
                t.name,
                t.platforms.label(),
                fmt_flags_inline(r.flags),
                r.script_pin,
                if r.code_runner_no_pin { "Yes" } else { "No" },
                t.changes_default.unwrap_or("—"),
            );
        }
    }

    // 4. CodeRunner
    out.push_str("\n## 4. `CodeRunner` rows\n\n");
    out.push_str(
        "| Command | Kind | Platforms | Inline code | Program pin (§11 item 8) | Unpinned prefix invalid (§11 item 4) | Changes default (§11) |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|\n");
    for t in TOOLS {
        if let ToolRowKind::CodeRunner(r) = t.kind {
            let _ = writeln!(
                out,
                "| `{}` | `CodeRunner` | {} | {} | {} | {} | {} |",
                t.name,
                t.platforms.label(),
                fmt_inline_code(r.inline_code),
                fmt_program_pin(r.program_pin),
                if r.code_runner_no_pin { "Yes" } else { "No" },
                t.changes_default.unwrap_or("—"),
            );
            for s in r.subcommands {
                if let SubcommandKind::CodeRunner(sr) = s.kind {
                    let _ = writeln!(
                        out,
                        "| `{} {}` | `CodeRunner` | {} | {} | {} | {} | {} |",
                        t.name,
                        s.name,
                        t.platforms.label(),
                        fmt_inline_code(sr.inline_code),
                        fmt_program_pin(sr.program_pin),
                        if sr.code_runner_no_pin { "Yes" } else { "No" },
                        s.changes_default.unwrap_or("—"),
                    );
                }
            }
        }
    }

    // 5. ConditionalRunner
    out.push_str("\n## 5. `ConditionalRunner` rows\n\n");
    out.push_str(
        "| Tool | Kind | Platforms | Triggers (make unit Unread) | Unpinned prefix invalid (§11 item 4) | Changes default (§11) |\n",
    );
    out.push_str("|---|---|---|---|---|---|\n");
    for t in TOOLS {
        if let ToolRowKind::ConditionalRunner(r) = t.kind {
            let triggers = r
                .triggers
                .iter()
                .copied()
                .map(fmt_runner_trigger)
                .collect::<Vec<_>>()
                .join("; ");
            let _ = writeln!(
                out,
                "| `{}` | `ConditionalRunner` | {} | {triggers} | {} | {} |",
                t.name,
                t.platforms.label(),
                if r.code_runner_no_pin { "Yes" } else { "No" },
                t.changes_default.unwrap_or("—"),
            );
        }
    }

    // 6. DerivedDestinationWriter
    out.push_str("\n## 6. `DerivedDestinationWriter` rows\n\n");
    out.push_str("| Command | Kind | Platforms | Trigger | Changes default (§11) |\n");
    out.push_str("|---|---|---|---|---|\n");
    for t in TOOLS {
        if let ToolRowKind::DerivedDestinationWriter(r) = t.kind {
            let _ = writeln!(
                out,
                "| `{}` | `DerivedDestinationWriter` | {} | {} | {} |",
                t.name,
                t.platforms.label(),
                fmt_derived_trigger(r.trigger),
                t.changes_default.unwrap_or("—"),
            );
        }
        for s in t.subcommands() {
            if let SubcommandKind::DerivedDestinationWriter(r) = s.kind {
                let _ = writeln!(
                    out,
                    "| `{} {}` | `DerivedDestinationWriter` | {} | {} | {} |",
                    t.name,
                    s.name,
                    t.platforms.label(),
                    fmt_derived_trigger(r.trigger),
                    s.changes_default.unwrap_or("—"),
                );
            }
        }
    }

    // 7. Closed option lists; 8. DerivedDestinations (D-233)
    write_closed_lists(&mut out);
    write_derived_destinations(&mut out);

    // Detailed flag tables (Search, Wrapper, NestedShell only)
    out.push_str("\n## Detailed flag tables\n");
    write_flag_table(&mut out, "rg", RG_FLAGS);
    write_flag_table(
        &mut out,
        "grep / egrep / fgrep / zgrep / ggrep / rgrep",
        GREP_FLAGS,
    );
    write_flag_table(&mut out, "nice", NICE_FLAGS);
    write_flag_table(&mut out, "timeout", TIMEOUT_FLAGS);
    write_flag_table(&mut out, "sh / bash / dash", MODELED_SHELL_FLAGS);

    // 8. Outside the model
    out.push_str("\n## Outside the model (`OUTSIDE_MODEL`)\n\n");
    out.push_str(
        "| Name | Platforms | Unpinned prefix invalid | Contract | Changes default (§11) | Reason |\n",
    );
    out.push_str("|---|---|---|---|---|---|\n");
    for e in OUTSIDE_MODEL {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} |",
            e.name,
            e.platforms.label(),
            if e.code_runner_no_pin { "Yes" } else { "No" },
            e.contract_section,
            e.changes_default.unwrap_or("—"),
            e.reason,
        );
    }

    // 9. Unknown tools by design
    out.push_str("\n## Unknown tools by design (`UNKNOWN_BY_DESIGN`)\n\n");
    out.push_str(
        "Every tool below leaves the table under D-141 and receives §4's unknown-tool \
         treatment: every word is a candidate `Path` (`ReadWrite`), the unit is a possible \
         writer (§5), and it is never Home-eligible.\n\n",
    );
    out.push_str("| Tool | `dev` list | Reason |\n");
    out.push_str("|---|---|---|\n");
    for e in UNKNOWN_BY_DESIGN {
        let _ = writeln!(out, "| `{}` | `{}` | {} |", e.name, e.dev_list, e.reason);
    }

    // 10. Summary of rows changing defaults (for Pedro)
    out.push_str("\n## Summary of rows changing `dev` defaults (§11)\n\n");
    out.push_str("| Entry | Kind | §11 item(s) |\n");
    out.push_str("|---|---|---|\n");
    for t in TOOLS {
        if let Some(cd) = t.changes_default {
            let _ = writeln!(out, "| `{}` | `{}` | {cd} |", t.name, t.kind.label());
        }
        for s in t.subcommands() {
            if let Some(cd) = s.changes_default {
                let _ = writeln!(
                    out,
                    "| `{} {}` | `{}` | {cd} |",
                    t.name,
                    s.name,
                    s.kind.label()
                );
            }
        }
    }
    for e in OUTSIDE_MODEL {
        if let Some(cd) = e.changes_default {
            let _ = writeln!(out, "| `{}` | `OutsideModel` | {cd} |", e.name);
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Integrity tests, D-141 fixtures & Markdown snapshot test
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;

    // D-177 item 2: `dev`'s table is a test fixture now
    use crate::policy::dev_parity::home_readonly::HOME_READONLY_COMMANDS;

    use super::*;
    use crate::policy::dev_parity::{deny, engine, shell, words};

    fn check_flag_slice_unique(context: &str, flags: &[FlagSpec]) {
        let mut shorts = HashSet::new();
        let mut longs = HashSet::new();
        for f in flags {
            assert!(
                f.short.is_some() || f.long.is_some(),
                "{context}: flag has neither short nor long name"
            );
            if let Some(s) = f.short {
                assert!(shorts.insert(s), "{context}: duplicate short flag -{s}");
            }
            if let Some(l) = f.long {
                assert!(
                    !l.starts_with('-'),
                    "{context}: long flag `{l}` must omit leading `--`"
                );
                assert!(longs.insert(l), "{context}: duplicate long flag --{l}");
            }
        }
    }

    #[test]
    fn no_duplicate_names_subcommands_or_flags() {
        let mut names = HashSet::new();
        for t in TOOLS {
            assert!(names.insert(t.name), "duplicate tool name `{}`", t.name);
            check_flag_slice_unique(t.name, t.flags());
            let mut subs = HashSet::new();
            for s in t.subcommands() {
                assert!(
                    subs.insert(s.name),
                    "duplicate subcommand `{} {}`",
                    t.name,
                    s.name
                );
            }
        }
        let mut outside = HashSet::new();
        for e in OUTSIDE_MODEL {
            assert!(
                outside.insert(e.name),
                "duplicate OUTSIDE_MODEL name `{}`",
                e.name
            );
            // D-238: `systemd-run` keeps its `TOOLS` row, but the explicit
            // entry is looked up first, so the row is never reached.
            assert!(
                !names.contains(e.name) || is_manager_control(e),
                "`{}` appears in both TOOLS and OUTSIDE_MODEL",
                e.name
            );
        }
        let mut unknown = HashSet::new();
        for e in UNKNOWN_BY_DESIGN {
            assert!(
                unknown.insert(e.name),
                "duplicate UNKNOWN_BY_DESIGN name `{}`",
                e.name
            );
            assert!(
                !names.contains(e.name),
                "`{}` appears in both TOOLS and UNKNOWN_BY_DESIGN",
                e.name
            );
            assert!(
                !outside.contains(e.name),
                "`{}` appears in both OUTSIDE_MODEL and UNKNOWN_BY_DESIGN",
                e.name
            );
            assert!(
                !e.reason.trim().is_empty(),
                "UNKNOWN_BY_DESIGN `{}` must provide a one-line reason",
                e.name
            );
        }
    }

    #[test]
    fn every_flag_declares_explicit_effect_or_none_reason() {
        for t in TOOLS {
            for f in t.flags() {
                let flag_name = match (f.short, f.long) {
                    (Some(s), Some(l)) => format!("-{s}/--{l}"),
                    (Some(s), None) => format!("-{s}"),
                    (None, Some(l)) => format!("--{l}"),
                    (None, None) => "<unnamed>".to_string(),
                };
                match f.effect {
                    Effect::None { reason } => {
                        assert!(
                            !reason.trim().is_empty(),
                            "{} {flag_name}: Effect::None must provide a non-empty reason",
                            t.name
                        );
                    }
                    Effect::Applied(e) => {
                        assert!(
                            e.has_any_effect(),
                            "{} {flag_name}: Effect::Applied must declare at least one effect",
                            t.name
                        );
                    }
                }
                let eff = f.effects();
                if eff.filter.is_some() {
                    assert_eq!(
                        f.kind,
                        FlagKind::Value(ValueRole::Pattern),
                        "{} {flag_name}: modeled filter flag must take Value(Pattern)",
                        t.name
                    );
                    assert!(
                        eff.unread.is_none(),
                        "{} {flag_name}: modeled filter flag must not also set unread",
                        t.name
                    );
                }
            }
        }
    }

    #[test]
    fn every_code_runner_names_code_location_or_pin() {
        let check_runner = |label: &str,
                            row: CodeRunnerRow,
                            changes_default: Option<&'static str>,
                            is_priv: bool| {
            let has_inline = match row.inline_code {
                InlineCodeSpec::None => false,
                InlineCodeSpec::Flags(fs) => {
                    assert!(!fs.is_empty(), "{label}: InlineCodeSpec::Flags is empty");
                    true
                }
                InlineCodeSpec::Operand(_) | InlineCodeSpec::OperandsFrom(_) => true,
            };
            let has_pin = match row.program_pin {
                None => false,
                Some(p) => {
                    if p.pin == ProgramPin::FlagValue {
                        assert!(
                            !p.flags.is_empty(),
                            "{label}: ProgramPin::FlagValue must list its flag(s)"
                        );
                    }
                    assert!(
                        changes_default.is_some_and(|cd| cd.contains("§11 item 8")),
                        "{label}: pinned CodeRunner must cite §11 item 8"
                    );
                    true
                }
            };
            let sub_pins = row.subcommands.iter().any(|s| {
                matches!(
                    s.kind,
                    SubcommandKind::CodeRunner(sr)
                        if !matches!(sr.inline_code, InlineCodeSpec::None)
                            || sr.program_pin.is_some()
                )
            });
            assert!(
                has_inline || has_pin || sub_pins,
                "{label}: CodeRunner must name its inline-code location or program pin"
            );
            if row.code_runner_no_pin && !is_priv {
                assert!(
                    changes_default.is_some_and(|cd| cd.contains("§11 item 4")),
                    "{label}: code_runner_no_pin must cite §11 item 4"
                );
            }
        };

        for t in TOOLS {
            match t.kind {
                ToolRowKind::CodeRunner(r) => {
                    let is_priv = deny::PRIV.contains(&t.name);
                    check_runner(t.name, r, t.changes_default, is_priv);
                    for s in r.subcommands {
                        if let SubcommandKind::CodeRunner(sr) = s.kind {
                            check_runner(
                                &format!("{} {}", t.name, s.name),
                                sr,
                                s.changes_default,
                                false,
                            );
                        }
                    }
                }
                ToolRowKind::NestedShell(r) => {
                    assert!(r.code_runner_no_pin);
                    assert!(
                        t.changes_default.is_some_and(
                            |cd| cd.contains("§11 item 4") && cd.contains("§11 item 8")
                        ),
                        "NestedShell `{}` must cite §11 item 4 and item 8",
                        t.name
                    );
                }
                ToolRowKind::ConditionalRunner(r) => {
                    assert!(r.code_runner_no_pin);
                    assert!(
                        t.changes_default
                            .is_some_and(|cd| cd.contains("§11 item 4")),
                        "ConditionalRunner `{}` must cite §11 item 4",
                        t.name
                    );
                    if r.triggers
                        .iter()
                        .any(|trig| matches!(trig, RunnerTrigger::ProgramFileFlag { .. }))
                    {
                        assert!(
                            t.changes_default
                                .is_some_and(|cd| cd.contains("§11 item 8")),
                            "ConditionalRunner `{}` with ProgramFileFlag must cite §11 item 8",
                            t.name
                        );
                    }
                }
                _ => {}
            }
        }
        for e in OUTSIDE_MODEL {
            if e.code_runner_no_pin {
                assert!(
                    e.changes_default
                        .is_some_and(|cd| cd.contains("§11 item 4")),
                    "OUTSIDE_MODEL `{}` with code_runner_no_pin must cite §11 item 4",
                    e.name
                );
            }
        }
    }

    #[test]
    fn every_trigger_list_is_non_empty() {
        for t in TOOLS {
            match t.kind {
                ToolRowKind::ConditionalRunner(r) => {
                    assert!(
                        !r.triggers.is_empty(),
                        "ConditionalRunner `{}` must have at least one trigger",
                        t.name
                    );
                    for trig in r.triggers {
                        if let RunnerTrigger::ScriptCommands(cmds) = trig {
                            assert!(
                                !cmds.is_empty(),
                                "ConditionalRunner `{}` has empty ScriptCommands trigger",
                                t.name
                            );
                        }
                    }
                }
                ToolRowKind::DerivedDestinationWriter(r) => {
                    if let DerivedDestinationTrigger::Flags(fs) = r.trigger {
                        assert!(
                            !fs.is_empty(),
                            "DerivedDestinationWriter `{}` has empty trigger flag list",
                            t.name
                        );
                    }
                }
                _ => {}
            }
            for s in t.subcommands() {
                if let SubcommandKind::DerivedDestinationWriter(r) = s.kind
                    && let DerivedDestinationTrigger::Flags(fs) = r.trigger
                {
                    assert!(
                        !fs.is_empty(),
                        "DerivedDestinationWriter `{} {}` has empty trigger flag list",
                        t.name,
                        s.name
                    );
                }
            }
        }
    }

    #[test]
    fn changes_default_citations_reference_valid_items() {
        let check = |label: &str, s: &str| {
            let parts: Vec<&str> = s.split(';').map(str::trim).collect();
            assert!(!parts.is_empty(), "{label}: empty changes_default");
            for p in parts {
                let num_str = p
                    .strip_prefix("§11 item ")
                    .unwrap_or_else(|| panic!("{label}: invalid citation `{p}`"));
                let n: u8 = num_str
                    .parse()
                    .unwrap_or_else(|_| panic!("{label}: non-numeric item in `{p}`"));
                assert!(
                    (1..=15).contains(&n),
                    "{label}: item {n} outside 1..=15 in `{p}`"
                );
            }
        };
        for t in TOOLS {
            if let Some(cd) = t.changes_default {
                check(t.name, cd);
            }
            for s in t.subcommands() {
                if let Some(cd) = s.changes_default {
                    check(&format!("{} {}", t.name, s.name), cd);
                }
            }
        }
        for e in OUTSIDE_MODEL {
            if let Some(cd) = e.changes_default {
                check(e.name, cd);
            }
        }
    }

    /// Test-only helper modeling Home read-only acceptance against D-141 rows.
    fn table_accepts_in_home(argv: &[&str]) -> bool {
        let Some(&cmd) = argv.first() else {
            return false;
        };
        let Some(tool) = lookup(cmd) else {
            return false;
        };
        match tool.kind {
            ToolRowKind::HomeReadOnly(row) => {
                let home = row.home_readonly;
                let args = &argv[1..];
                if let Some(only) = home.only
                    && !args.iter().all(|a| only.contains(a))
                {
                    return false;
                }
                for &tok in args {
                    if tok == "--" {
                        break;
                    }
                    if is_forbidden_flag(home.forbidden, tok) {
                        return false;
                    }
                }
                true
            }
            ToolRowKind::ConditionalRunner(_) => {
                let Some(&sub_name) = argv.get(1) else {
                    return false;
                };
                let Some(sub) = subcommand(tool, sub_name) else {
                    return false;
                };
                let SubcommandKind::HomeReadOnly(row) = sub.kind else {
                    return false;
                };
                let home = row.home_readonly;
                let args = &argv[2..];
                if let Some(only) = home.only
                    && !args.iter().all(|a| only.contains(a))
                {
                    return false;
                }
                for &tok in args {
                    if tok == "--" {
                        break;
                    }
                    if is_forbidden_flag(home.forbidden, tok) {
                        return false;
                    }
                }
                true
            }
            ToolRowKind::Search(row) => {
                let Some(home) = row.home_readonly else {
                    return false;
                };
                let args = &argv[1..];
                let mut i = 0;
                let mut dd = false;
                let mut follows_below = row.links.below_root;
                while i < args.len() {
                    let tok = args[i];
                    i += 1;
                    if dd || !tok.starts_with('-') || tok == "-" {
                        continue;
                    }
                    if tok == "--" {
                        dd = true;
                        continue;
                    }
                    if is_forbidden_flag(home.forbidden, tok) {
                        return false;
                    }
                    if let Some(rest) = tok.strip_prefix("--") {
                        let (name, has_eq) = match rest.split_once('=') {
                            Some((n, _)) => (n, true),
                            None => (rest, false),
                        };
                        let Some(spec) = flag_long(row.flags, name) else {
                            return false;
                        };
                        let eff = spec.effects();
                        if eff.unread.is_some() {
                            return false;
                        }
                        follows_below = eff.follows_links_below_root.apply(follows_below);
                        if matches!(spec.kind, FlagKind::Value(_)) && !has_eq {
                            i += 1;
                        }
                    } else {
                        let chars: Vec<char> = tok[1..].chars().collect();
                        for (k, &c) in chars.iter().enumerate() {
                            let Some(spec) = flag_short(row.flags, c) else {
                                return false;
                            };
                            let eff = spec.effects();
                            if eff.unread.is_some() {
                                return false;
                            }
                            follows_below = eff.follows_links_below_root.apply(follows_below);
                            if matches!(spec.kind, FlagKind::Value(_)) {
                                if k + 1 == chars.len() {
                                    i += 1;
                                }
                                break;
                            }
                        }
                    }
                }
                !(follows_below && !home.allow_followed_search)
            }
            _ => false,
        }
    }

    #[test]
    fn home_readonly_effective_forms_and_metadata_parity() {
        // 1. Metadata parity with HOME_READONLY_COMMANDS
        let mut table_rows: Vec<HomeReadOnlySpec> = Vec::new();
        for t in TOOLS {
            if let Some(h) = t.home_readonly() {
                assert!(
                    matches!(
                        t.kind,
                        ToolRowKind::HomeReadOnly(_) | ToolRowKind::Search(_)
                    ),
                    "only HomeReadOnly or Search rows may carry home_readonly: `{}`",
                    t.name
                );
                table_rows.push(h);
            }
            for s in t.subcommands() {
                if let Some(h) = s.home_readonly() {
                    assert!(
                        matches!(s.kind, SubcommandKind::HomeReadOnly(_)),
                        "only HomeReadOnly subcommands may carry home_readonly: `{} {}`",
                        t.name,
                        s.name
                    );
                    table_rows.push(h);
                }
            }
        }
        assert_eq!(
            table_rows.len(),
            HOME_READONLY_COMMANDS.len(),
            "Home read-only row count differs from HOME_READONLY_COMMANDS"
        );
        for proto in HOME_READONLY_COMMANDS {
            let matched = table_rows
                .iter()
                .find(|r| r.prefix == proto.prefix)
                .unwrap_or_else(|| {
                    panic!(
                        "HOME_READONLY_COMMANDS entry {:?} missing from tools.rs",
                        proto.prefix
                    )
                });
            assert_eq!(matched.forbidden, proto.forbidden);
            assert_eq!(matched.only, proto.only);
            assert_eq!(matched.recursion, proto.recursion);
        }

        // 2. Effective accepted forms in Home
        let home_accepted: &[&[&str]] = &[
            &["ls", "-la"],
            &["ls", "-la", "README.md"],
            &["pwd"],
            &["pwd", "-P"],
            &["cat", "-n", "README.md"],
            &["head", "-n", "5", "README.md"],
            &["tail", "-n", "20", "README.md"],
            &["wc", "-l", "README.md"],
            &["file", "-i", "README.md"],
            &["stat", "-c", "%s", "README.md"],
            &["du", "-sh", "src"],
            &["df", "-h"],
            &["which", "-a", "git"],
            &["uname", "-a"],
            &["date", "+%Y-%m-%d"],
            &["whoami"],
            &["tree", "-L", "2", "src"],
            &["rg", "-n", "--hidden", "needle", "src"],
            &["grep", "-rn", "needle", "src"],
            &["git", "status", "--short"],
            &["git", "log", "-n", "5", "--oneline"],
            &["git", "diff", "--stat", "HEAD~1"],
            &["git", "diff", "--no-index", "a", "b"],
            &["git", "show", "--stat", "HEAD"],
            &["git", "branch", "-a", "-v"],
            &["git", "branch", "--show-current"],
            &["git", "rev-parse", "--show-toplevel"],
            &["git", "ls-files", "--others"],
        ];
        for cmd in home_accepted {
            assert!(
                table_accepts_in_home(cmd),
                "Home read-only must accept {cmd:?}"
            );
        }

        // §11 item 15 (§10 row 15, D-139): controlled by ALLOW_HOME_FOLLOWED_SEARCH
        assert_eq!(
            table_accepts_in_home(&["rg", "-L", "x", "proj"]),
            ALLOW_HOME_FOLLOWED_SEARCH
        );
        assert_eq!(
            table_accepts_in_home(&["grep", "-R", "x", "proj"]),
            ALLOW_HOME_FOLLOWED_SEARCH
        );
        // `-R` overridden by later `-r` disables following links below root, so
        // Home accepts regardless of ALLOW_HOME_FOLLOWED_SEARCH.
        assert!(table_accepts_in_home(&["grep", "-R", "-r", "x", "proj"]));

        // 3. Effective rejected forms in Home
        let home_rejected: &[&[&str]] = &[
            &["file", "-f", "list.txt"],
            &["file", "-if", "list.txt"],
            &["file", "--compile", "magic"],
            &["file", "--comp", "magic"],
            &["file", "-m", "magic", "README.md"],
            &["date", "-s", "2026-01-01"],
            &["date", "--file", "dates.txt"],
            &["tree", "-o", "out.txt"],
            &["tree", "-Lo", "out.txt"],
            &["tree", "--out=out.txt"],
            &["tree", "-R", "src"],
            &["rg", "--pre", "cat", "x", "proj"],
            &["rg", "--unknown-flag", "x", "proj"],
            &["rg", "-f", "pats", "proj"],
            &["rg", "-t", "rust", "x", "proj"],
            &["grep", "-f", "pats", "proj"],
            &["grep", "--exclude=key", "x", "proj"],
            &["grep", "--exclude-dir=sub", "x", "proj"],
            &["grep", "--include-dir=sub", "x", "proj"],
            &["grep", "--unknown-flag", "x", "proj"],
            &["git", "status", "-c", "core.fsmonitor=x"],
            &["git", "diff", "--output", "out.patch"],
            &["git", "diff", "--out=out.patch"],
            &["git", "diff", "--ext-diff"],
            &["git", "branch", "topic"],
            &["git", "branch", "-d", "topic"],
            // Non-Home tools must never qualify
            &["patch", "target.txt", "patch.diff"],
            &["codesign", "-v", "app"],
            &["sed", "-e", "p", "README.md"],
            &["cp", "a", "b"],
        ];
        for cmd in home_rejected {
            assert!(
                !table_accepts_in_home(cmd),
                "Home read-only must reject {cmd:?}"
            );
        }
    }

    #[test]
    fn dev_lists_and_flag_tables_fully_accounted_for() {
        // 1. HOME_READONLY_COMMANDS
        for entry in HOME_READONLY_COMMANDS {
            let cmd = entry.prefix[0];
            let tool =
                lookup(cmd).unwrap_or_else(|| panic!("HOME_READONLY_COMMANDS `{cmd}` missing"));
            if entry.prefix.len() > 1 {
                let sub = subcommand(tool, entry.prefix[1]).unwrap_or_else(|| {
                    panic!(
                        "HOME_READONLY_COMMANDS subcommand {:?} missing",
                        entry.prefix
                    )
                });
                assert!(
                    matches!(sub.kind, SubcommandKind::HomeReadOnly(_)),
                    "{:?} must be HomeReadOnly",
                    entry.prefix
                );
            } else {
                assert!(
                    matches!(
                        tool.kind,
                        ToolRowKind::HomeReadOnly(_) | ToolRowKind::Search(_)
                    ),
                    "`{cmd}` must be HomeReadOnly or Search"
                );
            }
        }

        // 2. shell::SHELLS
        for &s in shell::SHELLS {
            if matches!(s, "sh" | "bash" | "dash") {
                assert!(
                    matches!(lookup(s).map(|t| t.kind), Some(ToolRowKind::NestedShell(_))),
                    "shell `{s}` must be NestedShell"
                );
            } else {
                assert!(
                    lookup_outside_model(s).is_some(),
                    "non-modeled shell `{s}` must be in OUTSIDE_MODEL"
                );
            }
        }

        // 3. shell::COMMAND_RUNNERS
        for &c in shell::COMMAND_RUNNERS {
            assert!(
                matches!(lookup(c).map(|t| t.kind), Some(ToolRowKind::CodeRunner(_))),
                "shell::COMMAND_RUNNERS `{c}` must be CodeRunner"
            );
        }

        // 4. shell::RESERVED
        for &r in shell::RESERVED {
            assert!(
                lookup_outside_model(r).is_some(),
                "shell::RESERVED `{r}` must be in OUTSIDE_MODEL"
            );
        }

        // 5. shell.rs wrappers
        for w in ["command", "exec", "nice", "timeout", "time", "env"] {
            assert!(
                matches!(lookup(w).map(|t| t.kind), Some(ToolRowKind::Wrapper(_))),
                "§4 wrapper `{w}` must be Wrapper"
            );
        }
        assert!(matches!(
            lookup("xargs").map(|t| t.kind),
            Some(ToolRowKind::CodeRunner(_))
        ));
        for w in [
            "nohup",
            "builtin",
            "busybox",
            "toybox",
            "setsid",
            "unbuffer",
            "caffeinate",
            "sandbox-exec",
            "chroot",
            "ionice",
            "stdbuf",
            "chrt",
            "taskset",
            "flock",
            "script",
            "arch",
        ] {
            assert!(
                lookup_outside_model(w).is_some(),
                "non-§4 wrapper `{w}` must be in OUTSIDE_MODEL"
            );
        }

        // 6. words::WRITERS, words::READERS, deny::DOWNLOADERS, deny::PRIV
        for &w in words::WRITERS {
            if matches!(w, "cp" | "mv" | "rsync") {
                assert!(
                    matches!(
                        lookup(w).map(|t| t.kind),
                        Some(ToolRowKind::DerivedDestinationWriter(_))
                    ),
                    "words::WRITERS `{w}` must be DerivedDestinationWriter"
                );
            } else {
                assert!(
                    lookup_unknown_by_design(w).is_some(),
                    "words::WRITERS `{w}` must be in UNKNOWN_BY_DESIGN"
                );
            }
        }
        for &r in words::READERS {
            if matches!(r, "pushd" | "popd") {
                assert!(
                    lookup_outside_model(r).is_some(),
                    "words::READERS `{r}` must be in OUTSIDE_MODEL"
                );
            } else if let Some(t) = lookup(r) {
                assert!(
                    matches!(
                        t.kind,
                        ToolRowKind::HomeReadOnly(_)
                            | ToolRowKind::Search(_)
                            | ToolRowKind::CodeRunner(_)
                            | ToolRowKind::ConditionalRunner(_)
                    ),
                    "words::READERS `{r}` has unexpected kind {:?}",
                    t.kind.label()
                );
            } else {
                assert!(
                    lookup_unknown_by_design(r).is_some(),
                    "words::READERS `{r}` must be in TOOLS or UNKNOWN_BY_DESIGN"
                );
            }
        }
        for &d in deny::DOWNLOADERS {
            assert!(
                lookup_unknown_by_design(d).is_some(),
                "deny::DOWNLOADERS `{d}` must be in UNKNOWN_BY_DESIGN"
            );
        }
        for &p in deny::PRIV {
            if p == "su" {
                assert!(
                    matches!(lookup(p).map(|t| t.kind), Some(ToolRowKind::CodeRunner(_))),
                    "deny::PRIV `su` must be CodeRunner"
                );
            } else {
                assert!(
                    lookup_unknown_by_design(p).is_some(),
                    "deny::PRIV `{p}` must be in UNKNOWN_BY_DESIGN"
                );
            }
        }
        // Two-way check: no stale UNKNOWN_BY_DESIGN entries outside dev's lists.
        for e in UNKNOWN_BY_DESIGN {
            let in_dev = words::WRITERS.contains(&e.name)
                || words::READERS.contains(&e.name)
                || deny::DOWNLOADERS.contains(&e.name)
                || deny::PRIV.contains(&e.name);
            assert!(
                in_dev,
                "UNKNOWN_BY_DESIGN `{}` is not in any dev list",
                e.name
            );
        }
        // Verify grep siblings share GREP_FLAGS.
        for name in ["egrep", "fgrep", "zgrep", "ggrep", "rgrep"] {
            let t = lookup(name).unwrap();
            assert!(
                matches!(t.kind, ToolRowKind::Search(_)),
                "`{name}` must be Search"
            );
            assert_eq!(t.flags(), GREP_FLAGS);
        }

        // 7. engine.rs GIT_CRED_* parity
        assert_eq!(GIT_CRED_SUFFIXES, engine::GIT_CRED_SUFFIXES);
        assert_eq!(GIT_CRED_NAMES, engine::GIT_CRED_NAMES);
        assert_eq!(GIT_CRED_DIRS, engine::GIT_CRED_DIRS);

        // 8. Two-way flag parity: engine.rs RG_* & GREP_* (+ gate.rs follow/file)
        let rg = lookup("rg").unwrap();
        let rg_dev_bool_s: HashSet<char> = engine::RG_BOOL_S
            .chars()
            .chain(std::iter::once('L'))
            .collect();
        let rg_dev_val_s: HashSet<char> = engine::RG_VAL_S
            .chars()
            .chain(std::iter::once('f'))
            .collect();
        let rg_dev_bool_l: HashSet<&str> = engine::RG_BOOL_L
            .iter()
            .copied()
            .chain(std::iter::once("follow"))
            .collect();
        let rg_dev_val_l: HashSet<&str> = engine::RG_VAL_L
            .iter()
            .copied()
            .chain(std::iter::once("file"))
            .collect();
        for &c in &rg_dev_bool_s {
            let f = flag_short(rg.flags(), c).unwrap_or_else(|| panic!("rg missing -{c}"));
            assert_eq!(f.kind, FlagKind::Bool, "rg -{c} must be Bool");
        }
        for &c in &rg_dev_val_s {
            let f = flag_short(rg.flags(), c).unwrap_or_else(|| panic!("rg missing -{c}"));
            assert!(
                matches!(f.kind, FlagKind::Value(_) | FlagKind::Optional),
                "rg -{c} must take a Value"
            );
        }
        for &l in &rg_dev_bool_l {
            let f = flag_long(rg.flags(), l).unwrap_or_else(|| panic!("rg missing --{l}"));
            assert_eq!(f.kind, FlagKind::Bool, "rg --{l} must be Bool");
        }
        for &l in &rg_dev_val_l {
            let f = flag_long(rg.flags(), l).unwrap_or_else(|| panic!("rg missing --{l}"));
            assert!(
                matches!(f.kind, FlagKind::Value(_) | FlagKind::Optional),
                "rg --{l} must take a Value"
            );
        }
        for f in rg.flags() {
            if let Some(c) = f.short {
                match f.kind {
                    FlagKind::Bool => assert!(
                        rg_dev_bool_s.contains(&c),
                        "rg invented short bool flag -{c} beyond dev's table"
                    ),
                    FlagKind::Value(_) | FlagKind::Optional => assert!(
                        rg_dev_val_s.contains(&c),
                        "rg invented short value flag -{c} beyond dev's table"
                    ),
                }
            }
            if let Some(l) = f.long {
                match f.kind {
                    FlagKind::Bool => assert!(
                        rg_dev_bool_l.contains(l),
                        "rg invented long bool flag --{l} beyond dev's table"
                    ),
                    FlagKind::Value(_) | FlagKind::Optional => assert!(
                        rg_dev_val_l.contains(l),
                        "rg invented long value flag --{l} beyond dev's table"
                    ),
                }
            }
        }

        let grep = lookup("grep").unwrap();
        let grep_dev_bool_s: HashSet<char> = engine::GREP_BOOL_S.chars().collect();
        let grep_dev_val_s: HashSet<char> = engine::GREP_VAL_S
            .chars()
            .chain(std::iter::once('f'))
            .collect();
        let grep_dev_bool_l: HashSet<&str> = engine::GREP_BOOL_L.iter().copied().collect();
        let grep_dev_val_l: HashSet<&str> = engine::GREP_VAL_L
            .iter()
            .copied()
            .chain(std::iter::once("file"))
            .collect();
        for &c in &grep_dev_bool_s {
            let f = flag_short(grep.flags(), c).unwrap_or_else(|| panic!("grep missing -{c}"));
            assert_eq!(f.kind, FlagKind::Bool, "grep -{c} must be Bool");
        }
        for &c in &grep_dev_val_s {
            let f = flag_short(grep.flags(), c).unwrap_or_else(|| panic!("grep missing -{c}"));
            assert!(
                matches!(f.kind, FlagKind::Value(_) | FlagKind::Optional),
                "grep -{c} must take a Value"
            );
        }
        for &l in &grep_dev_bool_l {
            let f = flag_long(grep.flags(), l).unwrap_or_else(|| panic!("grep missing --{l}"));
            assert_eq!(f.kind, FlagKind::Bool, "grep --{l} must be Bool");
        }
        for &l in &grep_dev_val_l {
            let f = flag_long(grep.flags(), l).unwrap_or_else(|| panic!("grep missing --{l}"));
            assert!(
                matches!(f.kind, FlagKind::Value(_) | FlagKind::Optional),
                "grep --{l} must take a Value"
            );
        }
        for f in grep.flags() {
            if let Some(c) = f.short {
                match f.kind {
                    FlagKind::Bool => assert!(
                        grep_dev_bool_s.contains(&c),
                        "grep invented short bool flag -{c} beyond dev's table"
                    ),
                    FlagKind::Value(_) | FlagKind::Optional => assert!(
                        grep_dev_val_s.contains(&c),
                        "grep invented short value flag -{c} beyond dev's table"
                    ),
                }
            }
            if let Some(l) = f.long {
                match f.kind {
                    FlagKind::Bool => assert!(
                        grep_dev_bool_l.contains(l),
                        "grep invented long bool flag --{l} beyond dev's table"
                    ),
                    FlagKind::Value(_) | FlagKind::Optional => assert!(
                        grep_dev_val_l.contains(l),
                        "grep invented long value flag --{l} beyond dev's table"
                    ),
                }
            }
        }
    }

    #[test]
    fn accessors_preserve_p1_signatures_and_read_table() {
        let rg = lookup("rg").unwrap();
        assert_eq!(flag(rg.flags(), "-g").unwrap().long, Some("glob"));
        assert_eq!(flag_for_tool(rg, "--iglob").unwrap().short, None);
        assert!(flag(rg.flags(), "--").is_none());
        assert!(flag(rg.flags(), "-ab").is_none());

        let nice = lookup("nice").unwrap();
        assert_eq!(nice.wrapper(), Some(WrapperKind::Nice));
        assert_eq!(
            flag_for_tool(nice, "-n").unwrap().kind,
            FlagKind::Value(ValueRole::Text)
        );

        let timeout = lookup("timeout").unwrap();
        assert_eq!(timeout.wrapper(), Some(WrapperKind::Timeout));
        assert!(flag_for_tool(timeout, "-s").is_some());
        assert!(flag_for_tool(timeout, "-k").is_some());

        let sh = lookup("sh").unwrap();
        assert!(sh.is_nested_shell());
        assert!(flag_for_tool(sh, "-c").unwrap().effects().runs_code);
        assert!(flag_for_tool(sh, "-e").is_some());

        let git = lookup("git").unwrap();
        let show = subcommand(git, "show").unwrap();
        assert!(matches!(
            show.kind,
            SubcommandKind::HomeReadOnly(HomeReadOnlyRow {
                git_selects_by_name: true,
                ..
            })
        ));
        let clone = subcommand(git, "clone").unwrap();
        assert!(matches!(
            clone.kind,
            SubcommandKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
                trigger: DerivedDestinationTrigger::Always,
            })
        ));

        assert!(lookup_outside_model("zsh").is_some());
        assert!(lookup_unknown_by_design("patch").is_some());
        assert!(lookup_unknown_by_design("codesign").is_some());
        assert!(lookup("patch").is_none());
        assert!(lookup("codesign").is_none());
    }

    #[test]
    fn d141_row_kinds_and_triggers_behave_as_specified() {
        // 1. HomeReadOnly forbidden matching (short clusters & 3-char long prefixes)
        assert!(is_forbidden_flag(GIT_FORBIDDEN, "--out=patch.diff"));
        assert!(is_forbidden_flag(GIT_FORBIDDEN, "--o=x"));
        assert!(is_forbidden_flag(GIT_FORBIDDEN, "-xc"));
        assert!(is_forbidden_flag(&["-o"], "-o"));
        assert!(!is_forbidden_flag(GIT_FORBIDDEN, "--=x"));
        assert!(!is_forbidden_flag(GIT_FORBIDDEN, "-"));
        assert!(!is_forbidden_flag(GIT_FORBIDDEN, "--no-index"));
        assert!(!is_forbidden_flag(GIT_FORBIDDEN, "--"));

        // HomeReadOnly / ConditionalRunner / DerivedDestinationWriter carry no FlagSpec tables.
        for t in TOOLS {
            if matches!(
                t.kind,
                ToolRowKind::HomeReadOnly(_)
                    | ToolRowKind::CodeRunner(_)
                    | ToolRowKind::ConditionalRunner(_)
                    | ToolRowKind::DerivedDestinationWriter(_)
            ) {
                assert!(
                    t.flags().is_empty(),
                    "`{}` ({}) must have no FlagSpec table",
                    t.name,
                    t.kind.label()
                );
            }
        }

        // `git diff` is HomeReadOnly with no operand relaxations (resolves round 4 finding 1).
        let git = lookup("git").unwrap();
        let git_diff = subcommand(git, "diff").unwrap();
        assert!(matches!(
            git_diff.kind,
            SubcommandKind::HomeReadOnly(HomeReadOnlyRow {
                git_selects_by_name: true,
                ..
            })
        ));
        assert!(!git_diff.code_runner_no_pin());
        assert_eq!(git_diff.changes_default, Some("§11 item 10"));

        // 2. Search: rg filter case toggle ordering (Rule E) & grep -r/-R link toggle ordering
        let rg = lookup("rg").unwrap();
        let mut ci = false;
        for tok in ["--glob-case-insensitive", "--no-glob-case-insensitive"] {
            ci = flag_for_tool(rg, tok)
                .unwrap()
                .effects()
                .filter_case_insensitive
                .apply(ci);
        }
        assert!(!ci);
        ci = flag_for_tool(rg, "--glob-case-insensitive")
            .unwrap()
            .effects()
            .filter_case_insensitive
            .apply(ci);
        assert!(ci);
        assert_eq!(
            flag_for_tool(rg, "-g").unwrap().effects().filter,
            Some(FilterSpec {
                dialect: FilterDialect::RgGlob,
                case: FilterCase::FollowGlobalToggle,
            })
        );
        assert_eq!(
            flag_for_tool(rg, "--iglob").unwrap().effects().filter,
            Some(FilterSpec {
                dialect: FilterDialect::RgGlob,
                case: FilterCase::AlwaysInsensitive,
            })
        );
        for tok in [
            "-t",
            "-T",
            "-d",
            "--maxdepth",
            "--max-filesize",
            "--type-add",
            "--type-clear",
        ] {
            assert_eq!(
                flag_for_tool(rg, tok).unwrap().effects().unread,
                Some(FlagUnread::FilterForm),
                "rg {tok} must be Unread(UnsupportedFilterForm)"
            );
        }

        let grep = lookup("grep").unwrap();
        let mut below = false;
        for tok in ["-R", "-r"] {
            below = flag_for_tool(grep, tok)
                .unwrap()
                .effects()
                .follows_links_below_root
                .apply(below);
        }
        assert!(!below);
        below = flag_for_tool(grep, "-R")
            .unwrap()
            .effects()
            .follows_links_below_root
            .apply(below);
        assert!(below);
        assert_eq!(
            flag_for_tool(grep, "--include").unwrap().effects().filter,
            Some(FilterSpec {
                dialect: FilterDialect::GrepInclude,
                case: FilterCase::AlwaysSensitive,
            })
        );
        for tok in ["--exclude", "--exclude-dir"] {
            assert_eq!(
                flag_for_tool(grep, tok).unwrap().effects().unread,
                Some(FlagUnread::FilterForm)
            );
        }
        assert_eq!(
            flag_for_tool(grep, "-d").unwrap().effects().unread,
            Some(FlagUnread::FlagEffect)
        );
        assert!(flag_for_tool(grep, "--include-dir").is_none());

        // 3. CodeRunner: awk -f FILE, python FILE, cargo SUBCOMMAND, pipx run PKG
        let awk = lookup("awk").unwrap();
        assert!(matches!(
            awk.kind,
            ToolRowKind::CodeRunner(CodeRunnerRow {
                inline_code: InlineCodeSpec::Operand(0),
                program_pin: Some(ProgramPinSpec {
                    pin: ProgramPin::FlagValue,
                    flags: &["-f", "--file"],
                }),
                code_runner_no_pin: true,
                ..
            })
        ));
        let cargo = lookup("cargo").unwrap();
        assert!(cargo.code_runner_no_pin());
        assert!(!subcommand(cargo, "test").unwrap().code_runner_no_pin());
        let pipx = lookup("pipx").unwrap();
        assert!(pipx.code_runner_no_pin());
        assert!(subcommand(pipx, "run").unwrap().code_runner_no_pin());

        // 4. ConditionalRunner: find, git, sed have triggers only (no flag tables)
        for name in ["find", "git", "sed"] {
            let t = lookup(name).unwrap();
            assert!(t.flags().is_empty(), "`{name}` must have no FlagSpec table");
            assert!(matches!(t.kind, ToolRowKind::ConditionalRunner(_)));
        }
        if let ToolRowKind::ConditionalRunner(sed) = lookup("sed").unwrap().kind {
            assert!(
                sed.triggers
                    .contains(&RunnerTrigger::ScriptCommands(&['e', 'w', 'r']))
            );
            assert!(sed.triggers.contains(&RunnerTrigger::ProgramFileFlag {
                flag: "-f",
                pin: ProgramPin::FlagValue,
            }));
        }
        if let ToolRowKind::ConditionalRunner(find) = lookup("find").unwrap().kind {
            for f in ["-exec", "-execdir", "-ok", "-okdir"] {
                assert!(find.triggers.contains(&RunnerTrigger::Flag(f)));
            }
        }
        if let ToolRowKind::ConditionalRunner(git_r) = git.kind {
            for f in ["-c", "--config-env", "--exec-path"] {
                assert!(git_r.triggers.contains(&RunnerTrigger::Flag(f)));
            }
            assert!(
                git_r
                    .triggers
                    .contains(&RunnerTrigger::Subcommand("merge-index"))
            );
            assert!(
                git_r
                    .triggers
                    .contains(&RunnerTrigger::Subcommand("filter-branch"))
            );
            assert!(git_r.triggers.contains(&RunnerTrigger::SubcommandWithFlag {
                subcommand: "diff",
                flag: "--ext-diff",
            }));
        }

        // 5. DerivedDestinationWriter: cp (-R/-r/-a), mv, rsync, tar (-x), unzip, git clone/checkout
        assert!(matches!(
            lookup("cp").unwrap().kind,
            ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
                trigger: DerivedDestinationTrigger::Flags(fs),
            }) if fs.contains(&"-R") && fs.contains(&"-r") && fs.contains(&"-a")
        ));
        assert!(matches!(
            lookup("mv").unwrap().kind,
            ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
                trigger: DerivedDestinationTrigger::WhenSourceIsDir,
            })
        ));
        assert!(matches!(
            lookup("rsync").unwrap().kind,
            ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
                trigger: DerivedDestinationTrigger::Always,
            })
        ));
        assert!(matches!(
            lookup("tar").unwrap().kind,
            ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
                trigger: DerivedDestinationTrigger::Flags(fs),
            }) if fs.contains(&"-x") && fs.contains(&"--extract") && fs.contains(&"--get")
        ));
        assert!(matches!(
            lookup("unzip").unwrap().kind,
            ToolRowKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
                trigger: DerivedDestinationTrigger::Always,
            })
        ));
        for sub in ["clone", "checkout"] {
            assert!(matches!(
                subcommand(git, sub).unwrap().kind,
                SubcommandKind::DerivedDestinationWriter(DerivedDestinationWriterRow {
                    trigger: DerivedDestinationTrigger::Always,
                })
            ));
        }

        // 6. Removed tools are unknown by design
        for removed in [
            "patch", "codesign", "ag", "ack", "rm", "ln", "sort", "curl", "sudo",
        ] {
            assert!(
                lookup(removed).is_none(),
                "`{removed}` must not be in TOOLS"
            );
            assert!(
                lookup_outside_model(removed).is_none(),
                "`{removed}` must not be in OUTSIDE_MODEL"
            );
            assert!(
                lookup_unknown_by_design(removed).is_some(),
                "`{removed}` must be in UNKNOWN_BY_DESIGN"
            );
        }
    }

    #[test]
    fn markdown_renders_kinds_triggers_and_unknown_by_design() {
        let md = render_markdown();
        assert!(md.contains("## 1. `HomeReadOnly` rows"));
        assert!(md.contains("## 2. `Search` rows"));
        assert!(md.contains("## 3. `Wrapper` and `NestedShell` rows"));
        assert!(md.contains("## 4. `CodeRunner` rows"));
        assert!(md.contains("## 5. `ConditionalRunner` rows"));
        assert!(md.contains("## 6. `DerivedDestinationWriter` rows"));
        assert!(md.contains("## Outside the model (`OUTSIDE_MODEL`)"));
        assert!(md.contains("## Unknown tools by design (`UNKNOWN_BY_DESIGN`)"));
        assert!(md.contains("| `patch` | `words::WRITERS` |"));
        assert!(md.contains("| `codesign` | `words::READERS` |"));
        assert!(md.contains("script commands `e`, `w`, `r`"));
        assert!(md.contains("program file `-f` (pin: `FlagValue`)"));
        assert!(md.contains("flag `-exec`"));
    }

    #[test]
    fn tool_table_markdown_matches_doc() {
        let doc_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/contracts/m1-policy-rev4-tools.md");
        let rendered = render_markdown();
        if std::env::var_os("UPDATE_TOOL_TABLE").is_some_and(|v| v == "1") {
            std::fs::write(&doc_path, &rendered)
                .unwrap_or_else(|e| panic!("failed writing {}: {e}", doc_path.display()));
            return;
        }
        let existing = std::fs::read_to_string(&doc_path).unwrap_or_else(|e| {
            panic!(
                "failed reading {} ({e}); regenerate with: env UPDATE_TOOL_TABLE=1 cargo test -p atrium-core tools",
                doc_path.display()
            )
        });
        assert_eq!(
            existing, rendered,
            "docs/contracts/m1-policy-rev4-tools.md is out of date; regenerate with: env UPDATE_TOOL_TABLE=1 cargo test -p atrium-core tools"
        );
    }
}
