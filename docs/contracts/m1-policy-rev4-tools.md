# Policy engine rev 4: normative tool table (annex to §6, D-141)

Generated from `crates/atrium-core/src/policy/tools.rs`. Do not edit by hand; regenerate with `env UPDATE_TOOL_TABLE=1 cargo test -p atrium-core tools`.

**D-141 structure — six row kinds plus unknown-tool fallback (§4, §6):**
- **`HomeReadOnly`:** tools and `git` subcommands in `HOME_READONLY_COMMANDS` (without a search flag table). Uses `AnyExceptForbidden` mirroring `dev`'s `forbidden_flag` matching (short clusters and long abbreviations of `>= 3` chars including `--`). Every word is a candidate `Path` (`ReadWrite`, no operand relaxations), and a forbidden flag **only** removes Home read-only eligibility (never makes the unit `Unread` on its own).
- **`Search`:** `rg` and the `grep` family, keeping `dev`'s flag tables (listed flags only), the pattern operand (§11 item 9), modeled filter dialects and case rules, unsupported filters as `Unread`, and recursion / link-following flags with the §11 item 15 toggle.
- **`Wrapper` and `NestedShell`:** §4's closed wrapper forms and `sh`/`bash`/`dash` nested shells.
- **`CodeRunner`:** always `Unread`, naming its inline-code location or pinned program (`Unread (program)`, §11 item 8), with `code_runner_no_pin` per §7 / §11 item 4.
- **`ConditionalRunner`:** unknown-tool treatment unless a listed trigger fires (`find`, `git`, `sed`), making the unit `Unread` (or pinnable `Unread (program)` for `sed -f`/`--file`). Under D-233 `find` and `git` also have closed lists (§7): an unlisted primary, option or `git` subcommand is `Unread`.
- **`DerivedDestinationWriter`:** `cp` (`-R`/`-r`/`-a`), `mv`, `rsync`, `tar` (`-x`), `unzip`, `git clone`, `git checkout`. When triggered, the writer itself is `Unread(DerivedDestinations)` (§11 item 10) while every word stays a candidate `Path` (`ReadWrite`). Without a trigger, the unit receives unknown-tool treatment. D-233 adds `patch`, `wget`, `curl -O`, `git apply`/`am`/`restore`/`switch`/`worktree` (§8).
- **Closed option lists (D-230, D-231, D-233):** every program row's options are listed (§7); anything else makes the unit `Unread`.
- **Every other tool** (including **Unknown tools by design** below) is an **unknown tool** (§4): every word is a candidate `Path` (`ReadWrite`) for hard-deny, store, and self-protection checks, the unit is a possible writer (§5), and it is never Home-eligible.
- **Outside the model (`OUTSIDE_MODEL`):** non-§4 shells, non-§4 wrappers, shell reserved words, and `pushd`/`popd` always make their unit `Unread`.

## 1. `HomeReadOnly` rows

| Command | Kind | Platforms | Forbidden flags (Home only) | Only args (Home only) | Git checks | Changes default (§11) |
|---|---|---|---|---|---|---|
| `ls` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `pwd` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `cat` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `head` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `tail` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `wc` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `file` | `HomeReadOnly` | Linux, macOS | `-C`, `--compile`, `-m`, `--magic-file`, `-f`, `--files-from` | — | — | — |
| `stat` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `du` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `df` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `which` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `uname` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `date` | `HomeReadOnly` | Linux, macOS | `-s`, `--set`, `-f`, `--file` | — | — | — |
| `whoami` | `HomeReadOnly` | Linux, macOS | — | — | — | — |
| `tree` | `HomeReadOnly` | Linux, macOS | `-o`, `--output`, `-R` | — | — | — |
| `git status` | `HomeReadOnly` | Linux, macOS | `--output`, `--ext-diff`, `--exec-path`, `--config-env`, `-c` | — | wildcard pathspec → Unread | §11 item 10 |
| `git log` | `HomeReadOnly` | Linux, macOS | `--output`, `--ext-diff`, `--exec-path`, `--config-env`, `-c` | — | CR-12 git-cred-select; wildcard pathspec → Unread | §11 item 10 |
| `git diff` | `HomeReadOnly` | Linux, macOS | `--output`, `--ext-diff`, `--exec-path`, `--config-env`, `-c` | — | CR-12 git-cred-select; wildcard pathspec → Unread | §11 item 10 |
| `git show` | `HomeReadOnly` | Linux, macOS | `--output`, `--ext-diff`, `--exec-path`, `--config-env`, `-c` | — | CR-12 git-cred-select; wildcard pathspec → Unread | §11 item 10 |
| `git branch` | `HomeReadOnly` | Linux, macOS | `--output`, `--ext-diff`, `--exec-path`, `--config-env`, `-c` | `-a`, `--all`, `-r`, `--remotes`, `-v`, `-vv`, `--verbose`, `--list`, `-l`, `--show-current` | — | — |
| `git rev-parse` | `HomeReadOnly` | Linux, macOS | `--output`, `--ext-diff`, `--exec-path`, `--config-env`, `-c` | — | — | — |
| `git ls-files` | `HomeReadOnly` | Linux, macOS | `--output`, `--ext-diff`, `--exec-path`, `--config-env`, `-c` | — | wildcard pathspec → Unread | §11 item 10 |

## 2. `Search` rows

| Tool | Kind | Platforms | Flags | Filter dialect | Recursion | Default links | Home read-only | Changes default (§11) |
|---|---|---|---|---|---|---|---|---|
| `rg` | `Search` | Linux, macOS | 83 listed flags (53 bool, 30 value; see flag table below) | `RgGlob` | always | root=Y, below=N | Yes (forbids --pre, --pre-glob, -z, --search-zip, --hostname-bin, -f, --file) [recursive] [allows followed search (§11 item 15)] | §11 item 2; §11 item 9; §11 item 15 |
| `grep` | `Search` | Linux, macOS | 56 listed flags (40 bool, 16 value; see flag table below) | `GrepInclude` | with flags (`-r`/`-R`/`-d`) | root=Y, below=N | Yes (forbids -f, --file) [recursive w/ flags] [allows followed search (§11 item 15)] | §11 item 2; §11 item 9; §11 item 15 |
| `egrep` | `Search` | Linux, macOS | 56 listed flags (40 bool, 16 value; see flag table below) | `GrepInclude` | with flags (`-r`/`-R`/`-d`) | root=Y, below=N | No | §11 item 2; §11 item 9 |
| `fgrep` | `Search` | Linux, macOS | 56 listed flags (40 bool, 16 value; see flag table below) | `GrepInclude` | with flags (`-r`/`-R`/`-d`) | root=Y, below=N | No | §11 item 2; §11 item 9 |
| `zgrep` | `Search` | Linux, macOS | 56 listed flags (40 bool, 16 value; see flag table below) | `GrepInclude` | with flags (`-r`/`-R`/`-d`) | root=Y, below=N | No | §11 item 2; §11 item 9 |
| `ggrep` | `Search` | Linux, macOS | 56 listed flags (40 bool, 16 value; see flag table below) | `GrepInclude` | with flags (`-r`/`-R`/`-d`) | root=Y, below=N | No | §11 item 2; §11 item 9 |
| `rgrep` | `Search` | Linux, macOS | 56 listed flags (40 bool, 16 value; see flag table below) | `GrepInclude` | always | root=Y, below=N | No | §11 item 2; §11 item 9 |

## 3. `Wrapper` and `NestedShell` rows

### `Wrapper` (§4)

| Tool | Kind | Platforms | Wrapper | Allowed flags | `--` allowed | Wrapper operands | Changes default (§11) |
|---|---|---|---|---|---|---|---|
| `command` | `Wrapper` | Linux, macOS | `Command` | none (any flag → Unread) | Yes | — | §11 item 10 |
| `exec` | `Wrapper` | Linux, macOS | `Exec` | none (any flag → Unread) | No | — | §11 item 10 |
| `nice` | `Wrapper` | Linux, macOS | `Nice` | `-n` (Text) | No | — | §11 item 9; §11 item 10 |
| `timeout` | `Wrapper` | Linux, macOS | `Timeout` | `-s` (Text), `-k` (Text) | No | [0] Text | §11 item 9; §11 item 10 |
| `time` | `Wrapper` | Linux, macOS | `Time` | none (any flag → Unread) | No | — | §11 item 10 |
| `env` | `Wrapper` | Linux, macOS | `Env` | none (any flag → Unread) | No | — | §11 item 2; §11 item 10 |

### `NestedShell` (§4)

| Tool | Kind | Platforms | Allowed flags | Script pin (§11 item 8) | Unpinned prefix invalid (§11 item 4) | Changes default (§11) |
|---|---|---|---|---|---|---|
| `sh` | `NestedShell` | Linux, macOS | `-e`, `-u`, `-x`, `-c` (Code) [runs-code] | `FirstOperand` | Yes | §11 item 2; §11 item 4; §11 item 8 |
| `bash` | `NestedShell` | Linux, macOS | `-e`, `-u`, `-x`, `-c` (Code) [runs-code] | `FirstOperand` | Yes | §11 item 2; §11 item 4; §11 item 8 |
| `dash` | `NestedShell` | Linux, macOS | `-e`, `-u`, `-x`, `-c` (Code) [runs-code] | `FirstOperand` | Yes | §11 item 2; §11 item 4; §11 item 8 |

## 4. `CodeRunner` rows

| Command | Kind | Platforms | Inline code | Program pin (§11 item 8) | Unpinned prefix invalid (§11 item 4) | Changes default (§11) |
|---|---|---|---|---|---|---|
| `awk` | `CodeRunner` | Linux, macOS | operand `[0]` | FlagValue (`-f`/`--file`) | Yes | §11 item 4; §11 item 8 |
| `gawk` | `CodeRunner` | Linux, macOS | operand `[0]` | FlagValue (`-f`/`--file`) | Yes | §11 item 4; §11 item 8 |
| `mawk` | `CodeRunner` | Linux, macOS | operand `[0]` | FlagValue (`-f`/`--file`) | Yes | §11 item 4; §11 item 8 |
| `perl` | `CodeRunner` | Linux, macOS | `-e`, `-E` | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `python` | `CodeRunner` | Linux, macOS | `-c`, `-m` | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `python3` | `CodeRunner` | Linux, macOS | `-c`, `-m` | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `node` | `CodeRunner` | Linux, macOS | `-e`, `--eval`, `-p`, `--print` | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `ruby` | `CodeRunner` | Linux, macOS | `-e` | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `eval` | `CodeRunner` | Linux, macOS | operands `[0..]` | — | Yes | §11 item 4 |
| `xargs` | `CodeRunner` | Linux, macOS | operands `[0..]` | — | Yes | §11 item 4 |
| `source` | `CodeRunner` | Linux, macOS | — | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `.` | `CodeRunner` | Linux, macOS | — | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `npx` | `CodeRunner` | Linux, macOS | — | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `cargo` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | Yes | §11 item 4; §11 item 8 |
| `cargo test` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | No | §11 item 8 |
| `cargo build` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | No | §11 item 8 |
| `cargo run` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | No | §11 item 8 |
| `cargo check` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | No | §11 item 8 |
| `cargo bench` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | No | §11 item 8 |
| `cargo doc` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | No | §11 item 8 |
| `cargo clippy` | `CodeRunner` | Linux, macOS | — | CommandAndSubcommand | No | §11 item 8 |
| `pipx` | `CodeRunner` | Linux, macOS | — | — | Yes | §11 item 4 |
| `pipx run` | `CodeRunner` | Linux, macOS | — | FirstOperand | Yes | §11 item 4; §11 item 8 |
| `ssh` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `mosh` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `autossh` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `nsenter` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `unshare` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `docker` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `podman` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `nerdctl` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `kubectl` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `oc` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `lxc` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `incus` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `machinectl` | `CodeRunner` | Linux | operands `[1..]` | — | Yes | §11 item 4 |
| `systemd-run` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `systemd-nspawn` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `firejail` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `bwrap` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `flatpak-spawn` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `toolbox` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `distrobox` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `distrobox-enter` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `multipass` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `vagrant` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `limactl` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `colima` | `CodeRunner` | Linux, macOS | operands `[1..]` | — | Yes | §11 item 4 |
| `su` | `CodeRunner` | Linux, macOS | operands `[0..]` | — | Yes | — |
| `runuser` | `CodeRunner` | Linux | operands `[1..]` | — | Yes | §11 item 4 |
| `setpriv` | `CodeRunner` | Linux | operands `[0..]` | — | Yes | §11 item 4 |
| `parallel` | `CodeRunner` | Linux, macOS | operands `[0..]` | — | Yes | §11 item 4 |

