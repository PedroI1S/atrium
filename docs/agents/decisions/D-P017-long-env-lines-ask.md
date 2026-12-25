# D-P017: under Full Access, a long `env` line that can't be read in full may ask

**2026-12-25, decided by Pedro** (D-013), for issue [#48](https://github.com/PedroI1S/atrium/issues/48). It changes part of D-133.

**The case.** An `env` line with an option that `env` doesn't have can be read in many ways, and the engine lists only so many. D-133 kept `dev`'s behaviour for such a line: Allow under Full Access unless a hard deny applies. That also lets a line through whose words could hide a command, for example behind a quote or a backslash.

Pedro was asked whether Atrium may ask on these long lines under Full Access. The alternative was to ask only when a dangerous command is recognised, which could let a disguise through. He chose "Pode perguntar" (it may ask), as recommended.

- **Rule:** when a reading was left out, and a word of the line could hide a command, the line asks, under Full Access too.
- **What stays of D-133:** a long line in which no word could hide a command keeps `dev`'s Allow, such as D-133's own (`env -A0 v0 … make`).
- **Accepted cost:** some harmless lines newly ask under Full Access. Measured: 172 of 8,892 ordinary lines, all of them with `env -Z`, an option the engine doesn't know, and with 25 words or more.
