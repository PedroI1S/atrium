# M1-62-gate-r3-policy-tools handoff

Branch `agent/opus/M1-62-gate-r3-policy-tools`, from `dev` @ `294eb04` (rebased onto `dev` @ `0839737` after the commit, as the coordinator asked). Neon r3 findings 1, 2, 3, 5, 6 and 7, and D-233.

## Status of the findings

| Finding | Status | Where |
|---|---|---|
| 1. `patch`, `git apply`/`am` write the files the patch names | Fixed. `patch` has `derived: Always`. `git apply`, `am`, `restore`, `switch`, `checkout`, `worktree` and `clone` are `GitSubModel::Derived`, so they are `Unread(DerivedDestinations)`: a non-rememberable Ask. HardDeny checks still run on the explicit operands (`-i`, `-o`/`--output=`, `-r`, the patch file). | `tools.rs` (`PATCH`, `GIT_SUB_ROWS`), `trees.rs` (`apply_modeled`, `apply_git`) |
| 2. `cp` into a folder, `ln -s` targets | Fixed. P2 (`command.rs::derived_names`) resolves each `<folder>/<basename(src)>` as a Write. "Into a folder" means `-t`, more than 2 operands, a trailing `/`, a glob, or an existing folder (or one that can't be read). A glob or a bad basename makes it `Unread(DerivedDestinations)`. `ln -s` targets resolve against the link's folder (`-t`, the last operand's folder, or `dirname(link)`). `ln -r`/`--relative` is listed as Unread. `cp -s` is off `cp`'s list. `dev` (`words.rs::derived_words`) adds the same names as Write words. | `command.rs`, `dev/words.rs`, `tools.rs` (`CP_OPTS`, `LN_OPTS`) |
| 3. `git grep` reads trees | Fixed. `git grep` is `GitSubModel::TreeReader`: operands are Path/Read, the first operand without `-e` is the Pattern, and it reads recursively with links followed at the root. Its list leaves out `-O`/`--open-files-in-pager`, `--textconv`, `--recurse-submodules` and `-f`; `--no-index` is listed (it reads the folder as files, which the tree reading already covers). | `trees.rs::git_grep`, `GIT_GREP_OPTS` |
| 5. `git log`/`show` `--ext-diff`/`--textconv` | Fixed. Both are off the lists, so they are Unread. Their diff options are `GIT_DIFF_OPTS`, matched by prefix (`more`, `prefixes_in_more_only`). The revision options are matched whole, so `--ext` can't abbreviate to `--extended-regexp`. | `GIT_LOG_OPTIONS` |
| 6. Separate-word outputs | Fixed. `git archive -o`, `curl -o`/`--output`/`-D`/`-c`/`--trace*`/`--stderr` and `wget -O`/`-o`/`-a` are `WrP` values. That makes them known writers (`writes_by_options`), so the device and link checks run on separate-word values. `curl -O`, a `curl -o` `#` template without `-g`, and `wget` without `-O`/`--spider` are `DerivedDestinations`. | `CURL_OPTS`, `WGET_OPTS`, `GIT_ARCHIVE_OPTS`, `trees.rs::curl_output_template` |
| 7. `push --recurse-submodules` | Fixed. git 2.56.1 takes the next word as its value (`git push --recurse-submodules nosuchremote +main` gives "fatal: bad recurse-submodules argument: nosuchremote"). The option is `lou`: with a value it is Unread, and bare it marks the next word as doubted, so `dev`'s `force_push` never counts that word as the remote. `+main` after it stays protected. The other `PARSE_OPT_OPTARG` options were probed the same way (below). | `GIT_PUSH_OPTS`, `options.rs` (`doubt_next`), `dev/deny.rs::force_push` |
| D-233 closed lists | Done. Every `TOOLS` program row has a closed list or a model that makes anything unlisted Unread (table below). A git subcommand with no row is `OutsideToolModel`. | `tools.rs`, `options.rs`, `trees.rs::apply_find` |

The tests are in `crates/atrium-core/tests/m1_gate_r3_tools.rs`: 18 tests, 172 lines × settings. On the branch point 15 of them failed (588 failing checks) and 3 passed. Now all 18 pass.

## Design notes

- `ModeledOptions` gained four fields:
  - `more`: a second slice, such as git log's diff options or `head`/`tail`'s `-0`…`-9`.
  - `prefixes_in_more_only`.
  - `derived` (`DerivedByOptions::{Never, Always, UnlessAny}`).
  - The defaults `TOOL` and `GIT_SUB`.
- `OptArg::UnreadOptional` is used for `=`-only options that git also reads from the next word when they come bare.
- `GIT_SUB_ROWS` and `lookup_git_sub` match case-insensitively (D-231). The charge is `(len+1)*(rows+1)`.
- `find` (`trees.rs::apply_find`, `FIND_PRIMARIES`):
  - Every word is a primary from the list, a value of one, or an operand.
  - An unlisted primary is `UnknownFlag`.
  - `-H`, `-L` and `-follow` are `UnsupportedFlagEffect`.
  - `-delete` is listed. Its deletes stay checked as before (every `find` word is ReadWrite, plus `dev`'s `find_delete`).
- **Budget (§8): the shared reader now reads argv in place.** `options::ArgvBytes` is implemented for `[A: AsRef<[u8]>]` and `[Word]`, so P2, P3 and `dev` no longer copy the word list.
  - P3 (`apply_modeled`) skips reading when no word starts with `-` and there is no key bundle.
  - The `evaluate.rs` value pass skips reading when no word starts with `-` and none is globbed.
  - `dev`'s `writes_by_options` returns early for a list with no writing option.
  - `dev`'s `force_push` reads only git.
  - Without these, listing `cat` etc. ran `d208_a_deep_cd_chain_fits_the_budget` out of allocation budget. With them, its line uses exactly the branch point's allocation (14,585 bytes left both times) and about 66K more compute units (of the 16.7M budget). No budget was changed.

## Audit: `TOOLS` rows

| Row | Model after D-233 |
|---|---|
| `ls`, `pwd`, `cat`, `head`, `tail`, `wc`, `file`, `stat`, `du`, `df`, `which`, `uname`, `date`, `whoami`, `tree` | `MODELED_OPTIONS` list (new here: all but `wc`, `du`, `tree`, which come from M1-59) |
| `rg`, `grep`, `egrep`, `fgrep`, `zgrep`, `ggrep`, `rgrep` | the existing search flag tables (`RG_FLAGS`, `GREP_FLAGS`): an unknown flag is Unread (unchanged) |
| `command`, `exec`, `nice`, `timeout`, `time`, `env` | wrapper option readers (unchanged): an unlisted option is Unread (D-223) |
| `sh`, `bash`, `dash`, `awk`/`gawk`/`mawk`, `perl`, `python`, `python3`, `node`, `ruby`, `eval`, `xargs`, `source`, `.`, `npx`, `cargo`, `pipx`, and the container/remote/sandbox runners (`ssh` … `parallel`, `su`) | code runners: inline code or a program is Unread (unchanged) |
| `find` | `FIND_PRIMARIES` (new) |
| `git` | `GIT_GLOBAL_OPTIONS` + `GIT_SUB_ROWS` (new); no row means `OutsideToolModel` |
| `sed` | the sed script model (unchanged) |
| `cp`, `mv`, `rsync`, `tar`, `unzip` | M1-59 lists; `cp -s` removed, `cp` and `ln` names derived (finding 2) |
| outside shells, wrappers and reserved words (`zsh` … `coproc`), `cd`/`pushd`/`popd` | `OutsideToolModel`, or the `cd` model (unchanged) |
| `MODELED_OPTIONS` tools not in `TOOLS`: `zip`, `diff`, `ln`, `install`, `sort`, `patch`, `curl`, `wget` | lists; `patch` is `derived: Always`; `curl`/`wget` are new |

## Audit: every option of every new list

Arity: **flag**; **value** (next word, attached, or `=`); **`=`opt** (long, value only after `=`); **opt-att** (short, value only attached); **Unread** (listed, so the unit is Unread). Values are Text unless the line says otherwise.

The rule is D-231's. An option is portable when GNU coreutils, BSD/macOS and busybox agree on it, or when an implementation without it rejects it and runs nothing. It is inert when it runs no code, follows no link, reads no file list, and names a path only as its `OptValue` says. Long names are matched whole, except in git's subcommand lists (prefixes, as git does).

**ls**: left out are `-L`, `-H`, `--dereference*` (they follow links), and every letter whose meaning or arity differs between GNU and BSD (`-B -D -G -I -N -O -P -T -U -W -X -Z -e -g -o -v -w`).

| Entry | Arity | Why inert |
|---|---|---|
| `-a`/`--all` | flag | lists more names |
| `-A`/`--almost-all` | flag | lists more names |
| `-b`/`--escape` | flag | output format |
| `-C` | flag | output format |
| `-c` | flag | sort/time key |
| `-d`/`--directory` | flag | lists the folder itself |
| `-f` | flag | unsorted |
| `-F` | flag | output format |
| `-h`/`--human-readable` | flag | output format |
| `-i`/`--inode` | flag | output format |
| `-k`/`--kibibytes` | flag | output format |
| `-l` | flag | output format (lstat) |
| `-m` | flag | output format |
| `-n`/`--numeric-uid-gid` | flag | output format |
| `-p`/`--file-type` | flag | output format |
| `-q`/`--hide-control-chars` | flag | output format |
| `-R`/`--recursive` | flag | reads below, links not followed (as before) |
| `-r`/`--reverse` | flag | sort order |
| `-S`/`--size` | flag | sort key |
| `-s` | flag | output format |
| `-t` | flag | sort key |
| `-u` | flag | sort/time key |
| `-x` | flag | output format |
| `-1` | flag | output format |
| `--author` | flag | output format |
| `--full-time` | flag | output format |
| `--group-directories-first` | flag | sort order |
| `--ignore-backups` | flag | lists fewer names |
| `--literal` | flag | output format |
| `--show-control-chars` | flag | output format |
| `--si` | flag | output format |
| `--zero` | flag | output format |
| `--help`, `--version` | flag | print only |
| `--classify` | `=`opt | output format |
| `--color` | `=`opt | output format |
| `--hyperlink` | `=`opt | output format |
| `--block-size` | value | output format |
| `--format` | value | output format |
| `--hide` | value | pattern; lists fewer names |
| `--ignore` | value | pattern; lists fewer names |
| `--indicator-style` | value | output format |
| `--quoting-style` | value | output format |
| `--sort` | value | sort key |
| `--tabsize` | value | output format |
| `--time` | value | time key |
| `--time-style` | value | output format |
| `--width` | value | output format |

**pwd**

| Entry | Arity | Why inert |
|---|---|---|
| `-L` | flag | logical path |
| `-P` | flag | physical path (reads no file) |
| `--help`, `--version` | flag | print only |

**cat**: BSD's `-l` (it locks the output) is left out.

| Entry | Arity | Why inert |
|---|---|---|
| `-A`/`--show-all` | flag | output format |
| `-b`/`--number-nonblank` | flag | output format |
| `-e` | flag | output format |
| `-E`/`--show-ends` | flag | output format |
| `-n`/`--number` | flag | output format |
| `-s`/`--squeeze-blank` | flag | output format |
| `-t` | flag | output format |
| `-T`/`--show-tabs` | flag | output format |
| `-u` | flag | unbuffered |
| `-v`/`--show-nonprinting` | flag | output format |
| `--help`, `--version` | flag | print only |

**head**

| Entry | Arity | Why inert |
|---|---|---|
| `-n`/`--lines` | value | count |
| `-c`/`--bytes` | value | count |
| `-q`/`--quiet`, `--silent` | flag | output format |
| `-v`/`--verbose` | flag | output format |
| `-z`/`--zero-terminated` | flag | delimiter |
| `--help`, `--version` | flag | print only |
| `-0` … `-9` (10 entries, `more`) | flag | obsolete `-N` count |

**tail**: `-F`, `--follow`, `--retry`, `--pid`, `-s` (its arity differs on BSD) and `-r` are left out, with every other option.

| Entry | Arity | Why inert |
|---|---|---|
| `-n`/`--lines` | value | count |
| `-c`/`--bytes` | value | count |
| `-f` | flag | keeps reading the same files |
| `-q`/`--quiet`, `--silent` | flag | output format |
| `-v`/`--verbose` | flag | output format |
| `-z`/`--zero-terminated` | flag | delimiter |
| `--help`, `--version` | flag | print only |
| `-0` … `-9` (10 entries, `more`) | flag | obsolete `-N` count |

**file**: these are left out:
- `-C`/`--compile` (writes a magic file);
- `-m`/`--magic-file` and `-f`/`--files-from` (read a file list or database);
- `-L`/`--dereference` (follows links);
- `-z`/`-Z` (decompress, maybe with a program);
- `-s` (reads devices);
- `-i` (GNU: MIME; macOS: skip regular files);
- every other option.

| Entry | Arity | Why inert |
|---|---|---|
| `-b`/`--brief` | flag | output format |
| `-h`/`--no-dereference` | flag | follows less |
| `-k`/`--keep-going` | flag | output format |
| `--mime`, `--mime-type`, `--mime-encoding` | flag | output format |
| `--help`, `--version` | flag | print only |

**stat**: these are left out:
- `-L`/`--dereference` (follows links);
- `-f` (GNU: the file system; BSD: a format);
- `-t` (GNU: terse; BSD: a time format);
- `-x`, `-n`, `-r`, `-s`;
- every other option.

| Entry | Arity | Why inert |
|---|---|---|
| `-c` | value | format |
| `--format`, `--printf` | value | format |
| `--terse` | flag | output format |
| `--file-system` | flag | statfs, reads no file |
| `--help`, `--version` | flag | print only |

**df**: `-T` (GNU: print types; BSD: a type list), `-x`, `-m`, `-g`, `-b` and `-n` are left out, with every other option.

| Entry | Arity | Why inert |
|---|---|---|
| `-a`/`--all` | flag | lists more |
| `-h`/`--human-readable` | flag | output format |
| `-H` | flag | output format |
| `--si` | flag | output format |
| `-i`/`--inodes` | flag | output format |
| `-k` | flag | output format |
| `-l`/`--local` | flag | lists fewer |
| `-P`/`--portability` | flag | output format |
| `--print-type`, `--total` | flag | output format |
| `--sync`, `--no-sync` | flag | statfs timing |
| `--help`, `--version` | flag | print only |
| `-t`/`--type` | value | fs type filter |
| `--exclude-type` | value | fs type filter |
| `--block-size` | value | output format |
| `--output` | `=`opt | column list |

**which**: `-s` is left out, and so is every GNU `which` option (`--read-alias` and `--read-functions` read their input as shell code).

| Entry | Arity | Why inert |
|---|---|---|
| `-a` | flag | prints every match |

**uname**

| Entry | Arity | Why inert |
|---|---|---|
| `-a`/`--all`, `-s`/`--kernel-name`, `-n`/`--nodename`, `-r`/`--kernel-release`, `-v`/`--kernel-version`, `-m`/`--machine`, `-p`/`--processor`, `-i`/`--hardware-platform`, `-o`/`--operating-system` (9 entries) | flag | field selection |
| `--help`, `--version` | flag | print only |

**date**: these are left out:
- `-s`/`--set` (sets the clock);
- `-f`/`--file` (reads a file of dates; BSD: an input format);
- `-r`/`--reference` (GNU: a file; BSD: seconds);
- `-d` (GNU: a date; BSD: sets the kernel's DST);
- `-v`, `-n`;
- every other option.

| Entry | Arity | Why inert |
|---|---|---|
| `-u`/`--utc`, `--universal` | flag | time zone |
| `-R`/`--rfc-email` | flag | output format |
| `-j` | flag | BSD: don't set the clock (GNU rejects it) |
| `-I` | opt-att | output format |
| `--iso-8601` | `=`opt | output format |
| `--rfc-3339` | value | output format |
| `--date` | value | date string (GNU only; BSD rejects it) |
| `--debug` | flag | diagnostics |
| `--help`, `--version` | flag | print only |

**whoami**

| Entry | Arity | Why inert |
|---|---|---|
| `--help`, `--version` | flag | print only |

**curl**: these are left out:
- `-K`/`--config` (reads options from a file);
- `-n`/`--netrc*` (read `~/.netrc`);
- `-d`/`--data`, `--data-binary`, `--data-urlencode`, `--json`, `-F`/`--form`, `-H`/`--header`, `-w`/`--write-out`, `-b`/`--cookie` (an `@file` or a plain name reads a file);
- `-T`/`--upload-file`;
- `-J`, `--remote-name-all`, `--output-dir`, `--create-dirs` (derived or created names);
- `-E`/`--cert`, `--key`, `--cacert`, `--capath` (read files);
- every other option.

| Entry | Arity | Why inert |
|---|---|---|
| `-s`/`--silent` | flag | output |
| `-S`/`--show-error` | flag | output |
| `-L`/`--location` | flag | follows HTTP redirects (no file) |
| `-f`/`--fail`, `--fail-with-body`, `--fail-early` | flag | exit status |
| `-I`/`--head` | flag | request method |
| `-i`/`--include` | flag | output |
| `-k`/`--insecure` | flag | TLS check off (no file) |
| `-v`/`--verbose` | flag | output |
| `-#`/`--progress-bar`, `--no-progress-meter` | flag | output |
| `--compressed` | flag | encoding |
| `-g`/`--globoff` | flag | no URL globbing (stops the `#` template) |
| `-G`/`--get` | flag | request method |
| `-N`/`--no-buffer` | flag | output |
| `-4`/`--ipv4`, `-6`/`--ipv6` | flag | resolver |
| `--http1.1`, `--http2` | flag | protocol |
| `-R`/`--remote-time` | flag | metadata of the file it writes |
| `--path-as-is` | flag | URL handling |
| `--retry-connrefused`, `--retry-all-errors` | flag | retries |
| `--ssl-reqd` | flag | TLS |
| `--help`, `-V`/`--version` | flag | print only |
| `-O`/`--remote-name` | Unread | name from the URL (`DerivedDestinations`) |
| `-X`/`--request` | value | method |
| `-A`/`--user-agent` | value | header |
| `-e`/`--referer` | value | header |
| `-m`/`--max-time`, `--connect-timeout` | value | timing |
| `--retry`, `--retry-delay`, `--retry-max-time` | value | retries |
| `-r`/`--range` | value | range |
| `--limit-rate` | value | rate |
| `-x`/`--proxy` | value | proxy URL |
| `-u`/`--user` | value | credentials text (no file) |
| `--data-raw`, `--form-string` | value | literal body (no `@file`) |
| ~~`--url`~~ | removed in round 2 | `@file` reads a URL list and names outputs after it (curl 8.13) |
| `-o`/`--output` | value WrP | known writer; a `#` template without `-g` is `DerivedDestinations` |
| `-D`/`--dump-header` | value WrP | known writer |
| `-c`/`--cookie-jar` | value WrP | known writer |
| `--trace`, `--trace-ascii` | value WrP | known writer |
| `--stderr` | value WrP | known writer |

**wget**: these are left out:
- `-e`/`--execute` (runs a wgetrc command), `--config`;
- `-i` (reads a URL list);
- `-r`, `-m`, `-p`, `-k`, `-x`, `-N`, `-P` (recursive or derived writes, base folder);
- `-b` (background, writes `wget-log`);
- `-B`, `-F`, `-E`, `-l`, `-A`, `-R`, `-D`, `--content-disposition`, `--trust-server-names`;
- `--post-file`, `--body-file` (read files);
- every other option.

`derived: UnlessAny(-O, --output-document, --spider)`: without one of these, wget names the file from the URL.

| Entry | Arity | Why inert |
|---|---|---|
| `-q`/`--quiet`, `-v`/`--verbose`, `--no-verbose` | flag | output |
| `-n` | value | `-nv`/`-nc`/`-nd`… (cluster tail read as text; never a path) |
| `-c`/`--continue` | flag | appends to the named file |
| `--spider` | flag | writes no file |
| `-S`/`--server-response` | flag | output |
| `--no-check-certificate`, `--https-only` | flag | TLS |
| `-4`/`--inet4-only`, `-6`/`--inet6-only` | flag | resolver |
| `--show-progress` | flag | output |
| `--no-config` | flag | reads less |
| `-h`/`--help`, `-V`/`--version` | flag | print only |
| `-O`/`--output-document` | value WrP | known writer |
| `-o`/`--output-file` | value WrP | known writer (log) |
| `-a`/`--append-output` | value WrP | known writer (log) |
| `-t`/`--tries`, `-T`/`--timeout`, `-w`/`--wait` | value | timing |
| `-U`/`--user-agent`, `--header` | value | header |
| `--post-data`, `--body-data` | value | literal body |
| `--method` | value | method |
| `--limit-rate`, `--max-redirect`, `--progress` | value | transfer |
| `--user`, `--password` | value | credentials text |

**find** (`FIND_PRIMARIES`): these are left out:
- `-H`, `-L`, `-follow` (follow links; `UnsupportedFlagEffect`);
- `-fprint`, `-fprint0`, `-fprintf`, `-fls` (write a file);
- `-exec`, `-execdir`, `-ok`, `-okdir` (code runner, as before);
- `-newerXY`, `-xtype`, `-context`, `-files0-from`;
- BSD's `-E`, `-X`, `-d`, `-s`, `-x`, `-f`.

| Entry | Arity | Why inert |
|---|---|---|
| `-P` | flag | never follows links |
| `!`, `(`, `)`, `,`, `-not`, `-a`, `-and`, `-o`, `-or` | operator | expression |
| `-delete` | flag | deletes below the roots: every word ReadWrite + `dev`'s `find_delete` (as before) |
| `-print`, `-print0`, `-ls` | flag | stdout |
| `-prune`, `-depth`, `-quit`, `-xdev`, `-mount`, `-noleaf`, `-daystart`, `-ignore_readdir_race`, `-noignore_readdir_race` | flag | walk control |
| `-true`, `-false`, `-empty`, `-nouser`, `-nogroup`, `-readable`, `-writable`, `-executable` | flag | test |
| `-help`, `--help`, `-version`, `--version` | flag | print only |
| `-name`, `-iname`, `-path`, `-ipath`, `-wholename`, `-iwholename`, `-regex`, `-iregex`, `-regextype`, `-lname`, `-ilname` | value | pattern |
| `-type`, `-perm`, `-user`, `-group`, `-uid`, `-gid`, `-size`, `-links`, `-inum`, `-fstype` | value | test |
| `-mtime`, `-atime`, `-ctime`, `-mmin`, `-amin`, `-cmin`, `-used` | value | time test |
| `-maxdepth`, `-mindepth` | value | walk control |
| `-printf` | value | stdout format |
| `-newer`, `-anewer`, `-cnewer`, `-samefile` | value RdP | reads that file's metadata |

### git (`GIT_SUB_ROWS`)

These rows have an option list: `status`, `log`, `show` (log's list), `diff`, `branch`, `rev-parse`, `ls-files`, `cat-file`, `push`, `add`, `commit`, `fetch`, `archive`.
- `grep` is a TreeReader.
- `apply`, `am`, `restore`, `switch`, `checkout`, `worktree` and `clone` are Derived.
- Every other subcommand is `OutsideToolModel`.

`diff` (`GIT_DIFF_OPTS`), the global options and `push` keep M1-59's audit. In `push`, `--recurse-submodules` is now `lou`.

**Arity evidence.** The probes ran on git 2.56.1 in a scratch repo. Each `PARSE_OPT_OPTARG` option was given a next word, to see whether git takes it as the value. `lo` options (`--porcelain`, `--column`, `--abbrev`, `--decorate`, `--pretty`, `--format` on log, `--short`/`--abbrev-ref` on rev-parse, `--color`, …) don't take it. `git log --line-range=…` gives "fatal: unrecognized argument", so `--line-range` is not listed, and `-L` is.

**git status**: `--pathspec-from-file` (reads a list) and every other option are left out.

| Entry | Arity | Why inert |
|---|---|---|
| `-s`/`--short`, `-b`/`--branch`, `--show-stash`, `--long`, `-v`/`--verbose`, `-z` | flag | output format |
| `--ahead-behind`, `--no-ahead-behind`, `--renames`, `--no-renames`, `--no-column` | flag | output |
| `--porcelain` | `=`opt | output format |
| `-u` | opt-att | untracked mode |
| `--untracked-files`, `--ignored`, `--ignore-submodules`, `--column`, `--find-renames` | `=`opt | output selection |

**git log / git show** (also every `GIT_DIFF_OPTS` entry, by prefix). These are left out:
- `--ext-diff`, `--textconv` (run the drivers the config names; finding 5);
- `--show-signature` (runs the verifying program);
- `--stdin`, `--bisect`, `--diff-merges`, `--exclude-hidden`, `--encoding`, `--glob`, `--exclude`;
- every other option.

`--output` is in the diff list, as WrP (M1-59).

| Entry | Arity | Why inert |
|---|---|---|
| `--oneline`, `--graph`, `--no-decorate`, `--clear-decorations`, `--source`, `--abbrev-commit`, `--no-abbrev-commit`, `--relative-date`, `--log-size`, `--parents`, `--children`, `--left-right` | flag | output format |
| `--all`, `--reflog`, `--first-parent`, `--merges`, `--no-merges`, `--do-walk`, `--not`, `--ignore-missing`, `--single-worktree`, `--root` | flag | revision selection (`--alternate-refs` removed in round 2: runs `core.alternateRefsCommand`) |
| `--topo-order`, `--date-order`, `--author-date-order`, `--reverse`, `--in-commit-order` | flag | order |
| `--full-history`, `--simplify-merges`, `--simplify-by-decoration`, `--dense`, `--sparse`, `--boundary`, `--show-pulls`, `--remove-empty` | flag | history simplification |
| `--left-only`, `--right-only`, `--cherry`, `--cherry-mark`, `--cherry-pick` | flag | symmetric difference |
| `--follow` | flag | rename tracking |
| `-i`/`--regexp-ignore-case`, `-E`/`--extended-regexp`, `-F`/`--fixed-strings`, `-P`/`--perl-regexp`, `--basic-regexp`, `--invert-grep`, `--all-match` | flag | message grep |
| `--no-min-parents`, `--no-max-parents` | flag | selection |
| `--use-mailmap`, `--no-use-mailmap`, `--mailmap`, `--no-mailmap` | flag | repository mailmap (not a file from the line) |
| `--no-expand-tabs`, `--no-notes`, `--standard-notes`, `--no-standard-notes` | flag | output |
| `--full-diff`, `--no-diff-merges`, `--remerge-diff`, `-m`, `-c`, `--cc`, `--dd`, `-t`, `-r` | flag | diff output |
| `-g`/`--walk-reflogs` | flag | reflog walk |
| `-4` … `-9` | flag | `-N` count (`-0`…`-3` are diff's `-0`/`-1`/`-2`/`-3`) |
| `--pretty`, `--format`, `--decorate`, `--expand-tabs`, `--notes`, `--show-notes`, `--show-linear-break` | `=`opt | output format |
| `--branches`, `--tags`, `--remotes`, `--no-walk`, `--ancestry-path` | `=`opt | revision selection |
| `--min-parents`, `--max-parents` | `=`opt | selection |
| `-n`, `--max-count`, `--skip` | value | count |
| `-L` | value | `start,end:file` or `:func:file`, read from history |
| `--since`, `--after`, `--until`, `--before`, `--max-age`, `--min-age` | value | date |
| `--author`, `--committer`, `--grep` | value | pattern |
| `--date` | value | output format |
| `--decorate-refs`, `--decorate-refs-exclude` | value | pattern |

**git branch**: `--edit-description` (runs the editor), `--recurse-submodules` and every other option are left out.

| Entry | Arity | Why inert |
|---|---|---|
| `-a`/`--all`, `-r`/`--remotes`, `-v`/`--verbose`, `-l`/`--list`, `--show-current`, `-q`/`--quiet`, `-i`/`--ignore-case`, `--omit-empty`, `--no-color`, `--no-column`, `--no-abbrev` | flag | listing |
| `-d`, `-D`, `--delete`, `-m`, `-M`, `--move`, `-c`, `-C`, `--copy`, `-f`/`--force` | flag | refs in `.git` only (the row's `only` keeps these out of Home) |
| `--no-track`, `--unset-upstream`, `--create-reflog` | flag | refs/config in `.git` |
| `--color`, `--column`, `--abbrev`, `--track` | `=`opt | output / tracking mode |
| `-t` | opt-att | tracking mode |
| `--contains`, `--no-contains`, `--merged`, `--no-merged`, `--points-at` | value | commit |
| `--sort`, `--format` | value | output |
| `-u`/`--set-upstream-to` | value | upstream ref |

**git rev-parse**: `clusters: false`, `long_prefixes: false`. `--parseopt` and `--sq-quote` (they read the rest as data), `--resolve-git-dir` and every other option are left out.

| Entry | Arity | Why inert |
|---|---|---|
| `--show-toplevel`, `--show-prefix`, `--show-cdup`, `--git-dir`, `--git-common-dir`, `--absolute-git-dir`, `--is-inside-work-tree`, `--is-inside-git-dir`, `--is-bare-repository`, `--is-shallow-repository`, `--show-superproject-working-tree`, `--shared-index-path`, `--local-env-vars` | flag | prints repository facts |
| `--verify`, `-q`/`--quiet`, `--symbolic`, `--symbolic-full-name`, `--all`, `--sq`, `--not`, `--revs-only`, `--no-revs`, `--flags`, `--no-flags` | flag | output |
| `--short`, `--abbrev-ref`, `--branches`, `--tags`, `--remotes`, `--path-format`, `--since`, `--after`, `--until`, `--before`, `--disambiguate`, `--show-object-format` | `=`opt | output |
| `--default`, `--git-path` | value | text (`--git-path` prints a path, opens none; `--prefix` removed in round 2: the paths after it are read from another folder) |

**git ls-files**: `--recurse-submodules` and every other option are left out.

| Entry | Arity | Why inert |
|---|---|---|
| `-c`/`--cached`, `-d`/`--deleted`, `-m`/`--modified`, `-o`/`--others`, `-i`/`--ignored`, `-s`/`--stage`, `-u`/`--unmerged`, `-k`/`--killed` | flag | selection |
| `-z`, `-t`, `-v`, `-f`, `--directory`, `--no-empty-directory`, `--eol`, `--deduplicate`, `--full-name`, `--debug`, `--sparse`, `--resolve-undo` | flag | output |
| `--exclude-standard`, `--error-unmatch` | flag | selection |
| `--abbrev` | `=`opt | output |
| `-x`/`--exclude` | value | pattern |
| ~~`-X`/`--exclude-from`~~ | removed in round 2 | read at the top of the work tree, not the cwd (probed) |
| ~~`--exclude-per-directory`~~ | removed in round 2 | a file read in every folder visited |
| `--with-tree` | value | tree-ish |
| `--format` | value | output |

**git cat-file**: `--textconv` and `--filters` (they run drivers), `--follow-symlinks` and every other option are left out.

| Entry | Arity | Why inert |
|---|---|---|
| `-t`, `-s`, `-e`, `-p`, `-Z` | flag | object output |
| `--batch-all-objects`, `--buffer`, `--unordered`, `--allow-unknown-type` | flag | output |
| `--use-mailmap`, `--no-use-mailmap`, `--mailmap`, `--no-mailmap` | flag | repository mailmap |
| `--batch`, `--batch-check`, `--batch-command` | `=`opt | stdin batch format |

**git add**: these are left out:
- `-i`/`--interactive`, `-p`/`--patch`, `-e`/`--edit` (run the editor or a prompt loop);
- `--pathspec-from-file` (reads a list);
- every other option.

`--chmod` is listed: it changes the index only.

| Entry | Arity | Why inert |
|---|---|---|
| `-n`/`--dry-run`, `-v`/`--verbose`, `-f`/`--force` | flag | index only |
| `-u`/`--update`, `-A`/`--all`, `--no-all`, `--ignore-removal`, `--no-ignore-removal`, `-N`/`--intent-to-add` | flag | index only |
| `--refresh`, `--ignore-errors`, `--ignore-missing`, `--sparse` | flag | index only (`--renormalize` removed in round 2: runs the clean filters on every tracked file) |
| `--chmod` | value | index mode |

**git commit**: these are left out:
- `-e`/`--edit`, `-c`/`--reedit-message`, `-t`/`--template` (run the editor);
- `-p`/`--patch`, `--interactive`;
- `-S`/`--gpg-sign` (runs the signing program);
- `--pathspec-from-file`;
- every other option.

Hooks, which config selects, are outside the line (below).

| Entry | Arity | Why inert |
|---|---|---|
| `-a`/`--all`, `-i`/`--include`, `-o`/`--only` | flag | what is committed |
| `--reset-author`, `--amend`, `--allow-empty`, `--allow-empty-message`, `--no-edit`, `--no-post-rewrite`, `--no-gpg-sign` | flag | commit object |
| `--short`, `--branch`, `--porcelain`, `--long`, `-z`/`--null`, `--dry-run`, `--status`, `--no-status`, `-v`/`--verbose`, `-q`/`--quiet` | flag | output |
| `-s`/`--signoff`, `--no-signoff` | flag | message trailer |
| `-n`/`--no-verify`, `--verify` | flag | hooks off / default |
| `-u` | opt-att | untracked mode |
| `--untracked-files` | `=`opt | untracked mode |
| `-m`/`--message` | value | message |
| `-F`/`--file` | value RdP | reads the message file |
| `-C`/`--reuse-message` | value | commit (`--fixup` with `amend:`/`reword:`, and `--squash`, removed in round 2: they run the editor) |
| `--cleanup`, `--author`, `--date` | value | commit object (`--trailer` removed in round 2: runs `trailer.<key>.cmd`) |

**git fetch**: these are left out:
- `--upload-pack` (runs a program);
- `--recurse-submodules`, `--recurse-submodules-default`;
- `-u`/`--update-head-ok`;
- `--auto-maintenance`/`--auto-gc` (run maintenance);
- every other option.

| Entry | Arity | Why inert |
|---|---|---|
| `--all`, `-a`/`--append`, `--atomic`, `--multiple`, `--prefetch`, `--refetch`, `--set-upstream` | flag | refs in `.git` |
| `--unshallow`, `--update-shallow` | flag | history depth |
| `-f`/`--force`, `-k`/`--keep`, `-p`/`--prune`, `-P`/`--prune-tags`, `-n`/`--no-tags`, `-t`/`--tags` | flag | refs |
| `--no-recurse-submodules` | flag | fetches less |
| `-q`/`--quiet`, `-v`/`--verbose`, `--progress`, `--no-progress`, `--porcelain` | flag | output |
| `-4`/`--ipv4`, `-6`/`--ipv6` | flag | resolver |
| `--dry-run`, `--write-fetch-head`, `--no-write-fetch-head`, `--negotiate-only`, `--show-forced-updates`, `--no-show-forced-updates` | flag | refs |
| `--depth`, `--deepen`, `--shallow-since`, `--shallow-exclude` | value | history depth |
| `--refmap`, `--negotiation-tip` | value | refspec |
| `-j`/`--jobs` | value | count |
| `--filter` | value | object filter |
| `-o`/`--server-option` | value | text sent to the server |

**git grep** (TreeReader; finding 3): these are left out:
- `-O`/`--open-files-in-pager` (runs a pager);
- `--textconv`;
- `--recurse-submodules`;
- `-f` (pattern file).

| Entry | Arity | Why inert |
|---|---|---|
| `--cached`, `--no-index`, `--untracked`, `--no-exclude-standard`, `--exclude-standard` | flag | what is searched (read recursively) |
| `-a`/`--text`, `--no-textconv` | flag | matching |
| `-i`/`--ignore-case`, `-I`, `-w`/`--word-regexp`, `-v`/`--invert-match` | flag | matching |
| `-E`/`--extended-regexp`, `-G`/`--basic-regexp`, `-F`/`--fixed-strings`, `-P`/`--perl-regexp` | flag | matching |
| `-h`, `-H`, `--full-name`, `-n`/`--line-number`, `--column`, `-l`/`--files-with-matches`, `--name-only`, `-L`/`--files-without-match`, `-z`/`--null`, `-o`/`--only-matching`, `-c`/`--count`, `--no-color`, `--break`, `--heading`, `-p`/`--show-function`, `-W`/`--function-context`, `-q`/`--quiet` | flag | output |
| `--all-match`, `--and`, `--or`, `--not` | flag | expression |
| `-r`/`--recursive`, `--no-recursive` | flag | depth |
| `--color` | `=`opt | output |
| `-e` | value | pattern (then every operand is a path) |
| `--max-depth`, `-m`/`--max-count`, `--threads` | value | count |
| `-A`/`--after-context`, `-B`/`--before-context`, `-C`/`--context` | value | count |
| `-0` … `-9` (10 entries, `more`) | flag | context count |

**git archive**: `--remote` and `--exec` are left out (code runner, remote).

| Entry | Arity | Why inert |
|---|---|---|
| `-l`/`--list`, `-v`/`--verbose`, `--worktree-attributes` | flag | output |
| `--prefix`, `--mtime` | value | archive contents (`--format` removed in round 2: may select `tar.<name>.command`) |
| `-o`/`--output` | value WrP | known writer (finding 6) |
| `--add-file` | value RdP | reads that file into the archive |
| `--add-virtual-file` | value | `path:content` text |

## Ordinary commands that now ask (D-233)

Each of these is a non-rememberable Ask in every setting, unless a HardDeny applies.
- `find -L …`, `find -H …`, `find … -follow` (link following; D-141's Allow under Any/FullAccess is gone).
- Every git subcommand without a row: `stash`, `reset`, `merge`, `pull`, `rebase`, `cherry-pick`, `revert`, `tag`, `remote`, `config`, `bisect`, `submodule`, `blame`, `shortlog`, `describe`, `reflog`, `clean`, `rm`, `mv`, `init`, `difftool`, `mergetool`, `show-ref`, `for-each-ref`, `ls-remote`, `ls-tree`, `notes`, `gc`, `fsck`, `help`, ….
- `git restore`, `git switch`, `git checkout`, `git worktree`, `git clone`, `git apply`, `git am` (finding 1, `DerivedDestinations`).
- `patch …` (finding 1; Allow under a prefix rule and FullAccess before).
- `cp` with a glob into a folder (`cp *.rs dst/`), and `cp`/`ln` whose source has no basename.
- `ln -sr`/`ln --relative`.
- `wget URL` without `-O` or `--spider`.
- `curl -O URL`, and `curl -o 'f_#1' URL` without `-g`.
- Any unlisted option of a listed tool. Common ones:
  - `ls -I…`, `ls -L`, `ls -G`, `ls -o`, `ls -g`;
  - `tail -F`, `tail --follow=name`;
  - `date -d …`, `date -r f`;
  - `stat -L`, `stat -f`;
  - `file -L`, `file -z`;
  - `git log --show-signature`, `git log --line-range=…` (git rejects it);
  - `git grep -O`, `git commit -S`, `git add -p`, `git fetch --recurse-submodules`.

## Existing test expectations changed (each required by D-233 or finding 1; each cites it in the code)

- `src/policy/v4/tools/tests.rs`:
  - `home_readonly_forbidden_flags_and_only_never_emit_unread`: `date -s now`, `date --file=/tmp/x` and `file -Cf list` are now `UnknownFlag` (Unread). They were "never Unread" before.
  - `conditional_runner_git_triggers_and_subcommands`: the near misses `git bisect start`, `git submodule status` and `git rebase main` may now carry `OutsideToolModel`. They still carry no code-runner trigger.
  - `outside_model_unknown_by_design_and_cd`: `patch -p1` moved out of the unknown-tool loop. It is now checked as `DerivedDestinations`, with roles Path/ReadWrite.
  - `d156_git_trigger_detection_never_consumes_option_values`: `git rebase -X ours main`, `git rebase --onto main`, `git difftool -t`/`--tool=`, `git mergetool -t` and `git push -u origin main` may now carry `OutsideToolModel`. They still carry no trigger.
- `tests/adversarial_m1_18.rs`:
  - `fix3_finding4_git_line_range_and_glob_class`: the three `git log --line-range…` rows went from `ALLOW4`/`ASKS_HOME_NO_PREFIX` to `D223`. git 2.56.1 has no `--line-range`.
  - `k2_links_at_any_hop…`: `find -L D -name '*rsa*'` and `find D -follow …` (2 and 3 hops) went from `[Ask, Allow, Allow]` to `[Ask, Ask, Ask]`. So did `find -L clean -name '*.rs'` and `find -L clean -name x.rs`.
- `tests/adversarial_ordinary.rs`, `round_6_ordinary_lines_keep_devs_verdict`: `find -L . -name '*.rs'` and `find -H src -type d` went from `[Ask, Ask, Allow, Allow]` to `d223`.
- `tests/m1_gate_bypasses.rs`:
  - `r1_f4_writer_flag_value_to_ordinary_file_is_unchanged`: `patch --output=out.c a.patch` in FullAccess went from Allow to `AskUnread`.
  - `r21_f4_a_line_read_in_full_takes_no_literal_tilde_from_dev`: the `ls -I'x…~/../../.ssh/id_rsa'` row is now `ls --ignore='x…~/../../.ssh/id_rsa'`, which keeps the test's intent: a listed value option, read in full, with no literal `~` from `dev`. `-I` is off `ls`'s list because GNU gives it a value and BSD doesn't, so the old line is Unread. D-213 then keeps `dev`'s literal `~` reading, which makes it a HardDeny.
- `tests/m1_gate_r2_tools.rs`, `d230_ordinary_commands_of_listed_tools`: `patch -p1 -i x.patch` went from `(Q, A, A)` to `(Q, N, N)`.
- My own d233 test: `find . -delete` was removed from the "unlisted" rows (`-delete` is listed). `tail -f f` was replaced with `tail --pid=1 f`. The `cp -t` test folder is `dkey`, not `dak`: P3's D-156 cluster scan of `cp` reads `-tdak` as containing `-a`, which is conservative and predates this work.

`find -delete` and `git log -L` were regressions in my first full run. Listing them fixed both, and their rows were not changed.

## Round 2 (Codex Sol review, `docs/agents/reviews/M1-62-gate-r3-policy-tools-round1.md`)

| Finding | Fix | Where |
|---|---|---|
| 1. `git grep --no-index -- PATTERN` | The first operand is the pattern even after a leading `--` (unless `-e` gave one). A later `--` starts the paths. So with no path, the implicit cwd root is read. | `trees.rs::git_grep` |
| 2. `ln` into a folder | `ln`, symbolic **and hard**, into a folder (`-t`, attached or separate, a trailing `/`, an existing folder, more than 2 operands) writes `<dest>/<basename(target)>`, resolved as a Write in P2. With one operand and no `-T`, the folder is the cwd. The relative-target check of `ln -s` is kept separately. `dev`'s `derived_words` adds the same names (`.` for the cwd case). | `command.rs::derived_names`, `push_derived_name`; `dev/words.rs::derived_words` |
| 3. `curl --url` | `--url` is off `CURL_OPTS`. A URL operand holding `file:` (any case), or, without `-g`, a `{`/`[` before its `://` (a glob can spell the scheme), is `Unread` (`UnsupportedFlagEffect`). | `CURL_OPTS`, `trees.rs::curl_local_url` |
| 4. `ls-files --exclude-per-directory` | Off the list. `-X`/`--exclude-from` is off too: probed, it is read at the top of the work tree, not the cwd. | `GIT_LS_FILES_OPTS` |
| 5. `--alternate-refs`, archive `--format` | Both off their lists. Probed on git 2.56.1: `git archive -o x.zip` ran `tar.zip.command`, while `x.tar`, `x.my.tar` and a name without a dot ran nothing. So an `-o` name with a `.` that doesn't end in `.tar` is `Unread`. | `GIT_LOG_OPTS`, `GIT_ARCHIVE_OPTS`, `trees.rs::archive_configured_output` |

**Re-audit (the three questions), more removals:**
- `git commit --trailer`: runs `trailer.<key>.cmd`.
- `git commit --fixup` and `--squash`: `amend:`/`reword:` run the editor, as `-e` does.
- `git add --renormalize`: runs the clean filters on every tracked file.
- `git rev-parse --prefix`: the paths after it are read from another folder.
- `git log`/`show`: `--pretty=`/`--format=` are kept, but a value that runs `gpg.program` is `Unread` (`trees.rs::git_format_runs_command`). That means a format string with `%G`, or a name that isn't a built-in one, since a `pretty.<alias>` may hold `%G` and git takes prefixes. For `git branch`, a `--format`/`--sort` value naming the `signature` atom is `Unread`.
- Kept, and checked or probed:
  - cwd-relative: `git diff -O`/`--output`, `git commit -F`, `git archive --add-file`, `tar -X` (even after `-C`), `diff`/`du -X`, `rsync --exclude-from`/`--include-from`/`--log-file`, `sort -T`/`--random-source`;
  - no `@file`: `curl -u`/`-e`/`-A`/`-x`/`--data-raw`/`--form-string`, `wget --header`/`--post-data`/`--body-data`;
  - text only: `git fetch --filter`/`-o`, `git status --ignore-submodules`, `git cat-file --batch-command`, `ls --hide`/`--ignore`, `date --date`, `stat --printf`.

**Repository configuration (coordinator: outside the promise, `m1-policy-rev4.md` §2 "Assumptions", and contract `m1.md`'s "known limit: a repository's own git config can run programs during git reads"):**
- These run on a listed subcommand with no option, and the current rows Allow them under a prefix rule and FullAccess, as before M1-62. Probed through the gate: `git status`, `git diff`, `git log -p`, `git add a`, `git commit -m x` and `git fetch origin` are Allow.
  - `git status`/`diff`/`ls-files`/`add`/`commit`: `core.fsmonitor`.
  - `git log`/`diff`: `core.pager`.
  - `git diff`: `diff.external`.
  - `log -p`/`show`/`diff`: textconv by default.
  - `git add`/`commit -a`: clean filters.
  - `git commit`: hooks, and the editor when there is no `-m`/`-F`/`-C`.
  - `git log`: `log.showSignature`.
  - `git fetch`/`push`: credential helpers and remote helpers.
- Config put **on the line** is covered: `git -c core.fsmonitor=x status`, `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsmonitor … git status`, `GIT_EXTERNAL_DIFF=x git diff`, `GIT_PAGER=x git log`, `GIT_DIR=…`, `--git-dir=…` and `-C …` are all a non-rememberable `Unread` Ask under a prefix rule and FullAccess.
- Likewise `curl` reads `~/.curlrc`, and `wget` reads `~/.wgetrc`.
- Nothing changed for these.

**Ordinary commands that now ask (round 2):**
- `git archive --format=…` (even `tar`), and `git archive -o x.zip` / `-o x.tar.gz`;
- `git log --alternate-refs`, and a custom or `%G` `--pretty`/`--format`;
- `git commit --trailer`/`--fixup`/`--squash`;
- `git add --renormalize`;
- `git ls-files -X`;
- `git rev-parse --prefix`;
- `curl --url`, `curl file:…`, and `curl '{a,b}.example.com'`-style scheme-position globs without `-g`. Globs after `://` still Allow.
- `ln` into a protected folder is now a HardDeny where it was an Allow.

**Tests (failing first):**
- `tests/m1_gate_r3_tools.rs`: `r2_f1_…` to `r2_f5_…`, 5 tests.
- `src/policy/v4/evaluate/dev/tests.rs`: `ln_into_a_folder_writes_the_derived_name`, which tests `dev` alone with the unit file protected.
- On `697cf25`, in a temporary worktree built with `RUSTFLAGS=--cfg tmpdbg_base` so no stale binary was reused, all 6 failed.
  - Every new Ask/Hard row failed there, usually as Allow under Any/prefix/FullAccess.
  - Two `git grep … -- PRIVATE -- <path>` rows are controls and passed there: a path after a second `--` was already read.
  - The `--fixup`/`--squash` rows were added after that run. Before their removal, the gate probe showed `git commit --fixup=amend:HEAD` as Allow.
- All pass now.

**Existing expectation changed (round 2):** `tests/adversarial_m1_18.rs`, `cr_12_ordinary_lines_keep_devs_verdict`. The row `git log --format=x:.npmrc` became `git log --format=tformat:x:.npmrc`. git reads a name without `%` as a `pretty.<alias>`, which may hold `%G`, so the old row is now Unread. The new row keeps the test's point (`.npmrc` inside a format is not a path) and still Allows.

## Round 3 (Codex Sol round 2, `docs/agents/reviews/M1-62-gate-r3-policy-tools-round2.md`: 1 major)

**Fix.** The `%G` guard is now lexical: in a user format, any `%` followed by any run of `+`, `-` and spaces, then `G`, is Unread. That covers `%+GS`, `%-GS`, `% GS` and `%+- GF`. The guard is `trees.rs::git_format_runs_command`, and the scan is linear: each scan stops at the next non-modifier.

**What git's `pretty.c` does.** `format_commit_item` takes one magic byte (`+`, `-` or space) and then the placeholder.
- A padding item (`%<(N)`, `%>(N)`, `%><(N)`, `%<|(N)`) pads the next `%` item. That item keeps its own `%`, so `%<(10)%-GK` is caught.
- `%xNN` and `%%` produce literal output, not placeholders. `%%G…` is flagged anyway, which is conservative.
- Branch `%(…signature…)` atoms were already matched by a case-insensitive substring, so `*signature` and `-signature` are covered.

**Tests.** `r2_f5_…` has 6 new rows in all four settings: `%+GS`, `format:%-GS`, `% GS`, `tformat:%+G?x`, `%<(10)%-GK` and `%+- GF`. Before the fix, five of the rows were Allow in all four settings. The sixth, `tformat:%+G?x`, was run unquoted then: the glob `?` made it ask in Home and under the prefix rule, but it was Allow under Any and FullAccess. It is quoted now. After the fix, all six are a non-rememberable Ask in every setting.

**Scope notes (coordinator):** D-238 makes service-manager controls `Unread (program)`. M1-64 makes that table change and may touch a file of this branch; on rebase, keep both sides.

## Not done / for the driver

- **Contract doc (done in round 1b).** The renderer (`tools.rs::render_markdown`) now adds two sections to `docs/contracts/m1-policy-rev4-tools.md`, the generated annex to §6:
  - §7, "Closed option lists". It gives every `MODELED_OPTIONS` list, with its reading rules and one line per option. Then come the `git` subcommand table, with the rule "a `git` subcommand without a row is Unread (`OutsideToolModel`)", the global options, each subcommand's list, and `FIND_PRIMARIES`.
  - §8, "`DerivedDestinations`". It lists every derived row: `TOOLS` writers, `patch`, `wget`, `curl`, `git apply`/`am`/`restore`/`switch`/`checkout`/`worktree`/`clone`, and the `cp`/`ln` name rule.
  - The intro bullets mention both sections.
  - `tool_table_markdown_matches_doc` stays green after regenerating (`UPDATE_TOOL_TABLE=1`).
  - `m1-policy-rev4.md` itself is hand-written and has no generated table, so it is unchanged.
- **Outside the line.** Hooks, pager, editor, diff and textconv drivers, credential helpers and `core.fsmonitor` all come from git config or the repository, not from the command line. `git commit` runs hooks, and `git log`/`diff` may use a configured pager or driver. The policy reads the line only, so this is unchanged by D-233.
- **Conservative `cp` scan.** The existing P3 D-156 scan treats `a`/`r`/`R` inside `cp -t<dir>` as cluster letters, so it may over-ask. This predates M1-62 and is left alone.
- `command.rs::derived_names` resolves each derived name through `resolve_literal_impl` and `push_checked`. Each one costs as an operand does.

## Verification

All commands used `CARGO_TARGET_DIR=/home/rodrigo/.t62-target-dir-x`, `RUSTUP_TOOLCHAIN=1.99.1` and `CARGO_BUILD_JOBS=8`.
- `cargo test -p atrium-core --no-fail-fast`:
  - on `294eb04`: 903 passed, 0 failed, 27 ignored;
  - rebased onto `dev` @ `0839737` (M1-63 merged; clean rebase): 913 passed, 0 failed, 27 ignored.
  - round 2: 919 passed, 0 failed, 27 ignored. The first run had 918 passed and 1 failed (the `cr_12` row above). After the fix, `adversarial_m1_18` was re-run alone and all 41 passed.
  - round 3: 919 passed, 0 failed, 27 ignored. The new rows are in an existing test. The 4 budget tests, `d208`, fmt and clippy are clean.
  - In round 2 the 4 budget tests, `d208`, `cargo fmt --all -- --check` and `clippy -D warnings` are clean too. The tool doc was regenerated with `UPDATE_TOOL_TABLE=1`.
- The 4 budget tests pass: `r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`. So does `d208_a_deep_cd_chain_fits_the_budget`.
- `cargo fmt --all -- --check` and `cargo clippy -p atrium-core --all-targets -- -D warnings`: clean, both before and after the rebase.