## 5. `ConditionalRunner` rows

| Tool | Kind | Platforms | Triggers (make unit Unread) | Unpinned prefix invalid (§11 item 4) | Changes default (§11) |
|---|---|---|---|---|---|
| `find` | `ConditionalRunner` | Linux, macOS | flag `-exec`; flag `-execdir`; flag `-ok`; flag `-okdir` | Yes | §11 item 4 |
| `git` | `ConditionalRunner` | Linux, macOS | flag `-c`; flag `--config-env`; flag `--exec-path`; subcommand `merge-index`; subcommand `filter-branch`; `bisect run`; `rebase -x`; `rebase --exec`; `submodule foreach`; `difftool -x`; `difftool --tool-cmd`; `mergetool -x`; `mergetool --tool-cmd`; `diff --ext-diff`; `push --receive-pack`; `push --exec` | Yes | §11 item 4 |
| `sed` | `ConditionalRunner` | Linux, macOS | script commands `e`, `w`, `r`; program file `-f` (pin: `FlagValue`); program file `--file` (pin: `FlagValue`) | Yes | §11 item 4; §11 item 8 |

## 6. `DerivedDestinationWriter` rows

| Command | Kind | Platforms | Trigger | Changes default (§11) |
|---|---|---|---|---|
| `git clone` | `DerivedDestinationWriter` | Linux, macOS | always | §11 item 10 |
| `git checkout` | `DerivedDestinationWriter` | Linux, macOS | always | §11 item 10 |
| `cp` | `DerivedDestinationWriter` | Linux, macOS | `-R`, `-r`, `-a`, `--recursive`, `--archive` | §11 item 10 |
| `mv` | `DerivedDestinationWriter` | Linux, macOS | when source is a directory | §11 item 10 |
| `rsync` | `DerivedDestinationWriter` | Linux, macOS | always | §11 item 10 |
| `tar` | `DerivedDestinationWriter` | Linux, macOS | `-x`, `--extract`, `--get` | §11 item 10 |
| `unzip` | `DerivedDestinationWriter` | Linux, macOS | always | §11 item 10 |

## 7. Closed option lists (D-230, D-231, D-233)

Every program row has a closed list of portable, inert options (D-231): an option that is not listed (or that a list marks Unread) makes its unit `Unread`, a non-rememberable Ask in every setting but FullAccess (D-223, D-P003). P3, P2 and `dev` read the same lists (`v4/tools/options.rs`). The `Search`, `Wrapper` and `NestedShell` rows keep their flag tables (below); a `CodeRunner` is always `Unread`.

### `tar` / `bsdtar` / `gtar` (30 listed options)

Reading: short options cluster; long names whole; old-style key bundle. Writes its archive with: `-c`, `-r`, `-u`, `--delete`. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-c` | `--create` | flag |
| `-r` | `--append` | flag |
| `-t` | `--list` | flag |
| `-u` | `--update` | flag |
| `-x` | `--extract` | flag |
| — | `--delete` | flag |
| `-z` | `--gzip` | flag |
| `-j` | `--bzip2` | flag |
| `-J` | `--xz` | flag |
| `-v` | `--verbose` | flag |
| `-k` | `--keep-old-files` | flag |
| — | `--keep-newer-files` | flag |
| `-m` | — | flag |
| `-p` | `--preserve-permissions` | flag |
| — | `--same-owner` | flag |
| — | `--no-same-owner` | flag |
| — | `--numeric-owner` | flag |
| `-O` | `--to-stdout` | flag |
| — | `--no-recursion` | flag |
| — | `--one-file-system` | flag |
| — | `--exclude-vcs` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| `-f` | `--file` | value: ReadWrite path |
| `-C` | `--directory` | value: BaseDir (Unread) |
| `-b` | — | value: Text |
| `-X` | `--exclude-from` | value: Read path |
| — | `--exclude` | value: Text |
| — | `--format` | value: Text |
| — | `--strip-components` | value: Text |

### `zip` (15 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-r` | `--recurse-paths` | flag |
| `-q` | `--quiet` | flag |
| — | `--junk-paths` | flag |
| `-y` | `--symlinks` | flag |
| `-X` | `--no-extra` | flag |
| `-0` | — | flag |
| `-1` | — | flag |
| `-2` | — | flag |
| `-3` | — | flag |
| `-4` | — | flag |
| `-5` | — | flag |
| `-6` | — | flag |
| `-7` | — | flag |
| `-8` | — | flag |
| `-9` | — | flag |

### `unzip` (9 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-l` | — | flag |
| `-t` | — | flag |
| `-v` | — | flag |
| `-q` | — | flag |
| `-o` | — | flag |
| `-n` | — | flag |
| `-j` | — | flag |
| `-p` | — | flag |
| `-d` | — | value: Dest folder |

### `diff` (45 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--text` | flag |
| `-b` | `--ignore-space-change` | flag |
| `-B` | `--ignore-blank-lines` | flag |
| `-c` | — | flag |
| `-d` | `--minimal` | flag |
| `-e` | `--ed` | flag |
| `-E` | `--ignore-tab-expansion` | flag |
| `-i` | `--ignore-case` | flag |
| `-n` | `--rcs` | flag |
| `-N` | `--new-file` | flag |
| `-p` | `--show-c-function` | flag |
| `-q` | `--brief` | flag |
| `-r` | `--recursive` | flag |
| `-s` | `--report-identical-files` | flag |
| `-t` | `--expand-tabs` | flag |
| `-T` | `--initial-tab` | flag |
| `-u` | — | flag |
| `-w` | `--ignore-all-space` | flag |
| `-y` | `--side-by-side` | flag |
| — | `--normal` | flag |
| — | `--left-column` | flag |
| — | `--suppress-common-lines` | flag |
| — | `--suppress-blank-empty` | flag |
| — | `--no-dereference` | flag |
| — | `--unidirectional-new-file` | flag |
| — | `--ignore-file-name-case` | flag |
| — | `--no-ignore-file-name-case` | flag |
| — | `--strip-trailing-cr` | flag |
| — | `--speed-large-files` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| — | `--context` | optional value, attached or after `=` only: Text |
| — | `--unified` | optional value, attached or after `=` only: Text |
| `-C` | — | value: Text |
| `-U` | — | value: Text |
| `-D` | `--ifdef` | value: Text |
| `-F` | `--show-function-line` | value: Text |
| `-I` | `--ignore-matching-lines` | value: Text |
| `-L` | `--label` | value: Text |
| `-S` | `--starting-file` | value: Text |
| `-W` | `--width` | value: Text |
| `-x` | `--exclude` | value: Text |
| `-X` | `--exclude-from` | value: Read path |
| — | `--tabsize` | value: Text |
| — | `--horizon-lines` | value: Text |

### `du` (21 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--all` | flag |
| — | `--apparent-size` | flag |
| `-b` | `--bytes` | flag |
| `-c` | `--total` | flag |
| `-h` | `--human-readable` | flag |
| — | `--si` | flag |
| — | `--inodes` | flag |
| `-k` | — | flag |
| `-m` | — | flag |
| `-l` | `--count-links` | flag |
| `-P` | `--no-dereference` | flag |
| `-0` | `--null` | flag |
| `-s` | `--summarize` | flag |
| `-x` | `--one-file-system` | flag |
| `-g` | — | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| `-d` | `--max-depth` | value: Text |
| `-t` | `--threshold` | value: Text |
| — | `--exclude` | value: Text |
| `-X` | `--exclude-from` | value: Read path |

### `wc` (8 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-c` | `--bytes` | flag |
| `-m` | `--chars` | flag |
| `-l` | `--lines` | flag |
| `-L` | `--max-line-length` | flag |
| `-w` | `--words` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| — | `--total` | value: Text |

### `cp` (26 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--archive` | flag |
| — | `--attributes-only` | flag |
| `-d` | — | flag |
| `-f` | `--force` | flag |
| `-i` | `--interactive` | flag |
| `-l` | `--link` | flag |
| `-n` | `--no-clobber` | flag |
| `-P` | `--no-dereference` | flag |
| `-p` | — | flag |
| `-R` | `--recursive` | flag |
| `-r` | — | flag |
| — | `--remove-destination` | flag |
| — | `--strip-trailing-slashes` | flag |
| `-T` | `--no-target-directory` | flag |
| `-u` | — | flag |
| `-v` | `--verbose` | flag |
| `-x` | `--one-file-system` | flag |
| — | `--debug` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| — | `--preserve` | optional value, attached or after `=` only: Text |
| — | `--reflink` | optional value, attached or after `=` only: Text |
| — | `--update` | optional value, attached or after `=` only: Text |
| — | `--no-preserve` | value: Text |
| — | `--sparse` | value: Text |
| `-t` | `--target-directory` | value: Dest folder |

### `mv` (13 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-f` | `--force` | flag |
| `-i` | `--interactive` | flag |
| `-n` | `--no-clobber` | flag |
| — | `--no-copy` | flag |
| — | `--strip-trailing-slashes` | flag |
| `-T` | `--no-target-directory` | flag |
| `-u` | — | flag |
| `-v` | `--verbose` | flag |
| — | `--debug` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| — | `--update` | optional value, attached or after `=` only: Text |
| `-t` | `--target-directory` | value: Dest folder |

### `ln` (12 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-f` | `--force` | flag |
| `-i` | `--interactive` | flag |
| `-n` | `--no-dereference` | flag |
| `-P` | `--physical` | flag |
| `-r` | `--relative` | listed, makes the unit Unread |
| `-s` | `--symbolic` | flag |
| `-T` | `--no-target-directory` | flag |
| `-v` | `--verbose` | flag |
| `-h` | — | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| `-t` | `--target-directory` | value: Dest folder |

### `install` (13 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-C` | `--compare` | flag |
| `-c` | — | flag |
| `-d` | `--directory` | flag |
| `-p` | `--preserve-timestamps` | flag |
| — | `--no-target-directory` | flag |
| `-v` | `--verbose` | flag |
| — | `--debug` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| `-g` | `--group` | value: Text |
| `-m` | `--mode` | value: Text |
| `-o` | `--owner` | value: Text |
| `-t` | `--target-directory` | value: Dest folder |

### `sort` (30 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-b` | `--ignore-leading-blanks` | flag |
| `-d` | `--dictionary-order` | flag |
| `-f` | `--ignore-case` | flag |
| `-g` | `--general-numeric-sort` | flag |
| `-h` | `--human-numeric-sort` | flag |
| `-i` | `--ignore-nonprinting` | flag |
| `-M` | `--month-sort` | flag |
| `-n` | `--numeric-sort` | flag |
| `-R` | `--random-sort` | flag |
| `-r` | `--reverse` | flag |
| `-V` | `--version-sort` | flag |
| `-c` | — | flag |
| `-C` | — | flag |
| `-m` | `--merge` | flag |
| `-s` | `--stable` | flag |
| `-u` | `--unique` | flag |
| `-z` | `--zero-terminated` | flag |
| — | `--debug` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| — | `--check` | optional value, attached or after `=` only: Text |
| `-k` | `--key` | value: Text |
| `-t` | `--field-separator` | value: Text |
| `-o` | `--output` | value: Write path |
| `-S` | `--buffer-size` | value: Text |
| `-T` | `--temporary-directory` | value: Write path |
| — | `--sort` | value: Text |
| — | `--batch-size` | value: Text |
| — | `--parallel` | value: Text |
| — | `--random-source` | value: Read path |

### `patch` (26 listed options)

