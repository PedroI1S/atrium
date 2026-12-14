# D-P005: under Full Access, a call also runs when Atrium doesn't know everything it protects

**2026-12-14, decided by Pedro** under D-013, while M2S1-06 was in review. It settles how far D-P003 goes.

**The case.** Sometimes Atrium reads a call in full (an edit of `proj/a.txt`) but can't establish every path it protects: the user's systemd didn't say where its unit folders are, a unit folder's entries can't be read, or `~/.ssh` can't be listed. The engine then marks every target that could be one of those paths Unread (D-145 rule 4, D-234, D-237). Until D-P003 that asked in every setting. Six Linux tests of M1-64 failed on it, and neither the macOS test run nor the first review had shown it.

Pedro was asked whether D-P003 covers this, with the recommendation that Full Access keep asking. He chose "Passar direto" (let it run).

- **Rule:** under FullAccess, an Unread part is Allow\* whatever made it Unread, a gap in the protected set included.
- **What still holds:** every path Atrium did establish stays a hard deny in every setting, the default service folders included. Every other preset still asks, with the Unread notice.
- **Accepted cost:** while such a failure lasts, a Full Access thread can change a service file of Atrium or a credential that Atrium couldn't identify, without being shown. The same goes for the service manager's own programs (`systemctl --user`, `launchctl`), which are Unread (program).
- **Tests:** a FullAccess verdict no longer shows that a call was read in full or that there is no gap. Tests that relied on it check a Home thread, or an Any rule, as well.