Reading: short options cluster; long names whole. `DerivedDestinations`: always. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| — | `--no-backup-if-mismatch` | flag |
| `-c` | `--context` | flag |
| — | `--dry-run` | flag |
| `-E` | `--remove-empty-files` | flag |
| `-f` | `--force` | flag |
| `-l` | `--ignore-whitespace` | flag |
| `-n` | `--normal` | flag |
| `-N` | `--forward` | flag |
| `-R` | `--reverse` | flag |
| `-s` | `--quiet` | flag |
| — | `--silent` | flag |
| `-t` | `--batch` | flag |
| `-T` | `--set-time` | flag |
| `-Z` | `--set-utc` | flag |
| `-u` | `--unified` | flag |
| — | `--verbose` | flag |
| — | `--posix` | flag |
| — | `--help` | flag |
| `-v` | `--version` | flag |
| `-d` | `--directory` | value: BaseDir (Unread) |
| `-D` | `--ifdef` | value: Text |
| `-F` | `--fuzz` | value: Text |
| `-i` | `--input` | value: Read path |
| `-o` | `--output` | value: Write path |
| `-p` | `--strip` | value: Text |
| `-r` | `--reject-file` | value: Write path |

### `rsync` (57 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-v` | `--verbose` | flag |
| `-q` | `--quiet` | flag |
| `-c` | `--checksum` | flag |
| `-a` | `--archive` | flag |
| `-r` | `--recursive` | flag |
| `-u` | `--update` | flag |
| `-l` | `--links` | flag |
| — | `--safe-links` | flag |
| `-H` | `--hard-links` | flag |
| `-p` | `--perms` | flag |
| `-o` | `--owner` | flag |
| `-g` | `--group` | flag |
| `-D` | — | flag |
| — | `--devices` | flag |
| — | `--specials` | flag |
| `-t` | `--times` | flag |
| `-O` | `--omit-dir-times` | flag |
| `-n` | `--dry-run` | flag |
| `-W` | `--whole-file` | flag |
| `-x` | `--one-file-system` | flag |
| — | `--existing` | flag |
| — | `--ignore-existing` | flag |
| — | `--delete` | flag |
| `-m` | `--prune-empty-dirs` | flag |
| — | `--numeric-ids` | flag |
| `-I` | `--ignore-times` | flag |
| — | `--size-only` | flag |
| `-z` | `--compress` | flag |
| — | `--stats` | flag |
| `-h` | `--human-readable` | flag |
| — | `--progress` | flag |
| — | `--partial` | flag |
| `-P` | — | flag |
| `-i` | `--itemize-changes` | flag |
| `-S` | `--sparse` | flag |
| — | `--mkpath` | flag |
| — | `--no-perms` | flag |
| — | `--no-owner` | flag |
| — | `--no-group` | flag |
| — | `--no-times` | flag |
| — | `--no-links` | flag |
| — | `--help` | flag |
| `-V` | `--version` | flag |
| — | `--exclude` | value: Text |
| — | `--include` | value: Text |
| — | `--exclude-from` | value: Read path |
| — | `--include-from` | value: Read path |
| — | `--chmod` | value: Text |
| — | `--max-size` | value: Text |
| — | `--min-size` | value: Text |
| — | `--bwlimit` | value: Text |
| — | `--timeout` | value: Text |
| — | `--compress-level` | value: Text |
| — | `--info` | value: Text |
| — | `--debug` | value: Text |
| — | `--out-format` | value: Text |
| — | `--log-file` | value: Write path |

### `tree` (46 listed options)

Reading: short options cluster; long names whole; each value letter takes the next word. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-o` | — | value: Write path; makes the unit Unread |
| — | `--output` | value: Write path; makes the unit Unread |
| `-a` | — | flag |
| `-d` | — | flag |
| `-f` | — | flag |
| `-i` | — | flag |
| `-x` | — | flag |
| `-p` | — | flag |
| `-s` | — | flag |
| `-h` | — | flag |
| `-u` | — | flag |
| `-g` | — | flag |
| `-D` | — | flag |
| `-F` | — | flag |
| `-q` | — | flag |
| `-N` | — | flag |
| `-Q` | — | flag |
| `-C` | — | flag |
| `-n` | — | flag |
| `-A` | — | flag |
| `-S` | — | flag |
| `-J` | — | flag |
| `-v` | — | flag |
| `-t` | — | flag |
| `-r` | — | flag |
| `-c` | — | flag |
| `-U` | — | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| — | `--noreport` | flag |
| — | `--inodes` | flag |
| — | `--device` | flag |
| — | `--dirsfirst` | flag |
| — | `--prune` | flag |
| — | `--matchdirs` | flag |
| — | `--ignore-case` | flag |
| — | `--du` | flag |
| — | `--si` | flag |
| `-L` | — | value: Text |
| `-P` | — | value: Text |
| `-I` | — | value: Text |
| `-T` | — | value: Text |
| — | `--charset` | value: Text |
| — | `--filelimit` | value: Text |
| — | `--timefmt` | value: Text |
| — | `--sort` | value: Text |

### `ls` (48 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--all` | flag |
| `-A` | `--almost-all` | flag |
| `-b` | `--escape` | flag |
| `-C` | — | flag |
| `-c` | — | flag |
| `-d` | `--directory` | flag |
| `-f` | — | flag |
| `-F` | — | flag |
| `-h` | `--human-readable` | flag |
| `-i` | `--inode` | flag |
| `-k` | `--kibibytes` | flag |
| `-l` | — | flag |
| `-m` | — | flag |
| `-n` | `--numeric-uid-gid` | flag |
| `-p` | `--file-type` | flag |
| `-q` | `--hide-control-chars` | flag |
| `-R` | `--recursive` | flag |
| `-r` | `--reverse` | flag |
| `-S` | `--size` | flag |
| `-s` | — | flag |
| `-t` | — | flag |
| `-u` | — | flag |
| `-x` | — | flag |
| `-1` | — | flag |
| — | `--author` | flag |
| — | `--full-time` | flag |
| — | `--group-directories-first` | flag |
| — | `--ignore-backups` | flag |
| — | `--literal` | flag |
| — | `--show-control-chars` | flag |
| — | `--si` | flag |
| — | `--zero` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| — | `--classify` | optional value, attached or after `=` only: Text |
| — | `--color` | optional value, attached or after `=` only: Text |
| — | `--hyperlink` | optional value, attached or after `=` only: Text |
| — | `--block-size` | value: Text |
| — | `--format` | value: Text |
| — | `--hide` | value: Text |
| — | `--ignore` | value: Text |
| — | `--indicator-style` | value: Text |
| — | `--quoting-style` | value: Text |
| — | `--sort` | value: Text |
| — | `--tabsize` | value: Text |
| — | `--time` | value: Text |
| — | `--time-style` | value: Text |
| — | `--width` | value: Text |

### `pwd` (4 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-L` | — | flag |
| `-P` | — | flag |
| — | `--help` | flag |
| — | `--version` | flag |

### `cat` (12 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-A` | `--show-all` | flag |
| `-b` | `--number-nonblank` | flag |
| `-e` | — | flag |
| `-E` | `--show-ends` | flag |
| `-n` | `--number` | flag |
| `-s` | `--squeeze-blank` | flag |
| `-t` | — | flag |
| `-T` | `--show-tabs` | flag |
| `-u` | — | flag |
| `-v` | `--show-nonprinting` | flag |
| — | `--help` | flag |
| — | `--version` | flag |

### `head` (18 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-n` | `--lines` | value: Text |
| `-c` | `--bytes` | value: Text |
| `-q` | `--quiet` | flag |
| — | `--silent` | flag |
| `-v` | `--verbose` | flag |
| `-z` | `--zero-terminated` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| `-0` | — | flag |
| `-1` | — | flag |
| `-2` | — | flag |
| `-3` | — | flag |
| `-4` | — | flag |
| `-5` | — | flag |
| `-6` | — | flag |
| `-7` | — | flag |
| `-8` | — | flag |
| `-9` | — | flag |

### `tail` (19 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-n` | `--lines` | value: Text |
| `-c` | `--bytes` | value: Text |
| `-f` | — | flag |
| `-q` | `--quiet` | flag |
| — | `--silent` | flag |
| `-v` | `--verbose` | flag |
| `-z` | `--zero-terminated` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| `-0` | — | flag |
| `-1` | — | flag |
| `-2` | — | flag |
| `-3` | — | flag |
| `-4` | — | flag |
| `-5` | — | flag |
| `-6` | — | flag |
| `-7` | — | flag |
| `-8` | — | flag |
| `-9` | — | flag |

### `file` (8 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-b` | `--brief` | flag |
| `-h` | `--no-dereference` | flag |
| `-k` | `--keep-going` | flag |
| — | `--mime` | flag |
| — | `--mime-type` | flag |
| — | `--mime-encoding` | flag |
| — | `--help` | flag |
| — | `--version` | flag |

### `stat` (7 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-c` | — | value: Text |
| — | `--format` | value: Text |
| — | `--printf` | value: Text |
| — | `--terse` | flag |
| — | `--file-system` | flag |
| — | `--help` | flag |
| — | `--version` | flag |

### `df` (18 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--all` | flag |
| `-h` | `--human-readable` | flag |
| `-H` | — | flag |
| — | `--si` | flag |
| `-i` | `--inodes` | flag |
| `-k` | — | flag |
| `-l` | `--local` | flag |
| `-P` | `--portability` | flag |
| — | `--print-type` | flag |
| — | `--total` | flag |
| — | `--sync` | flag |
| — | `--no-sync` | flag |
| — | `--help` | flag |
| — | `--version` | flag |
| `-t` | `--type` | value: Text |
| — | `--exclude-type` | value: Text |
| — | `--block-size` | value: Text |
| — | `--output` | optional value, attached or after `=` only: Text |

### `which` (1 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | — | flag |

### `uname` (11 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--all` | flag |
| `-s` | `--kernel-name` | flag |
| `-n` | `--nodename` | flag |
| `-r` | `--kernel-release` | flag |
| `-v` | `--kernel-version` | flag |
| `-m` | `--machine` | flag |
| `-p` | `--processor` | flag |
| `-i` | `--hardware-platform` | flag |
| `-o` | `--operating-system` | flag |
| — | `--help` | flag |
| — | `--version` | flag |

### `date` (11 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-u` | `--utc` | flag |
| — | `--universal` | flag |
| `-R` | `--rfc-email` | flag |
| `-j` | — | flag |
| `-I` | — | optional value, attached or after `=` only: Text |
| — | `--iso-8601` | optional value, attached or after `=` only: Text |
| — | `--rfc-3339` | value: Text |
| — | `--date` | value: Text |
| — | `--debug` | flag |
| — | `--help` | flag |
| — | `--version` | flag |

### `whoami` (2 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| — | `--help` | flag |
| — | `--version` | flag |

### `curl` (48 listed options)

Reading: short options cluster; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-s` | `--silent` | flag |
| `-S` | `--show-error` | flag |
| `-L` | `--location` | flag |
| `-f` | `--fail` | flag |
| — | `--fail-with-body` | flag |
| — | `--fail-early` | flag |
| `-I` | `--head` | flag |
| `-i` | `--include` | flag |
| `-k` | `--insecure` | flag |
| `-v` | `--verbose` | flag |
| `-#` | `--progress-bar` | flag |
| — | `--no-progress-meter` | flag |
| — | `--compressed` | flag |
| `-g` | `--globoff` | flag |
| `-G` | `--get` | flag |
| `-N` | `--no-buffer` | flag |
| `-4` | `--ipv4` | flag |
| `-6` | `--ipv6` | flag |
| — | `--http1.1` | flag |
| — | `--http2` | flag |
| `-R` | `--remote-time` | flag |
| — | `--path-as-is` | flag |
| — | `--retry-connrefused` | flag |
| — | `--retry-all-errors` | flag |
| — | `--ssl-reqd` | flag |
| — | `--help` | flag |
| `-V` | `--version` | flag |
| `-O` | `--remote-name` | listed, makes the unit Unread |
| `-X` | `--request` | value: Text |
| `-A` | `--user-agent` | value: Text |
| `-e` | `--referer` | value: Text |
| `-m` | `--max-time` | value: Text |
| — | `--connect-timeout` | value: Text |
| — | `--retry` | value: Text |
| — | `--retry-delay` | value: Text |
| — | `--retry-max-time` | value: Text |
| `-r` | `--range` | value: Text |
| — | `--limit-rate` | value: Text |
| `-x` | `--proxy` | value: Text |
| `-u` | `--user` | value: Text |
| — | `--data-raw` | value: Text |
| — | `--form-string` | value: Text |
| `-o` | `--output` | value: Write path |
| `-D` | `--dump-header` | value: Write path |
| `-c` | `--cookie-jar` | value: Write path |
| — | `--trace` | value: Write path |
| — | `--trace-ascii` | value: Write path |
| — | `--stderr` | value: Write path |

### `wget` (31 listed options)

Reading: short options cluster; long names whole. `DerivedDestinations`: unless `-O`, `--output-document`, `--spider`. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-q` | `--quiet` | flag |
| `-v` | `--verbose` | flag |
| — | `--no-verbose` | flag |
| `-n` | — | value: Text |
| `-c` | `--continue` | flag |
| — | `--spider` | flag |
| `-S` | `--server-response` | flag |
| — | `--no-check-certificate` | flag |
| — | `--https-only` | flag |
| `-4` | `--inet4-only` | flag |
| `-6` | `--inet6-only` | flag |
| — | `--show-progress` | flag |
| — | `--no-config` | flag |
| `-h` | `--help` | flag |
| `-V` | `--version` | flag |
| `-O` | `--output-document` | value: Write path |
| `-o` | `--output-file` | value: Write path |
| `-a` | `--append-output` | value: Write path |
| `-t` | `--tries` | value: Text |
| `-T` | `--timeout` | value: Text |
| `-U` | `--user-agent` | value: Text |
| `-w` | `--wait` | value: Text |
| — | `--header` | value: Text |
| — | `--post-data` | value: Text |
| — | `--body-data` | value: Text |
| — | `--method` | value: Text |
| — | `--limit-rate` | value: Text |
| — | `--max-redirect` | value: Text |
| — | `--progress` | value: Text |
| — | `--user` | value: Text |
| — | `--password` | value: Text |

### `git`

**A `git` subcommand without a row below is Unread (`OutsideToolModel`).** The global options come first; the subcommand is the first operand after them, matched ASCII-case-insensitively. A `Derived` subcommand is `Unread(DerivedDestinations)`; a `TreeReader` reads its operands (or the cwd) recursively, following links at the root.

| Subcommand | Model | Option list |
|---|---|---|
| `status` | options | `git status` below |
| `log` | options | `git log` below |
| `show` | options | `git log`'s |
| `diff` | options | `git diff` below |
| `branch` | options | `git branch` below |
| `rev-parse` | options | `git rev-parse` below |
| `ls-files` | options | `git ls-files` below |
| `cat-file` | options | `git cat-file` below |
| `push` | options | `git push` below |
| `add` | options | `git add` below |
| `commit` | options | `git commit` below |
| `fetch` | options | `git fetch` below |
| `archive` | options | `git archive` below |
| `grep` | tree reader | `git grep` below |
| `apply` | `Unread(DerivedDestinations)` | — |
| `am` | `Unread(DerivedDestinations)` | — |
| `restore` | `Unread(DerivedDestinations)` | — |
| `switch` | `Unread(DerivedDestinations)` | — |
| `checkout` | `Unread(DerivedDestinations)` | — |
| `worktree` | `Unread(DerivedDestinations)` | — |
| `clone` | `Unread(DerivedDestinations)` | — |

### `git` global options (23 listed options)

Reading: no clusters; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-P` | `--no-pager` | flag |
| `-v` | `--version` | flag |
| — | `--no-replace-objects` | flag |
| — | `--no-lazy-fetch` | flag |
| — | `--literal-pathspecs` | flag |
| — | `--glob-pathspecs` | flag |
| — | `--noglob-pathspecs` | flag |
| — | `--icase-pathspecs` | flag |
| — | `--no-optional-locks` | flag |
| — | `--no-advice` | flag |
| — | `--html-path` | flag |
| — | `--man-path` | flag |
| — | `--info-path` | flag |
| — | `--exec-path` | listed, makes the unit Unread |
| `-c` | — | value: Text; makes the unit Unread |
| — | `--config-env` | value: Text; makes the unit Unread |
| `-C` | — | value: BaseDir (Unread) |
| — | `--git-dir` | value: BaseDir (Unread) |
| — | `--work-tree` | value: BaseDir (Unread) |
| — | `--super-prefix` | value: BaseDir (Unread) |
| — | `--namespace` | value: Text |
| — | `--list-cmds` | optional value, attached or after `=` only: Text |
| — | `--attr-source` | value: Text; makes the unit Unread |

### `git status` (18 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-s` | `--short` | flag |
| `-b` | `--branch` | flag |
| — | `--show-stash` | flag |
| — | `--long` | flag |
| `-v` | `--verbose` | flag |
| `-z` | — | flag |
| — | `--ahead-behind` | flag |
| — | `--no-ahead-behind` | flag |
| — | `--renames` | flag |
| — | `--no-renames` | flag |
| — | `--no-column` | flag |
| — | `--porcelain` | optional value, attached or after `=` only: Text |
| `-u` | — | optional value, attached or after `=` only: Text |
| — | `--untracked-files` | optional value, attached or after `=` only: Text |
| — | `--ignored` | optional value, attached or after `=` only: Text |
| — | `--ignore-submodules` | optional value, attached or after `=` only: Text |
| — | `--column` | optional value, attached or after `=` only: Text |
| — | `--find-renames` | optional value, attached or after `=` only: Text |

### `git log` (200 listed options)

Reading: short options cluster; long names whole, except the diff options (prefixes, as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| — | `--oneline` | flag |
| — | `--all` | flag |
| — | `--reflog` | flag |
| — | `--first-parent` | flag |
| — | `--merges` | flag |
| — | `--no-merges` | flag |
| — | `--do-walk` | flag |
| — | `--topo-order` | flag |
| — | `--date-order` | flag |
| — | `--author-date-order` | flag |
| — | `--reverse` | flag |
| — | `--graph` | flag |
| — | `--no-decorate` | flag |
| — | `--clear-decorations` | flag |
| — | `--source` | flag |
| — | `--abbrev-commit` | flag |
| — | `--no-abbrev-commit` | flag |
| — | `--full-history` | flag |
| — | `--simplify-merges` | flag |
| — | `--simplify-by-decoration` | flag |
| — | `--dense` | flag |
| — | `--sparse` | flag |
| — | `--boundary` | flag |
| — | `--left-right` | flag |
| — | `--left-only` | flag |
| — | `--right-only` | flag |
| — | `--cherry` | flag |
| — | `--cherry-mark` | flag |
| — | `--cherry-pick` | flag |
| — | `--parents` | flag |
| — | `--children` | flag |
| — | `--relative-date` | flag |
| — | `--log-size` | flag |
| — | `--follow` | flag |
| `-i` | `--regexp-ignore-case` | flag |
| `-E` | `--extended-regexp` | flag |
| `-F` | `--fixed-strings` | flag |
| `-P` | `--perl-regexp` | flag |
| — | `--basic-regexp` | flag |
| — | `--invert-grep` | flag |
| — | `--all-match` | flag |
| — | `--remove-empty` | flag |
| — | `--no-min-parents` | flag |
| — | `--no-max-parents` | flag |
| — | `--use-mailmap` | flag |
| — | `--no-use-mailmap` | flag |
| — | `--mailmap` | flag |
| — | `--no-mailmap` | flag |
| — | `--no-expand-tabs` | flag |
| — | `--no-notes` | flag |
| — | `--standard-notes` | flag |
| — | `--no-standard-notes` | flag |
| — | `--full-diff` | flag |
| — | `--no-diff-merges` | flag |
| — | `--remerge-diff` | flag |
| `-m` | — | flag |
| `-c` | — | flag |
| — | `--cc` | flag |
| — | `--dd` | flag |
| `-t` | — | flag |
| `-r` | — | flag |
| — | `--root` | flag |
| — | `--not` | flag |
| — | `--ignore-missing` | flag |
| — | `--in-commit-order` | flag |
| — | `--show-pulls` | flag |
| — | `--single-worktree` | flag |
| `-g` | `--walk-reflogs` | flag |
| `-4` | — | flag |
| `-5` | — | flag |
| `-6` | — | flag |
| `-7` | — | flag |
| `-8` | — | flag |
| `-9` | — | flag |
| — | `--pretty` | optional value, attached or after `=` only: Text |
| — | `--format` | optional value, attached or after `=` only: Text |
| — | `--branches` | optional value, attached or after `=` only: Text |
| — | `--tags` | optional value, attached or after `=` only: Text |
| — | `--remotes` | optional value, attached or after `=` only: Text |
| — | `--no-walk` | optional value, attached or after `=` only: Text |
| — | `--decorate` | optional value, attached or after `=` only: Text |
| — | `--ancestry-path` | optional value, attached or after `=` only: Text |
| — | `--expand-tabs` | optional value, attached or after `=` only: Text |
| — | `--notes` | optional value, attached or after `=` only: Text |
| — | `--show-notes` | optional value, attached or after `=` only: Text |
| — | `--show-linear-break` | optional value, attached or after `=` only: Text |
| — | `--min-parents` | optional value, attached or after `=` only: Text |
| — | `--max-parents` | optional value, attached or after `=` only: Text |
| `-n` | — | value: Text |
| `-L` | — | value: Text |
| — | `--max-count` | value: Text |
| — | `--skip` | value: Text |
| — | `--since` | value: Text |
| — | `--after` | value: Text |
| — | `--until` | value: Text |
| — | `--before` | value: Text |
| — | `--max-age` | value: Text |
| — | `--min-age` | value: Text |
| — | `--author` | value: Text |
| — | `--committer` | value: Text |
| — | `--grep` | value: Text |
| — | `--date` | value: Text |
| — | `--decorate-refs` | value: Text |
| — | `--decorate-refs-exclude` | value: Text |
| `-p` | `--patch` | flag |
| `-u` | — | flag |
| `-s` | `--no-patch` | flag |
| — | `--raw` | flag |
| — | `--patch-with-raw` | flag |
| — | `--patch-with-stat` | flag |
| — | `--minimal` | flag |
| — | `--patience` | flag |
| — | `--histogram` | flag |
| — | `--numstat` | flag |
| — | `--shortstat` | flag |
| — | `--summary` | flag |
| — | `--compact-summary` | flag |
| — | `--cumulative` | flag |
| — | `--name-only` | flag |
| — | `--name-status` | flag |
| `-z` | — | flag |
| — | `--full-index` | flag |
| — | `--binary` | flag |
| `-a` | `--text` | flag |
| — | `--ignore-cr-at-eol` | flag |
| — | `--ignore-space-at-eol` | flag |
| `-b` | `--ignore-space-change` | flag |
| `-w` | `--ignore-all-space` | flag |
| — | `--ignore-blank-lines` | flag |
| `-W` | `--function-context` | flag |
| — | `--exit-code` | flag |
| — | `--quiet` | flag |
| — | `--no-ext-diff` | flag |
| — | `--no-textconv` | flag |
| — | `--check` | flag |
| — | `--no-renames` | flag |
| — | `--rename-empty` | flag |
| — | `--no-rename-empty` | flag |
| `-D` | `--irreversible-delete` | flag |
| — | `--find-copies-harder` | flag |
| — | `--pickaxe-all` | flag |
| — | `--pickaxe-regex` | flag |
| — | `--no-prefix` | flag |
| — | `--default-prefix` | flag |
| — | `--ita-invisible-in-index` | flag |
| — | `--ita-visible-in-index` | flag |
| — | `--cached` | flag |
| — | `--staged` | flag |
| — | `--merge-base` | flag |
| — | `--no-index` | flag |
| — | `--indent-heuristic` | flag |
| — | `--no-indent-heuristic` | flag |
| — | `--no-color` | flag |
| — | `--no-color-moved` | flag |
| — | `--no-stat` | flag |
| — | `--combined-all-paths` | flag |
| `-R` | `--reverse` | flag |
| `-1` | `--base` | flag |
| `-2` | `--ours` | flag |
| `-3` | `--theirs` | flag |
| `-0` | — | flag |
| — | `--stat` | optional value, attached or after `=` only: Text |
| — | `--unified` | optional value, attached or after `=` only: Text |
| — | `--word-diff` | optional value, attached or after `=` only: Text |
| — | `--color` | optional value, attached or after `=` only: Text |
| — | `--color-words` | optional value, attached or after `=` only: Text |
| — | `--color-moved` | optional value, attached or after `=` only: Text |
| — | `--relative` | optional value, attached or after `=` only: Text |
| — | `--abbrev` | optional value, attached or after `=` only: Text |
| — | `--ignore-submodules` | optional value, attached or after `=` only: Text |
| — | `--dirstat` | optional value, attached or after `=` only: Text |
| `-M` | `--find-renames` | optional value, attached or after `=` only: Text |
| `-C` | `--find-copies` | optional value, attached or after `=` only: Text |
| `-B` | `--break-rewrites` | optional value, attached or after `=` only: Text |
| `-X` | — | optional value, attached or after `=` only: Text |
| `-U` | — | optional value, attached or after `=` only: Text |
| `-G` | — | value: Text |
| `-S` | — | value: Text |
| `-O` | — | value: Read path |
| `-l` | — | value: Text |
| `-I` | `--ignore-matching-lines` | value: Text |
| — | `--diff-algorithm` | value: Text |
| — | `--word-diff-regex` | value: Text |
| — | `--color-moved-ws` | value: Text |
| — | `--src-prefix` | value: Text |
| — | `--dst-prefix` | value: Text |
| — | `--line-prefix` | value: Text |
| — | `--diff-filter` | value: Text |
| — | `--output` | value: Write path |
| — | `--output-indicator-new` | value: Text |
| — | `--output-indicator-old` | value: Text |
| — | `--output-indicator-context` | value: Text |
| — | `--inter-hunk-context` | value: Text |
| — | `--stat-width` | value: Text |
| — | `--stat-name-width` | value: Text |
| — | `--stat-count` | value: Text |
| — | `--stat-graph-width` | value: Text |
| — | `--anchored` | value: Text |
| — | `--rotate-to` | value: Text |
| — | `--skip-to` | value: Text |

### `git diff` (96 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-p` | `--patch` | flag |
| `-u` | — | flag |
| `-s` | `--no-patch` | flag |
| — | `--raw` | flag |
| — | `--patch-with-raw` | flag |
| — | `--patch-with-stat` | flag |
| — | `--minimal` | flag |
| — | `--patience` | flag |
| — | `--histogram` | flag |
| — | `--numstat` | flag |
| — | `--shortstat` | flag |
| — | `--summary` | flag |
| — | `--compact-summary` | flag |
| — | `--cumulative` | flag |
| — | `--name-only` | flag |
| — | `--name-status` | flag |
| `-z` | — | flag |
| — | `--full-index` | flag |
| — | `--binary` | flag |
| `-a` | `--text` | flag |
| — | `--ignore-cr-at-eol` | flag |
| — | `--ignore-space-at-eol` | flag |
| `-b` | `--ignore-space-change` | flag |
| `-w` | `--ignore-all-space` | flag |
| — | `--ignore-blank-lines` | flag |
| `-W` | `--function-context` | flag |
| — | `--exit-code` | flag |
| — | `--quiet` | flag |
| — | `--no-ext-diff` | flag |
| — | `--no-textconv` | flag |
| — | `--check` | flag |
| — | `--no-renames` | flag |
| — | `--rename-empty` | flag |
| — | `--no-rename-empty` | flag |
| `-D` | `--irreversible-delete` | flag |
| — | `--find-copies-harder` | flag |
| — | `--pickaxe-all` | flag |
| — | `--pickaxe-regex` | flag |
| — | `--no-prefix` | flag |
| — | `--default-prefix` | flag |
| — | `--ita-invisible-in-index` | flag |
| — | `--ita-visible-in-index` | flag |
| — | `--cached` | flag |
| — | `--staged` | flag |
| — | `--merge-base` | flag |
| — | `--no-index` | flag |
| — | `--indent-heuristic` | flag |
| — | `--no-indent-heuristic` | flag |
| — | `--no-color` | flag |
| — | `--no-color-moved` | flag |
| — | `--no-stat` | flag |
| — | `--combined-all-paths` | flag |
| `-R` | `--reverse` | flag |
| `-1` | `--base` | flag |
| `-2` | `--ours` | flag |
| `-3` | `--theirs` | flag |
| `-0` | — | flag |
| — | `--stat` | optional value, attached or after `=` only: Text |
| — | `--unified` | optional value, attached or after `=` only: Text |
| — | `--word-diff` | optional value, attached or after `=` only: Text |
| — | `--color` | optional value, attached or after `=` only: Text |
| — | `--color-words` | optional value, attached or after `=` only: Text |
| — | `--color-moved` | optional value, attached or after `=` only: Text |
| — | `--relative` | optional value, attached or after `=` only: Text |
| — | `--abbrev` | optional value, attached or after `=` only: Text |
| — | `--ignore-submodules` | optional value, attached or after `=` only: Text |
| — | `--dirstat` | optional value, attached or after `=` only: Text |
| `-M` | `--find-renames` | optional value, attached or after `=` only: Text |
| `-C` | `--find-copies` | optional value, attached or after `=` only: Text |
| `-B` | `--break-rewrites` | optional value, attached or after `=` only: Text |
| `-X` | — | optional value, attached or after `=` only: Text |
| `-U` | — | optional value, attached or after `=` only: Text |
| `-G` | — | value: Text |
| `-S` | — | value: Text |
| `-O` | — | value: Read path |
| `-l` | — | value: Text |
| `-I` | `--ignore-matching-lines` | value: Text |
| — | `--diff-algorithm` | value: Text |
| — | `--word-diff-regex` | value: Text |
| — | `--color-moved-ws` | value: Text |
| — | `--src-prefix` | value: Text |
| — | `--dst-prefix` | value: Text |
| — | `--line-prefix` | value: Text |
| — | `--diff-filter` | value: Text |
| — | `--output` | value: Write path |
| — | `--output-indicator-new` | value: Text |
| — | `--output-indicator-old` | value: Text |
| — | `--output-indicator-context` | value: Text |
| — | `--inter-hunk-context` | value: Text |
| — | `--stat-width` | value: Text |
| — | `--stat-name-width` | value: Text |
| — | `--stat-count` | value: Text |
| — | `--stat-graph-width` | value: Text |
| — | `--anchored` | value: Text |
| — | `--rotate-to` | value: Text |
| — | `--skip-to` | value: Text |

### `git branch` (37 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--all` | flag |
| `-r` | `--remotes` | flag |
| `-v` | `--verbose` | flag |
| `-l` | `--list` | flag |
| — | `--show-current` | flag |
| `-q` | `--quiet` | flag |
| `-i` | `--ignore-case` | flag |
| — | `--omit-empty` | flag |
| — | `--no-color` | flag |
| — | `--no-column` | flag |
| — | `--no-abbrev` | flag |
| `-d` | — | flag |
| `-D` | — | flag |
| — | `--delete` | flag |
| `-m` | — | flag |
| `-M` | — | flag |
| — | `--move` | flag |
| `-c` | — | flag |
| `-C` | — | flag |
| — | `--copy` | flag |
| `-f` | `--force` | flag |
| — | `--no-track` | flag |
| — | `--unset-upstream` | flag |
| — | `--create-reflog` | flag |
| — | `--color` | optional value, attached or after `=` only: Text |
| — | `--column` | optional value, attached or after `=` only: Text |
| — | `--abbrev` | optional value, attached or after `=` only: Text |
| `-t` | — | optional value, attached or after `=` only: Text |
| — | `--track` | optional value, attached or after `=` only: Text |
| — | `--contains` | value: Text |
| — | `--no-contains` | value: Text |
| — | `--merged` | value: Text |
| — | `--no-merged` | value: Text |
| — | `--points-at` | value: Text |
| — | `--sort` | value: Text |
| — | `--format` | value: Text |
| `-u` | `--set-upstream-to` | value: Text |

### `git rev-parse` (38 listed options)

Reading: no clusters; long names whole. Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| — | `--show-toplevel` | flag |
| — | `--show-prefix` | flag |
| — | `--show-cdup` | flag |
| — | `--git-dir` | flag |
| — | `--git-common-dir` | flag |
| — | `--absolute-git-dir` | flag |
| — | `--is-inside-work-tree` | flag |
| — | `--is-inside-git-dir` | flag |
| — | `--is-bare-repository` | flag |
| — | `--is-shallow-repository` | flag |
| — | `--show-superproject-working-tree` | flag |
| — | `--shared-index-path` | flag |
| — | `--local-env-vars` | flag |
| — | `--verify` | flag |
| `-q` | `--quiet` | flag |
| — | `--symbolic` | flag |
| — | `--symbolic-full-name` | flag |
| — | `--all` | flag |
| — | `--sq` | flag |
| — | `--not` | flag |
| — | `--revs-only` | flag |
| — | `--no-revs` | flag |
| — | `--flags` | flag |
| — | `--no-flags` | flag |
| — | `--short` | optional value, attached or after `=` only: Text |
| — | `--abbrev-ref` | optional value, attached or after `=` only: Text |
| — | `--branches` | optional value, attached or after `=` only: Text |
| — | `--tags` | optional value, attached or after `=` only: Text |
| — | `--remotes` | optional value, attached or after `=` only: Text |
| — | `--path-format` | optional value, attached or after `=` only: Text |
| — | `--since` | optional value, attached or after `=` only: Text |
| — | `--after` | optional value, attached or after `=` only: Text |
| — | `--until` | optional value, attached or after `=` only: Text |
| — | `--before` | optional value, attached or after `=` only: Text |
| — | `--disambiguate` | optional value, attached or after `=` only: Text |
| — | `--show-object-format` | optional value, attached or after `=` only: Text |
| — | `--default` | value: Text |
| — | `--git-path` | value: Text |

### `git ls-files` (26 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-c` | `--cached` | flag |
| `-d` | `--deleted` | flag |
| `-m` | `--modified` | flag |
| `-o` | `--others` | flag |
| `-i` | `--ignored` | flag |
| `-s` | `--stage` | flag |
| `-u` | `--unmerged` | flag |
| `-k` | `--killed` | flag |
| `-z` | — | flag |
| `-t` | — | flag |
| `-v` | — | flag |
| `-f` | — | flag |
| — | `--directory` | flag |
| — | `--no-empty-directory` | flag |
| — | `--eol` | flag |
| — | `--deduplicate` | flag |
| — | `--exclude-standard` | flag |
| — | `--error-unmatch` | flag |
| — | `--full-name` | flag |
| — | `--debug` | flag |
| — | `--sparse` | flag |
| — | `--resolve-undo` | flag |
| — | `--abbrev` | optional value, attached or after `=` only: Text |
| `-x` | `--exclude` | value: Text |
| — | `--with-tree` | value: Text |
| — | `--format` | value: Text |

### `git cat-file` (16 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-t` | — | flag |
| `-s` | — | flag |
| `-e` | — | flag |
| `-p` | — | flag |
| `-Z` | — | flag |
| — | `--batch-all-objects` | flag |
| — | `--buffer` | flag |
| — | `--unordered` | flag |
| — | `--allow-unknown-type` | flag |
| — | `--use-mailmap` | flag |
| — | `--no-use-mailmap` | flag |
| — | `--mailmap` | flag |
| — | `--no-mailmap` | flag |
| — | `--batch` | optional value, attached or after `=` only: Text |
| — | `--batch-check` | optional value, attached or after `=` only: Text |
| — | `--batch-command` | optional value, attached or after `=` only: Text |

### `git push` (33 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| — | `--all` | flag |
| — | `--branches` | flag |
| — | `--mirror` | flag |
| — | `--tags` | flag |
| — | `--follow-tags` | flag |
| — | `--no-follow-tags` | flag |
| — | `--atomic` | flag |
| — | `--no-atomic` | flag |
| `-n` | `--dry-run` | flag |
| — | `--porcelain` | flag |
| `-d` | `--delete` | flag |
| — | `--prune` | flag |
| `-f` | `--force` | flag |
| — | `--no-force-with-lease` | flag |
| — | `--force-if-includes` | flag |
| — | `--no-force-if-includes` | flag |
| `-u` | `--set-upstream` | flag |
| — | `--thin` | flag |
| — | `--no-thin` | flag |
| `-q` | `--quiet` | flag |
| `-v` | `--verbose` | flag |
| — | `--progress` | flag |
| — | `--no-progress` | flag |
| — | `--no-recurse-submodules` | flag |
| — | `--verify` | flag |
| — | `--no-verify` | flag |
| — | `--no-signed` | flag |
| `-4` | `--ipv4` | flag |
| `-6` | `--ipv6` | flag |
| — | `--force-with-lease` | optional value, attached or after `=` only: Text |
| — | `--repo` | value: Text |
| — | `--recurse-submodules` | optional value (Text): with a value the unit is Unread; bare, the next word may be its value |
| `-o` | `--push-option` | value: Text |

### `git add` (14 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-n` | `--dry-run` | flag |
| `-v` | `--verbose` | flag |
| `-f` | `--force` | flag |
| `-u` | `--update` | flag |
| `-A` | `--all` | flag |
| — | `--no-all` | flag |
| — | `--ignore-removal` | flag |
| — | `--no-ignore-removal` | flag |
| `-N` | `--intent-to-add` | flag |
| — | `--refresh` | flag |
| — | `--ignore-errors` | flag |
| — | `--ignore-missing` | flag |
| — | `--sparse` | flag |
| — | `--chmod` | value: Text |

### `git commit` (32 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-a` | `--all` | flag |
| — | `--reset-author` | flag |
| — | `--short` | flag |
| — | `--branch` | flag |
| — | `--porcelain` | flag |
| — | `--long` | flag |
| `-z` | `--null` | flag |
| `-s` | `--signoff` | flag |
| — | `--no-signoff` | flag |
| `-n` | `--no-verify` | flag |
| — | `--verify` | flag |
| — | `--allow-empty` | flag |
| — | `--allow-empty-message` | flag |
| — | `--no-edit` | flag |
| — | `--amend` | flag |
| — | `--no-post-rewrite` | flag |
| `-i` | `--include` | flag |
| `-o` | `--only` | flag |
| `-v` | `--verbose` | flag |
| `-q` | `--quiet` | flag |
| — | `--dry-run` | flag |
| — | `--status` | flag |
| — | `--no-status` | flag |
| — | `--no-gpg-sign` | flag |
| `-u` | — | optional value, attached or after `=` only: Text |
| — | `--untracked-files` | optional value, attached or after `=` only: Text |
| `-m` | `--message` | value: Text |
| `-F` | `--file` | value: Read path |
| `-C` | `--reuse-message` | value: Text |
| — | `--cleanup` | value: Text |
| — | `--author` | value: Text |
| — | `--date` | value: Text |

### `git fetch` (38 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| — | `--all` | flag |
| `-a` | `--append` | flag |
| — | `--atomic` | flag |
| — | `--unshallow` | flag |
| — | `--update-shallow` | flag |
| `-f` | `--force` | flag |
| `-k` | `--keep` | flag |
| — | `--multiple` | flag |
| — | `--prefetch` | flag |
| `-p` | `--prune` | flag |
| `-P` | `--prune-tags` | flag |
| `-n` | `--no-tags` | flag |
| `-t` | `--tags` | flag |
| — | `--refetch` | flag |
| — | `--no-recurse-submodules` | flag |
| — | `--set-upstream` | flag |
| `-q` | `--quiet` | flag |
| `-v` | `--verbose` | flag |
| — | `--progress` | flag |
| — | `--no-progress` | flag |
| `-4` | `--ipv4` | flag |
| `-6` | `--ipv6` | flag |
| — | `--dry-run` | flag |
| — | `--porcelain` | flag |
| — | `--write-fetch-head` | flag |
| — | `--no-write-fetch-head` | flag |
| — | `--negotiate-only` | flag |
| — | `--show-forced-updates` | flag |
| — | `--no-show-forced-updates` | flag |
| — | `--depth` | value: Text |
| — | `--deepen` | value: Text |
| — | `--shallow-since` | value: Text |
| — | `--shallow-exclude` | value: Text |
| — | `--refmap` | value: Text |
| `-j` | `--jobs` | value: Text |
| — | `--negotiation-tip` | value: Text |
| — | `--filter` | value: Text |
| `-o` | `--server-option` | value: Text |

### `git archive` (18 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| `-l` | `--list` | flag |
| `-v` | `--verbose` | flag |
| — | `--worktree-attributes` | flag |
| — | `--prefix` | value: Text |
| `-o` | `--output` | value: Write path |
| — | `--add-file` | value: Read path |
| — | `--add-virtual-file` | value: Text |
| — | `--mtime` | value: Text |
| `-0` | — | flag |
| `-1` | — | flag |
| `-2` | — | flag |
| `-3` | — | flag |
| `-4` | — | flag |
| `-5` | — | flag |
| `-6` | — | flag |
| `-7` | — | flag |
| `-8` | — | flag |
| `-9` | — | flag |

### `git grep` (56 listed options)

Reading: short options cluster; long names by unique prefix (as git takes them). Any other option is Unread.

| Short | Long | Takes |
|---|---|---|
| — | `--cached` | flag |
| — | `--no-index` | flag |
| — | `--untracked` | flag |
| — | `--no-exclude-standard` | flag |
| — | `--exclude-standard` | flag |
| `-a` | `--text` | flag |
| — | `--no-textconv` | flag |
| `-i` | `--ignore-case` | flag |
| `-I` | — | flag |
| `-w` | `--word-regexp` | flag |
| `-v` | `--invert-match` | flag |
| `-h` | — | flag |
| `-H` | — | flag |
| — | `--full-name` | flag |
| `-E` | `--extended-regexp` | flag |
| `-G` | `--basic-regexp` | flag |
| `-F` | `--fixed-strings` | flag |
| `-P` | `--perl-regexp` | flag |
| `-n` | `--line-number` | flag |
| — | `--column` | flag |
| `-l` | `--files-with-matches` | flag |
| — | `--name-only` | flag |
| `-L` | `--files-without-match` | flag |
| `-z` | `--null` | flag |
| `-o` | `--only-matching` | flag |
| `-c` | `--count` | flag |
| — | `--no-color` | flag |
| — | `--break` | flag |
| — | `--heading` | flag |
| `-p` | `--show-function` | flag |
| `-W` | `--function-context` | flag |
| `-q` | `--quiet` | flag |
| — | `--all-match` | flag |
| — | `--and` | flag |
| — | `--or` | flag |
| — | `--not` | flag |
| `-r` | `--recursive` | flag |
| — | `--no-recursive` | flag |
| — | `--color` | optional value, attached or after `=` only: Text |
| `-e` | — | value: Text |
| — | `--max-depth` | value: Text |
| `-m` | `--max-count` | value: Text |
| — | `--threads` | value: Text |
| `-A` | `--after-context` | value: Text |
| `-B` | `--before-context` | value: Text |
| `-C` | `--context` | value: Text |
| `-0` | — | flag |
| `-1` | — | flag |
| `-2` | — | flag |
| `-3` | — | flag |
| `-4` | — | flag |
| `-5` | — | flag |
| `-6` | — | flag |
| `-7` | — | flag |
| `-8` | — | flag |
| `-9` | — | flag |

### `find` primaries

Every word after the roots is a listed primary, the value of one, or an operator; any other word is Unread (`-H`, `-L` and `-follow` follow links). `-exec`, `-execdir`, `-ok` and `-okdir` stay `ConditionalRunner` triggers.

| Primary | Takes |
|---|---|
| `-P` | nothing |
| `!` | nothing |
| `(` | nothing |
| `)` | nothing |
| `,` | nothing |
| `-not` | nothing |
| `-a` | nothing |
| `-and` | nothing |
| `-o` | nothing |
| `-or` | nothing |
| `-delete` | nothing |
| `-print` | nothing |
| `-print0` | nothing |
| `-prune` | nothing |
| `-depth` | nothing |
| `-true` | nothing |
| `-false` | nothing |
| `-empty` | nothing |
| `-ls` | nothing |
| `-quit` | nothing |
| `-xdev` | nothing |
| `-mount` | nothing |
| `-nouser` | nothing |
| `-nogroup` | nothing |
| `-readable` | nothing |
| `-writable` | nothing |
| `-executable` | nothing |
| `-noleaf` | nothing |
| `-daystart` | nothing |
| `-ignore_readdir_race` | nothing |
| `-noignore_readdir_race` | nothing |
| `-help` | nothing |
| `--help` | nothing |
| `-version` | nothing |
| `--version` | nothing |
| `-name` | a value: Text |
| `-iname` | a value: Text |
| `-path` | a value: Text |
| `-ipath` | a value: Text |
| `-wholename` | a value: Text |
| `-iwholename` | a value: Text |
| `-regex` | a value: Text |
| `-iregex` | a value: Text |
| `-regextype` | a value: Text |
| `-lname` | a value: Text |
| `-ilname` | a value: Text |
| `-type` | a value: Text |
| `-perm` | a value: Text |
| `-user` | a value: Text |
| `-group` | a value: Text |
| `-uid` | a value: Text |
| `-gid` | a value: Text |
| `-size` | a value: Text |
| `-mtime` | a value: Text |
| `-atime` | a value: Text |
| `-ctime` | a value: Text |
| `-mmin` | a value: Text |
| `-amin` | a value: Text |
| `-cmin` | a value: Text |
| `-used` | a value: Text |
| `-maxdepth` | a value: Text |
| `-mindepth` | a value: Text |
| `-links` | a value: Text |
| `-inum` | a value: Text |
| `-fstype` | a value: Text |
| `-printf` | a value: Text |
| `-newer` | a value: Read path |
| `-anewer` | a value: Read path |
| `-cnewer` | a value: Read path |
| `-samefile` | a value: Read path |

## 8. `DerivedDestinations` (D-233; M1 gate round 3, findings 1, 2 and 6)

A command that writes files whose names come from data (a patch, a URL, an archive) is `Unread(DerivedDestinations)`: a non-rememberable Ask in every setting but FullAccess (D-223, D-P003). HardDeny checks on its explicit operands and values still run.

| Command | When |
|---|---|
| `git clone` | always |
| `git checkout` | always |
| `cp` | `-R`, `-r`, `-a`, `--recursive`, `--archive` |
| `mv` | when source is a directory |
| `rsync` | always |
| `tar` | `-x`, `--extract`, `--get` |
| `unzip` | always |
| `patch` | always |
| `wget` | unless `-O`, `--output-document`, `--spider` |
| `curl` | `-O`/`--remote-name` (listed Unread), or an `-o`/`--output` value holding `#` (a URL-glob template) without `-g`/`--globoff` |
| `git apply` | always |
| `git am` | always |
| `git restore` | always |
| `git switch` | always |
| `git worktree` | always |

`cp`/`install` into a folder and `ln -s` are not `DerivedDestinations` when the name can be read: P2 and `dev` resolve each `<folder>/<basename(source)>` as a Write (`cp`, `install`), and each relative `ln -s` target against the link's folder. The folder is the `-t` value, else the last operand when there are more than two operands, it ends in `/`, or it is (or may be) a folder. A glob in the folder or a source, or a source without a base name, makes the unit `Unread(DerivedDestinations)`; `ln -r`/`--relative` is listed Unread.

## Detailed flag tables

### `rg` (83 listed flags)

| Short | Long | Kind | Effects |
|---|---|---|---|
| `-i` | `--ignore-case` | Bool | none (content match case-insensitivity only) |
| `-S` | `--smart-case` | Bool | none (content match smart-case only) |
| `-s` | `--case-sensitive` | Bool | none (content match case-sensitivity only) |
| `-n` | `--line-number` | Bool | none (output formatting: print line numbers) |
| `-N` | `--no-line-number` | Bool | none (output formatting: omit line numbers) |
| `-H` | `--with-filename` | Bool | none (output formatting: print filename) |
| `-I` | `--no-filename` | Bool | none (output formatting: omit filename) |
| `-l` | `--files-with-matches` | Bool | none (output formatting: print matching filenames only) |
| `-c` | `--count` | Bool | none (output formatting: print match count) |
| `-o` | `--only-matching` | Bool | none (output formatting: print matched text only) |
| `-v` | `--invert-match` | Bool | none (content match inversion only) |
| `-w` | `--word-regexp` | Bool | none (content match word boundaries only) |
| `-x` | `--line-regexp` | Bool | none (content match whole lines only) |
| `-u` | `--unrestricted` | Bool | none (disables default ignore/hidden skipping; model checks all entries) |
| `-a` | `--text` | Bool | none (treat binary files as text during match) |
| `-U` | `--multiline` | Bool | none (multiline content match only) |
| `-F` | `--fixed-strings` | Bool | none (literal content match only) |
| `-P` | `--pcre2` | Bool | none (PCRE2 content regex engine only) |
| `-q` | `--quiet` | Bool | none (suppress output) |
| `-0` | `--null` | Bool | none (output formatting: NUL filename separator) |
| `-p` | `--pretty` | Bool | none (output formatting: pretty display) |
| `-b` | `--byte-offset` | Bool | none (output formatting: print byte offset) |
| `-L` | `--follow` | Bool | links(root=+, below=+) |
| — | `--hidden` | Bool | none (searches dotfiles; model already checks all entries) |
| — | `--no-ignore` | Bool | none (disables ignore files; model already checks all entries) |
| — | `--no-ignore-vcs` | Bool | none (disables VCS ignore files; model already checks all entries) |
| — | `--no-ignore-dot` | Bool | none (disables .ignore files; model already checks all entries) |
| — | `--no-ignore-parent` | Bool | none (disables parent ignore files; model already checks all entries) |
| — | `--no-ignore-global` | Bool | none (disables global ignore files; model already checks all entries) |
| — | `--no-ignore-files` | Bool | none (disables --ignore-file entries; model already checks all entries) |
| — | `--no-messages` | Bool | none (suppress error messages) |
| — | `--no-heading` | Bool | none (output formatting: omit file headings) |
| — | `--heading` | Bool | none (output formatting: print file headings) |
| — | `--count-matches` | Bool | none (output formatting: print total match count) |
| — | `--files-without-match` | Bool | none (output formatting: print non-matching filenames) |
| — | `--multiline-dotall` | Bool | none (multiline regex dotall mode only) |
| — | `--binary` | Bool | none (search binary files for content matches) |
| — | `--files` | Bool | provides-pattern |
| — | `--type-list` | Bool | provides-pattern |
| — | `--json` | Bool | none (output formatting: JSON lines) |
| — | `--column` | Bool | none (output formatting: print column number) |
| — | `--no-column` | Bool | none (output formatting: omit column number) |
| — | `--vimgrep` | Bool | none (output formatting: vimgrep format) |
| — | `--trim` | Bool | none (output formatting: trim leading whitespace) |
| — | `--stats` | Bool | none (output formatting: print search statistics) |
| — | `--no-config` | Bool | none (ignore ripgrep config file) |
| — | `--version` | Bool | none (print version and exit) |
| — | `--help` | Bool | none (print help and exit) |
| — | `--no-pcre2` | Bool | none (disable PCRE2 content regex engine) |
| — | `--crlf` | Bool | none (CRLF line terminator handling only) |
| — | `--include-zero` | Bool | none (output formatting: include zero counts) |
| — | `--glob-case-insensitive` | Bool | filter-ci:+ |
| — | `--no-glob-case-insensitive` | Bool | filter-ci:- |
| `-e` | `--regexp` | Value(Pattern) | provides-pattern |
| `-g` | `--glob` | Value(Pattern) | filter(RgGlob, global-toggle) |
| — | `--iglob` | Value(Pattern) | filter(RgGlob, insensitive) |
| `-f` | `--file` | Value(Path) | provides-pattern |
| `-t` | `--type` | Value(Pattern) | unread(FilterForm) |
| `-T` | `--type-not` | Value(Pattern) | unread(FilterForm) |
| `-m` | `--max-count` | Value(Text) | none (limits matches printed per file) |
| `-A` | `--after-context` | Value(Text) | none (prints trailing context lines) |
| `-B` | `--before-context` | Value(Text) | none (prints leading context lines) |
| `-C` | `--context` | Value(Text) | none (prints surrounding context lines) |
| `-d` | `--max-depth` | Value(Text) | unread(FilterForm) |
| — | `--maxdepth` | Value(Text) | unread(FilterForm) |
| `-j` | `--threads` | Value(Text) | none (sets worker thread count) |
| `-M` | `--max-columns` | Value(Text) | none (truncates long output lines) |
| `-E` | `--encoding` | Value(Text) | none (selects text decoding for content match) |
| `-r` | `--replace` | Value(Text) | none (formats matched output text) |
| — | `--colors` | Value(Text) | none (output color specification) |
| — | `--color` | Value(Text) | none (output color mode) |
| — | `--sort` | Value(Text) | none (sorts output order) |
| — | `--sortr` | Value(Text) | none (reverse-sorts output order) |
| — | `--max-filesize` | Value(Text) | unread(FilterForm) |
| — | `--path-separator` | Value(Text) | none (output path display separator only) |
| — | `--engine` | Value(Text) | none (selects regex engine) |
| — | `--context-separator` | Value(Text) | none (output context separator string) |
| — | `--type-add` | Value(Pattern) | unread(FilterForm) |
| — | `--type-clear` | Value(Pattern) | unread(FilterForm) |
| — | `--field-context-separator` | Value(Text) | none (output field separator string) |
| — | `--field-match-separator` | Value(Text) | none (output field separator string) |
| — | `--dfa-size-limit` | Value(Text) | none (regex DFA memory limit) |
| — | `--regex-size-limit` | Value(Text) | none (regex compilation memory limit) |

### `grep / egrep / fgrep / zgrep / ggrep / rgrep` (56 listed flags)

| Short | Long | Kind | Effects |
|---|---|---|---|
| `-i` | `--ignore-case` | Bool | none (content match case-insensitivity only) |
| — | `--no-ignore-case` | Bool | none (content match case-sensitivity only) |
| `-v` | `--invert-match` | Bool | none (content match inversion only) |
| `-n` | `--line-number` | Bool | none (output formatting: print line numbers) |
| `-c` | `--count` | Bool | none (output formatting: print match count) |
| `-l` | `--files-with-matches` | Bool | none (output formatting: print matching filenames only) |
| `-L` | `--files-without-match` | Bool | none (output formatting: print non-matching filenames) |
| `-o` | `--only-matching` | Bool | none (output formatting: print matched text only) |
| `-q` | `--quiet` | Bool | none (suppress output) |
| — | `--silent` | Bool | none (suppress output) |
| `-s` | `--no-messages` | Bool | none (suppress error messages) |
| `-w` | `--word-regexp` | Bool | none (content match word boundaries only) |
| `-x` | `--line-regexp` | Bool | none (content match whole lines only) |
| `-h` | `--no-filename` | Bool | none (output formatting: omit filename) |
| `-H` | `--with-filename` | Bool | none (output formatting: print filename) |
| `-E` | `--extended-regexp` | Bool | none (ERE content regex dialect only) |
| `-F` | `--fixed-strings` | Bool | none (literal content match only) |
| `-G` | `--basic-regexp` | Bool | none (BRE content regex dialect only) |
| `-P` | `--perl-regexp` | Bool | none (PCRE content regex dialect only) |
| `-a` | `--text` | Bool | none (treat binary files as text during match) |
| `-z` | `--null-data` | Bool | none (NUL-delimited input lines only) |
| `-Z` | `--null` | Bool | none (output formatting: NUL filename separator) |
| `-b` | `--byte-offset` | Bool | none (output formatting: print byte offset) |
| `-T` | `--initial-tab` | Bool | none (output formatting: align tab) |
| `-r` | `--recursive` | Bool | recursive:+; links(root==, below=-) |
| `-R` | `--dereference-recursive` | Bool | recursive:+; links(root=+, below=+) |
| — | `--no-group-separator` | Bool | none (output formatting: omit context group separator) |
| `-I` | — | Bool | none (skip binary files in content match only) |
| `-U` | — | Bool | none (binary CR handling on MS-DOS/Windows only) |
| `-y` | — | Bool | none (obsolete alias for -i ignore-case) |
| `-0` | — | Bool | none (digit context-line count shorthand) |
| `-1` | — | Bool | none (digit context-line count shorthand) |
| `-2` | — | Bool | none (digit context-line count shorthand) |
| `-3` | — | Bool | none (digit context-line count shorthand) |
| `-4` | — | Bool | none (digit context-line count shorthand) |
| `-5` | — | Bool | none (digit context-line count shorthand) |
| `-6` | — | Bool | none (digit context-line count shorthand) |
| `-7` | — | Bool | none (digit context-line count shorthand) |
| `-8` | — | Bool | none (digit context-line count shorthand) |
| `-9` | — | Bool | none (digit context-line count shorthand) |
| `-e` | `--regexp` | Value(Pattern) | provides-pattern |
| `-f` | `--file` | Value(Path) | provides-pattern |
| `-m` | `--max-count` | Value(Text) | none (limits matches printed per file) |
| `-A` | `--after-context` | Value(Text) | none (prints trailing context lines) |
| `-B` | `--before-context` | Value(Text) | none (prints leading context lines) |
| `-C` | `--context` | Value(Text) | none (prints surrounding context lines) |
| `-d` | `--directories` | Value(Text) | recursive:+; unread(FlagEffect) |
| `-D` | `--devices` | Value(Text) | none (device/FIFO handling only; does not change file or directory selection) |
| — | `--include` | Value(Pattern) | filter(GrepInclude, sensitive) |
| — | `--exclude` | Value(Pattern) | unread(FilterForm) |
| — | `--exclude-dir` | Value(Pattern) | unread(FilterForm) |
| — | `--label` | Value(Text) | none (stdin display label in output) |
| — | `--color` | Value(Text) | none (output color mode) |
| — | `--colour` | Value(Text) | none (output color mode) |
| — | `--binary-files` | Value(Text) | none (binary file content match mode only) |
| — | `--group-separator` | Value(Text) | none (output context group separator string) |

### `nice` (1 listed flags)

| Short | Long | Kind | Effects |
|---|---|---|---|
| `-n` | — | Value(Text) | none (scheduling priority increment; allowed wrapper option (§4)) |

### `timeout` (2 listed flags)

| Short | Long | Kind | Effects |
|---|---|---|---|
| `-s` | — | Value(Text) | none (termination signal name/number; allowed wrapper option (§4)) |
| `-k` | — | Value(Text) | none (kill-after duration; allowed wrapper option (§4)) |

### `sh / bash / dash` (4 listed flags)

| Short | Long | Kind | Effects |
|---|---|---|---|
| `-e` | — | Bool | none (shell errexit option; allowed before -c (§4)) |
| `-u` | — | Bool | none (shell nounset option; allowed before -c (§4)) |
| `-x` | — | Bool | none (shell xtrace option; allowed before -c (§4)) |
| `-c` | — | Value(Code) | runs-code |

## Outside the model (`OUTSIDE_MODEL`)

| Name | Platforms | Unpinned prefix invalid | Contract | Changes default (§11) | Reason |
|---|---|---|---|---|---|
| `systemctl` | Linux | No | §2 | — | Controls the service manager, which loads atriumd's configuration (D-238) |
| `systemd-run` | Linux | No | §2 | — | Controls the service manager, which loads atriumd's configuration (D-238) |
| `busctl` | Linux | No | §2 | — | Controls the service manager, which loads atriumd's configuration (D-238) |
| `dbus-send` | Linux, macOS | No | §2 | — | Controls the service manager, which loads atriumd's configuration (D-238) |
| `gdbus` | Linux, macOS | No | §2 | — | Controls the service manager, which loads atriumd's configuration (D-238) |
| `qdbus` | Linux, macOS | No | §2 | — | Controls the service manager, which loads atriumd's configuration (D-238) |
| `launchctl` | macOS | No | §2 | — | Controls the service manager, which loads atriumd's configuration (D-238) |
| `zsh` | Linux, macOS | Yes | §4 | §11 item 4 | zsh glob qualifiers and `=cmd` run code; outside §4's nested-shell model |
| `ksh` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `fish` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `ash` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `csh` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `tcsh` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `mksh` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `yash` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `rbash` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `posh` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `elvish` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `xonsh` | Linux, macOS | Yes | §4 | §11 item 4 | Shell outside §4's modeled sh/bash/dash subset; makes the unit Unread |
| `nohup` | Linux, macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `builtin` | Linux, macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `busybox` | Linux | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `toybox` | Linux | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `setsid` | Linux | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `unbuffer` | Linux, macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `caffeinate` | macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `sandbox-exec` | macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `chroot` | Linux, macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `ionice` | Linux | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `stdbuf` | Linux, macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `chrt` | Linux | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `taskset` | Linux | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `flock` | Linux | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `script` | Linux, macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `arch` | macOS | Yes | §4 | §11 item 4; §11 item 10 | Wrapper outside §4's closed list; makes the unit Unread |
| `if` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `then` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `else` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `elif` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `fi` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `for` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `while` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `until` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `do` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `done` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `case` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `esac` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `function` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `select` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `{` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `}` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `!` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `[[` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `coproc` | Linux, macOS | No | §3 | — | Shell reserved word or compound construct outside §3's simple-command model |
| `pushd` | Linux, macOS | No | §5 | — | Mutates shell directory stack; makes cwd unknown (§5) |
| `popd` | Linux, macOS | No | §5 | — | Mutates shell directory stack; makes cwd unknown (§5) |

## Unknown tools by design (`UNKNOWN_BY_DESIGN`)

Every tool below leaves the table under D-141 and receives §4's unknown-tool treatment: every word is a candidate `Path` (`ReadWrite`), the unit is a possible writer (§5), and it is never Home-eligible.

| Tool | `dev` list | Reason |
|---|---|---|
| `rm` | `words::WRITERS` | Not Home-eligible; recursive delete checked by hard-deny pass, otherwise unknown-tool treatment (§4) |
| `tee` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `touch` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `chmod` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `chown` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `chgrp` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `ln` | `words::WRITERS` | Every word checked as ReadWrite candidate path (as on dev), so protected link targets remain hits (§4, §6) |
| `truncate` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `install` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `mkdir` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `rmdir` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `unlink` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `shred` | `words::WRITERS` | Writer with no derived destinations or code triggers; unknown-tool treatment (§4) |
| `patch` | `words::WRITERS` | Removed per D-141; unknown-tool treatment (possible writer, every word a ReadWrite candidate path) |
| `ed` | `words::WRITERS` | Removed per D-141; never Home-eligible, possible writer, every word a ReadWrite candidate path |
| `ex` | `words::WRITERS` | Removed per D-141; never Home-eligible, possible writer, every word a ReadWrite candidate path |
| `wipefs` | `words::WRITERS` | Checked by destructive-disk hard-deny pass; otherwise unknown-tool treatment (§4) |
| `blkdiscard` | `words::WRITERS` | Checked by destructive-disk hard-deny pass; otherwise unknown-tool treatment (§4) |
| `less` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `more` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `ag` | `words::READERS` | Outside rg/grep search family with no modeled filter dialect; unknown-tool treatment (D-141) |
| `ack` | `words::READERS` | Outside rg/grep search family with no modeled filter dialect; unknown-tool treatment (D-141) |
| `diff` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `cmp` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `md5` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `md5sum` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `shasum` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `sha1sum` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `sha256sum` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `echo` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `printf` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `whereis` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `type` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `readlink` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `realpath` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `basename` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `dirname` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `test` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `[` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `sort` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `uniq` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `cut` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `tr` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `nl` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `od` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `xxd` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `hexdump` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `strings` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `bat` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `jq` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `column` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `fold` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `expand` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `true` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `false` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `id` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `cd` | `words::READERS` | Handled directly by P2's §5 cwd tracker, not a D-141 tool-table row |
| `open` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `spctl` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `mdls` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `mdfind` | `words::READERS` | Not in HOME_READONLY_COMMANDS; unknown-tool treatment (§4) |
| `codesign` | `words::READERS` | Removed per D-141; not in HOME_READONLY_COMMANDS, unknown-tool treatment (§4) |
| `curl` | `deny::DOWNLOADERS` | Checked by pipe-to-shell hard-deny pass; otherwise unknown-tool treatment (§4) |
| `wget` | `deny::DOWNLOADERS` | Checked by pipe-to-shell hard-deny pass; otherwise unknown-tool treatment (§4) |
| `fetch` | `deny::DOWNLOADERS` | Checked by pipe-to-shell hard-deny pass; otherwise unknown-tool treatment (§4) |
| `sudo` | `deny::PRIV` | Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise |
| `sudoedit` | `deny::PRIV` | Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise |
| `doas` | `deny::PRIV` | Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise |
| `pkexec` | `deny::PRIV` | Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise |
| `run0` | `deny::PRIV` | Always HardDeny (privilege-escalation) before tool classification; unknown-tool treatment otherwise |

## Summary of rows changing `dev` defaults (§11)

| Entry | Kind | §11 item(s) |
|---|---|---|
| `rg` | `Search` | §11 item 2; §11 item 9; §11 item 15 |
| `grep` | `Search` | §11 item 2; §11 item 9; §11 item 15 |
| `egrep` | `Search` | §11 item 2; §11 item 9 |
| `fgrep` | `Search` | §11 item 2; §11 item 9 |
| `zgrep` | `Search` | §11 item 2; §11 item 9 |
| `ggrep` | `Search` | §11 item 2; §11 item 9 |
| `rgrep` | `Search` | §11 item 2; §11 item 9 |
| `command` | `Wrapper` | §11 item 10 |
| `exec` | `Wrapper` | §11 item 10 |
| `nice` | `Wrapper` | §11 item 9; §11 item 10 |
| `timeout` | `Wrapper` | §11 item 9; §11 item 10 |
| `time` | `Wrapper` | §11 item 10 |
| `env` | `Wrapper` | §11 item 2; §11 item 10 |
| `sh` | `NestedShell` | §11 item 2; §11 item 4; §11 item 8 |
| `bash` | `NestedShell` | §11 item 2; §11 item 4; §11 item 8 |
| `dash` | `NestedShell` | §11 item 2; §11 item 4; §11 item 8 |
| `awk` | `CodeRunner` | §11 item 4; §11 item 8 |
| `gawk` | `CodeRunner` | §11 item 4; §11 item 8 |
| `mawk` | `CodeRunner` | §11 item 4; §11 item 8 |
| `perl` | `CodeRunner` | §11 item 4; §11 item 8 |
| `python` | `CodeRunner` | §11 item 4; §11 item 8 |
| `python3` | `CodeRunner` | §11 item 4; §11 item 8 |
| `node` | `CodeRunner` | §11 item 4; §11 item 8 |
| `ruby` | `CodeRunner` | §11 item 4; §11 item 8 |
| `eval` | `CodeRunner` | §11 item 4 |
| `xargs` | `CodeRunner` | §11 item 4 |
| `source` | `CodeRunner` | §11 item 4; §11 item 8 |
| `.` | `CodeRunner` | §11 item 4; §11 item 8 |
| `npx` | `CodeRunner` | §11 item 4; §11 item 8 |
| `cargo` | `CodeRunner` | §11 item 4; §11 item 8 |
| `cargo test` | `CodeRunner` | §11 item 8 |
| `cargo build` | `CodeRunner` | §11 item 8 |
| `cargo run` | `CodeRunner` | §11 item 8 |
| `cargo check` | `CodeRunner` | §11 item 8 |
| `cargo bench` | `CodeRunner` | §11 item 8 |
| `cargo doc` | `CodeRunner` | §11 item 8 |
| `cargo clippy` | `CodeRunner` | §11 item 8 |
| `pipx` | `CodeRunner` | §11 item 4 |
| `pipx run` | `CodeRunner` | §11 item 4; §11 item 8 |
| `ssh` | `CodeRunner` | §11 item 4 |
| `mosh` | `CodeRunner` | §11 item 4 |
| `autossh` | `CodeRunner` | §11 item 4 |
| `nsenter` | `CodeRunner` | §11 item 4 |
| `unshare` | `CodeRunner` | §11 item 4 |
| `docker` | `CodeRunner` | §11 item 4 |
| `podman` | `CodeRunner` | §11 item 4 |
| `nerdctl` | `CodeRunner` | §11 item 4 |
| `kubectl` | `CodeRunner` | §11 item 4 |
| `oc` | `CodeRunner` | §11 item 4 |
| `lxc` | `CodeRunner` | §11 item 4 |
| `incus` | `CodeRunner` | §11 item 4 |
| `machinectl` | `CodeRunner` | §11 item 4 |
| `systemd-run` | `CodeRunner` | §11 item 4 |
| `systemd-nspawn` | `CodeRunner` | §11 item 4 |
| `firejail` | `CodeRunner` | §11 item 4 |
| `bwrap` | `CodeRunner` | §11 item 4 |
| `flatpak-spawn` | `CodeRunner` | §11 item 4 |
| `toolbox` | `CodeRunner` | §11 item 4 |
| `distrobox` | `CodeRunner` | §11 item 4 |
| `distrobox-enter` | `CodeRunner` | §11 item 4 |
| `multipass` | `CodeRunner` | §11 item 4 |
| `vagrant` | `CodeRunner` | §11 item 4 |
| `limactl` | `CodeRunner` | §11 item 4 |
| `colima` | `CodeRunner` | §11 item 4 |
| `runuser` | `CodeRunner` | §11 item 4 |
| `setpriv` | `CodeRunner` | §11 item 4 |
| `parallel` | `CodeRunner` | §11 item 4 |
| `find` | `ConditionalRunner` | §11 item 4 |
| `git` | `ConditionalRunner` | §11 item 4 |
| `git status` | `HomeReadOnly` | §11 item 10 |
| `git log` | `HomeReadOnly` | §11 item 10 |
| `git diff` | `HomeReadOnly` | §11 item 10 |
| `git show` | `HomeReadOnly` | §11 item 10 |
| `git ls-files` | `HomeReadOnly` | §11 item 10 |
| `git clone` | `DerivedDestinationWriter` | §11 item 10 |
| `git checkout` | `DerivedDestinationWriter` | §11 item 10 |
| `sed` | `ConditionalRunner` | §11 item 4; §11 item 8 |
| `cp` | `DerivedDestinationWriter` | §11 item 10 |
| `mv` | `DerivedDestinationWriter` | §11 item 10 |
| `rsync` | `DerivedDestinationWriter` | §11 item 10 |
| `tar` | `DerivedDestinationWriter` | §11 item 10 |
| `unzip` | `DerivedDestinationWriter` | §11 item 10 |
| `zsh` | `OutsideModel` | §11 item 4 |
| `ksh` | `OutsideModel` | §11 item 4 |
| `fish` | `OutsideModel` | §11 item 4 |
| `ash` | `OutsideModel` | §11 item 4 |
| `csh` | `OutsideModel` | §11 item 4 |
| `tcsh` | `OutsideModel` | §11 item 4 |
| `mksh` | `OutsideModel` | §11 item 4 |
| `yash` | `OutsideModel` | §11 item 4 |
| `rbash` | `OutsideModel` | §11 item 4 |
| `posh` | `OutsideModel` | §11 item 4 |
| `elvish` | `OutsideModel` | §11 item 4 |
| `xonsh` | `OutsideModel` | §11 item 4 |
| `nohup` | `OutsideModel` | §11 item 4; §11 item 10 |
| `builtin` | `OutsideModel` | §11 item 4; §11 item 10 |
| `busybox` | `OutsideModel` | §11 item 4; §11 item 10 |
| `toybox` | `OutsideModel` | §11 item 4; §11 item 10 |
| `setsid` | `OutsideModel` | §11 item 4; §11 item 10 |
| `unbuffer` | `OutsideModel` | §11 item 4; §11 item 10 |
| `caffeinate` | `OutsideModel` | §11 item 4; §11 item 10 |
| `sandbox-exec` | `OutsideModel` | §11 item 4; §11 item 10 |
| `chroot` | `OutsideModel` | §11 item 4; §11 item 10 |
| `ionice` | `OutsideModel` | §11 item 4; §11 item 10 |
| `stdbuf` | `OutsideModel` | §11 item 4; §11 item 10 |
| `chrt` | `OutsideModel` | §11 item 4; §11 item 10 |
| `taskset` | `OutsideModel` | §11 item 4; §11 item 10 |
| `flock` | `OutsideModel` | §11 item 4; §11 item 10 |
| `script` | `OutsideModel` | §11 item 4; §11 item 10 |
| `arch` | `OutsideModel` | §11 item 4; §11 item 10 |
